//! An encoded plan as its sections: the header, the three pools and each
//! table's rows as fixed-width bytes, laid out by `plan/tables/format.json`
//! (`build.rs`). The splitter cuts these sections and the assembler joins
//! them back into bytes that [`Plan::decode`](exact_plan::Plan::decode)
//! validates whole.

use crate::StreamError;
use exact_plan::bytes::{Reader, Writer};

/// What a field holds, as far as moving rows between plans is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Codec {
    /// A number, flag or enum ordinal: copied as it is.
    Plain,
    /// A string pool id.
    Str,
    /// An offset and length into the code pool.
    Code,
    /// An offset and length into the data pool.
    Bytes,
    /// A row index into the table with this index.
    Idx(usize),
    /// A row index or `u32::MAX` for none.
    Opt(usize),
    /// A start row and a length.
    Range(usize),
}

/// One field of a row.
#[derive(Debug)]
pub(crate) struct Field {
    pub name: &'static str,
    pub offset: usize,
    pub codec: Codec,
}

/// One table's row layout.
#[derive(Debug)]
pub(crate) struct Table {
    pub name: &'static str,
    pub width: usize,
    pub fields: &'static [Field],
}

impl Table {
    pub(crate) fn field(&self, name: &str) -> &Field {
        self.fields
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("format: no field `{}.{name}`", self.name))
    }
}

include!(concat!(env!("OUT_DIR"), "/layout.rs"));

/// The "none" of an `opt:` field.
pub(crate) const NONE: u32 = u32::MAX;

/// Magic, version word, format digest, kernel schema digest, compiler identity.
const FIXED_HEADER: usize = 4 + 4 + 8 + 8 + 8;
/// The bit of a string record's tag that marks a qualified member (`pool/members.rs`).
const QUALIFIED: u32 = 1 << 31;

/// An encoded plan, cut at its sections.
#[derive(Debug, Clone)]
pub(crate) struct Sections {
    /// Every byte before the string pool, as written.
    pub header: Vec<u8>,
    pub strings: Vec<String>,
    pub code: Vec<u8>,
    pub data: Vec<u8>,
    /// Each table's rows, `TABLES[i].width` bytes a row.
    pub tables: Vec<Vec<u8>>,
}

impl Sections {
    /// Cut a plan's canonical bytes. Qualified member records are expanded to
    /// their text (`<name>#<hex digest>`), which is what the decoder reads.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Sections, StreamError> {
        let mut r = Reader::new(bytes);
        r.bytes(FIXED_HEADER)?;
        for &(_, string) in HEADER {
            if string {
                r.str()?;
            } else {
                r.u32()?;
            }
        }
        let header = bytes[..r.position()].to_vec();
        let strings = parse_strings(&mut r)?;
        let n = r.u32()? as usize;
        let code = r.bytes(n)?.to_vec();
        let n = r.u32()? as usize;
        let data = r.bytes(n)?.to_vec();
        let mut tables = Vec::with_capacity(TABLES.len());
        for table in TABLES {
            let n = r.u32()? as usize;
            let len = n
                .checked_mul(table.width)
                .ok_or(StreamError::Malformed("table length"))?;
            tables.push(r.bytes(len)?.to_vec());
        }
        if !r.is_empty() {
            return Err(StreamError::Malformed("bytes after the last table"));
        }
        Ok(Sections {
            header,
            strings,
            code,
            data,
            tables,
        })
    }
}

/// Join sections into plan bytes. Every string is written as a literal
/// record, which can represent any string; the decoder reads the same text
/// as from the qualified form, and re-encoding the decoded plan restores it.
pub(crate) fn encode<'a>(
    header: &[u8],
    strings: impl ExactSizeIterator<Item = &'a str>,
    code: &[u8],
    data: &[u8],
    tables: &[Vec<u8>],
) -> Vec<u8> {
    let mut w = Writer::default();
    w.bytes(header);
    w.u32(strings.len() as u32);
    for s in strings {
        w.string(s);
    }
    w.u32(code.len() as u32);
    w.bytes(code);
    w.u32(data.len() as u32);
    w.bytes(data);
    for (table, rows) in TABLES.iter().zip(tables) {
        w.u32((rows.len() / table.width) as u32);
        w.bytes(rows);
    }
    w.into_vec()
}

/// The string pool: a count, then a record a string. A literal record is
/// its length and bytes; a qualified one (tag bit 31) names an owner digest
/// and a member name by index, supplying each the first time it occurs.
fn parse_strings(r: &mut Reader<'_>) -> Result<Vec<String>, StreamError> {
    let n = r.u32()? as usize;
    let mut strings = Vec::with_capacity(n.min(r.remaining() / 4));
    let mut names: Vec<String> = Vec::new();
    let mut owners: Vec<String> = Vec::new();
    for _ in 0..n {
        let tag = r.u32()?;
        if tag & QUALIFIED == 0 {
            let text = std::str::from_utf8(r.bytes(tag as usize)?)
                .map_err(|_| StreamError::Malformed("string pool UTF-8"))?;
            strings.push(text.to_owned());
            continue;
        }
        let owner = (tag & !QUALIFIED) as usize;
        let name = r.u32()? as usize;
        if name == names.len() {
            names.push(r.string()?);
        }
        if owner == owners.len() {
            let digest = r.bytes(32)?;
            owners.push(digest.iter().map(|b| format!("{b:02x}")).collect());
        }
        match (names.get(name), owners.get(owner)) {
            (Some(name), Some(owner)) => strings.push(format!("{name}#{owner}")),
            _ => return Err(StreamError::Malformed("string pool member index")),
        }
    }
    Ok(strings)
}

pub(crate) fn read_u32(row: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(row[at..at + 4].try_into().expect("four bytes"))
}

pub(crate) fn write_u32(row: &mut [u8], at: usize, v: u32) {
    row[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// The header's `surface` field: `terminal` plans decode through their own entry.
pub(crate) fn header_surface(header: &[u8]) -> Result<String, StreamError> {
    let mut r = Reader::new(header);
    r.bytes(FIXED_HEADER)?;
    for &(name, string) in HEADER {
        if string {
            let s = r.str()?;
            if name == "surface" {
                return Ok(s.to_owned());
            }
        } else {
            r.u32()?;
        }
    }
    Ok(String::new())
}
