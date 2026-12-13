//! Generates the plan's wire layout from `plan/tables/format.json`, the
//! table authority `exact-plan` generates its codec from: each table's row
//! width and, for every field, its byte offset and what it references. The
//! splitter and assembler move rows as bytes and rewrite only the references
//! this layout names, so a schema change needs no edit here.

use serde::Deserialize;
use std::fmt::Write as _;
use std::path::Path;

const SCHEMA: &str = "../plan/tables/format.json";

#[derive(Deserialize)]
struct Schema {
    header: Vec<Field>,
    tables: Vec<Table>,
}

#[derive(Deserialize)]
struct Table {
    name: String,
    fields: Vec<Field>,
}

#[derive(Deserialize)]
struct Field {
    name: String,
    codec: String,
}

fn main() {
    println!("cargo:rerun-if-changed={SCHEMA}");
    let text = std::fs::read_to_string(SCHEMA).expect("read plan/tables/format.json");
    let schema: Schema = serde_json::from_str(&text).expect("parse plan/tables/format.json");
    let index = |name: &str| {
        schema
            .tables
            .iter()
            .position(|t| t.name == name)
            .unwrap_or_else(|| panic!("format: no table `{name}`"))
    };
    let mut w = String::new();
    w.push_str("/// Every table, in wire order.\npub(crate) const TABLES: &[Table] = &[\n");
    for table in &schema.tables {
        let mut offset = 0;
        let mut fields = String::new();
        for field in &table.fields {
            let (codec, width) = match field.codec.as_str() {
                "u8" | "bool" => ("Codec::Plain".to_string(), 1),
                "u16" => ("Codec::Plain".to_string(), 2),
                "u32" | "i32" => ("Codec::Plain".to_string(), 4),
                "f64" => ("Codec::Plain".to_string(), 8),
                "str" => ("Codec::Str".to_string(), 4),
                "code" => ("Codec::Code".to_string(), 8),
                "bytes" => ("Codec::Bytes".to_string(), 8),
                other if other.starts_with("enum:") => ("Codec::Plain".to_string(), 1),
                other => {
                    let (kind, target, width) = if let Some(t) = other.strip_prefix("idx:") {
                        ("Idx", t, 4)
                    } else if let Some(t) = other.strip_prefix("opt:") {
                        ("Opt", t, 4)
                    } else if let Some(t) = other.strip_prefix("range:") {
                        ("Range", t, 8)
                    } else {
                        panic!("format: unknown codec `{other}`")
                    };
                    (format!("Codec::{kind}({})", index(target)), width)
                }
            };
            let _ = write!(
                fields,
                "Field {{ name: {:?}, offset: {offset}, codec: {codec} }}, ",
                field.name
            );
            offset += width;
        }
        let _ = writeln!(
            w,
            "    Table {{ name: {:?}, width: {offset}, fields: &[{fields}] }},",
            table.name
        );
    }
    w.push_str("];\n\n/// The header's variable fields after the fixed integers, in wire order: `true` for a length-prefixed string, `false` for a u32.\npub(crate) const HEADER: &[(&str, bool)] = &[\n");
    for field in &schema.header {
        let string = match field.codec.as_str() {
            "string" => true,
            c if c.starts_with("opt:") => false,
            c => panic!("format: unknown header codec `{c}`"),
        };
        let _ = writeln!(w, "    ({:?}, {string}),", field.name);
    }
    w.push_str("];\n\n/// Table indices by name.\n#[allow(dead_code)]\npub(crate) mod t {\n");
    for (i, table) in schema.tables.iter().enumerate() {
        let _ = writeln!(
            w,
            "    pub const {}: usize = {i};",
            table.name.to_uppercase()
        );
    }
    w.push_str("}\n");
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("layout.rs");
    std::fs::write(out, w).expect("write layout.rs");
}
