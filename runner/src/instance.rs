//! The instance tree, and the ops that keep the kernel equal to it.
//!
//! @ref LLP 0485 §8.2 (keyed instance management, never reconciliation of trees; research)
//!
//! The plan's nodes and regions are *sites*. An instance realizes a site as a
//! kernel view, an active `if`/`match` arm, or a `for` row per key. Updates
//! visit sites with changed inputs ([`deps`]) or enclosing rows/arms, evaluating
//! only stale bindings. They emit binding ops only for changed values,
//! `SetChildren` only for changed child lists, and create/destroy only for
//! added/removed keys. [`Update::full`] evaluates everything and is the reference
//! for incremental updates. No tree diff is needed: a row's key, not its position,
//! preserves its views across reorders.

/// Variable-height viewport collections and their portable host feedback seam.
mod anchors;
mod bound;
mod children;
pub mod collection;
mod deps;
mod document;
mod find;
mod foresee;
mod keys;
mod list_places;
pub mod looks;
mod media;
mod owned;
mod owners;
pub(crate) mod place;
mod portal;
mod retained;
pub(crate) use list_places::CandidateLists;
pub use list_places::RetainedLists;
pub use owned::CarriedOwned;
pub use owners::OwnerInst;
pub use retained::RetainedViews;
mod rare;
mod region;
mod retire;
pub mod tabs;
pub mod theme;
mod trapped;
use trapped::Evaluated;

use crate::bridge;
use crate::vm::{self, Env, Frame, RowSlots, Trap};
pub use anchors::{Anchor, Anchors};
use children::{update_all, Children};
use deps::{Bits, Reads, Seen};
pub(crate) use deps::{Deps, Reads as DepReads};
pub use deps::{Input, RowDependencies, RowWrites};
pub use document::{DocNode, DocTree, DocTreeError};
use exact_kernel::{Kernel, NodeType, Op, StyleProps, ViewId};
use exact_plan::{ArmsId, BindingKind, Items, NodesId, Plan, RegionKind, RegionsId, Value};
pub use foresee::Mount;
pub(crate) use keys::key_text;
use keys::{disambiguate, ident, key_text_into, repeated};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// List engine entries (LLP 1047 D3; LLP 1047.000 §9).
/// Artifacts without virtualized lists carry no engine. Admission (D6)
/// refuses virtualized lists when this table is absent.
pub struct ListLinks {
    pub(crate) browser_into_view_target: Option<collection::IntoViewTargetLink>,
    create: CreateList,
    update: UpdateList,
    typography: ListTypography,
    pub(crate) collections_json: fn(&Tree) -> String,
    /// `scrollIntoView` (LLP 1070.000): a request begun on its list.
    pub(crate) into_view: IntoViewLink,
    /// A logical row needed for a host's keyboard focus traversal.
    pub(crate) reveal_index: RevealIndexLink,
    pub(crate) scroll_anchor: ScrollAnchorLink,
    /// `state.scrollIntoView`: each list's latest request.
    pub(crate) into_view_json: fn(&Tree) -> String,
    /// `state.kept`: inner lists' kept positions (LLP 1070 §4.2).
    pub(crate) kept_json: fn(&Tree) -> String,
    /// What the platform covers of a list's port, where no row is aligned.
    pub(crate) covered: fn(&mut Tree, ViewId, [f64; 2]) -> bool,
}

type IntoViewLink = fn(
    &mut Tree,
    &mut Update<'_>,
    &collection::IntoView,
    &mut Option<collection::IntoView>,
) -> Result<collection::IntoViewStatus, InstanceError>;
type ScrollAnchorLink = fn(&Tree, &Kernel, ViewId, f64, f64, f64, f64) -> Option<(Value, f64)>;
type RevealIndexLink = fn(&mut Tree, &mut Update<'_>, ViewId, usize) -> Result<bool, InstanceError>;

type CreateList = fn(
    &mut Update<'_>,
    NodesId,
    ViewId,
    &[Frame],
    &mut Children,
) -> Result<Option<Box<dyn rare::ListState>>, InstanceError>;
type UpdateList = fn(
    &mut dyn rare::ListState,
    &mut Update<'_>,
    collection::DataUpdate<'_>,
) -> Result<(), InstanceError>;
type ListTypography = fn(&mut [Child], &mut Update<'_>, &[Frame]) -> Result<(), InstanceError>;

/// The list engine.
pub static LISTS: ListLinks = ListLinks {
    browser_into_view_target: None,
    create: collection::create_state,
    update: collection::update_state,
    typography: collection::invalidate_typography,
    collections_json: collection::collections_json,
    into_view: Tree::scroll_into_view,
    reveal_index: Tree::reveal_collection_index,
    into_view_json: Tree::into_view_json,
    scroll_anchor: Tree::collection_scroll_anchor,
    kept_json: Tree::kept_positions_json,
    covered: Tree::set_list_covered,
};
/// The browser applies relative scrolls before starting a later keyed reveal.
pub static BROWSER_LISTS: ListLinks = ListLinks {
    browser_into_view_target: Some(Tree::resolve_into_view_target),
    ..LISTS
};

/// A list engine's state where the plan has no way to reach it: admission
/// refused the plan, so this is the runner's defect, named rather than trapped on.
fn unlinked() -> InstanceError {
    InstanceError::collection(
        "a list engine is in use but this artifact doesn't link lists (LLP 1047 D6)",
    )
}

pub(crate) mod errors;
use errors::invalid;
pub use errors::InstanceError;

/// One realized node.
#[derive(Debug, Clone)]
pub struct NodeInst {
    /// The site.
    pub node: NodesId,
    /// The kernel view.
    pub view: ViewId,
    /// Last emitted value per binding that can change, in binding order
    /// ([`NodeInst::slot`]); a constant binding's is the site index's.
    /// Rollback snapshots share these values until a binding changes.
    /// A node with only constant bindings needs no storage here.
    last: Option<Rc<[Option<Value>]>>,
    /// Ordered children: static nodes and regions interleaved by `order`.
    children: Children,
    /// Last emitted child list.
    last_children: Box<[ViewId]>,
    /// What few nodes keep, behind one pointer: `Child` is 112 bytes, a
    /// class of Apple's allocator, and most child vectors hold one.
    rare: Option<Box<rare::Rare>>,
    /// The app tuple its rows and children are in (LLP 1121 D5).
    tuple: u32,
    /// Which of its bindings' text read a token.
    themed: theme::Themed,
    /// One of its inherited colour rows was set since its children last
    /// took the text they inherit (D7): they are visited again.
    colour_moved: bool,
    /// Whether a region can appear under this node.
    contains_regions: bool,
    /// Whether a virtualized collection can appear in `children` under this node.
    contains_collections: bool,
    /// The tuple around it when its rows were last set.
    around: u32,
}

#[derive(Debug, Clone)]
enum Child {
    Node(NodeInst),
    Region(RegionInst),
}

/// One realized region.
#[derive(Debug, Clone)]
pub struct RegionInst {
    region: RegionsId,
    /// Whether a virtualized collection can appear inside this region.
    contains_collections: bool,
    active: Active,
    /// A `for` subject as last keyed: the same object again, with the key's
    /// other inputs unchanged, is the same keys.
    subject: Option<Value>,
}

#[derive(Debug, Clone)]
enum Active {
    /// `if` / `match`: the active arm and its roots.
    Arm {
        arm: Option<usize>,
        frame: ArmFrame,
        roots: Vec<Child>,
    },
    /// `for`: rows by key, in current order.
    Rows { rows: Vec<Row> },
}

/// A conditional arm has a match binding and optional owned state, but no
/// loop item or index. Expand those absent fields only while visiting its scope.
#[derive(Debug, Clone, Default)]
struct ArmFrame {
    bound: Option<Value>,
    row: Option<RowSlots>,
    region: Option<u32>,
}

impl ArmFrame {
    fn scope(&self) -> Frame {
        Frame {
            bound: self.bound.clone(),
            row: self.row.clone(),
            region: self.region,
            ..Frame::default()
        }
    }
}

#[derive(Debug, Clone)]
struct Row {
    key: Value,
    /// Which repeat of `key` this row is: 0 for the first; the data gave the
    /// rest the same key, and they are told apart by order (see [`ident`]).
    dup: u32,
    frame: Frame,
    roots: Vec<Child>,
    /// The row's own slots (LLP 1017 P4c): the `state` a child component
    /// declared, one value per row, kept across reorders with the key,
    /// dropped with the row, initialized when the row is created.
    /// Ordinary stateless rows omit it unless nested state needs the identity.
    slots: Option<RowSlots>,
}

/// One step of the instance path from the plan's roots to a view: the
/// region crossed and, for a `for` row, its key; for an `if`/`match`
/// region, the active arm (LLP 1035.002 D6 — what identifies *this*
/// instance of a repeated site).
#[derive(Debug, Clone, PartialEq)]
pub enum InstanceStep {
    /// A keyed row of a `for`.
    Row {
        /// The region.
        region: RegionsId,
        /// The row's key.
        key: Value,
    },
    /// The active arm of an `if`/`match`.
    Arm {
        /// The region.
        region: RegionsId,
        /// Which arm, when one is active.
        arm: Option<usize>,
    },
}

/// Allocates kernel view ids — never reusing one within a runner's life —
/// and remembers which plan node each instance view realizes.
#[derive(Debug, Default)]
pub struct Ids {
    next: ViewId,
    kept: std::vec::IntoIter<Option<ViewId>>,
    /// Every instance node's view and site, destroyed ones kept till [`Ids::retain`] drops them.
    sites: exact_kernel::id::IdMap<ViewId, NodesId>,
    /// Instance views whose site handles `EventKind::Intersect`, pruned by
    /// [`Ids::retain`] and [`crate::Runner::intersect_due`].
    intersect: Vec<ViewId>,
    /// New resize subscriptions awaiting the kernel commit that mounts them.
    pub(crate) resize_mounts: Vec<ViewId>,
    /// Each plan site's work across its instances' lifetimes, by node
    /// index; empty while nothing is measured (LLP 1079 D1).
    pub(crate) work: crate::perf::Work,
    /// Every row that read a theme token (LLP 1121 D7).
    pub theme: theme::ThemeIndex,
    pub(crate) tabs: tabs::Tabs, // tab panels waiting for their first selection (tabs.rs)
    /// Instance state a replacement carried, until the first tree takes it (`owned`).
    pub(crate) owned: CarriedOwned,
    /// Viewport width crossed a `Plan.media` breakpoint since the last commit (LLP 1048.003 D3).
    pub(crate) media_changed: bool,
    /// Display scale moved a display-dependent length (`-exact-hairline` or snapped border): invalidate cached collection extents on this commit.
    pub(crate) scale_changed: bool,
    /// `Plan.media` rules are evaluated by the page's stylesheet (`data-exact-media`), not overlaid inline.
    pub(crate) defer_media: bool,
}

/// A refused render restores ownership; view IDs and work counters keep advancing.
#[derive(Debug)]
pub(crate) struct IdsCheckpoint {
    sites: exact_kernel::id::IdMap<ViewId, NodesId>,
    intersect: Vec<ViewId>,
    resize_mounts: Vec<ViewId>,
    theme: theme::ThemeIndex,
    tabs: tabs::Tabs,
    media_changed: bool,
    scale_changed: bool,
}

impl Ids {
    pub(crate) fn checkpoint(&self) -> IdsCheckpoint {
        IdsCheckpoint {
            sites: self.sites.clone(),
            intersect: self.intersect.clone(),
            resize_mounts: self.resize_mounts.clone(),
            theme: self.theme.clone(),
            tabs: self.tabs.clone(),
            media_changed: self.media_changed,
            scale_changed: self.scale_changed,
        }
    }

    pub(crate) fn restore(&mut self, saved: IdsCheckpoint) {
        self.sites = saved.sites;
        self.intersect = saved.intersect;
        self.resize_mounts = saved.resize_mounts;
        self.theme = saved.theme;
        self.tabs = saved.tabs;
        self.media_changed = saved.media_changed;
        self.scale_changed = saved.scale_changed;
    }

    fn fresh(&mut self) -> Result<ViewId, InstanceError> {
        if let Some(Some(view)) = self.kept.next() {
            return Ok(view);
        }
        self.next = self
            .next
            .checked_add(1)
            .ok_or(InstanceError::ViewIdsExhausted)?;
        Ok(self.next)
    }

    /// The plan node `view` realized, if an instance node created it.
    pub fn site(&self, view: ViewId) -> Option<NodesId> {
        self.sites.get(&view).copied()
    }

    /// Every remembered instance view and its site.
    pub fn sites(&self) -> impl Iterator<Item = (ViewId, NodesId)> + '_ {
        self.sites.iter().map(|(v, n)| (*v, *n))
    }

    /// Remembered views whose site handles `EventKind::Intersect`.
    pub(crate) fn intersect_views(&self) -> &[ViewId] {
        &self.intersect
    }

    #[cfg(test)]
    pub(crate) fn intersect_capacity(&self) -> usize {
        self.intersect.capacity()
    }

    /// Visit remembered intersect views and drop those `live` says are gone.
    pub(crate) fn retain_intersect(&mut self, mut live: impl FnMut(ViewId) -> bool) {
        const COMPACT_FLOOR: usize = 64;
        #[cfg(debug_assertions)]
        let sites = &self.sites;
        self.intersect.retain(|&view| {
            #[cfg(debug_assertions)]
            debug_assert!(
                sites.contains_key(&view),
                "intersect view {view} missing from site map"
            );
            live(view)
        });
        let cap = self.intersect.capacity();
        if cap > COMPACT_FLOOR {
            let len = self.intersect.len();
            if len == 0 {
                self.intersect = Vec::new();
            } else if len.saturating_mul(4) < cap {
                self.intersect.shrink_to(len.saturating_mul(2));
            }
            debug_assert!(
                self.intersect.capacity() <= COMPACT_FLOOR
                    || self.intersect.capacity() <= len.saturating_mul(4)
            );
        }
    }

    /// Forget views `live` says are gone; a measured site keeps the count.
    pub fn retain(&mut self, live: impl Fn(ViewId) -> bool) {
        self.theme.retain(&live);
        self.retain_intersect(&live);
        let work = &mut self.work.sites;
        self.sites.retain(|view, node| {
            let keep = live(*view);
            if !keep {
                if let Some(w) = work.get_mut(node.0 as usize) {
                    w.forgotten += 1;
                }
            }
            keep
        });
    }

    fn evaluated(&mut self, node: NodesId, unchanged: bool) {
        if let Some(w) = self.work.sites.get_mut(node.0 as usize) {
            w.evaluated += 1;
            w.unchanged += unchanged as u64;
        }
    }

    /// How many views are remembered.
    pub fn remembered(&self) -> usize {
        self.sites.len()
    }
}

/// A value as the JSON a surface's arguments cross in: numbers shortest,
/// records and lists as arrays, `none` as `null`.
pub fn value_json(value: &Value, out: &mut String) {
    crate::json::untyped_signed_json(value, out);
}

/// A canvas node's surface inputs, evaluated against state: the runner's
/// side-output for the host's GPU module (LLP 1009 D2). Published only
/// after the commit that produced it applied.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceUpdate {
    /// The canvas node's kernel view.
    pub view: ViewId,
    /// The surface's name in the app's GPU module.
    pub name: String,
    /// The authored call mode survives even when no arguments were supplied.
    pub mode: exact_plan::SurfaceArgsMode,
    /// Argument names in source order, or empty for positional arguments.
    pub names: Vec<String>,
    /// Its arguments, evaluated.
    pub values: Vec<Value>,
    /// Colour argument positions and the design tokens they read at this canvas.
    pub colors: Vec<(usize, exact_plan::ThemeId)>,
    /// Each argument's declared type, where it has one (LLP 1056 D1).
    pub types: Vec<Option<exact_plan::TypesId>>,
}

impl SurfaceUpdate {
    /// Positional JSON array or named JSON object consumed by the surface module.
    /// Host reserialization may reorder keys: transport bytes are never hash inputs.
    pub fn arguments_json(&self) -> String {
        let named = self.mode == exact_plan::SurfaceArgsMode::Named;
        let mut out = String::from(if named { "{" } else { "[" });
        for (i, value) in self.values.iter().enumerate() {
            if i != 0 {
                out.push(',');
            }
            if named {
                crate::json::quote(&self.names[i], &mut out);
                out.push(':');
            }
            let color = self.colors.iter().any(|(slot, _)| *slot == i);
            if color {
                out.push_str("{\"color\":");
            }
            value_json(value, &mut out);
            if color {
                out.push('}');
            }
        }
        out.push(if named { '}' } else { ']' });
        out
    }
}

/// What one update needs: the environment and the id allocator, plus the op
/// batch under construction and the surface inputs that changed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct InstanceWork {
    /// Created or revisited node instances (not native views).
    pub nodes_visited: usize,
    /// Rows whose key expression ran in this update.
    pub rows_keyed: usize,
    /// Rows retained without revisiting their unchanged subtree.
    pub rows_reused: usize,
    /// Outer keyed regions bypassed because their inputs were unchanged.
    pub regions_skipped: usize,
    /// Binding expressions evaluated (created or revisited nodes).
    pub bindings_evaluated: usize,
    /// Rows examined, visited or not: a `for`'s kept rows, a list's
    /// mounted rows, and the rows compared to find the event's view.
    pub rows_scanned: usize,
    /// Derive bodies settlement evaluated (the rest kept their values).
    pub derives_evaluated: usize,
    /// Store bytes copied so a refusal could put the store back.
    pub store_bytes_copied: usize,
    /// Retiring list rows rebound to another item instead of building one
    /// (LLP 1078).
    pub rows_rebound: usize,
    /// Newly constructed list rows (`Collection::build_row`).
    pub rows_built: usize,
}

pub(crate) trait InitializerFacts {
    fn provenance(&self, code: exact_plan::Code, frames: &[crate::vm::Frame]) -> u8;
}

/// Per-commit evaluation context and deterministic work counters.
pub struct Update<'a> {
    pub(crate) initializer_facts: Option<&'a dyn InitializerFacts>,
    pub(crate) list_seeds: Option<&'a CandidateLists>,
    /// The keys of the `for` rows the instance being built is in, outermost
    /// first: where a replacement's carried instance state is found (`owned`).
    pub(crate) row_path: Vec<String>,
    /// The environment every expression sees.
    pub env: Env<'a>,
    /// Run-time installed-family stack ids shared across commits in a session.
    pub fonts: Option<Rc<RefCell<bridge::RuntimeFonts>>>,
    pub(crate) roles: Option<&'a Rc<exact_kernel::style::roles::Roles>>,
    /// Immutable child sites for this environment's plan.
    pub sites: &'a SiteIndex,
    /// The id allocator.
    pub ids: &'a mut Ids,
    /// Ops accumulated for one atomic `Kernel::apply`.
    pub ops: Vec<Op>,
    /// Reusable scalar `StyleProps` patch boxes returned by `Runner::apply`.
    pub patch_pool: Vec<Box<StyleProps>>,
    /// Surface inputs that changed, in tree order.
    pub surfaces: Vec<SurfaceUpdate>,
    /// Work performed during instance evaluation.
    pub work: InstanceWork,
    /// Evaluate every site, whatever changed: the reference an incremental
    /// update must equal. A runtime switch, never a build feature.
    pub full: bool,
    /// Rows an action wrote since the last update.
    pub rows: RowWrites,
    /// Resources a child declares whose request in some instance shows
    /// something new since the last update (LLP 1035.005.004 D2).
    pub owned: Vec<usize>,
    /// Mutations a child declares whose `pending` or failure in some
    /// instance changed since the last update (D6).
    pub owned_sends: Vec<usize>,
    /// Inputs changed since the tree last updated; `None` outside
    /// [`Tree::update`], where everything is stale.
    changed: Option<Bits>,
    /// Enclosing frames whose value changed in this update, by relative depth.
    dirty_frames: u64,
    /// The fields of the innermost frame's value that changed, when bit 0
    /// of `dirty_frames` is set ([`crate::compare::changed_fields`]).
    dirty_fields: u64,
    /// Whether the scopes walked so far enclose every written row, or lie
    /// inside one.
    on_path: bool,
    /// Whether a row the scopes walked so far entered was itself written.
    /// Every scope nested in it — the rows of a `for` in a child component
    /// the row instantiated — reads that row's slots through its frames
    /// ([`vm::Frame::row_of`]), so none of them leaves the path.
    in_written: bool,
    /// Journal lines for what the data got wrong and the tree absorbed: an
    /// invalid style or prop value, a repeated key. Written with the commit.
    pub notes: Vec<String>,
    /// A nested `scrollIntoView`'s inner part a report refused (LLP 1070.000
    /// §2.6), by the inner list's `id` and why: journaled and kept for
    /// `state` as the command's refusals are.
    pub refused: Vec<(String, String)>,
    /// No kernel mirrors the tree (a detached kernel's runner, LLP
    /// 1048.004): bindings are evaluated and kept, and no style or prop op
    /// is built. The document is written from the tree ([`Tree::document`]).
    pub discard: bool,
    /// A discarded update changed a text row (`StyleMask::TEXT`), or the display
    /// scale moved a display-dependent length: invalidate cached collection
    /// extents and restore scroll anchors in [`Tree::update`].
    invalidate_extents: bool,
    /// The views of list rows rebound to another item (LLP 1078), every one
    /// a fresh mount to motion and to the host: the commit's receipt names
    /// them `renewed`.
    pub renewed: Vec<ViewId>,
    /// List rows mounted out of their port, and those that showed (LLP 1055 D13).
    pub shown: crate::list_api::RowsShown,
    /// Rebind retiring list rows to new items (LLP 1078), as the runner was
    /// told ([`crate::Runner::set_row_reuse`]).
    pub reuse: bool,
    /// And rows whose items left the data ([`crate::Runner::set_row_reuse_on_update`]).
    pub reuse_on_update: bool,
    /// Reuse operand and local storage while visiting this update's bindings.
    scratch: vm::Scratch,
    /// Empty lexical-frame buffers, reused within this update only.
    frame_buffers: Vec<Vec<Frame>>,
    /// Children waiting for their shared array. A nested build uses a suffix.
    child_buffer: Vec<Child>,
    /// Resolved CSS alignment insets, top/right/bottom/left (LLP 1010 §6.9).
    pub scroll_padding: Option<&'a dyn Fn(ViewId, [f64; 2]) -> [f64; 4]>,
    /// Resolved CSS target outsets, top/right/bottom/left.
    pub scroll_margin: Option<&'a dyn Fn(ViewId) -> [f64; 4]>,
    /// Row margins resolved by the kernel for a keyed list jump.
    pub row_margins: Option<&'a dyn Fn(ViewId) -> Option<[f64; 4]>>,
    /// The reporting list's laid-out border-box height as the host measured its port.
    pub port_box: Option<f32>,
    /// The app modes around the nodes being visited (LLP 1121 D5).
    pub theme: theme::Around,
    /// Layout viewport width in CSS px for `Plan.media` evaluation (LLP 1048.003 D3).
    pub viewport_width: f64,
    /// True when the viewport width crossed a `Plan.media` breakpoint on this commit.
    pub media_changed: bool,
}
impl<'a> Update<'a> {
    /// A context over `env` with no ops yet.
    pub fn new(env: Env<'a>, sites: &'a SiteIndex, ids: &'a mut Ids) -> Self {
        // A visit starts in the window's modes (LLP 1121 D5).
        let theme = theme::Around {
            tuple: ids.theme.window,
            retheme: std::mem::take(&mut ids.theme.moved),
            ..Default::default()
        };
        let media_changed = std::mem::take(&mut ids.media_changed);
        let invalidate_extents = std::mem::take(&mut ids.scale_changed);
        Update {
            initializer_facts: None,
            env,
            fonts: None,
            roles: None,
            sites,
            ids,
            ops: Vec::new(),
            patch_pool: Vec::new(),
            surfaces: Vec::new(),
            work: InstanceWork::default(),
            full: false,
            rows: RowWrites::default(),
            owned: Vec::new(),
            owned_sends: Vec::new(),
            changed: None,
            dirty_frames: 0,
            dirty_fields: 0,
            on_path: true,
            in_written: false,
            notes: Vec::new(),
            refused: Vec::new(),
            discard: false,
            invalidate_extents,
            renewed: Vec::new(),
            shown: Default::default(),
            reuse: false,
            reuse_on_update: false,
            scratch: vm::Scratch::default(),
            frame_buffers: Vec::new(),
            child_buffer: Vec::new(),
            list_seeds: None,
            row_path: Vec::new(),
            scroll_padding: None,
            scroll_margin: None,
            row_margins: None,
            port_box: None,
            theme,
            viewport_width: 0.0,
            media_changed,
        }
    }

    /// Detach removed views before destroying them, in the same atomic batch.
    /// Both groups keep their order; retaining the live-op buffer avoids
    /// allocating and growing a second copy of the whole update.
    fn detach_before_destroy(&mut self) {
        let gone: Vec<_> = self
            .ops
            .extract_if(.., |op| matches!(op, Op::DestroyView { .. }))
            .collect();
        self.ops.extend(gone);
    }

    fn with_frame<R>(
        &mut self,
        frames: &[Frame],
        frame: Frame,
        visit: impl FnOnce(&mut Self, &[Frame]) -> Result<R, InstanceError>,
    ) -> Result<R, InstanceError> {
        let mut inner = self.frame_buffers.pop().unwrap_or_default();
        inner.reserve_exact(frames.len() + 1);
        inner.extend_from_slice(frames);
        inner.push(frame);
        let result = visit(self, &inner);
        // A failed evaluation releases its scope too. Keep capacity, never
        // values or row slots, and let the whole pool go with this update.
        inner.clear();
        self.frame_buffers.push(inner);
        result
    }

    fn eval(&mut self, code: exact_plan::Code, frames: &[Frame]) -> Result<Value, Trap> {
        let env = Env { frames, ..self.env };
        vm::eval_value_reusing(self.env.plan.code(code), &env, &mut self.scratch)
    }

    fn eval_binding(
        &mut self,
        binding: exact_plan::BindingsId,
        code: exact_plan::Code,
        frames: &[Frame],
    ) -> Result<Value, Trap> {
        let code = self.env.plan.code(code);
        (self.sites.data).eval_binding(binding, code, &self.env, frames, &mut self.scratch)
    }

    /// Whether anything `reads` reads may differ from what the tree shows.
    fn stale(&self, reads: &Reads) -> bool {
        self.stale_outside(reads, 0)
    }

    /// [`Update::stale`] for reads made `shift` scopes further in (a key or
    /// a row body seen from its region), counting only enclosing frames.
    fn stale_outside(&self, reads: &Reads, shift: u32) -> bool {
        // A changed tuple sets every themed row again (LLP 1121 D7); a crossed
        // width breakpoint re-evaluates media-styled nodes (LLP 1048.003 D3).
        self.full || self.theme.retheme || self.media_changed || self.changed_outside(reads, shift)
    }

    /// Whether an input `reads` names actually changed, whatever
    /// [`Update::full`] says: what decides host-visible protocol state (a
    /// list's measurement epochs and revision) identically in both modes.
    fn changed_outside(&self, reads: &Reads, shift: u32) -> bool {
        let Some(changed) = &self.changed else {
            return true;
        };
        let frames = reads.frames_outside(shift) & self.dirty_frames;
        reads.opaque
            || reads.bits.intersects(changed)
            // Only the innermost frame, seen from inside it: only if a field
            // read is a field that changed (LLP 1017.003 D6).
            || (frames == 1 && shift == 0 && reads.fields & self.dirty_fields != 0)
            || (frames != 0 && (frames != 1 || shift != 0))
            || (reads.row_slots
                && self.on_path
                && self
                    .rows
                    .writes
                    .iter()
                    .any(|(_, slot)| reads.bits.get(*slot as usize)))
    }

    /// Enter a row or arm scope whose frame value changed in the fields
    /// `dirty` names (none: unchanged).
    fn enter(&mut self, dirty: u64, row: Option<&RowSlots>) -> (u64, u64, bool, bool) {
        let saved = (
            self.dirty_frames,
            self.dirty_fields,
            self.on_path,
            self.in_written,
        );
        self.dirty_frames = deps::into_scope(self.dirty_frames, dirty != 0);
        self.dirty_fields = dirty;
        // A row off every written row's scope chain reads none of their
        // slots, unless it is nested in a written row: it reads that row's
        // slots as an enclosing frame's.
        if let Some(row) = row.filter(|_| !self.in_written) {
            let id = RowWrites::id(row);
            self.on_path &= self.rows.path.contains(&id);
            self.in_written = self.on_path && self.rows.writes.iter().any(|(w, _)| *w == id);
        }
        saved
    }

    fn leave(&mut self, saved: (u64, u64, bool, bool)) {
        (
            self.dirty_frames,
            self.dirty_fields,
            self.on_path,
            self.in_written,
        ) = saved;
    }
}

mod index;
pub(crate) use index::SiteData;
pub use index::SiteIndex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Site {
    Node(NodesId),
    Region(RegionsId),
}

impl Site {
    fn rank(self) -> u32 {
        match self {
            Site::Node(n) => n.0,
            Site::Region(r) => r.0,
        }
    }
}

/// The indices `0..n` in the order a stable sort by `less` gives. A bottom-up
/// merge sort written once, so each caller doesn't link its own
/// instantiation of core's sort (LLP 1047 §6).
fn stable_order(n: usize, less: &dyn Fn(usize, usize) -> bool) -> Vec<usize> {
    let mut a: Vec<usize> = (0..n).collect();
    let mut b = a.clone();
    let mut width = 1;
    while width < n {
        let mut start = 0;
        while start < n {
            let mid = (start + width).min(n);
            let end = (start + 2 * width).min(n);
            let (mut l, mut r) = (start, mid);
            for slot in &mut b[start..end] {
                // The right run's element goes first only when strictly less.
                let right = r < end && (l == mid || less(a[r], a[l]));
                if right {
                    *slot = a[r];
                    r += 1;
                } else {
                    *slot = a[l];
                    l += 1;
                }
            }
            start = end;
        }
        std::mem::swap(&mut a, &mut b);
        width *= 2;
    }
    a
}

/// For each of `n` texts, how many earlier texts equal it.
// A region adds one lexical frame. Reserve it with the inherited frames so
// row construction does not allocate and then immediately reallocate.
fn with_frame(frames: &[Frame], frame: Frame) -> Vec<Frame> {
    let mut inner = Vec::with_capacity(frames.len() + 1);
    inner.extend_from_slice(frames);
    inner.push(frame);
    inner
}

/// Realize the sites under (`parent`, `arm`) for the first time.
fn realize(
    u: &mut Update<'_>,
    parent: Option<NodesId>,
    arm: Option<ArmsId>,
    frames: &[Frame],
) -> Result<Vec<Child>, InstanceError> {
    let children = u.sites.children(parent, arm);
    let mut out = Vec::new();
    for &(_, site) in children {
        let child = realize_child(u, site, frames)?;
        if out.is_empty() {
            out.reserve_exact(children.len());
        }
        out.push(child);
    }
    Ok(out)
}

fn realize_child(u: &mut Update<'_>, site: Site, frames: &[Frame]) -> Result<Child, InstanceError> {
    match site {
        Site::Node(id) => NodeInst::create(u, id, frames).map(Child::Node),
        Site::Region(id) => RegionInst::create(u, id, frames).map(Child::Region),
    }
}

fn roots_of(children: &[Child]) -> Vec<ViewId> {
    let mut out = Vec::new();
    push_roots(children, &mut out);
    out
}

fn first_root(children: &[Child]) -> Option<ViewId> {
    children.iter().find_map(|c| match c {
        Child::Node(n) => Some(n.view),
        Child::Region(r) => r.first_root(),
    })
}

fn push_roots(children: &[Child], out: &mut Vec<ViewId>) {
    for c in children {
        match c {
            Child::Node(n) => out.push(n.view),
            Child::Region(r) => r.collect_roots(out),
        }
    }
}

fn destroy_all(u: &mut Update<'_>, children: Vec<Child>) {
    for c in children {
        match c {
            Child::Node(n) => n.destroy(u),
            Child::Region(r) => r.destroy(u),
        }
    }
}

/// Visit a kept row when anything its body reads changed, the fields of its
/// own item that changed included (`dirty`, [`crate::compare::changed_fields`]);
/// whether its roots changed.
fn update_row(
    u: &mut Update<'_>,
    row: &mut Row,
    frames: &[Frame],
    dirty: u64,
    body: &Reads,
) -> Result<bool, InstanceError> {
    u.work.rows_scanned += 1;
    let saved = u.enter(dirty, row.slots.as_ref());
    let result = if u.stale(body) {
        u.with_frame(frames, row.frame.clone(), |u, inner| {
            update_all(u, &mut row.roots, inner)
        })
    } else {
        u.work.rows_reused += 1;
        Ok(false)
    };
    u.leave(saved);
    result
}

impl NodeInst {
    fn create(
        u: &mut Update<'_>,
        node: NodesId,
        frames: &[Frame],
    ) -> Result<NodeInst, InstanceError> {
        u.work.nodes_visited += 1;
        let plan = u.env.plan;
        let row = plan.node(node);
        let node_type = NodeType::from_wire(row.node_type)
            .ok_or(InstanceError::UnknownNodeType(row.node_type))?;
        let view = u.ids.fresh()?;
        let replaced = u.ids.sites.insert(view, node);
        debug_assert!(replaced.is_none(), "fresh view id {view} already mapped");
        if u.sites.has_intersect(node) {
            u.ids.intersect.push(view);
        }
        if !u.discard && u.sites.has_resize(node) {
            u.ids.resize_mounts.push(view);
        }
        if let Some(w) = u.ids.work.sites.get_mut(node.0 as usize) {
            w.created += 1;
        }
        u.ops.push(Op::CreateView {
            id: view,
            node_type,
        });
        let slots = u.sites.data.node_dynamic[node.0 as usize].len();
        let mut inst = NodeInst {
            node,
            view,
            last: (slots != 0).then(|| (0..slots).map(|_| None).collect()),
            children: Children::default(),
            last_children: Box::default(),
            rare: None,
            tuple: u.theme.tuple,
            themed: theme::Themed::default(),
            colour_moved: false,
            contains_regions: u.sites.data.contains_regions[node.0 as usize],
            contains_collections: u.sites.data.contains_collections[node.0 as usize],
            around: u.theme.tuple,
        };
        inst.emit_bindings(u, frames, true)
            .map_err(|e| e.at_view(view, node))?;
        // Its children are created in what it sets: nothing to visit again.
        inst.colour_moved = false;
        let saved = inst.enter(u, inst.tuple);
        let realized = (|| {
            if !tabs::wait(u, node, view) {
                inst.create_list(u, frames)?;
                if inst.list().is_none() {
                    inst.children = Children::realize(u, node, row.arm, frames)?;
                    inst.emit_children(u);
                }
            }
            Ok(())
        })();
        u.theme = saved;
        realized
            .map_err(|e: InstanceError| e.at_view(view, node))
            .map(|()| inst)
    }

    fn emit_bindings(
        &mut self,
        u: &mut Update<'_>,
        frames: &[Frame],
        fresh: bool,
    ) -> Result<(), InstanceError> {
        let plan = u.env.plan;
        let row = plan.node(self.node);
        let mut patch: Option<Box<StyleProps>> = None;
        let deps = &u.sites.data.deps;
        // A pin is read first: the node's other rows are in the tuple it
        // makes (LLP 1121 D5). Without a theme, nothing here runs.
        let themed_plan = !plan.theme.is_empty();
        let mode = themed_plan
            .then(|| theme::binding_of(plan, &row, exact_kernel::StyleId::Mode))
            .flatten();
        let (around, before) = (u.theme.tuple, self.tuple);
        // The tuple around moved: a pin's row is the tuple it makes over it.
        let around_moved = !fresh && (u.theme.retheme || around != self.around);
        self.around = around;
        let _tuple = theme::Bound::new(around);
        let mut tuned = mode.is_none();
        let mut force = false;
        if tuned {
            self.tuple = around;
            bridge::set_tuple(around);
            force = !fresh && (u.theme.retheme || around != before);
        }
        let layered = u.sites.data.layered_styles[self.node.0 as usize];
        let mut dirty_layered = exact_kernel::StyleMask::default();
        let mut changed_layered = Vec::new();
        let mut dup_last: Option<(u32, Value)> = None;
        let static_key =
            (fresh && !themed_plan && layered.is_empty() && !u.discard && u.fonts.is_none())
                .then(|| self.static_style_key(plan, u.sites, &row))
                .flatten();
        let skip_styles = static_key
            .as_deref()
            .is_some_and(|key| self.try_cached_static_styles(u, &row, key, &mut patch));
        let mut style_clean = static_key.is_some() && !skip_styles;
        let order = Self::binding_order(u.sites, self.node, &row, mode, fresh || force || u.full);
        for i in order {
            let b = exact_plan::BindingsId(row.bindings.start + i as u32);
            if skip_styles && plan.binding(b).kind == BindingKind::Style {
                continue;
            }
            if !tuned && Some(i) != mode {
                let pin = mode.and_then(|m| self.emitted(plan, u.sites, m));
                self.tuple = theme::tuple_of(plan, pin.as_ref(), around);
                bridge::set_tuple(self.tuple);
                force = !fresh && (u.theme.retheme || self.tuple != before);
                tuned = true;
            }
            let forced = match Some(i) == mode {
                true => around_moved,
                false => force && self.themed.get(i),
            };
            if !fresh && !forced && !u.stale(&deps.bindings[b.0 as usize]) {
                continue;
            }
            let binding = plan.binding(b);
            let layered_style = (binding.kind == BindingKind::Style && !layered.is_empty())
                .then(|| exact_kernel::StyleId::from_bit(binding.id as u32))
                .flatten()
                .filter(|s| layered.has(*s));
            let evaluated = u.work.bindings_evaluated;
            // A constant's value is the one it was created with.
            let meta = u.sites.data.node_binding(self.node, i);
            let slot = (meta.slot != u32::MAX).then_some(meta.slot as usize);
            let value = if slot.is_none() {
                let known = u.sites.constants.borrow().get(&b.0).cloned();
                match known {
                    Some(value) => Evaluated::Value(value),
                    None => {
                        u.work.bindings_evaluated += 1;
                        let value = self.eval_row(u, b, frames)?;
                        if let Evaluated::Value(value) = &value {
                            u.sites.constants.borrow_mut().insert(b.0, value.clone());
                        }
                        value
                    }
                }
            } else {
                self.eval_shared(u, b, i, meta, frames, &mut dup_last)?
            };
            // A trap unsets the row (`trapped`); the next value is new.
            let value = match value {
                Evaluated::Value(value) => value,
                Evaluated::Trapped { first } => {
                    u.ids.evaluated(self.node, !first);
                    if let Some(slot) = slot {
                        self.set_emitted(slot, None);
                    }
                    if first && !u.discard {
                        if let Some(style) = layered_style {
                            dirty_layered.set(style);
                            changed_layered.push(i);
                        } else {
                            self.unset_trapped(u, i, &binding);
                        }
                    }
                    continue;
                }
            };
            let unchanged = match slot {
                None => !fresh,
                Some(slot) => self.last.as_ref().expect("binding slots")[slot]
                    .as_ref()
                    .is_some_and(|last| crate::compare::equal(last, &value) == Some(true)),
            };
            if u.work.bindings_evaluated != evaluated {
                u.ids.evaluated(self.node, unchanged);
            }
            if unchanged && !forced {
                continue;
            }
            if u.discard {
                if binding.kind == BindingKind::Style
                    && !fresh
                    && exact_kernel::StyleId::from_bit(binding.id as u32)
                        .is_some_and(|style| exact_kernel::StyleMask::TEXT.has(style))
                {
                    u.invalidate_extents = true;
                }
                if let Some(slot) = slot {
                    self.set_emitted(slot, Some(value));
                }
                continue;
            }
            if let Some(style) = layered_style {
                if let Some(slot) = slot {
                    self.set_emitted(slot, Some(value));
                }
                dirty_layered.set(style);
                changed_layered.push(i);
                continue;
            }
            // A binding is a declaration whose value is computed from state, as a `var()` reference
            // is. A value its row's grammar refuses is invalid at computed-value time (CSS Custom
            // Properties §3.1): the row is unset and a journal line says so (a `BridgeError::Unset`
            // unsets it silently). Not CSSOM's `setProperty`, which keeps the earlier value: the
            // view would then depend on history, not state. Unknown rows are plan defects.
            let node_type = exact_kernel::NodeType::from_wire(row.node_type)
                .unwrap_or(exact_kernel::NodeType::View);
            match binding.kind {
                BindingKind::Prop => self.apply_prop_binding(u, i, node_type, &binding, &value)?,
                BindingKind::Style => {
                    let redo = fresh || forced;
                    if !self.skip_zero_translate(redo, meta, patch.as_deref(), &value, slot) {
                        let (ops_s, notes_s) = (u.ops.len(), u.notes.len());
                        self.apply_style_binding(u, i, &binding, &value, themed_plan, &mut patch)?;
                        style_clean &= u.ops.len() == ops_s && u.notes.len() == notes_s;
                    }
                }
            }
            if let Some(slot) = slot {
                self.set_emitted(slot, Some(value));
            }
        }
        if style_clean {
            if let (Some(key), Some(p)) = (static_key, patch.as_deref()) {
                self.cache_static_styles(u, &row, key, p);
            }
        }
        if !dirty_layered.is_empty() {
            self.emit_layered_styles(
                u,
                &row,
                dirty_layered,
                &changed_layered,
                themed_plan,
                &mut patch,
            )?;
        }
        if !tuned {
            let pin = mode.and_then(|m| self.emitted(plan, u.sites, m));
            self.tuple = theme::tuple_of(plan, pin.as_ref(), around);
        }
        if themed_plan && theme::boundary(plan, &row) {
            bridge::set_tuple(self.tuple);
            self.boundary_rows(
                u,
                &mut patch,
                fresh || u.theme.retheme || self.tuple != before,
            );
        }
        self.emit_media(
            u,
            frames,
            &mut patch,
            fresh,
            u.theme.retheme || self.tuple != before,
        )?;
        if let Some(p) = patch {
            u.ops.push(Op::SetStyle {
                id: self.view,
                patch: p,
            });
        }
        self.emit_looks(u, frames, fresh, u.theme.retheme || self.tuple != before)?;
        // A canvas's surface inputs: evaluated with the bindings (so a trap
        // refuses the commit whole), published only with a successful apply.
        if let Some(surface) = row.surface.filter(|s| {
            fresh
                || plan
                    .surface(*s)
                    .args
                    .iter()
                    .any(|a| u.stale(&deps.surface_args[a.0 as usize]))
        }) {
            let s = plan.surface(surface);
            let mut values = Vec::with_capacity(s.args.len as usize);
            for (k, a) in s.args.iter().enumerate() {
                values.push(u.eval_named(plan.surface_arg(a).expr, frames, || {
                    format!("surface argument {}", k + 1)
                })?);
            }
            if self.rare.as_ref().and_then(|r| r.last_surface.as_ref()) != Some(&values) {
                u.surfaces.push(SurfaceUpdate {
                    view: self.view,
                    name: plan.str(s.name).to_string(),
                    mode: s.mode,
                    names: s
                        .args
                        .iter()
                        .map(|a| plan.str(plan.surface_arg(a).name))
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned)
                        .collect(),
                    values: values.clone(),
                    colors: s
                        .args
                        .iter()
                        .enumerate()
                        .filter_map(|(i, a)| plan.surface_arg(a).color.map(|t| (i, t)))
                        .collect(),
                    types: s.args.iter().map(|a| plan.surface_arg(a).ty).collect(),
                });
                self.rare().last_surface = Some(values);
            }
        }
        Ok(())
    }

    fn emit_children(&mut self, u: &mut Update<'_>) {
        let now = roots_of(&self.children);
        if *now != *self.last_children {
            u.ops.push(Op::SetChildren {
                id: self.view,
                children: now.clone(),
            });
            self.last_children = now.into_boxed_slice();
        }
    }

    fn update(&mut self, u: &mut Update<'_>, frames: &[Frame]) -> Result<(), InstanceError> {
        u.work.nodes_visited += 1;
        let before = self.tuple;
        self.emit_bindings(u, frames, false)
            .map_err(|e| e.at_view(self.view, self.node))?;
        let saved = self.enter(u, before);
        let updated = self.update_children(u, frames);
        u.theme = saved;
        updated.map_err(|e| e.at_view(self.view, self.node))
    }

    fn update_children(
        &mut self,
        u: &mut Update<'_>,
        frames: &[Frame],
    ) -> Result<(), InstanceError> {
        let plan = u.env.plan;
        let follow = self.list().is_some()
            && plan
                .node(self.node)
                .bindings
                .iter()
                .position(|b| {
                    let b = plan.binding(b);
                    b.kind == BindingKind::Prop
                        && b.id == exact_kernel::PropId::ScrollFollowEnd as u16
                })
                .is_some_and(|i| self.emitted(plan, u.sites, i) == Some(Value::Bool(true)));
        let keep = self
            .list()
            .and_then(|_| self.bound_prop(plan, u.sites, exact_kernel::PropId::KeepMounted));
        let smooth = self.list().is_some()
            && self
                .bound_style(plan, u.sites, exact_kernel::StyleId::ScrollBehavior)
                .is_some_and(|value| value.as_str() == Some("smooth"));
        let align_end = self.list().is_some()
            && self
                .bound_style(plan, u.sites, exact_kernel::StyleId::AlignContent)
                .is_some_and(|value| matches!(value.as_str(), Some("end" | "flex-end")));
        // Its estimate and its gap, read again as they change (`sizing.rs`).
        use exact_kernel::PropId::{EstimatedItemHeight, EstimatedItemWidth};
        let estimate = (self
            .list()
            .map(|_| self.bound_prop(plan, u.sites, EstimatedItemWidth)))
        .and_then(|w| w.or_else(|| self.bound_prop(plan, u.sites, EstimatedItemHeight)));
        let gap = (self.list())
            .and_then(|_| self.bound_style(plan, u.sites, exact_kernel::StyleId::ColumnGap));
        if self.list().is_some() {
            self.children.update(u, frames)?;
        }
        if let Some(list) = self.rare.as_mut().and_then(|r| r.collection.as_deref_mut()) {
            (u.env.lists.ok_or_else(unlinked)?.update)(
                list,
                u,
                collection::DataUpdate {
                    frames,
                    follow,
                    smooth,
                    align_end,
                    keep: keep.as_ref(),
                    sizing: [estimate.as_ref(), gap.as_ref()],
                    children: &self.children,
                },
            )?;
        } else if self.children.update(u, frames)? {
            self.emit_children(u);
        }
        Ok(())
    }

    fn destroy(self, u: &mut Update<'_>) {
        // Destroying the view destroys its subtree in the kernel; the instance
        // tree just drops.
        retire::retire_node(u, &self);
        u.ops.push(Op::DestroyView { id: self.view });
    }
}

/// A face's colour that is no colour (LLP 1045.000 D2), as written; `then`
/// says what is drawn instead.
pub(crate) fn invalid_face(view: ViewId, text: String, then: &str) -> String {
    let shown = serde_json::Value::String(text);
    format!("view {view}: invalid atomFaces colour {shown}; {then}")
}

/// The root of the instance tree: the plan's top-level sites.
#[derive(Debug, Clone)]
pub struct Tree {
    #[cfg(test)]
    pub(crate) collection_walks: usize,
    pub(crate) has_collections: bool,
    children: Vec<Child>,
    last_roots: Vec<ViewId>,
    /// The inputs the kernel shows, as of the last create or update.
    seen: Seen,
    /// Work performed by the last instance update.
    pub last_work: InstanceWork,
    /// Placement by `portal`, for a plan that says it (`portal.rs`).
    portals: Option<Box<portal::Portals>>,
}

impl Tree {
    /// Realize the plan's root sites.
    pub fn create(u: &mut Update<'_>) -> Result<Tree, InstanceError> {
        let children = realize(u, None, None, &[])?;
        let mut tree = Tree {
            #[cfg(test)]
            collection_walks: 0,
            has_collections: u.env.plan.bindings.iter().any(|b| {
                b.kind == BindingKind::Prop
                    && b.id == exact_kernel::PropId::Virtualized as u16
                    && u.env.plan.read_code(u.env.plan.code(b.expr)).0
                        != [
                            exact_plan::Opcode::Bool as u8,
                            0,
                            exact_plan::Opcode::Return as u8,
                        ]
            }),
            children,
            last_roots: Vec::new(),
            seen: Seen::of(&u.env),
            last_work: u.work,
            portals: Tree::portals_for(u.env.plan),
        };
        tree.open_tabs(u)?;
        tree.emit_roots(u);
        Ok(tree)
    }

    /// Bring every site whose reads changed since the last update up to date
    /// (every site, under [`Update::full`]).
    pub fn update(&mut self, u: &mut Update<'_>) -> Result<(), InstanceError> {
        // New views cannot change the typography of already measured rows.
        let last_existing_view = u.ids.next;
        let mut changed = u.sites.data.deps.changed(&self.seen, &u.env);
        for &i in &u.owned {
            u.sites.data.deps.mark_resource(&mut changed, i);
        }
        for &i in &u.owned_sends {
            u.sites.data.deps.mark_mutation(&mut changed, i);
        }
        u.changed = Some(changed);
        let roots = update_all(u, &mut self.children, &[]);
        u.changed = None;
        if roots? {
            self.emit_roots(u);
        }
        self.open_tabs(u)?;
        if self.has_collections
            && (u.invalidate_extents
                || u.ops.iter().any(|op| {
                    let (id, mask) = match op {
                        Op::SetStyle { id, patch } => (id, &patch.mask),
                        Op::ClearStyle { id, mask, .. } => (id, mask),
                        _ => return false,
                    };
                    *id <= last_existing_view && mask.intersects(exact_kernel::StyleMask::TEXT)
                }))
        {
            if let Some(lists) = u.env.lists {
                (lists.typography)(&mut self.children, u, &[])?;
            }
        }
        // Views are never reused within a runner. Detach removed children in
        // the final child lists before destroying them, so a removed list does
        // not rebuild its parent's siblings once per row. Still one atomic
        // batch; preserve relative destroy order for receipts and host effects.
        u.detach_before_destroy();
        self.seen = Seen::of(&u.env);
        self.last_work = u.work;
        Ok(())
    }

    fn emit_roots(&mut self, u: &mut Update<'_>) {
        let roots = roots_of(&self.children);
        for r in &roots {
            if !self.last_roots.contains(r) {
                u.ops.push(Op::AttachRoot { id: *r });
            }
        }
        self.last_roots = roots;
    }

    /// Resource `i`'s value was released to the plan's bytes
    /// ([`crate::held::Held::released`]): the last inputs hold it no more.
    pub(crate) fn release_resource(&mut self, i: usize, held: &crate::held::Held) {
        self.seen.release(i, held);
    }

    /// The current kernel roots.
    pub fn roots(&self) -> Vec<ViewId> {
        roots_of(&self.children)
    }

    /// The site owning `view` and the instance path to it: the regions
    /// crossed, with the row key or the active arm at each (LLP 1035.002).
    pub fn site(&self, view: ViewId) -> Option<(NodesId, Vec<InstanceStep>)> {
        self.site_in(view).map(|(node, _, path)| (node, path))
    }

    /// The app tuple `view`'s node is in (LLP 1121 D5): the window's,
    /// overridden by the pins above it, for an inspected node's report.
    pub fn tuple_of(&self, view: ViewId) -> Option<u32> {
        self.site_in(view).map(|(_, tuple, _)| tuple)
    }

    fn site_in(&self, view: ViewId) -> Option<(NodesId, u32, Vec<InstanceStep>)> {
        let mut path = Vec::new();
        for c in &self.children {
            let found = match c {
                Child::Node(n) => n.site(view, &mut path),
                Child::Region(r) => r.site(view, &mut path),
            };
            if let Some((node, tuple)) = found {
                return Some((node, tuple, path));
            }
        }
        None
    }
}

impl NodeInst {
    fn site(&self, view: ViewId, path: &mut Vec<InstanceStep>) -> Option<(NodesId, u32)> {
        if self.view == view {
            return Some((self.node, self.tuple));
        }
        if let Some(list) = self.list() {
            if let Some(found) = list.site(view, path) {
                return Some(found);
            }
        }
        for c in self.children.iter() {
            let found = match c {
                Child::Node(n) => n.site(view, path),
                Child::Region(r) => r.site(view, path),
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }
}

impl RegionInst {
    fn site(&self, view: ViewId, path: &mut Vec<InstanceStep>) -> Option<(NodesId, u32)> {
        let walk = |roots: &[Child], path: &mut Vec<InstanceStep>| -> Option<(NodesId, u32)> {
            roots.iter().find_map(|c| match c {
                Child::Node(n) => n.site(view, path),
                Child::Region(r) => r.site(view, path),
            })
        };
        let region = self.region;
        match &self.active {
            Active::Arm { roots, arm, .. } => {
                path.push(InstanceStep::Arm { region, arm: *arm });
                walk(roots, path).or_else(|| {
                    path.pop();
                    None
                })
            }
            Active::Rows { rows } => {
                for r in rows {
                    path.push(InstanceStep::Row {
                        region,
                        key: r.key.clone(),
                    });
                    if let Some(found) = walk(&r.roots, path) {
                        return Some(found);
                    }
                    path.pop();
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod site_tests;
#[cfg(test)]
pub(crate) use site_tests::{count_allocations, peak_allocation_bytes};
