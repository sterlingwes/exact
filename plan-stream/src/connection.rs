//! A client's side of a long-lived connection: revision after revision, each
//! a plan's chunks behind a [`Frame::Revision`].
//!
//! Bytes go in as they arrive ([`Connection::push`]); the plan to show comes
//! out only when the host is ready to apply one ([`Connection::take`]), so a
//! host that falls behind assembles and applies the newest plan once instead
//! of every plan in between. A revision's last plan is told at once
//! ([`Event::Complete`]), so a host can keep it whatever it applies.

use crate::{Assembler, Frame, FrameReader, StreamError};

/// Reads a connection's frames and assembles its revisions.
#[derive(Debug, Default)]
pub struct Connection {
    frames: FrameReader,
    revision: Option<(u64, String)>,
    /// The current revision's assembler; `None` before its preamble, or once
    /// one of its chunks was refused (the rest of it is skipped).
    assembler: Option<Assembler>,
    /// The current revision's whole plan, once its end arrived.
    complete: Option<Vec<u8>>,
    /// Whether chunks arrived since the last [`take`](Connection::take).
    fresh: bool,
    /// Whether the current revision failed, so its other chunks are skipped unsaid.
    skipping: bool,
}

/// What a push told: everything but the plans, which [`Connection::take`]
/// assembles.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The server's hello.
    Hello(String),
    /// A revision began.
    Revision {
        /// Its number.
        id: u64,
        /// What it is.
        label: String,
    },
    /// The server refused this client.
    Refused(String),
    /// A revision's chunk could not be read or assembled; the rest of the
    /// revision is skipped and the next is awaited.
    Failed {
        /// The revision, if one was announced.
        revision: Option<u64>,
        /// Why.
        reason: String,
    },
    /// A revision is whole: its plan, the original's bytes.
    Complete {
        /// Its number.
        revision: Option<u64>,
        /// The plan's bytes.
        plan: Vec<u8>,
    },
}

/// The newest plan to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Latest {
    /// Its revision, if one was announced.
    pub revision: Option<u64>,
    /// The revision's label.
    pub label: String,
    /// The plan's bytes.
    pub plan: Vec<u8>,
    /// The chunks it was assembled from.
    pub chunks: u32,
    /// The placeholders it shows.
    pub pending: usize,
    /// Whether it is the revision's whole plan.
    pub done: bool,
}

impl Connection {
    /// A connection waiting for its first byte.
    pub fn new() -> Connection {
        Connection::default()
    }

    /// Take bytes as they arrive. An error is the connection's end: its
    /// framing is lost, so the host reconnects. A revision's own bad chunk
    /// is an [`Event::Failed`] instead.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Event>, StreamError> {
        self.frames.push(bytes);
        let mut events = Vec::new();
        loop {
            let frame = match self.frames.next_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                // A whole frame the reader understood the length of but not
                // the body: the next frame is still found.
                Err(
                    e @ (StreamError::FrameTooLarge(_) | StreamError::Malformed("empty frame")),
                ) => return Err(e),
                Err(e) => {
                    self.fail(e, &mut events);
                    continue;
                }
            };
            match frame {
                Frame::Hello(text) => events.push(Event::Hello(text)),
                Frame::Refusal(text) => events.push(Event::Refused(text)),
                Frame::Revision { id, label } => {
                    self.revision = Some((id, label.clone()));
                    self.assembler = None;
                    self.complete = None;
                    self.fresh = false;
                    self.skipping = false;
                    events.push(Event::Revision { id, label });
                }
                Frame::Chunk(chunk) => self.chunk(chunk, &mut events),
            }
        }
        Ok(events)
    }

    /// The newest plan, when chunks arrived since the last take: assembled
    /// now, once, however many arrived.
    pub fn take(&mut self) -> Result<Option<Latest>, StreamError> {
        if !std::mem::take(&mut self.fresh) {
            return Ok(None);
        }
        let Some(assembler) = &self.assembler else {
            return Ok(None);
        };
        let assembled = match &self.complete {
            Some(plan) => Latest {
                revision: self.revision_id(),
                label: self.label(),
                plan: plan.clone(),
                chunks: assembler.chunks(),
                pending: 0,
                done: true,
            },
            None => {
                let a = assembler.assemble()?;
                Latest {
                    revision: self.revision_id(),
                    label: self.label(),
                    plan: a.plan.encode(),
                    chunks: a.chunks,
                    pending: a.pending,
                    done: a.done,
                }
            }
        };
        Ok(Some(assembled))
    }

    /// Whether a [`take`](Connection::take) would assemble a plan.
    pub fn has_fresh(&self) -> bool {
        self.fresh && self.assembler.is_some()
    }

    fn chunk(&mut self, chunk: crate::Chunk, events: &mut Vec<Event>) {
        if matches!(chunk, crate::Chunk::Preamble(_)) {
            // A stream of one plan has no envelope: its preamble starts it.
            self.assembler = Some(Assembler::new());
            self.complete = None;
            self.skipping = false;
        }
        let Some(assembler) = self.assembler.as_mut() else {
            if !self.skipping {
                self.fail(StreamError::Order("before the preamble"), events);
            }
            return;
        };
        if let Err(e) = assembler.apply(chunk) {
            self.fail(e, events);
            return;
        }
        self.fresh = true;
        if assembler.is_done() {
            match assembler.assemble() {
                Ok(a) => {
                    let plan = a.plan.encode();
                    self.complete = Some(plan.clone());
                    events.push(Event::Complete {
                        revision: self.revision_id(),
                        plan,
                    });
                }
                Err(e) => self.fail(e, events),
            }
        }
    }

    fn fail(&mut self, e: StreamError, events: &mut Vec<Event>) {
        self.skipping = true;
        self.assembler = None;
        self.complete = None;
        self.fresh = false;
        events.push(Event::Failed {
            revision: self.revision_id(),
            reason: e.to_string(),
        });
    }

    fn revision_id(&self) -> Option<u64> {
        self.revision.as_ref().map(|r| r.0)
    }

    fn label(&self) -> String {
        self.revision
            .as_ref()
            .map_or_else(String::new, |r| r.1.clone())
    }
}
