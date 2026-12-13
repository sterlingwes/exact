//! What a plan needs of the client that runs it: the data sources it asks,
//! the native modules and package views it uses, the host commands its
//! actions issue, and the files it names. The preamble carries it ahead of
//! any table so a client can refuse a stream it cannot serve, and a server
//! can choose what to send a client that says what it has.

use crate::layout::{read_u32, Codec, Sections, TABLES};
use crate::refs::each_operand;
use exact_plan::bytes::{Reader, Writer};
use exact_plan::{data_module_source, Opcode, Operand, Plan};
use std::collections::BTreeSet;

/// A plan's requirements.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    /// The app identity (reverse DNS), empty when unnamed.
    pub app_id: String,
    /// `gui` or `terminal`; empty reads as `gui`.
    pub surface: String,
    /// Sources the app's data module answers.
    pub sources: Vec<String>,
    /// Each of [`sources`](Self::sources)' signatures, in the same order:
    /// its parameters and answer spelled out by structure, as
    /// `(args: [string]) => { id: string; title: string }[]`. Two builds whose
    /// signatures match ask and answer the same shapes.
    pub signatures: Vec<String>,
    /// Sources the runner answers itself (device facts, geometry, the clock's kin).
    pub runner_sources: Vec<String>,
    /// Sources the runner answers with one HTTP request, and their origins.
    pub fetches: Vec<FetchUse>,
    /// Sources a native module answers.
    pub modules: Vec<ModuleUse>,
    /// Custom elements a package serves.
    pub views: Vec<ViewUse>,
    /// Native module events the app hears.
    pub events: Vec<EventUse>,
    /// Host commands the plan's code issues (`openURL`, `haptic`, …).
    pub commands: Vec<String>,
    /// Hatch words the app calls.
    pub hatches: Vec<String>,
    /// App-relative files the plan names: font faces, sounds, colour
    /// profiles and icon SVGs.
    pub assets: Vec<String>,
}

/// A source answered by one HTTP request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FetchUse {
    /// The source's name.
    pub source: String,
    /// Its literal origin, which is its grant.
    pub origin: String,
}

/// A source a native module answers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleUse {
    /// The source's name.
    pub source: String,
    /// The extension implementing it.
    pub extension: String,
    /// The package declaring it.
    pub package: String,
    /// The name the package declares.
    pub declared: String,
}

/// A custom element a package serves.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewUse {
    /// The element's tag.
    pub tag: String,
    /// The extension implementing it.
    pub extension: String,
    /// The package declaring it.
    pub package: String,
}

/// A native module event the app hears.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventUse {
    /// The extension raising it.
    pub extension: String,
    /// The package declaring it.
    pub package: String,
    /// The name the package declares.
    pub declared: String,
}

impl Manifest {
    /// Read a plan's requirements.
    pub fn of(plan: &Plan) -> Manifest {
        let sections = Sections::parse(&plan.encode()).expect("a plan's own encoding");
        Manifest::read(plan, &sections)
    }

    pub(crate) fn read(plan: &Plan, sections: &Sections) -> Manifest {
        let s = |id| plan.str(id).to_owned();
        let source = |id: exact_plan::SourcesId| s(plan.sources[id.0 as usize].name);
        let mut assets: BTreeSet<String> = BTreeSet::new();
        assets.extend(plan.faces.iter().map(|f| s(f.source)));
        assets.extend(plan.sounds.iter().map(|f| s(f.src)));
        assets.extend(plan.profiles.iter().map(|f| s(f.src)));
        assets.extend(plan.icons.iter().map(|f| s(f.svg)));
        assets.remove("");
        Manifest {
            app_id: plan.app_id.clone(),
            surface: plan.surface.clone(),
            sources: plan.application_source_rows().map(|r| s(r.name)).collect(),
            signatures: (plan.application_source_rows())
                .map(|r| signature(plan, r))
                .collect(),
            runner_sources: (plan.sources.iter())
                .map(|r| s(r.name))
                .filter(|name| !data_module_source(name))
                .collect(),
            fetches: (plan.fetches.iter())
                .map(|f| FetchUse {
                    source: source(f.source),
                    origin: s(f.origin),
                })
                .collect(),
            modules: (plan.modules.iter())
                .map(|m| ModuleUse {
                    source: source(m.source),
                    extension: s(m.extension),
                    package: s(m.package),
                    declared: s(m.declared),
                })
                .collect(),
            views: (plan.views.iter())
                .map(|v| ViewUse {
                    tag: s(v.tag),
                    extension: s(v.extension),
                    package: s(v.package),
                })
                .collect(),
            events: (plan.module_events.iter())
                .map(|e| EventUse {
                    extension: s(e.extension),
                    package: s(e.package),
                    declared: s(e.declared),
                })
                .collect(),
            commands: commands(sections).into_iter().collect(),
            hatches: plan.hatches.iter().map(|h| s(h.word)).collect(),
            assets: assets.into_iter().collect(),
        }
    }

    /// The manifest as a JSON object.
    pub fn to_json(&self) -> String {
        let list = |items: &[String]| {
            let items: Vec<_> = items.iter().map(|i| json_string(i)).collect();
            format!("[{}]", items.join(", "))
        };
        let objects = |rows: Vec<Vec<(&str, &str)>>| {
            let rows: Vec<_> = rows
                .into_iter()
                .map(|fields| {
                    let fields: Vec<_> = fields
                        .into_iter()
                        .map(|(k, v)| format!("{}: {}", json_string(k), json_string(v)))
                        .collect();
                    format!("{{{}}}", fields.join(", "))
                })
                .collect();
            format!("[{}]", rows.join(", "))
        };
        let fields = [
            ("app_id", json_string(&self.app_id)),
            ("surface", json_string(&self.surface)),
            ("sources", list(&self.sources)),
            (
                "signatures",
                format!(
                    "{{{}}}",
                    (self.sources.iter().zip(&self.signatures))
                        .map(|(name, sig)| format!("{}: {}", json_string(name), json_string(sig)))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ),
            ("runner_sources", list(&self.runner_sources)),
            (
                "fetches",
                objects(
                    self.fetches
                        .iter()
                        .map(|f| vec![("source", &*f.source), ("origin", &*f.origin)])
                        .collect(),
                ),
            ),
            (
                "modules",
                objects(
                    (self.modules.iter())
                        .map(|m| {
                            vec![
                                ("source", &*m.source),
                                ("extension", &*m.extension),
                                ("package", &*m.package),
                                ("declared", &*m.declared),
                            ]
                        })
                        .collect(),
                ),
            ),
            (
                "views",
                objects(
                    (self.views.iter())
                        .map(|v| {
                            vec![
                                ("tag", &*v.tag),
                                ("extension", &*v.extension),
                                ("package", &*v.package),
                            ]
                        })
                        .collect(),
                ),
            ),
            (
                "events",
                objects(
                    (self.events.iter())
                        .map(|e| {
                            vec![
                                ("extension", &*e.extension),
                                ("package", &*e.package),
                                ("declared", &*e.declared),
                            ]
                        })
                        .collect(),
                ),
            ),
            ("commands", list(&self.commands)),
            ("hatches", list(&self.hatches)),
            ("assets", list(&self.assets)),
        ];
        let body: Vec<_> = fields
            .iter()
            .map(|(k, v)| format!("  {}: {v}", json_string(k)))
            .collect();
        format!("{{\n{}\n}}", body.join(",\n"))
    }

    pub(crate) fn encode(&self, w: &mut Writer) {
        w.string(&self.app_id);
        w.string(&self.surface);
        for list in [&self.sources, &self.signatures, &self.runner_sources] {
            strings(w, list);
        }
        w.u32(self.fetches.len() as u32);
        for f in &self.fetches {
            strings(w, &[&f.source, &f.origin]);
        }
        w.u32(self.modules.len() as u32);
        for m in &self.modules {
            strings(w, &[&m.source, &m.extension, &m.package, &m.declared]);
        }
        w.u32(self.views.len() as u32);
        for v in &self.views {
            strings(w, &[&v.tag, &v.extension, &v.package]);
        }
        w.u32(self.events.len() as u32);
        for e in &self.events {
            strings(w, &[&e.extension, &e.package, &e.declared]);
        }
        for list in [&self.commands, &self.hatches, &self.assets] {
            strings(w, list);
        }
    }

    pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Manifest, crate::StreamError> {
        let mut m = Manifest {
            app_id: r.string()?,
            surface: r.string()?,
            sources: read_strings(r)?,
            signatures: read_strings(r)?,
            runner_sources: read_strings(r)?,
            ..Manifest::default()
        };
        for _ in 0..r.count()? {
            let [source, origin] = read_n(r)?;
            m.fetches.push(FetchUse { source, origin });
        }
        for _ in 0..r.count()? {
            let [source, extension, package, declared] = read_n(r)?;
            m.modules.push(ModuleUse {
                source,
                extension,
                package,
                declared,
            });
        }
        for _ in 0..r.count()? {
            let [tag, extension, package] = read_n(r)?;
            m.views.push(ViewUse {
                tag,
                extension,
                package,
            });
        }
        for _ in 0..r.count()? {
            let [extension, package, declared] = read_n(r)?;
            m.events.push(EventUse {
                extension,
                package,
                declared,
            });
        }
        if m.signatures.len() != m.sources.len() {
            return Err(crate::StreamError::Malformed("manifest signatures"));
        }
        m.commands = read_strings(r)?;
        m.hatches = read_strings(r)?;
        m.assets = read_strings(r)?;
        Ok(m)
    }
}

/// A source's parameters and answer, spelled out by structure.
fn signature(plan: &Plan, row: &exact_plan::SourcesRow) -> String {
    let params: Vec<_> = (row.params.iter())
        .map(|p| type_text(plan, plan.source_param(p).ty))
        .collect();
    format!(
        "(args: [{}]) => {}",
        params.join(", "),
        type_text(plan, row.ty)
    )
}

fn type_text(plan: &Plan, id: exact_plan::TypesId) -> String {
    use exact_plan::TypeKind;
    let row = plan.type_(id);
    let elem = || {
        row.elem
            .map_or("unknown".to_string(), |e| type_text(plan, e))
    };
    match row.kind {
        TypeKind::Number => "number".into(),
        TypeKind::Bool => "boolean".into(),
        TypeKind::Unit => "void".into(),
        // A string type with members is an enumeration of them.
        TypeKind::String if row.fields.len > 0 => (row.fields.iter())
            .map(|f| format!("{:?}", plan.str(plan.field(f).name)))
            .collect::<Vec<_>>()
            .join(" | "),
        TypeKind::String => "string".into(),
        TypeKind::Option => format!("{} | null", elem()),
        TypeKind::List => format!("{}[]", elem()),
        TypeKind::Record => {
            let fields: Vec<_> = (row.fields.iter())
                .map(|f| {
                    let field = plan.field(f);
                    format!("{}: {}", plan.str(field.name), type_text(plan, field.ty))
                })
                .collect();
            format!("{{ {} }}", fields.join("; "))
        }
    }
}

/// The name of every `Command` instruction in any of the plan's code.
fn commands(sections: &Sections) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for (table, rows) in TABLES.iter().zip(&sections.tables) {
        for row in rows.chunks_exact(table.width) {
            for field in table.fields.iter().filter(|f| f.codec == Codec::Code) {
                let offset = read_u32(row, field.offset) as usize;
                let len = read_u32(row, field.offset + 4) as usize;
                each_operand(
                    &sections.code[offset..offset + len],
                    &mut |op, operand, v| {
                        if op == Opcode::Command && operand == Operand::Str {
                            names.insert(sections.strings[v as usize].clone());
                        }
                    },
                );
            }
        }
    }
    names
}

fn strings<S: AsRef<str>>(w: &mut Writer, list: &[S]) {
    w.u32(list.len() as u32);
    for s in list {
        w.string(s.as_ref());
    }
}

fn read_strings(r: &mut Reader<'_>) -> Result<Vec<String>, crate::StreamError> {
    (0..r.count()?).map(|_| Ok(r.string()?)).collect()
}

fn read_n<const N: usize>(r: &mut Reader<'_>) -> Result<[String; N], crate::StreamError> {
    let list = read_strings(r)?;
    list.try_into()
        .map_err(|_| crate::StreamError::Malformed("manifest row"))
}

fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
