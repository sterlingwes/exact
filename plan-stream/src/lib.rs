//! A compiled plan as a stream: an outline the client can boot at once,
//! then the view tree subtree by subtree, parent first.
//!
//! The server [`split`]s a plan into [`Chunk`]s and frames them
//! ([`encode_stream`]); the client feeds whatever bytes arrive to an
//! [`Assembler`], which yields after each whole chunk a complete plan that
//! [`Plan::decode`] has validated. A subtree that has not arrived is a
//! placeholder: a plain `View` carrying the style rows of the node it stands
//! for and the `testId` [`PENDING_TEST_ID`]. The last plan equals the
//! original, byte for byte.
//!
//! Every table but the view tree's is the preamble's: state, derives,
//! resources, actions, the bytecode functions, regions and their arms, the
//! theme and the rest. They keep their row ids in every assembled plan, so
//! bytecode is never rewritten and the runner's state carry finds the same
//! slots from one plan to the next. The view tree's rows (`nodes`,
//! `bindings`, `handlers`, `looks`, `media`) and the pool entries they alone
//! reference stream; each assembled plan renumbers them densely.

#![forbid(unsafe_code)]

mod assemble;
mod chunk;
mod connection;
mod layout;
mod manifest;
mod refs;
mod split;
mod wire;

pub use assemble::{Assembled, Assembler};
pub use chunk::{Chunk, ChunkKind};
pub use connection::{Connection, Event, Latest};
pub use manifest::{EventUse, FetchUse, Manifest, ModuleUse, ViewUse};
pub use split::{split, Granularity};
pub use wire::{encode_stream, envelope, frame, Frame, FrameKind, FrameReader};

use exact_plan::{Plan, PlanError};

/// The stream format's version, which a client must know to read it.
pub const STREAM_VERSION: u32 = 2;

/// The `testId` every placeholder carries.
pub const PENDING_TEST_ID: &str = "stream-pending";

/// The kernel's `View` node type ordinal: the only node a cut replaces, so a
/// placeholder (a `View`) is always where a `View` may be.
pub const VIEW_NODE_TYPE: u8 = 0;

/// The kernel's `testId` prop ordinal.
pub const TEST_ID_PROP: u16 = 11;

/// Why a plan could not be split, or a stream not assembled.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamError {
    /// The plan's or the stream's bytes are not what they say.
    Malformed(&'static str),
    /// The plan is of a kind the stream does not carry.
    Unsupported(&'static str),
    /// The stream was written for another stream version.
    StreamVersion(u32),
    /// The plan was compiled against another plan format than this build's.
    FormatDigest {
        /// This build's [`exact_plan::FORMAT_DIGEST`].
        expected: u64,
        /// The stream's.
        actual: u64,
    },
    /// A chunk arrived out of order: before the preamble, after the end, or
    /// filling no pending subtree.
    Order(&'static str),
    /// A frame announced more bytes than a frame may hold.
    FrameTooLarge(usize),
    /// An assembled plan failed validation.
    Plan(PlanError),
}

impl From<PlanError> for StreamError {
    fn from(e: PlanError) -> Self {
        match e {
            PlanError::Truncated { .. } => StreamError::Malformed("truncated"),
            e => StreamError::Plan(e),
        }
    }
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StreamError::Malformed(what) => write!(f, "malformed stream: {what}"),
            StreamError::Unsupported(what) => write!(f, "cannot stream {what}"),
            StreamError::StreamVersion(v) => {
                write!(f, "stream version {v}, this build reads {STREAM_VERSION}")
            }
            StreamError::FormatDigest { expected, actual } => write!(
                f,
                "plan format digest {actual:#018x}, this build reads {expected:#018x}"
            ),
            StreamError::Order(what) => write!(f, "chunk out of order: {what}"),
            StreamError::FrameTooLarge(n) => write!(f, "frame of {n} bytes"),
            StreamError::Plan(e) => write!(f, "assembled plan refused: {e:?}"),
        }
    }
}

impl std::error::Error for StreamError {}

/// Decode a whole plan the way its own surface's hosts do.
pub(crate) fn decode(bytes: &[u8], surface: &str) -> Result<Plan, StreamError> {
    Ok(match surface {
        "terminal" => Plan::decode_terminal(bytes)?,
        _ => Plan::decode(bytes)?,
    })
}
