//! The runner: boot, actions, events, resources, timers, the clock.
//! @ref LLP 1004 D3 (the refusal tuple) / D4 (the data seam) / D5 (restart)
//! Each event settles derives and changed resource arguments, evaluates all
//! sites, and applies one atomic kernel batch; hosts then lay out and paint.
//! Kernel validation precedes every write; a refusal leaves the kernel untouched.
mod admission;
mod advance;
pub use advance::{Advanced, DueMode, NativeNavigation, Timed};
mod capture;
mod native_timers;
mod retirement;
pub use native_timers::NativeTimer;
use native_timers::Timer;
pub use retirement::{ModuleIdentity, ModuleInstance};
mod background;
mod commit;
mod console;
mod drag_files;
mod drag_html;
pub use console::Console;
mod completion;
mod control;
mod errors;
mod reply;
mod reply_batch;
pub use completion::{Completion, CompletionCapability, CompletionReply, CompletionSubscription};
pub use reply_batch::{BatchOutcome, ReadyReply};
#[cfg(test)]
mod request_set_tests;
#[cfg(test)]
mod shared_plan_tests;
pub use errors::RunnerError;
mod event;
pub mod faults;
pub use faults::FaultSnapshot;
mod fetches;
mod field;
mod fonts;
pub mod foresee;
mod in_flight;
mod mapper_turns;
mod module_work;
mod trace;
pub use field::{FieldSelection, InputDetails, SelectionDirection};
mod host_kinds;
pub use host_kinds::{HistorySwipe, NaturalSize, ScrollDrag};
mod pointer;
pub use pointer::{
    AtomEvent, DragDataItem, DropEffect, DropEvent, MouseEvent, PointerEvent, WheelEvent,
};
mod intersect;
mod mounted_reorder;
mod observations;
mod reorder;
mod reorder_codec;
mod reorder_group;
pub use intersect::Intersection;
pub use shown::BlockPlacement;
mod box_resize;
mod geometry_facts;
mod measured;
pub use measured::Measured;
mod resize;
pub use resize::{ResizeRect, UNDELIVERED as RESIZE_UNDELIVERED};
mod held;
mod live;
mod mode;
pub use held::Asked;
mod audio_seam;
#[cfg(test)]
mod audio_seam_tests;
mod forma;
mod root_font;
mod shown;
mod sounds;
mod surface_colors;
mod theme;
pub use event::{
    ActionBinding, ActionBindingError, ActionBindingRefusal, ControlValue, Event, KeyModifiers,
    KeyboardEvent, ScrollEvent,
};
pub use forma::{
    Color as ColorKind, Font, Forma, Kind, Length as LengthKind, Number as NumberKind, Place,
    Token, Type as TypeKind,
};
pub use live::{LiveApplied, LiveRefusal};
mod canvas2d;
pub use canvas2d::{
    engine as canvas_engine, CanvasEngine, CanvasList, DrawReply, DrawRequest, Drawn, Geometry,
    Limits,
};
mod carry;
mod checkpoint;
mod collection;
mod snapshot;
mod source;
mod tabs;
pub use source::{
    names_app, Announce, BackgroundState, Changed, DataError, DataSource, DataSourceWrapper,
    GrantsData, InFlight, Interrupt, Native, NativeCall, NativeHandler, Overlaid, PreloadWake,
    QueuedSendReplacer, RenderWeb, Report, Reporter, ResourceChange, SnapshotModule, Target, Write,
    BACKGROUND, RENDER_CREDENTIALS_REFUSAL,
};
mod delivery;
mod links;
pub use links::{CanvasLink, FormatLink, GeometryLink, RouterLink, RunnerLinks, SurfaceAnswer};
pub use text_axes::TextAxesLink;
mod device;
mod device_links;
mod document;
pub use device::{Hold, HoldAnswer};
pub use device_links::{AuthLinks, DeviceLinks, PickerLinks, ShareLinks};
pub mod picker;
pub use picker::{Picked, PickerRequest, PICKED};
mod dated;
pub use dated::plan_tainted_for_bake;
mod each;
mod facts;
mod fragments;
mod gates;
pub(crate) mod resources;
mod waits;
pub use waits::{
    frame_at_or_after, virtual_frame, Admitted, IdleObservation, TaskTiming, Wait, WaitKinds, Waits,
};
mod into_view;
pub(crate) mod kept;
#[cfg(test)]
mod kept_tests;
mod kept_wait;
mod lines;
mod list_seam;
#[cfg(test)]
mod list_seam_tests;
mod listeners;
mod lists;
mod media_session;
pub mod outstanding;
mod overrun;
mod owned;
pub use owned::OwnedLaunch;
mod owned_sends;
mod owned_tasks;
mod page;
mod parallel;
mod perf;
pub mod persist;
mod query;
mod queue;
mod render;
mod resource_inspection;
mod world_origin;
pub use queue::QUEUE_BOUND;
mod history;
pub mod router;
pub use crate::list_api::{ListTextPolicy, ListTextPosition};
mod revalidation;
mod settlement;
pub(crate) use resources::zero;
mod sockets;
pub use sockets::{SocketBuffer, SocketPublished, SocketReader, SocketState};
mod activities;
mod apply;
mod live_time;
pub mod midi;
mod modules;
pub use modules::{check_arrival_field, check_source_substitute, source_answer_readers, AppState};
pub use modules::{read_listed, scan_listed, ListedKinds, LISTED_INPUT_REVISION};
mod calls;
pub use calls::CallHow;
mod module_seam;
pub use module_seam::Modules;
mod presence_secrets;
pub use presence_secrets::{PresenceAnswer, PresenceAsk};
mod processes;
mod provenance;
mod seams;
pub use audio_seam::{Audio, LinkedAudio, NoAudio};
pub use list_seam::Lists;
pub(crate) use processes::held as process_held;
pub use provenance::CallOrigin;
pub use seams::{ModuleLinks, PresenceSecrets, TextAxes, Tools};
mod wakes;
pub use wakes::WakeHow;
#[cfg(test)]
mod abort_tests;
mod canvas_performance;
mod split;
mod stream_fixture_spec;
mod surface_record;
mod text_axes;
mod time;
mod transport;
#[cfg(test)]
mod transport_tests;
mod uploads;
mod viewport;
mod writes;
use crate::instance::{Ids, InstanceError, InstanceStep, SurfaceUpdate, Tree, Update};
use crate::request::{Answer, Dispatch, Outcome, Request, RequestClass, RequestOut};
use crate::store::{Store, StoreWrite};
use crate::vm::{self, Frame, RowSlots};
pub use carry::Carried;
pub use checkpoint::{Checkpoint, FaultRow, RenderHttpPolicy};
use exact_kernel::{CommitReceipt, Kernel, ViewId};
use exact_plan::{ActionsId, EventKind, MutationMode, MutationsId, NodesId, Plan, Value};
pub use router::{launch_matches, routing, InputCommit, LaunchedEntry, RouterChange, Routing};
pub use split::{press_writes_router, RouteInspector, StackSplit};
pub use uploads::{UploadEnd, UploadMark};

pub use crate::commands::Command;

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
struct ResourceState {
    /// Development inspection only; zero means the request was not observed.
    inspection_generation: u64,
    args: Vec<Value>,
    value: crate::held::Held,
    /// Store revision this answer observed; checked only for known readers.
    store_revision: u64,
    /// A placeholder shown before an answer, including after failure, never an answer
    /// to reuse, carry or compile (LLP 1054.000.002 D4).
    placeholder: bool,
    /// Only a persisted boot seed can match identifying arguments before
    /// readiness (LLP 1027.005 D3). Settlement and rollback copy this with
    /// its value; activation or losing that identity consumes it.
    kept_seed: bool,
    /// The rendered page's answer, seeded from its checkpoint (LLP 1048.000
    /// D6), until another value replaces it: what the first frame showed is
    /// the page's, not the last session's.
    from_page: bool,
    /// The sequence when this answer was asked (0 for a compiled, kept,
    /// carried or placeholder value): a write that landed before it is
    /// answered by it (`writes.rs`).
    origin: u64,
    /// The arguments `value` answers when they are not `args`: the bake's,
    /// for a compiled answer standing in for newer arguments until the
    /// source can answer. An overlay lays writes over it for these.
    answered_for: Option<Vec<Value>>,
    /// Its `when` was false at the last settlement: idle, asked nothing
    /// (LLP 1161.002 D2).
    asleep: bool,
    /// The value was kept across idleness: no answer to the arguments it
    /// has now until a fresh one lands (LLP 1161.001 D1).
    slept: bool,
}

impl ResourceState {
    fn answered_args(&self) -> &[Value] {
        self.answered_for.as_deref().unwrap_or(&self.args)
    }

    /// This state, idle (LLP 1161.002 D2) and kept across idleness: no
    /// answer until a fresh one after the wake (LLP 1161.001 D1).
    fn sleeping(mut self) -> Self {
        self.asleep = true;
        self.slept = true;
        self
    }
}

/// What a boot starts from besides the plan and the launch.
#[derive(Clone, Copy)]
enum Seed<'a> {
    /// The plan's initial state.
    Fresh,
    /// Fresh state, keeping a running session's sequence.
    Reboot(&'a Carried),
    /// Fresh state evaluated at the supplied render clock.
    At(f64),
    /// A reload's carried state (LLP 1007 §6).
    Carried(&'a Carried),
    /// A rendered document's answers (LLP 1048.000 D6).
    Checkpoint(&'a Checkpoint, Option<&'a Carried>),
}

/// A request the host is running.
#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
struct PendingReq {
    completion: Option<CompletionReply>,
    module: Option<ModuleInstance>,
    inspection_generation: u64,
    refusal: Option<(String, bool)>,
    /// The host refused this ordered request before execution (LLP 1041 §8.4).
    /// Earlier source turns may already have executed effects.
    refused: bool,
    ticket: u64,
    target: Target,
    source: String,
    args: Vec<Value>,
    asked_args: Option<Vec<Value>>, // its source's, once an upload's context moved `args` (D10)
    /// The source's continuation token, when the request is one.
    continuation: Option<u64>,
    continuation_dispatched: bool,
    source_turn: bool,
    /// Store revision supplied to a dispatched worker turn.
    worker_revision: Option<u64>,
    /// The module's own ticket for the fetch this request is
    /// ([`crate::Request::fetch`]): what an app's abort names it by.
    fetch: Option<u64>,
    /// The host's id for the call (`Store::call`): the newer call's once kept.
    call: Option<u64>,
    /// The request itself when a re-ask may keep it: a resource's plain
    /// HTTP request (LLP 1054.000.000 D3).
    keepable: Option<Request>,
    /// An answer that keeps coming (LLP 1016.000): what it has delivered.
    stream: Option<StreamCount>,
    stream_url: Option<Box<str>>,
    /// An upload's answer ([`Request::upload_progress`]), including its reply's later turns.
    upload: bool,
    /// The upload has begun to go out (`UPLOAD_SENDING`, or its first bytes
    /// sent): a failure before that never reached the network (D10).
    sent: bool,
    /// A stream's: the grant line that admits it (`state.streams`).
    grant: Option<String>,
    /// Changes owed one ask when this answer lands (LLP 1054.000.000 D3).
    ask_again: resources::AskAgain,
    /// The store revision its answer stands at until another write: module
    /// work left it while it was in flight (LLP 1146 §2.3), or its own turn
    /// did before its result was kept (LLP 1103 D5a).
    module_again: Option<u64>,
    /// May change its server ([`crate::Request::has_effects`]): kept when let go (LLP 1146 D2).
    effects: bool,
    /// A held HTTP write may reach its server after handoff even if let go.
    held_http_write: bool,
    /// An earlier round may have changed its server, or left a store write
    /// standing (`reply.rs`): the answer cannot be replayed.
    replay_unsafe: bool,
    /// The sequence when its answer was first asked; its later rounds keep
    /// it. Only an answer asked after a write landed retires that write.
    origin: u64,
    /// A mutation's: the write it carries (`writes.rs`), which only its
    /// reply lands or ends.
    write: Option<u64>,
    /// Held (LLP 1016.000 D9, [`Request::is_held`]): pending, but no clock waits on it. A long poll (D8),
    /// `replied` once it has a reply of any kind, is held and named too.
    held: bool,
    long_poll: bool,
    replied: bool,
    /// A scripted stream fixture delivered its open batch (or opened empty/parked):
    /// `clock data` no longer waits on it while `pending(r)` still waits for the first mapped value.
    fixture_opened: bool,
    stream_meta: Option<Box<advance::stream_fixtures::StreamReqMeta>>,
    /// Never sent: when a resource an overrun refused is asked again (`overrun.rs`).
    reask_at: Option<f64>,
    /// Never sent: the result kept while its source is held (`advance/kept.rs`).
    kept: Option<advance::kept::Kept>,
    /// A driver fault failed this request or an earlier turn of its ask
    /// (`Runner::fault_failed`): a failure the ask ends with under a hold
    /// is then the test's (LLP 1103 D5a).
    faulted: bool,
    /// The launch's own ask (its target was in `Runner::launch` when asked),
    /// and what its replies ask for next: a wait for it, at the ask or after
    /// its reply's turn over its budget, asks again as the launch's. A refresh
    /// clears it (`force_refresh`).
    launch: bool,
    /// The re-asks after a turn over its budget this ask's streak has made.
    reasks: usize,
    /// Synthetic placeholder kept across early superseded POST delivery until
    /// settlement runs the queued source refresh.
    stand_in: bool,
}

/// An open stream's committed messages, and those the host coalesced away
/// (LLP 1016.000 D4, D5). One message landed ends its `pending`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamCount {
    /// Messages whose mapped values committed.
    pub messages: u64,
    /// Messages the host dropped for a newer one before delivery.
    pub coalesced: u64,
    /// A two-way socket's state (LLP 1016.000 D7); `None` for a listener.
    pub socket: Option<SocketState>,
}

type FocusPath = Vec<(ViewId, NodesId, Vec<Frame>)>;

/// A send made before the data source was ready: its target, source,
/// arguments and the cause `data_ready` sends it under (LLP 1133.023 D7a).
type Unsent = (Target, String, Vec<Value>, provenance::Cause);
/// A send's request this commit hands out once it stands.
type Later = (Target, String, Vec<Value>, Request);

/// One plan, one data source, one kernel.
pub struct Runner<D: DataSource> {
    plan: Plan,
    /// The plan's strings as values, made as they are read (`vm::intern`).
    strings: vm::Strings,
    sites: crate::instance::SiteIndex,
    inspection_digest: std::cell::OnceCell<String>,
    /// Panel templates with a route that can request a split.
    split_panel_sites: std::cell::OnceCell<Vec<NodesId>>,
    /// Three-column split root and middle sites (`instance/tabs.rs` `split_middle_sites`).
    split_middle_sites: std::cell::OnceCell<crate::instance::tabs::SplitMiddleSites>,
    /// The plan's tab panel sites and whether each needs a navigation controller.
    panel_navigation: std::cell::OnceCell<(Vec<NodesId>, Vec<bool>)>,
    /// [`Runner::keeps_midi`], made at the first agent read.
    keeps_midi: std::cell::OnceCell<bool>,
    action_binding_origin: std::rc::Rc<()>,
    detached_focus: Vec<(ViewId, FocusPath)>,
    drag_leaves: std::collections::BTreeMap<ViewId, event::DragLeave>,
    floating_videos: std::collections::BTreeMap<ViewId, event::FloatingVideo>,
    data: D,
    install_id: Option<String>,
    bake_warnings: Vec<String>,
    kernel: Kernel,
    generation: u64,
    replacement: Option<carry::Replacement>,
    /// What a waiting replacement waits for ([`Runner::set_replacement_pending`]).
    replacement_pending: Option<&'static str>,
    slots: Vec<Value>,
    render_initializer_facts: std::collections::BTreeMap<usize, u8>,
    derives: Vec<Option<Value>>,
    resources: resources::ResourceTable,
    tree: Option<Tree>,
    reorder_owner: Option<exact_kernel::NodeKey>,
    reorder_target: Option<exact_kernel::NodeKey>,
    reorder_ops: Vec<exact_kernel::Op>,
    // Keeping the boxes lets the next update reuse each patch allocation.
    #[allow(clippy::vec_box)]
    pub(crate) patch_pool: Vec<Box<exact_kernel::StyleProps>>,
    /// The wide colours the queued patches hold, kept from the table's sweep.
    reorder_kept: exact_kernel::style::wide::Keep,
    /// The design digest a live batch left (LLP 1121 stage 4); `None`: its plan's own.
    design: Option<String>,
    /// A development build admitting live batches ([`Runner::admit_live`]), and its last scrub frame.
    live: live::Live,
    /// What a binding was told of this plan's tokens (a name it lacks), each said once (LLP 1121 D12).
    forma_said: Vec<String>,
    /// How many times a token's value moved (`set_tokens`): a binding's input.
    design_moves: u64,
    /// Its role overrides, its own (LLP 1121 stage 5; [`Runner::roles`]).
    roles: exact_kernel::style::roles::Installed,
    /// The session the owner's token names (LLP 1094 D4).
    /// Only the list engine makes one (`reorder_group::Session`).
    reorder_session: Option<Box<dyn std::any::Any>>,
    /// A grouped drop's source while its `reorderdrop` runs (D2).
    dropping_from: Option<exact_kernel::NodeKey>,
    ids: Ids,
    pub(crate) orientation: crate::orientation::Said, // the host's readback, what was journaled (LLP 1133.029)
    now_ms: f64,
    timers: Vec<Timer>,
    clock: advance::Clock,
    batch: u64,
    commands: Vec<Command>,
    /// `scrollIntoView` commands an action stated, run after its update.
    into_view: Vec<crate::list_api::IntoView>,
    /// Where the host last showed each scroller (`frame`, LLP 1051.000 D1).
    scrolled: crate::geometry::Scrolled,
    /// Each `resize` handler's node and the content box last delivered.
    resize_observations: observations::Observations<Option<ResizeRect>>,
    intersections: intersect::Intersections,
    /// Refused requests, for `state` (LLP 1070.000 §2.2).
    into_view_refused: std::collections::VecDeque<String>,
    surfaces: Vec<SurfaceUpdate>,
    surface_colors: surface_colors::Bindings,
    /// Views the next applied batch renews (LLP 1078): rebound list rows.
    renewed: Vec<ViewId>,
    /// Rows the next batch mounts out of their port, and those that showed (LLP 1055 D13).
    shown: crate::list_api::RowsShown,
    /// Which retiring list rows are rebound to new items ([`list_seam::RowReuse`]).
    reuse: list_seam::RowReuse,
    /// Exact rows built or rebound by the last collection feedback or continuation turn.
    last_collection_built: usize,
    /// The 2D canvases (LLP 1056 D4), when Canvas 2D is linked.
    canvases: Option<Box<dyn canvas2d::CanvasEngine>>,
    canvas_owner: std::sync::Arc<()>,
    canvas_captures: Vec<(
        crate::Request,
        std::sync::Weak<std::sync::Mutex<crate::canvas_capture::CaptureState>>,
    )>,
    /// Requests in flight (LLP 1016): indexed by ticket, target, and open sockets.
    pending: in_flight::PendingTable,
    /// Replies deferred when a coalesced batch stopped on a yield or rollback.
    deferred_replies: std::collections::VecDeque<reply_batch::DeferredReply>,
    /// This commit let a request go: `conclude` tells the source what is still in flight.
    forgot: bool,
    /// The fetches the app aborted ([`DataSource::take_aborted`]) that name no
    /// request in flight yet (one a commit is still to hand out, a worker's
    /// turn still to land), by the module's ticket, with how many
    /// collections they have waited: matched as their request is enqueued.
    heard_aborts: Vec<(u64, u32)>,
    /// The requests whose fetch the app aborted, by ticket, until the host's
    /// next pump answers them aborted (`take_request_refusal`). Both lists are
    /// kept outside any commit's rollback: the module has already rejected
    /// an ordinary fetch, and an adopted one (LLP 1146 D2) waits, pending,
    /// for this answer to reject it in a module turn, so a refused aborting
    /// commit still delivers it on the next pump.
    module_aborts: Vec<u64>,
    failed_tickets: std::collections::BTreeMap<u64, String>,
    /// The tickets answered aborted, until the host cancels their requests
    /// whatever their method ([`Runner::take_explicit_aborts`]).
    explicit_aborts: Vec<u64>,
    /// Requests let go while still running, by module fetch ticket and
    /// runner ticket, until their reply ([`Runner::note_retired`]).
    retired_fetches: Vec<(u64, u64)>,
    /// The uploads asked and how each stands (LLP 1016.000 D10): none is
    /// asked again at its arguments.
    uploads: uploads::Uploads,
    /// The re-ask being committed, and the reply being landed (`overrun.rs`).
    overrun: overrun::Overrun,
    /// The kept ask the reply being landed made: its hold counts it, and it
    /// takes the reply's handles, only once the commit stands (`advance/kept.rs`).
    kept_landing: Option<u64>,
    /// Sources whose kept asks settlement created in this commit (`advance/kept.rs`).
    kept_settled: Vec<String>,
    /// The handles a reply carried whose result is kept, by kept ticket, until
    /// it is published or let go: at most one per resource row.
    kept_handles: Vec<(u64, (String, Vec<String>))>,
    pending_mut: Vec<bool>,
    failed_mut: Vec<Option<crate::failure::Failure>>,
    /// Mutations whose answer landed in the commit being made; their `then` actions are armed once it stands (LLP 1016.001).
    landed: Vec<owned_sends::LandedSend>,
    /// Sends made before the data source was ready, sent at `data_ready`
    /// (LLP 1027 D4): pending meanwhile, one per mutation but a parallel
    /// one, which keeps each.
    unsent: Vec<Unsent>,
    /// Each armed `then` holds its due time and any reply it passes.
    then_due: Vec<Option<owned_sends::ArmedThen>>,
    /// `queue` mutations' waiting sends, `next`s and stalls (LLP 1092).
    queues: queue::Queues,
    /// Each mutation row's instance: `None` for a declared row, a child's
    /// send for a row after them (LLP 1035.005.004 D6, `owned_sends.rs`).
    owned_sends: Vec<Option<owned_sends::OwnedSend>>,
    /// What this commit's sends wrote into instances, to put back if it is refused.
    send_undo: Vec<(
        std::rc::Weak<std::cell::RefCell<vm::Owned>>,
        u32,
        Option<Value>,
    )>,
    next_ticket: u64,
    /// Monotonic host call id (`Store::call`); never reset or restored.
    next_call: u64,
    completion_identity: std::cell::OnceCell<completion::Identity>,
    /// The module's background work's round, when one is out (LLP 1097 D5).
    background: background::Background,
    /// Module work's requests in flight (LLP 1146 D2).
    module_work: module_work::ModuleWork,
    mapper_turns: mapper_turns::MapperTurns,
    /// Files picked this run, for `app:/tmp/picked/` names (LLP 1069.002 D3).
    picked_count: u64,
    /// The live device registrations' numbers the session gave
    /// (`modules/declared/desktop.rs`), carried across reloads.
    registrations: modules::Numbers,
    /// Second edges waiting for the first action's async targets to settle,
    /// and lists whose edge waits for their covered route to show (`collection.rs`).
    deferred_edges: Vec<(u32, Vec<Target>)>,
    held_edges: Vec<u32>,
    /// Requests for the host, since the last take.
    requests: Vec<RequestOut>,
    /// Socket operations of commits that stood, since the last take (D7).
    sockets: Vec<crate::SocketSend>,
    /// Open sockets whose accepted data frames were discarded (#3003); survives rollback.
    failed_sockets: Vec<(u64, crate::FailureKind, String)>,
    /// The host's live views of its sockets (D7) and listeners (LLP 1133.005).
    socket_reader: sockets::Readers,
    /// The host's live view of its long polls' backoff waits (D8), if it has one.
    retry_reader: Option<crate::RetryReader>,
    sent_log: queue::SentLog,
    /// Resources an action asked to re-request (LLP 1054.000.000 D2).
    refresh_next: Vec<usize>,
    /// Async reply deferred by bake or render: reuse `settle_pass`'s placeholder path.
    deferred_reply: Option<(usize, Vec<Value>, bool)>,
    /// Runtime member rows (`>= plan.resources.len()`) mutated since the last
    /// settlement, so sparse settlement activates only affected members.
    dirty_members: Vec<usize>,
    /// The `late` slots are initialized: a `late` resource settles from now
    /// on (LLP 1035.005.004 D2).
    late_ready: bool,
    /// The boot render's instances are making their requests (D8).
    owned_launch: bool,
    /// `build_every_tab` is projecting waiting tab panels after boot.
    projecting_tabs: bool,
    /// `Ids::Any` projection boot: keep fault-row pending state without dispatching asks.
    projecting: bool,
    /// Resource whose current `query` hit a `FaultFamily::Source` rule.
    source_fault_ask: Option<usize>,
    /// Resources whose ask in the commit being made is the launch's own,
    /// replacing a stand-in: nobody asked for fresh data, so the request is
    /// not sent as a refresh, and a reply fetched for this launch may answer
    /// it (LLP 1162.000 D1). Set for the boot's settlement, `data_ready`'s
    /// commit and the re-ask of a wait that carries it; empty otherwise.
    launch: Vec<usize>,
    /// Sends to mutations that declare `refreshes`, shown over the answers
    /// of the resources they change until they end or are answered.
    writes: writes::Writes,
    /// Resources asked again after a write ended, or asked at `data_ready`
    /// in place of a stand-in: a refusal of that ask marks the resource
    /// failed instead of refusing the commit.
    reconciling: Vec<usize>,
    /// Sends made before the source was ready that it refused when sent, by
    /// target and write: a refused commit does not bring them back.
    refused_unsent: Vec<(Target, Option<u64>)>,
    /// Durable client state (LLP 1018 D1): the host's snapshot, and the
    /// writes since for the host to persist.
    store: Store,
    /// Each persisted slot's initial value, evaluated once (LLP 1018 D2).
    persist_initial: std::collections::BTreeMap<usize, Value>,
    /// The value each unstored persisted slot rests at (LLP 1018 D2).
    persist_rest: std::collections::BTreeMap<usize, Value>,
    /// The slots the commit in progress forgets, taken in `conclude`.
    pending_forgets: Vec<u32>,
    /// Peer changes to persisted keys a commit refused ([`Runner::store_changed`]).
    peer_refused: Vec<(String, Option<Vec<u8>>)>,
    persist_oversized: std::collections::BTreeMap<usize, String>,
    /// Topics the source or its native module announced since the host last
    /// applied them, from any thread ([`Runner::listen`]).
    announced: time::AnnouncedQueue,
    /// The native slot for a source that has none of its own (a Rust source):
    /// the host installs the app module here too (LLP 1067.000 Q9).
    native: Native,
    /// Whether fresh answers of store-reading resources are kept for the
    /// next boot: only for a source that may not be ready at boot.
    keeping: kept::Keeping,
    /// Resources asked again and again with new arguments (a development build's warning).
    churn: query::Churn,
    /// The agent's preferred answers of native modules' sources (LLP 1124 D7).
    extensions: module_seam::ModuleState,
    /// Boot-validated listed input kinds per `plan.modules` row (`modules/listed.rs`).
    listed: modules::listed::Listed,
    /// Who each commit, request and armed `then` comes from, and the
    /// invocation each is part of (`provenance.rs`).
    origins: provenance::Origins,
    /// `@exact/child-process`'s children and the host's process work clock.
    processes: processes::Processes,
    /// Wakes and background actions, running and to come (LLP 1133.017 D5).
    wakes: wakes::Wakes,
    /// Tool calls, running and to come (LLP 1133.023 D7).
    calls: calls::Calls,
    /// Locked secrets: the host's backend and the calls on it.
    presence: seams::PresenceState,
    /// The host's target, once it said ([`Runner::set_module_target`]).
    module_target: Option<String>,
    /// Effective page hostname on `"web"` for omitted `"omitted": "page"` grants.
    page_host: Option<String>,
    /// The optional parts this runner links, for its plan.
    seams: ModuleLinks<D>,
    poisoned: bool,
    /// Evaluate every site on every update (the incremental update's reference; `set_full_evaluation`).
    full: bool,
    /// Row slots actions wrote, for the next update.
    row_writes: crate::instance::RowWrites,
    /// Journal lines an update produced, written once its batch applies.
    notes: Vec<String>,
    /// This commit's work outside the tree: rows the event's lookup compared, derives settled
    /// by evaluation, and the store's copied bytes when it began.
    lookup_rows: std::cell::Cell<usize>,
    derives_evaluated: usize,
    copied_at_checkpoint: usize,
    /// The inputs the published derives were computed against.
    settled: Option<settlement::Settled>,
    /// Transactional checkpoint history for `self.settled`.
    settled_history: settlement::SettledHistory,
    /// Per derive: its value depends on the durable store (bake provenance).
    derive_store_dependent: Vec<bool>,
    /// Per-instance cache for top-level cached child derives (`derives.cached`).
    child_derives: vm::ChildDeriveCache,
    activities: activities::Activities,
    /// What this binary and its update store know about delivery (LLP 1030
    /// D4, D7): the embedded answer until a host says otherwise.
    delivery: crate::delivery::Delivery,
    // @ref LLP 1039 D2 — the layout size before settlement.
    viewport: crate::Viewport,
    viewport_geometry: crate::viewport::Geometry,
    // @ref LLP 1123 D6 — the geometry facts' answers and their bound.
    geometry: geometry_facts::Facts,
    // @ref LLP 1069.000 D2 — visibility, connectivity, the share sheet.
    platform: crate::page::BootPlatform,
    // @ref LLP 1094.000 D2, D19 — each node's standing drag refusals by part, each journaled once while it
    // stands, and its formatted text as bound with what it is admitted against.
    drag_refused: std::collections::HashMap<(ViewId, drag_files::DragPart), Vec<String>>,
    drag_html: std::collections::HashMap<ViewId, drag_html::DragHtml>,
    drag_custom: std::collections::HashMap<ViewId, drag_files::DragCustom>,
    page: crate::page::Page,
    presented: crate::page::Presented, // `exactPage().presented` (LLP 1069.000 D2)
    window_name: String,               // the page's `name` (LLP 1030.004 D2)
    // @ref LLP 1027.000.000 — the date, once the host says it.
    time: crate::time::WallTime,
    live_times: live_time::LiveTimes,
    text_axes: seams::TextAxesState,
    place: crate::time::Place,
    host_direction: Option<exact_kernel::Direction>, // the platform's, told at launch ([`Runner::direction`])
    surface_records: exact_kernel::SortedMap<String, String>,
    canvas_performance: exact_kernel::SortedMap<String, String>,
    surface_refusals: exact_kernel::SortedMap<String, String>,
    /// What the host links of the runner's own answers (LLP 1047 D3).
    links: RunnerLinks,
    router: Option<Box<dyn router::Routing>>,
    /// What happened, one line each, for the agent API's `logs`: the last
    /// [`JOURNAL_RING`] lines, and how many were dropped before them.
    journal: std::collections::VecDeque<String>,
    /// Where the app's `console` lines go (LLP 1027.009).
    console: console::Out,
    /// The driver's fetch faults (LLP 1103).
    faults: faults::Faults,
    /// Device requests held for the agent (LLP 1069.007 D3): not I/O.
    device_holds: Vec<device::Hold>,
    /// Replies landed for held requests, by target (LLP 1016.000 D9): `clock held`'s evidence.
    held_replies: Vec<(String, u64)>,
    /// The voice table (LLP 1096 D5), the transport (LLP 1125 D3) and the
    /// MIDI queue, behind the audio seam.
    audio: audio_seam::AudioState,
    /// The app's `setRootFontSize` over the host's size (LLP 1069.000 D3).
    root_font: root_font::RootFont,
    /// What a development host holds over the app's own, and what the app asked of it (LLP 1122 T7).
    held: held::Held,
    fonts: std::rc::Rc<std::cell::RefCell<crate::bridge::RuntimeFonts>>,
    /// Auth sessions (LLP 1069.006): live ones, and answers to deliver.
    pub(crate) auth: crate::auth::Sessions,
    pub(crate) share_ack: crate::share_ack::PendingAcks,
    /// The device capabilities linked (LLP 1047 D3): [`DeviceLinks`].
    device_links: DeviceLinks<D>,
    /// The view whose event is being dispatched, stamped on the commands
    /// its action issues (LLP 1069.003 D3).
    input_source: Option<ViewId>,
    own_input: Option<ViewId>, // the control whose `input` the last event was (`control_payload`)
    journal_start: usize,
    journal_echoed: std::cell::Cell<usize>,
    flow_warned: exact_kernel::SortedSet<exact_kernel::NodeKey>,
    fragment_warned: exact_kernel::SortedSet<exact_kernel::NodeKey>,
    /// The lists already found conforming to their types, so a live answer
    /// is checked where it changed (LLP 1053 §0 G8).
    conformed: std::cell::RefCell<crate::conform::Conformed>,
}
/// How many journal lines the runner retains (about an hour of a one-second
/// timer); older ones are dropped, and `logs` reports where its window starts.
pub const JOURNAL_RING: usize = 4096;
/// Largest accepted clock value: JavaScript's exact integer domain in ms.
pub const MAX_CLOCK_MS: f64 = 9_007_199_254_740_991.0;

/// Maximum timer commits one call to [`Runner::advance_timed`] may perform.
pub const TIMER_FIRE_LIMIT: usize = 4096;

/// The seekable clock's virtual display: a frame every 1000/60 ms after a
/// frame task last fired (LLP 1073 D3).
pub const VIRTUAL_FRAME_MS: f64 = 1000.0 / 60.0;

impl<D: DataSource> Runner<D> {
    /// Boot: refuse a plan built against another kernel schema, evaluate
    /// initial state, settle resources (compiled data first, the source
    /// otherwise), realize the tree, and apply the first frame's ops.
    pub fn boot(
        plan: Plan,
        data: D,
        kernel: Kernel,
        viewport: crate::Viewport,
        launch: &str,
    ) -> Result<Runner<D>, RunnerError> {
        Runner::boot_inner(
            RunnerLinks::ALL,
            ModuleLinks::ALL,
            plan,
            data,
            kernel,
            Seed::Fresh,
            Vec::new(),
            Default::default(),
            viewport,
            launch,
        )
        .map(Runner::linking_every_device)
    }

    #[allow(clippy::too_many_arguments)] // the host boot facts
    fn boot_inner(
        links: RunnerLinks,
        seams: ModuleLinks<D>,
        plan: impl Into<crate::Program>,
        mut data: D,
        mut kernel: Kernel,
        seed: Seed<'_>,
        snapshot: Vec<(String, Vec<u8>)>,
        delivery: crate::delivery::Delivery,
        // @ref LLP 1039 D2 — the layout size before settlement.
        mut viewport: crate::Viewport,
        launch: &str,
    ) -> Result<Runner<D>, RunnerError> {
        let program = plan.into();
        let plan = &*program;
        if let Some(preferences) = crate::time::launch_preferences() {
            viewport.preferences = preferences;
        }
        viewport.device_pixel_ratio = kernel
            .reported_display_scale()
            .map(f64::from)
            .or(viewport.device_pixel_ratio);
        viewport.validate()?;
        // @ref LLP 1095 D9 — every platform colour the plan can show is known
        // before the host's first report, a branch not yet taken included.
        for text in &plan.strings {
            exact_kernel::style::roles::intern_literals(text);
        }
        let carried = match seed {
            Seed::Carried(carried) => Some(carried),
            _ => None,
        };
        let sequence = match seed {
            Seed::Carried(c) | Seed::Reboot(c) => Some(c),
            Seed::Checkpoint(_, sequence) => sequence,
            _ => None,
        };
        if let Some(c) = sequence {
            kernel.continue_epoch(c.epoch);
        }
        let now_ms = match seed {
            Seed::Fresh | Seed::Reboot(_) => crate::time::launch_clock(),
            Seed::At(now_ms) => now_ms,
            Seed::Carried(carried) => carried.now_ms,
            Seed::Checkpoint(checkpoint, _) => checkpoint.now_ms,
        };
        if !now_ms.is_finite() {
            return Err(RunnerError::NonFiniteClock);
        }
        if !(0.0..=MAX_CLOCK_MS).contains(&now_ms) {
            return Err(RunnerError::ClockOutOfRange);
        }
        // A plan is validated where it is made: `Plan::decode` and
        // `PlanBuilder::finish` (the compiler's and the bake's) both check
        // every cross-reference, so the runner takes it as it is.
        if plan.kernel_schema_digest != exact_kernel::SCHEMA_DIGEST {
            return Err(RunnerError::KernelSchemaMismatch {
                plan: plan.kernel_schema_digest,
                kernel: exact_kernel::SCHEMA_DIGEST,
            });
        }
        // The identity gate (LLP 1023 D5): a plan naming one app against a
        // data crate naming another is a poisoned boot — the seam's names
        // and shapes cannot be trusted to line up.
        if !plan.is_app(data.app_id()) {
            return Err(RunnerError::app_mismatch(&plan.app_id, data.app_id()));
        }
        let roots = plan
            .nodes
            .iter()
            .filter(|n| n.parent.is_none() && n.arm.is_none())
            .count()
            + plan
                .regions
                .iter()
                .filter(|r| r.parent.is_none() && r.arm.is_none())
                .count();
        if roots != 1 {
            return Err(RunnerError::NotOneRoot(roots));
        }
        if plan
            .regions
            .iter()
            .any(|r| r.parent.is_none() && r.arm.is_none())
        {
            return Err(RunnerError::RootRegion);
        }
        let listed = modules::listed::listed_rows(plan)?;
        let same_logic = carried.is_none_or(|c| c.data_revision.as_deref() == data.revision());
        data.bind(plan);
        // A cold boot forgets the kept answers no resource seeds (`kept::obsolete`); an app
        // granting Health, at every boot, each not kept under `keep` (LLP 1069.008.000 D7).
        let private = crate::device::keeps_no_answers(data.grants());
        let obsolete_kept = match carried {
            _ if private => kept::unmarked(plan, &snapshot),
            None => kept::obsolete(plan, snapshot.iter().map(|(name, _)| name)),
            Some(_) => Vec::new(),
        };
        let mut store = Store::new_linked(data.grants(), snapshot, links.grants);
        store.set_web_callback(delivery.web_callback.clone());
        for name in &obsolete_kept {
            store.forget_kept(name);
        }
        if let Some(carried) = carried {
            // Forget incompatible seeds, not just their first use: a pending
            // replacement must not relabel an old answer on the next reload.
            for (name, _) in &carried.store {
                let Some(resource) = name.strip_prefix(Store::KEPT) else {
                    continue;
                };
                let compatible = same_logic && kept::compatible_on_reload(plan, carried, resource);
                let transient =
                    (plan.resources.iter()).any(|r| r.transient && plan.str(r.name) == resource);
                if !compatible || transient {
                    store.forget_kept(name);
                }
            }
        }
        let store_readers: Vec<bool> = plan
            .resources
            .iter()
            .map(|resource| {
                resource.reader
                    || exact_plan::runner_owned_source(plan.str(resource.source))
                    || (same_logic
                        && carried.is_some_and(|carried| {
                            let name = plan.str(resource.name);
                            let source = plan.str(resource.source);
                            carried
                                .store_readers
                                .iter()
                                .any(|(reader, origin)| reader == name && origin == source)
                        }))
            })
            .collect();
        // What each carried reader's asks read (LLP 1146 / 1069.005 D2).
        let read_contents: Vec<Option<crate::StoreReadSet>> = (plan.resources.iter())
            .map(|resource| {
                let (name, source) = (plan.str(resource.name), plan.str(resource.source));
                (carried.filter(|_| same_logic)?.read_contents.iter())
                    .find(|(reader, origin, _)| reader == name && origin == source)
                    .map(|(_, _, reads)| reads.clone().retain_granted(store.granted()))
            })
            .collect();
        let platform = crate::page::BootPlatform::resolve()?;
        let mut router = match links.router {
            Some(routing) => routing(plan)?,
            None => None,
        };
        if let Some(router) = router.as_mut() {
            router.set_web(platform.host == crate::page::Platform::Web);
        }
        let (launched_place, sites) = (crate::time::launch_place(), program.sites(links.keyframes));
        let strings = program.strings_for(platform.page.keyboard());
        // Its own buffers before its role overrides, which forget the token
        // edits keyed on them: a dropped runner's edits may key the same addresses.
        let plan = program.into_plan();
        // Its own role overrides (LLP 1121 stage 5): bound while it boots, installed once it has.
        let roles = exact_kernel::style::roles::Roles::new(crate::bridge::role_overrides(&plan));
        let booting = exact_kernel::style::roles::bind(&roles);
        root_font::bold_text_facts(&mut kernel, &plan, viewport.preferences.bold_text); // LLP 1115.000 D12.3
        let viewport_geometry = crate::viewport::Geometry::of(&kernel);
        let seams = seams.for_plan(
            &plan,
            !store.presence_names().is_empty(),
            links.lists.is_some(),
        );
        // The instance tree's list table runs only beside the runner's half.
        let links = RunnerLinks {
            lists: links.lists.filter(|_| seams.lists.linked()),
            ..links
        };
        let faults = match seed {
            Seed::Carried(c) => faults::Faults::for_carried(c),
            // A development checkpoint's source rules, when its logic answers
            // this boot, as its answers must (`seed_checkpoint`).
            Seed::Checkpoint(cp, _) if !delivery.production => faults::Faults::for_checkpoint(
                (cp.faults.as_deref()).filter(|_| cp.logic.as_deref() == data.revision()),
                cp.page_fault_bytes,
            ),
            _ => faults::Faults::for_boot(None),
        }
        .map_err(RunnerError::InvalidFaults)?;
        let auth = crate::auth::Sessions::declared(data.grants());
        let mut runner = Runner {
            sites,
            strings,
            failed_mut: vec![None; plan.mutations.len()],
            audio: audio_seam::AudioState(seams.audio.state(&plan, &data)),
            page: crate::time::launch_page(&plan),
            plan,
            inspection_digest: std::cell::OnceCell::new(),
            split_panel_sites: std::cell::OnceCell::new(),
            split_middle_sites: std::cell::OnceCell::new(),
            panel_navigation: std::cell::OnceCell::new(),
            keeps_midi: std::cell::OnceCell::new(),
            action_binding_origin: std::rc::Rc::new(()),
            completion_identity: Default::default(),
            detached_focus: Vec::new(),
            drag_leaves: Default::default(),
            floating_videos: Default::default(),
            data,
            install_id: None,
            kernel,
            slots: Vec::new(),
            render_initializer_facts: Default::default(),
            derives: Vec::new(),
            resources: resources::ResourceTable::new(
                store_readers
                    .into_iter()
                    .zip(read_contents)
                    .map(|(store_reader, reads)| resources::ResourceRow {
                        store_reader,
                        reads_known: reads.is_some(),
                        secret_reads: reads.unwrap_or_default(),
                        ..Default::default()
                    })
                    .collect(),
            ),
            tree: None,
            bake_warnings: Vec::new(),
            reorder_owner: None,
            reorder_target: None,
            reorder_ops: Vec::new(),
            patch_pool: Vec::new(),
            reorder_kept: Default::default(),
            design: None,
            live: Default::default(),
            forma_said: Vec::new(),
            design_moves: 0,
            roles: exact_kernel::style::roles::Installed::new(roles.clone()),
            reorder_session: None,
            dropping_from: None,
            ids: Ids::from_last(sequence.map_or(0, |c| c.last_view_id)),
            orientation: Default::default(),
            now_ms,
            timers: Vec::new(),
            clock: Default::default(),
            batch: 0,
            commands: Vec::new(),
            root_font: Default::default(),
            held: Default::default(),
            fonts: Default::default(),
            into_view: Vec::new(),
            scrolled: Default::default(),
            resize_observations: Default::default(),
            intersections: Default::default(),
            into_view_refused: Default::default(),
            surfaces: Vec::new(),
            surface_colors: Default::default(),
            renewed: Vec::new(),
            shown: Default::default(),
            reuse: Default::default(),
            last_collection_built: 0,
            canvases: links.canvas.map(|engine| engine()),
            canvas_owner: std::sync::Arc::new(()),
            canvas_captures: Vec::new(),
            pending: in_flight::PendingTable::default(),
            deferred_replies: std::collections::VecDeque::new(),
            pending_mut: Vec::new(),
            announced: Default::default(),
            native: Native::default(),
            landed: Vec::new(),
            unsent: Vec::new(),
            then_due: Vec::new(),
            queues: Default::default(),
            owned_sends: Vec::new(),
            send_undo: Vec::new(),
            next_ticket: 1,
            next_call: 1,
            background: Default::default(),
            module_work: Default::default(),
            mapper_turns: Default::default(),
            picked_count: carried.map_or(0, |c| c.picked_count),
            registrations: modules::Numbers::carried(carried),
            forgot: false,
            heard_aborts: Vec::new(),
            module_aborts: Vec::new(),
            failed_tickets: Default::default(),
            explicit_aborts: Vec::new(),
            retired_fetches: Vec::new(),
            uploads: Default::default(),
            overrun: Default::default(),
            kept_landing: None,
            kept_settled: Vec::new(),
            kept_handles: Vec::new(),
            deferred_edges: Vec::new(),
            held_edges: Vec::new(),
            requests: Vec::new(),
            sockets: Vec::new(),
            failed_sockets: Vec::new(),
            socket_reader: Default::default(),
            retry_reader: None,
            sent_log: Default::default(),
            refresh_next: Vec::new(),
            deferred_reply: None,
            dirty_members: Vec::new(),
            late_ready: false,
            owned_launch: false,
            projecting_tabs: false,
            projecting: matches!(seed, Seed::Checkpoint(cp, _) if cp.projecting),
            source_fault_ask: None,
            launch: Vec::new(),
            writes: writes::Writes::default(),
            reconciling: Vec::new(),
            refused_unsent: Vec::new(),
            store,
            persist_initial: Default::default(),
            persist_rest: Default::default(),
            pending_forgets: Vec::new(),
            peer_refused: carried.map_or_else(Vec::new, |c| c.peer_refused.clone()),
            persist_oversized: Default::default(),
            keeping: Default::default(),
            churn: Default::default(),
            activities: activities::Activities::default(),
            extensions: module_seam::ModuleState(seams.modules.state()),
            listed,
            // Boot is the app's, or the cold background entry that started it (LLP 1133.023 D7a).
            origins: provenance::Origins::booting_for(crate::time::launch_cold_entry()),
            processes: Default::default(),
            wakes: Default::default(),
            calls: Default::default(),
            presence: seams::PresenceState(seams.presence.state()),
            module_target: crate::time::launch_module_target(),
            page_host: crate::time::launch_page_host(),
            seams,
            delivery,
            viewport,
            viewport_geometry,
            geometry: Default::default(),
            presented: crate::page::Presented::at_boot(),
            time: crate::time::launch_time(),
            live_times: Default::default(),
            text_axes: seams::TextAxesState(seams.text_axes.state()),
            place: launched_place.clone().unwrap_or_default(),
            platform,
            drag_refused: Default::default(),
            drag_html: Default::default(),
            drag_custom: Default::default(),
            window_name: crate::time::launch_window_name(),
            host_direction: crate::time::launch_direction(),
            surface_records: Default::default(),
            canvas_performance: Default::default(),
            surface_refusals: Default::default(),
            links,
            router,
            poisoned: false,
            full: false,
            row_writes: Default::default(),
            notes: Vec::new(),
            lookup_rows: Default::default(),
            derives_evaluated: 0,
            copied_at_checkpoint: 0,
            settled: None,
            settled_history: Default::default(),
            derive_store_dependent: Vec::new(),
            child_derives: vm::ChildDeriveCache::default(),
            generation: sequence.map_or(1, |c| {
                c.generation
                    .checked_add(1)
                    .expect("session generation exhausted")
            }),
            replacement: None,
            replacement_pending: None,
            journal: std::collections::VecDeque::new(),
            console: Default::default(),
            faults,
            device_holds: Vec::new(),
            held_replies: Vec::new(),
            auth,
            share_ack: Default::default(),
            device_links: DeviceLinks::CORE,
            input_source: None,
            own_input: None,
            journal_start: 0,
            journal_echoed: Default::default(),
            flow_warned: Default::default(),
            fragment_warned: Default::default(),
            conformed: Default::default(),
        };
        runner.seams.modules.launch_substitutes(&mut runner)?;
        runner.seams.modules.launch_roster(&mut runner);
        runner.record_replacement(carried);
        runner.restore_carried_share(carried);
        runner.init_slots(carried, launch)?;
        runner.carry_modes(carried.map_or(&[], |c| &c.modes));
        runner.ask_kept_scheme();
        runner.derives = vec![None; runner.plan.derives.len()];
        runner.child_derives = vm::ChildDeriveCache::new(runner.plan.derives.len());
        runner.sync_store_clock();
        runner.adopt_carried_resources(carried, same_logic);
        // @ref LLP 1016.000 D10 — the uploads asked, carried by resource,
        // source and arguments whatever the data module; a launch starts with none.
        runner.carry_uploads_in(carried.map_or(&[][..], |c| &c.uploads));
        // @ref LLP 1048.000 D6 — a document's answers seed their resources.
        // The device's own store is an input its render never had.
        let (seeded, mut again) = match seed {
            Seed::Checkpoint(checkpoint, _) => runner.seed_checkpoint(checkpoint),
            _ => (vec![false; runner.resources.len()], Vec::new()),
        };
        // A carried answer of a stream still open, as a checkpoint's.
        let streamed = |name: &str| carried.is_some_and(|c| c.streams.iter().any(|s| s == name));
        again.extend((0..runner.plan.resources.len()).filter(|&i| {
            runner.resources[i].state.is_some()
                && streamed(runner.plan.str(runner.plan.resources[i].name))
        }));
        // A data module's store readers when it is not ready (a TypeScript module before its host
        // loads it, LLP 1027 D4): the answer kept from the last launch seeds the first frame if its
        // identifying arguments still match and its value still fits; the compiled empty-store
        // placeholder is the fallback (settlement); either way the resource is asked again at
        // `data_ready`.
        let ready = runner.data.ready();
        runner.keeping.on = !ready || carried.is_some_and(|c| c.keeps_answers);
        runner.keeping.private = private;
        runner.seed_at_boot(&seeded, ready);
        runner.carry_waiting_in(carried.filter(|_| same_logic));
        // A seeded answer asked again, an open stream's or, on a device with
        // its own store, a store reader's, shows until it answers: asked now
        // when its source can answer, else at `data_ready`.
        for i in again {
            runner.ask_at_launch(i);
        }
        runner.pending_mut = vec![false; runner.plan.mutations.len()];
        runner.then_due = vec![None; runner.plan.mutations.len()];
        runner.queues = queue::Queues::new(runner.plan.mutations.len());
        runner.owned_sends = vec![None; runner.plan.mutations.len()];
        // A carried boot never takes compiled data: it was baked for the
        // initial state, and the carried state is not that.
        runner.settle(carried.is_none())?;
        let note = match seed {
            Seed::Checkpoint(checkpoint, _) => runner.end_checkpoint_seeding(checkpoint, &seeded),
            _ => String::new(),
        };
        runner.journal_kept_seeds();
        runner.init_late_slots(carried)?;
        runner.settle_late(carried.is_none())?;
        runner.timers = runner.boot_timers();
        runner.gate_step()?;
        runner.launch.clear();
        // No commit's end follows the boot's settlement: what it did here.
        runner.hear_forgotten();
        runner.keep_sent(false);
        let audio = runner.seams.audio;
        audio.transport_stood(&mut runner);
        let mut ids = std::mem::take(&mut runner.ids);
        ids.tabs.carried = carried.map(|c| c.panels.clone()).unwrap_or_default();
        ids.owned = carried.map(|c| c.owned.clone()).unwrap_or_default();
        let lists = runner.prepare_view_ids(&mut ids, carried)?;
        let (tree, ops, surfaces, notes, shown) = {
            let mut u = runner.instance_update(&mut ids);
            u.list_seeds = Some(&lists);
            u.discard = runner.kernel.is_detached();
            let tree = Tree::create(&mut u)?;
            (tree, u.ops, u.surfaces, u.notes, u.shown)
        };
        ids.finish_first_frame();
        // Instances built later start from their initializers.
        ids.owned = Vec::new();
        (runner.notes, runner.shown) = (notes, shown);
        runner.ids = ids;
        runner.tree = Some(tree);
        let mut receipt = runner.apply(ops)?;
        // The instances the first frame made ask for what they own.
        runner.boot_owned(&mut receipt)?;
        runner.samples_stood();
        runner.kept_settled_stood();
        runner.publish_surfaces(surfaces);
        runner.pin_canvas_captures();
        let line = lines::boot(carried.is_some(), runner.kernel.live_count(), receipt.epoch);
        runner.log(line);
        runner.persist_boot();
        for (name, n) in carried
            .map(|c| c.forgot_waiting.as_slice())
            .unwrap_or_default()
        {
            runner.log(lines::forgot_waiting(*n, name));
        }
        if !note.is_empty() {
            runner.log(note);
        }
        runner.journal_build_time();
        // Grants that do not parse grant nothing: said once here, and in
        // each refusal (the store's, the host's).
        if let Some(why) = runner.store.unparsed() {
            let line = format!("{why}; nothing is granted");
            runner.log(line);
        }
        drop(booting);
        runner.roles.install();
        runner.origins.booted();
        Ok(runner)
    }

    /// Append a line to the journal the agent API's `logs` reads, stamped
    /// with the clock. Hosts add their own lines here (an image loaded, a
    /// layout refusal) so one read sees everything in order.
    pub fn log(&mut self, line: impl Into<String>) {
        let line = line.into();
        // While measuring, a development host also writes it to its
        // platform's log (LLP 1143 open question 1).
        if !self.ids.work.sites.is_empty() {
            crate::perf::queue(&self.ids.work.journal, line.clone());
        }
        self.journal_only(line);
    }

    /// Append a line to the journal and nowhere else: an alert, which its
    /// own queue carries to the platform's log.
    pub(crate) fn journal_only(&mut self, line: String) {
        let (journal, start, now) = (&mut self.journal, &mut self.journal_start, self.now_ms);
        lines::push_stamped(journal, start, JOURNAL_RING, now, &line);
    }

    /// Report unsupported auto-height flow once per leaf per boot.
    /// @ref LLP 1043.000 §4 stage 2 — M9 makes the deferred behavior visible.
    pub fn report_flow_skipped(&mut self, keys: &[exact_kernel::NodeKey]) {
        for &key in keys {
            if self.flow_warned.insert(key) {
                if let Some(node) = self.kernel.node_by_key(key) {
                    let why = node.flow_refusal().map_or("", |r| r.message());
                    self.log(format!(
                        "wrap-flow: text #{} has auto height and is not flowed: {why} (LLP 1043.000 §8)",
                        node.id
                    ));
                }
            }
        }
    }

    /// Journal an outcome. `was_poisoned` is the runner's state before the
    /// attempt: only the failure that poisons it is written as such.
    fn log_outcome(
        &mut self,
        what: &str,
        result: &Result<CommitReceipt, RunnerError>,
        was_poisoned: bool,
    ) {
        let mut alert = false;
        let line = match result {
            Ok(r) => lines::committed(
                what,
                r.epoch,
                r.created.len(),
                r.destroyed.len(),
                r.touched.len(),
            ),
            Err(e) if self.poisoned && !was_poisoned => {
                alert = true;
                format!("{what} poisoned the runner: {e:?}")
            }
            Err(e) => {
                alert = e.alerts_developer();
                format!("{what} refused: {e:?}")
            }
        };
        self.log_router_refusals();
        if alert {
            self.alert(line);
        } else {
            self.log(line);
        }
    }

    /// The kernel, for layout and export.
    pub fn kernel(&self) -> &Kernel {
        &self.kernel
    }

    /// The kernel, mutably (a host lays out through it).
    pub fn kernel_mut(&mut self) -> &mut Kernel {
        &mut self.kernel
    }

    /// The data source.
    pub fn data(&mut self) -> &mut D {
        &mut self.data
    }

    /// Inspect data-source identity and readiness without executing app logic.
    pub fn data_ref(&self) -> &D {
        &self.data
    }

    /// The app's grants: the data module's, and the origins its declared
    /// sources carry (LLP 1162.001 D3). What a host endows its executor with.
    pub fn grants(&self) -> String {
        crate::grants::with_declared(self.data.grants(), &self.plan)
    }

    /// Current value of a slot by name.
    pub fn slot(&self, name: &str) -> Option<&Value> {
        self.plan
            .slots
            .iter()
            .position(|s| self.plan.str(s.name) == name && s.owner.is_none())
            .map(|i| &self.slots[i])
    }

    /// Current value of a derive by name.
    pub fn derive(&self, name: &str) -> Option<&Value> {
        self.plan
            .derives
            .iter()
            .position(|d| self.plan.str(d.name) == name)
            .and_then(|i| self.derives[i].as_ref())
    }

    /// The plan's `i`th slot, for walking all slots without quadratic name lookups.
    pub fn slot_at(&self, i: usize) -> Option<&Value> {
        self.slots.get(i)
    }

    /// The plan's `i`th derive, for walking all derives without quadratic name lookups.
    pub fn derive_at(&self, i: usize) -> Option<&Value> {
        self.derives.get(i).and_then(Option::as_ref)
    }

    /// Each resource whose last request failed, by name, with why: what
    /// `failed(x)` reads, for the agent's `state.failed`.
    pub fn failed_resources(&self) -> Vec<(&str, &str)> {
        let failed = self
            .resources
            .iter()
            .take(self.plan.resources.len())
            .map(|row| (&row.failed_args, &row.failed_why))
            .enumerate();
        failed
            .filter(|(_, (args, _))| args.is_some())
            .map(|(i, (_, why))| {
                let name = self.plan.str(self.resource_row(i).name);
                (
                    name,
                    why.as_ref().map_or("it failed", |w| w.message.as_str()),
                )
            })
            .collect()
    }

    /// A resource's answer by name: what its source answered, without the writes laid over it.
    pub fn resource(&self, name: &str) -> Option<&Value> {
        self.resource_rows()
            .position(|r| self.plan.str(r.name) == name)
            .and_then(|i| self.resource_at(i))
    }

    /// The clock, in milliseconds.
    pub fn now_ms(&self) -> f64 {
        self.now_ms
    }

    /// The plan site a view was instantiated from and its instance path (the `for` keys and
    /// active arms crossed) for `layout <node>` (LLP 1035.002 D6); `None` outside the tree.
    pub fn site_of(&self, view: ViewId) -> Option<(NodesId, Vec<InstanceStep>)> {
        self.tree.as_ref().and_then(|t| t.site(view))
    }

    /// The plan site a view was instantiated from, without its instance path.
    pub fn plan_site_of(&self, view: ViewId) -> Option<NodesId> {
        self.ids.site(view)
    }

    /// The site owning `view` and the frames in force there, found along
    /// the kernel's parent chain.
    fn find(&self, view: ViewId) -> Option<(NodesId, Vec<Frame>)> {
        let mut scanned = 0;
        let found = self.tree.as_ref()?.find(
            view,
            |v| self.kernel.node(v).and_then(|n| n.parent),
            &mut scanned,
        );
        self.lookup_rows.set(scanned);
        found
    }

    /// The kernel roots.
    pub fn roots(&self) -> Vec<ViewId> {
        self.tree.as_ref().map(Tree::roots).unwrap_or_default()
    }

    /// Commands produced since the last take.
    /// Surface inputs that changed since the last take — a canvas node's
    /// arguments, evaluated — published only from commits that applied
    /// (LLP 1009 D2). The host hands them to the app's GPU module.
    pub fn take_surface_updates(&mut self) -> Vec<SurfaceUpdate> {
        std::mem::take(&mut self.surfaces)
    }

    /// The commands actions emitted since the last take, and the runner's
    /// own scroll to a fragment once its route's content has arrived.
    pub fn take_commands(&mut self) -> Vec<Command> {
        self.fragment_command();
        std::mem::take(&mut self.commands)
    }

    /// The store's writes since the last take, in order, for the host to
    /// persist (LLP 1018 D1) — only from commits that applied.
    pub fn take_store_writes(&mut self) -> Vec<StoreWrite> {
        let writes = self.store.take_writes();
        self.presence_writes(writes)
    }

    /// Deterministic instance work counters, separate from layout and host costs.
    pub fn last_instance_work(&self) -> crate::instance::InstanceWork {
        self.tree
            .as_ref()
            .map(|tree| tree.last_work)
            .unwrap_or_default()
    }

    /// Evaluate every site on every update instead of only those whose
    /// inputs changed: the reference an incremental update must equal
    /// (the differential test runs both). A runtime switch, not a feature.
    pub fn set_full_evaluation(&mut self, full: bool) {
        self.full = full;
    }

    /// Rebind a list row that leaves the window to the item the window needs next, instead of destroying it and
    /// building one (LLP 1078; off by default). The receipts name every view of a rebound row `renewed`: a host that
    /// turns this on resets what it keeps by view for each of them, as for a new one.
    pub fn set_row_reuse(&mut self, on: bool) {
        self.reuse.scroll = on;
    }

    /// Whether an update failed after the tree began to change (see
    /// [`RunnerError::Poisoned`]).
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }
    /// The auth sessions this runner keeps (LLP 1069.006; [`crate::auth`]).
    pub fn auth_mut(&mut self) -> &mut crate::auth::Sessions {
        &mut self.auth
    }
}
#[cfg(test)]
mod held_tests;
#[cfg(test)]
mod stream_tests;
