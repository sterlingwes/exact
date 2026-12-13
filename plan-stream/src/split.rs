//! The server's side: cut a plan into a preamble, subtree chunks in
//! breadth-first order of the subtrees they fill, and an end.

use crate::chunk::{Body, Done, Hole, Preamble, Subtree, TREE};
use crate::layout::{read_u32, t, Sections, TABLES};
use crate::manifest::Manifest;
use crate::refs::{Needs, Sent};
use crate::{Chunk, StreamError, VIEW_NODE_TYPE};
use exact_plan::{BindingKind, NodesId, Plan};
use std::collections::VecDeque;

/// How finely to cut. A chunk always carries its root's non-`View`
/// descendants (a placeholder is a `View`, so only a `View` waits), so it
/// may carry more than either limit says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Granularity {
    /// Levels below a chunk's root node that it carries: 0 carries the
    /// root alone. `None` is no limit.
    pub max_depth: Option<u32>,
    /// Most nodes a chunk carries. `None` is no limit.
    pub max_nodes: Option<u32>,
}

/// Cut a plan into the chunks of its stream: the preamble, then one chunk
/// per subtree in the order their placeholders appear, outline first, then
/// [`Chunk::Done`].
pub fn split(plan: &Plan, granularity: Granularity) -> Result<Vec<Chunk>, StreamError> {
    if !plan.snapshot_entry.is_empty() || !plan.activity_slots.is_empty() {
        return Err(StreamError::Unsupported("a snapshot entry"));
    }
    let bytes = plan.encode();
    let sections = Sections::parse(&bytes)?;
    let tree = Tree::of(plan);
    let mut cutter = Cutter {
        plan,
        sections: &sections,
        tree: &tree,
        granularity,
        sent: Sent::new(
            sections.strings.len(),
            sections.code.len(),
            sections.data.len(),
        ),
        rows: TREE.map(|table| vec![false; sections.tables[table].len() / TABLES[table].width]),
    };
    let mut chunks = vec![Chunk::Preamble(Box::new(cutter.preamble(&bytes)))];
    let mut pending: VecDeque<u32> = tree.roots.iter().copied().collect();
    while let Some(node) = pending.pop_front() {
        let seq = chunks.len() as u32;
        let body = cutter.subtree(node);
        pending.extend(body.holes.iter().map(|h| h.node));
        chunks.push(Chunk::Subtree(Subtree {
            seq,
            fills: node,
            body,
        }));
    }
    let chunks_before = chunks.len() as u32;
    chunks.push(Chunk::Done(cutter.done(chunks_before)));
    Ok(chunks)
}

/// The view tree as the reader sees it: a node's children are the nodes
/// under it, including those its regions' arms put there.
struct Tree {
    children: Vec<Vec<u32>>,
    roots: Vec<u32>,
    /// Each node's `looks` and `media` rows.
    looks: Vec<Vec<u32>>,
    media: Vec<Vec<u32>>,
}

impl Tree {
    fn of(plan: &Plan) -> Tree {
        let n = plan.nodes.len();
        let mut tree = Tree {
            children: vec![Vec::new(); n],
            roots: Vec::new(),
            looks: vec![Vec::new(); n],
            media: vec![Vec::new(); n],
        };
        for (i, node) in plan.nodes.iter().enumerate() {
            match shown_parent(plan, node.parent, node.arm) {
                Some(parent) => tree.children[parent as usize].push(i as u32),
                None => tree.roots.push(i as u32),
            }
        }
        for (i, look) in plan.looks.iter().enumerate() {
            tree.looks[look.node.0 as usize].push(i as u32);
        }
        for (i, media) in plan.media.iter().enumerate() {
            tree.media[media.node.0 as usize].push(i as u32);
        }
        tree
    }
}

/// The node a site renders under: its parent, or, for an arm's root, the
/// node its region renders under.
fn shown_parent(
    plan: &Plan,
    mut parent: Option<NodesId>,
    mut arm: Option<exact_plan::ArmsId>,
) -> Option<u32> {
    loop {
        if let Some(p) = parent {
            return Some(p.0);
        }
        let region = &plan.regions[plan.arms[arm?.0 as usize].region.0 as usize];
        (parent, arm) = (region.parent, region.arm);
    }
}

struct Cutter<'a> {
    plan: &'a Plan,
    sections: &'a Sections,
    tree: &'a Tree,
    granularity: Granularity,
    sent: Sent,
    /// For each [`TREE`] table, which rows a chunk has carried.
    rows: [Vec<bool>; 5],
}

impl Cutter<'_> {
    fn preamble(&mut self, bytes: &[u8]) -> Preamble {
        let s = self.sections;
        let mut needs = Needs::default();
        let globals: Vec<Vec<u8>> = (0..TABLES.len())
            .map(|i| match TREE.contains(&i) {
                true => Vec::new(),
                false => s.tables[i].clone(),
            })
            .collect();
        for (table, rows) in TABLES.iter().zip(&globals) {
            for row in rows.chunks_exact(table.width) {
                needs.row(table, row, &s.code);
            }
        }
        let mut body = Body::default();
        let tree = self.tree;
        for &root in &tree.roots {
            body.holes.push(self.hole(root, &mut needs));
        }
        body.pieces = self.sent.take(&needs, &s.strings, &s.code, &s.data);
        let anchors = (self.plan.regions.iter())
            .map(|region| {
                let mut chain = Vec::new();
                let mut at = region.parent;
                while let Some(node) = at {
                    chain.push(node.0);
                    at = self.plan.node(node).parent;
                }
                chain
            })
            .collect();
        Preamble {
            format_version: read_u32(bytes, 4),
            format_digest: u64::from_le_bytes(bytes[8..16].try_into().expect("eight bytes")),
            kernel_schema_digest: self.plan.kernel_schema_digest,
            compiler_identity: self.plan.compiler_identity,
            manifest: Manifest::read(self.plan, s),
            header: s.header.clone(),
            pools: [s.strings.len(), s.code.len(), s.data.len()].map(|n| n as u32),
            counts: (TABLES.iter().zip(&s.tables))
                .map(|(table, rows)| (rows.len() / table.width) as u32)
                .collect(),
            globals,
            anchors,
            body,
        }
    }

    /// The subtree under `root`, breadth first, until a limit leaves the
    /// rest of a level's `View`s pending.
    fn subtree(&mut self, root: u32) -> Body {
        let mut body = Body::default();
        let mut needs = Needs::default();
        let mut queue = VecDeque::from([(root, 0u32)]);
        let mut carried = 0u32;
        let tree = self.tree;
        while let Some((node, depth)) = queue.pop_front() {
            self.carry(node, &mut body, &mut needs);
            carried += 1;
            for &child in &tree.children[node as usize] {
                let full = self.granularity.max_depth.is_some_and(|d| depth >= d)
                    || (self.granularity.max_nodes)
                        .is_some_and(|m| carried + queue.len() as u32 >= m);
                if full && self.plan.node(NodesId(child)).node_type == VIEW_NODE_TYPE {
                    body.holes.push(self.hole(child, &mut needs));
                } else {
                    queue.push_back((child, depth + 1));
                }
            }
        }
        let s = self.sections;
        body.pieces = self.sent.take(&needs, &s.strings, &s.code, &s.data);
        body
    }

    /// Whatever no chunk carried: rows nothing reaches and pool entries no
    /// row names, so the last plan is the original whole.
    fn done(&mut self, chunks: u32) -> Done {
        let s = self.sections;
        let mut body = Body::default();
        for (k, &table) in TREE.iter().enumerate() {
            for id in 0..self.rows[k].len() as u32 {
                self.row(k, table, id, &mut body, &mut Needs::default());
            }
        }
        body.pieces = self.sent.rest(&s.strings, &s.code, &s.data);
        Done { chunks, body }
    }

    /// Carry one node whole: its row and every row of its own.
    fn carry(&mut self, node: u32, body: &mut Body, needs: &mut Needs) {
        let row = self.plan.node(NodesId(node));
        self.row(0, t::NODES, node, body, needs);
        let mut bindings: Vec<_> = vec![(row.bindings.start, row.bindings.len)];
        let tree = self.tree;
        for &look in &tree.looks[node as usize] {
            self.row(3, t::LOOKS, look, body, needs);
            let r = &self.plan.looks[look as usize].bindings;
            bindings.push((r.start, r.len));
        }
        for &media in &tree.media[node as usize] {
            self.row(4, t::MEDIA, media, body, needs);
            let r = &self.plan.media[media as usize].bindings;
            bindings.push((r.start, r.len));
        }
        for (start, len) in bindings {
            for id in start..start + len {
                self.row(1, t::BINDINGS, id, body, needs);
            }
        }
        for id in row.handlers.iter() {
            self.row(2, t::HANDLERS, id.0, body, needs);
        }
    }

    /// Carry row `id` of the `k`th [`TREE`] table, `table`, unless a chunk has.
    fn row(&mut self, k: usize, table: usize, id: u32, body: &mut Body, needs: &mut Needs) {
        if std::mem::replace(&mut self.rows[k][id as usize], true) {
            return;
        }
        let row = self.row_bytes(table, id).to_vec();
        needs.row(&TABLES[table], &row, &self.sections.code);
        body.rows[k].push((id, row));
    }

    /// Leave `node`'s subtree for a later chunk: carry its row now, and its
    /// style rows for its placeholder.
    fn hole(&mut self, node: u32, needs: &mut Needs) -> Hole {
        self.rows[0][node as usize] = true;
        let row = self.plan.node(NodesId(node));
        let hints: Vec<Vec<u8>> = (row.bindings.iter())
            .filter(|&b| self.plan.binding(b).kind == BindingKind::Style)
            .map(|b| self.row_bytes(t::BINDINGS, b.0).to_vec())
            .collect();
        for hint in &hints {
            needs.row(&TABLES[t::BINDINGS], hint, &self.sections.code);
        }
        Hole {
            node,
            row: self.row_bytes(t::NODES, node).to_vec(),
            hints,
        }
    }

    fn row_bytes(&self, table: usize, id: u32) -> &[u8] {
        let width = TABLES[table].width;
        let at = id as usize * width;
        &self.sections.tables[table][at..at + width]
    }
}
