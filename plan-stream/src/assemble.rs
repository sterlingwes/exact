//! The client's side: gather chunks as their bytes arrive and, after each,
//! assemble the whole plan they make so far.

use crate::chunk::{Body, Hole, Preamble, TREE};
use crate::layout::{self, read_u32, t, write_u32, Codec, NONE, TABLES};
use crate::{
    Chunk, FrameReader, Manifest, StreamError, PENDING_TEST_ID, TEST_ID_PROP, VIEW_NODE_TYPE,
};
use exact_plan::{BindingKind, Opcode, Plan};
use std::collections::BTreeMap;

/// Assembles plans from a stream's bytes, split however they arrive.
#[derive(Debug, Default)]
pub struct Assembler {
    frames: FrameReader,
    state: Option<State>,
    /// Chunks applied.
    chunks: u32,
    done: bool,
}

/// A plan assembled after a chunk.
#[derive(Debug, Clone)]
pub struct Assembled {
    /// The plan, validated whole.
    pub plan: Plan,
    /// The chunks it was assembled from.
    pub chunks: u32,
    /// The placeholders it shows.
    pub pending: usize,
    /// Whether the stream is complete: the plan is the original.
    pub done: bool,
}

#[derive(Debug)]
struct State {
    preamble: Preamble,
    surface: String,
    strings: Vec<Option<String>>,
    code: Vec<u8>,
    data: Vec<u8>,
    /// For each [`TREE`] table, the rows received by original id.
    rows: [BTreeMap<u32, Vec<u8>>; 5],
    /// Nodes whose rows have arrived but whose subtrees have not.
    holes: BTreeMap<u32, Hole>,
}

impl Assembler {
    /// An assembler waiting for a stream's first byte.
    pub fn new() -> Assembler {
        Assembler::default()
    }

    /// Take bytes as they arrive; assemble a plan after each chunk they complete.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Assembled>, StreamError> {
        self.frames.push(bytes);
        let mut plans = Vec::new();
        while let Some(chunk) = self.frames.next_chunk()? {
            self.apply(chunk)?;
            plans.push(self.assemble()?);
        }
        Ok(plans)
    }

    /// The requirements manifest, once the preamble has arrived.
    pub fn manifest(&self) -> Option<&Manifest> {
        self.state.as_ref().map(|s| &s.preamble.manifest)
    }

    /// The kernel schema digest the plan needs, once the preamble has arrived.
    pub fn kernel_schema_digest(&self) -> Option<u64> {
        self.state.as_ref().map(|s| s.preamble.kernel_schema_digest)
    }

    /// The chunks applied so far.
    pub fn chunks(&self) -> u32 {
        self.chunks
    }

    /// Whether the stream's end has arrived.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Take one chunk, without assembling.
    pub fn apply(&mut self, chunk: Chunk) -> Result<(), StreamError> {
        if self.done {
            return Err(StreamError::Order("a chunk after the end"));
        }
        match chunk {
            Chunk::Preamble(mut preamble) => {
                if self.state.is_some() {
                    return Err(StreamError::Order("a second preamble"));
                }
                let body = std::mem::take(&mut preamble.body);
                let [strings, code, data] = preamble.pools.map(|n| n as usize);
                if preamble.anchors.len() != preamble.counts[t::REGIONS] as usize {
                    return Err(StreamError::Malformed("region anchors"));
                }
                let mut state = State {
                    surface: layout::header_surface(&preamble.header)?,
                    preamble: *preamble,
                    strings: vec![None; strings],
                    code: vec![0; code],
                    data: vec![0; data],
                    rows: Default::default(),
                    holes: BTreeMap::new(),
                };
                state.take(body)?;
                self.state = Some(state);
            }
            Chunk::Subtree(subtree) => {
                let state = self
                    .state
                    .as_mut()
                    .ok_or(StreamError::Order("before the preamble"))?;
                if subtree.seq != self.chunks {
                    return Err(StreamError::Order("a subtree out of sequence"));
                }
                let hole = (state.holes.remove(&subtree.fills))
                    .ok_or(StreamError::Order("a subtree no placeholder awaits"))?;
                state.rows[0].insert(hole.node, hole.row);
                state.take(subtree.body)?;
            }
            Chunk::Done(done) => {
                let state = self
                    .state
                    .as_mut()
                    .ok_or(StreamError::Order("before the preamble"))?;
                if done.chunks != self.chunks || !state.holes.is_empty() {
                    return Err(StreamError::Order("the end before every subtree"));
                }
                state.take(done.body)?;
                self.done = true;
            }
        }
        self.chunks += 1;
        Ok(())
    }

    /// The plan the chunks so far make.
    pub fn assemble(&self) -> Result<Assembled, StreamError> {
        let state = self
            .state
            .as_ref()
            .ok_or(StreamError::Order("before the preamble"))?;
        Ok(Assembled {
            plan: state.plan(self.done)?,
            chunks: self.chunks,
            pending: state.holes.len(),
            done: self.done,
        })
    }
}

impl State {
    fn take(&mut self, body: Body) -> Result<(), StreamError> {
        let counts = &self.preamble.counts;
        for ((received, rows), &table) in self.rows.iter_mut().zip(body.rows).zip(&TREE) {
            for (id, row) in rows {
                if id >= counts[table] {
                    return Err(StreamError::Malformed("row id"));
                }
                received.insert(id, row);
            }
        }
        for hole in body.holes {
            if hole.node >= counts[t::NODES]
                || self.rows[0].contains_key(&hole.node)
                || self.holes.contains_key(&hole.node)
            {
                return Err(StreamError::Malformed("placeholder node"));
            }
            self.holes.insert(hole.node, hole);
        }
        for (id, text) in body.pieces.strings {
            *(self.strings.get_mut(id as usize)).ok_or(StreamError::Malformed("string id"))? =
                Some(text);
        }
        for (pool, runs) in [
            (&mut self.code, body.pieces.code),
            (&mut self.data, body.pieces.data),
        ] {
            for (at, bytes) in runs {
                let at = at as usize;
                (pool.get_mut(at..at + bytes.len()))
                    .ok_or(StreamError::Malformed("pool run"))?
                    .copy_from_slice(&bytes);
            }
        }
        Ok(())
    }

    /// Join what has arrived into plan bytes and decode them. Rows of the
    /// view tree are renumbered densely in their original order; a pending
    /// subtree's node becomes its placeholder, whose bindings follow every
    /// other row's.
    fn plan(&self, done: bool) -> Result<Plan, StreamError> {
        let mut ids: [Vec<u32>; 5] = Default::default();
        for (k, rows) in self.rows.iter().enumerate() {
            ids[k] = rows.keys().copied().collect();
        }
        ids[0].extend(self.holes.keys());
        ids[0].sort_unstable();
        let mut strings: Vec<&str> = (self.strings.iter())
            .map(|s| s.as_deref().unwrap_or(""))
            .collect();
        let mut code = self.code.clone();
        let mut tables = self.preamble.globals.clone();

        let at = TABLES[t::REGIONS].field("parent").offset;
        let (regions, _) = tables[t::REGIONS].as_chunks_mut::<{ TABLES[t::REGIONS].width }>();
        for (region, chain) in regions.iter_mut().zip(&self.preamble.anchors) {
            let parent = chain.iter().find(|n| ids[0].binary_search(n).is_ok());
            write_u32(region, at, parent.copied().unwrap_or(NONE));
            remap(t::REGIONS, region, &ids)?;
        }
        if !done {
            reach_every_fn(&mut code, &mut tables);
        }

        let marker = (!self.holes.is_empty()).then(|| {
            strings.push(PENDING_TEST_ID);
            let at = code.len() as u32;
            code.push(Opcode::Str as u8);
            code.extend_from_slice(&(strings.len() as u32 - 1).to_le_bytes());
            code.push(Opcode::Return as u8);
            (at, code.len() as u32 - at)
        });
        let mut placeholders = Vec::new();
        for &id in &ids[0] {
            let row = match (self.rows[0].get(&id), self.holes.get(&id)) {
                (Some(row), _) => {
                    let mut row = row.clone();
                    remap(t::NODES, &mut row, &ids)?;
                    row
                }
                (None, Some(hole)) => {
                    let first = (ids[1].len() + placeholders.len()) as u32;
                    let marker = marker.expect("a placeholder's marker");
                    placeholders.push(binding(BindingKind::Prop, TEST_ID_PROP, marker));
                    placeholders.extend(hole.hints.iter().cloned());
                    placeholder(hole, first, &ids)?
                }
                (None, None) => unreachable!("an id of a received row"),
            };
            tables[t::NODES].extend_from_slice(&row);
        }
        for (k, &table) in TREE.iter().enumerate().skip(1) {
            for row in self.rows[k].values() {
                let mut row = row.clone();
                remap(table, &mut row, &ids)?;
                tables[table].extend_from_slice(&row);
            }
        }
        placeholders
            .iter()
            .for_each(|row| tables[t::BINDINGS].extend_from_slice(row));

        let bytes = layout::encode(
            &self.preamble.header,
            strings.into_iter(),
            &code,
            &self.data,
            &tables,
        );
        crate::decode(&bytes, &self.surface)
    }
}

/// Point a row's references into the view tree at the renumbered rows: an
/// id at its rank among the ids present, a range at its start's.
fn remap(table: usize, row: &mut [u8], ids: &[Vec<u32>; 5]) -> Result<(), StreamError> {
    for field in TABLES[table].fields {
        let (target, optional) = match field.codec {
            Codec::Idx(x) | Codec::Range(x) => (x, false),
            Codec::Opt(x) => (x, true),
            _ => continue,
        };
        let Some(k) = TREE.iter().position(|&x| x == target) else {
            continue;
        };
        let id = read_u32(row, field.offset);
        if optional && id == NONE {
            continue;
        }
        let rank = ids[k].partition_point(|&x| x < id);
        if !matches!(field.codec, Codec::Range(_)) && ids[k].get(rank) != Some(&id) {
            return Err(StreamError::Malformed("a reference to a row not received"));
        }
        write_u32(row, field.offset, rank as u32);
    }
    Ok(())
}

/// A partial plan may leave a bytecode function uncalled, which the decoder
/// refuses (every `fns` row must be reached from a root). One `args` row
/// that no range names calls each, so each is reached; nothing evaluates it.
fn reach_every_fn(code: &mut Vec<u8>, tables: &mut [Vec<u8>]) {
    let fns = tables[t::FNS].len() / TABLES[t::FNS].width;
    if fns == 0 {
        return;
    }
    let at = code.len() as u32;
    for g in 0..fns as u32 {
        code.push(Opcode::CallFn as u8);
        code.extend_from_slice(&g.to_le_bytes());
        code.extend_from_slice(&0u16.to_le_bytes());
        code.push(Opcode::Pop as u8);
    }
    code.push(Opcode::Unit as u8);
    code.push(Opcode::Return as u8);
    let table = &TABLES[t::ARGS];
    let mut row = vec![0; table.width];
    let expr = table.field("expr").offset;
    write_u32(&mut row, expr, at);
    write_u32(&mut row, expr + 4, code.len() as u32 - at);
    tables[t::ARGS].extend_from_slice(&row);
}

fn binding(kind: BindingKind, id: u16, (at, len): (u32, u32)) -> Vec<u8> {
    let table = &TABLES[t::BINDINGS];
    let mut row = vec![0; table.width];
    row[table.field("kind").offset] = kind as u8;
    let id_at = table.field("id").offset;
    row[id_at..id_at + 2].copy_from_slice(&id.to_le_bytes());
    let expr = table.field("expr").offset;
    write_u32(&mut row, expr, at);
    write_u32(&mut row, expr + 4, len);
    row
}

/// A pending node's stand-in: a `View` in its place with its style rows, the
/// pending marker first, and no handlers or surface.
fn placeholder(hole: &Hole, first: u32, ids: &[Vec<u32>; 5]) -> Result<Vec<u8>, StreamError> {
    let table = &TABLES[t::NODES];
    let mut row = hole.row.clone();
    remap(t::NODES, &mut row, ids)?;
    row[table.field("node_type").offset] = VIEW_NODE_TYPE;
    let bindings = table.field("bindings").offset;
    write_u32(&mut row, bindings, first);
    write_u32(&mut row, bindings + 4, 1 + hole.hints.len() as u32);
    write_u32(&mut row, table.field("handlers").offset + 4, 0);
    write_u32(&mut row, table.field("surface").offset, NONE);
    Ok(row)
}
