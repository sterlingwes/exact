//! The stream's chunks and their payload encoding.
//!
//! Rows travel as the plan's own fixed-width row bytes under their original
//! row ids; the assembler renumbers them. Pool entries travel as string ids
//! with their text, and code and data runs at their original offsets.

use crate::layout::{t, TABLES};
use crate::manifest::Manifest;
use crate::refs::Pieces;
use crate::{StreamError, STREAM_VERSION};
use exact_plan::bytes::{Reader, Writer};

/// Magic at the start of a preamble's payload.
const MAGIC: &[u8; 4] = b"EXPS";

/// The view tree's tables, which stream; every other table is the preamble's.
pub(crate) const TREE: [usize; 5] = [t::NODES, t::BINDINGS, t::HANDLERS, t::LOOKS, t::MEDIA];

/// One unit of the stream.
#[derive(Debug, Clone, PartialEq)]
pub enum Chunk {
    /// Versions, digests, the requirements manifest, every table outside
    /// the view tree, and the root's placeholder.
    Preamble(Box<Preamble>),
    /// One subtree's rows, filling the placeholder it names, with the
    /// placeholders of the subtrees still below it.
    Subtree(Subtree),
    /// The end: whatever pool entries no earlier chunk needed.
    Done(Done),
}

/// What kind a chunk is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkKind {
    /// [`Chunk::Preamble`].
    Preamble = 1,
    /// [`Chunk::Subtree`].
    Subtree = 2,
    /// [`Chunk::Done`].
    Done = 3,
}

/// The stream's first chunk.
#[derive(Debug, Clone, PartialEq)]
pub struct Preamble {
    /// The plan's version word, which a reader of another format refuses.
    pub format_version: u32,
    /// [`exact_plan::FORMAT_DIGEST`] of the compiler that wrote the plan.
    pub format_digest: u64,
    /// The kernel schema the plan's ordinals were emitted against.
    pub kernel_schema_digest: u64,
    /// The compiler that wrote the plan.
    pub compiler_identity: u64,
    /// What the plan needs of the client.
    pub manifest: Manifest,
    /// The plan's header bytes, before the string pool.
    pub(crate) header: Vec<u8>,
    /// The pools' sizes: strings, code bytes, data bytes.
    pub(crate) pools: [u32; 3],
    /// Every table's row count in the whole plan.
    pub(crate) counts: Vec<u32>,
    /// Each table's rows; empty for the [`TREE`] tables.
    pub(crate) globals: Vec<Vec<u8>>,
    /// For each region, its parent node and that node's ancestors within
    /// the region's arm, nearest first: the assembler hangs the region from
    /// the nearest one it has.
    pub(crate) anchors: Vec<Vec<u32>>,
    pub(crate) body: Body,
}

/// A subtree chunk.
#[derive(Debug, Clone, PartialEq)]
pub struct Subtree {
    /// The chunk's position in the stream, the preamble's being 0.
    pub seq: u32,
    /// The node, one an earlier chunk left pending, whose subtree this is.
    pub fills: u32,
    pub(crate) body: Body,
}

/// The last chunk.
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    /// How many chunks came before it.
    pub chunks: u32,
    pub(crate) body: Body,
}

/// Rows, placeholders and pool entries, as every chunk carries them.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Body {
    /// For each [`TREE`] table, (row id, row bytes).
    pub rows: [Vec<(u32, Vec<u8>)>; 5],
    pub holes: Vec<Hole>,
    pub pieces: Pieces,
}

/// A node whose subtree a later chunk carries.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Hole {
    pub node: u32,
    /// The node's own row.
    pub row: Vec<u8>,
    /// The node's style binding rows, which its placeholder keeps.
    pub hints: Vec<Vec<u8>>,
}

impl Chunk {
    /// What kind it is.
    pub fn kind(&self) -> ChunkKind {
        match self {
            Chunk::Preamble(_) => ChunkKind::Preamble,
            Chunk::Subtree(_) => ChunkKind::Subtree,
            Chunk::Done(_) => ChunkKind::Done,
        }
    }

    /// The requirements manifest, on the preamble.
    pub fn manifest(&self) -> Option<&Manifest> {
        match self {
            Chunk::Preamble(p) => Some(&p.manifest),
            _ => None,
        }
    }

    /// How many view nodes it carries whole.
    pub fn nodes(&self) -> usize {
        self.body().rows[0].len()
    }

    /// How many subtrees it leaves pending.
    pub fn pending(&self) -> usize {
        self.body().holes.len()
    }

    pub(crate) fn body(&self) -> &Body {
        match self {
            Chunk::Preamble(p) => &p.body,
            Chunk::Subtree(s) => &s.body,
            Chunk::Done(d) => &d.body,
        }
    }

    /// The payload a frame carries after its kind byte.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        match self {
            Chunk::Preamble(p) => {
                w.bytes(MAGIC);
                w.u32(STREAM_VERSION);
                w.u32(p.format_version);
                w.u64(p.format_digest);
                w.u64(p.kernel_schema_digest);
                w.u64(p.compiler_identity);
                p.manifest.encode(&mut w);
                w.u32(p.header.len() as u32);
                w.bytes(&p.header);
                for n in p.pools {
                    w.u32(n);
                }
                w.u32(TABLES.len() as u32);
                for (count, rows) in p.counts.iter().zip(&p.globals) {
                    w.u32(*count);
                    w.u32(rows.len() as u32);
                    w.bytes(rows);
                }
                w.u32(p.anchors.len() as u32);
                for chain in &p.anchors {
                    w.u32(chain.len() as u32);
                    chain.iter().for_each(|&n| w.u32(n));
                }
                p.body.encode(&mut w);
            }
            Chunk::Subtree(s) => {
                w.u32(s.seq);
                w.u32(s.fills);
                s.body.encode(&mut w);
            }
            Chunk::Done(d) => {
                w.u32(d.chunks);
                d.body.encode(&mut w);
            }
        }
        w.into_vec()
    }

    /// Read a chunk from its kind byte and payload.
    pub fn decode(kind: u8, payload: &[u8]) -> Result<Chunk, StreamError> {
        let mut r = Reader::new(payload);
        let chunk = match kind {
            1 => Chunk::Preamble(Box::new(decode_preamble(&mut r)?)),
            2 => Chunk::Subtree(Subtree {
                seq: r.u32()?,
                fills: r.u32()?,
                body: Body::decode(&mut r)?,
            }),
            3 => Chunk::Done(Done {
                chunks: r.u32()?,
                body: Body::decode(&mut r)?,
            }),
            _ => return Err(StreamError::Malformed("chunk kind")),
        };
        if !r.is_empty() {
            return Err(StreamError::Malformed("bytes after a chunk"));
        }
        Ok(chunk)
    }
}

fn decode_preamble(r: &mut Reader<'_>) -> Result<Preamble, StreamError> {
    if r.bytes(4)? != MAGIC {
        return Err(StreamError::Malformed("preamble magic"));
    }
    let version = r.u32()?;
    if version != STREAM_VERSION {
        return Err(StreamError::StreamVersion(version));
    }
    let (format_version, format_digest) = (r.u32()?, r.u64()?);
    if format_digest != exact_plan::FORMAT_DIGEST {
        return Err(StreamError::FormatDigest {
            expected: exact_plan::FORMAT_DIGEST,
            actual: format_digest,
        });
    }
    let (kernel_schema_digest, compiler_identity) = (r.u64()?, r.u64()?);
    let manifest = Manifest::decode(r)?;
    let n = r.u32()? as usize;
    let header = r.bytes(n)?.to_vec();
    let pools = [r.u32()?, r.u32()?, r.u32()?];
    if r.u32()? as usize != TABLES.len() {
        return Err(StreamError::Malformed("table count"));
    }
    let (mut counts, mut globals) = (Vec::new(), Vec::new());
    for (i, table) in TABLES.iter().enumerate() {
        let count = r.u32()?;
        let n = r.u32()? as usize;
        let rows = r.bytes(n)?.to_vec();
        let whole = !TREE.contains(&i) && rows.len() == count as usize * table.width;
        if !whole && !(TREE.contains(&i) && rows.is_empty()) {
            return Err(StreamError::Malformed("preamble table"));
        }
        counts.push(count);
        globals.push(rows);
    }
    let mut anchors = Vec::new();
    for _ in 0..r.count()? {
        anchors.push((0..r.count()?).map(|_| r.u32()).collect::<Result<_, _>>()?);
    }
    Ok(Preamble {
        format_version,
        format_digest,
        kernel_schema_digest,
        compiler_identity,
        manifest,
        header,
        pools,
        counts,
        globals,
        anchors,
        body: Body::decode(r)?,
    })
}

impl Body {
    fn encode(&self, w: &mut Writer) {
        // Rows go as runs of consecutive ids: a subtree's rows mostly are.
        for rows in &self.rows {
            let mut sorted: Vec<_> = rows.iter().collect();
            sorted.sort_unstable_by_key(|(id, _)| *id);
            let mut runs: Vec<(u32, Vec<&[u8]>)> = Vec::new();
            for (id, row) in sorted {
                match runs.last_mut() {
                    Some((start, run)) if *start + run.len() as u32 == *id => run.push(row),
                    _ => runs.push((*id, vec![row])),
                }
            }
            w.u32(runs.len() as u32);
            for (start, run) in runs {
                w.u32(start);
                w.u32(run.len() as u32);
                run.iter().for_each(|row| w.bytes(row));
            }
        }
        w.u32(self.holes.len() as u32);
        for hole in &self.holes {
            w.u32(hole.node);
            w.bytes(&hole.row);
            w.u32(hole.hints.len() as u32);
            hole.hints.iter().for_each(|row| w.bytes(row));
        }
        let p = &self.pieces;
        w.u32(p.strings.len() as u32);
        for (id, s) in &p.strings {
            w.u32(*id);
            w.string(s);
        }
        for runs in [&p.code, &p.data] {
            w.u32(runs.len() as u32);
            for (at, bytes) in runs {
                w.u32(*at);
                w.u32(bytes.len() as u32);
                w.bytes(bytes);
            }
        }
    }

    fn decode(r: &mut Reader<'_>) -> Result<Body, StreamError> {
        let mut body = Body::default();
        for (rows, &table) in body.rows.iter_mut().zip(&TREE) {
            let width = TABLES[table].width;
            for _ in 0..r.count()? {
                let (start, n) = (r.u32()?, r.count()?);
                for id in start
                    ..start
                        .checked_add(n as u32)
                        .ok_or(StreamError::Malformed("row run"))?
                {
                    rows.push((id, r.bytes(width)?.to_vec()));
                }
            }
        }
        let (node, binding) = (TABLES[t::NODES].width, TABLES[t::BINDINGS].width);
        for _ in 0..r.count()? {
            let id = r.u32()?;
            let row = r.bytes(node)?.to_vec();
            let hints = (0..r.count()?)
                .map(|_| Ok(r.bytes(binding)?.to_vec()))
                .collect::<Result<_, StreamError>>()?;
            body.holes.push(Hole {
                node: id,
                row,
                hints,
            });
        }
        let p = &mut body.pieces;
        for _ in 0..r.count()? {
            let id = r.u32()?;
            p.strings.push((id, r.string()?));
        }
        for runs in [&mut p.code, &mut p.data] {
            for _ in 0..r.count()? {
                let at = r.u32()?;
                let n = r.u32()? as usize;
                runs.push((at, r.bytes(n)?.to_vec()));
            }
        }
        Ok(body)
    }
}
