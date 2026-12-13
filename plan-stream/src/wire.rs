//! Framing: each chunk is a little-endian u32 length, then that many bytes:
//! the chunk's kind byte and its payload. A chunked HTTP body keeps no
//! message boundaries, so a reader needs a length either way; binary
//! frames carry the plan's row bytes as they are, where NDJSON would cost a
//! base64 pass and a third more bytes for the same self-delimiting.

//!
//! A long-lived connection carries more than one plan: an envelope frame
//! opens each revision, and frames of their own carry the server's hello and
//! a refusal. A reader of one plan's chunks alone never sees them.

use crate::{Chunk, StreamError};

/// The most bytes one frame may announce, as the plan decoder bounds a count.
const MAX_FRAME: usize = exact_plan::bytes::MAX_COUNT;

/// One chunk as a frame.
pub fn frame(chunk: &Chunk) -> Vec<u8> {
    let payload = chunk.encode();
    let mut out = Vec::with_capacity(5 + payload.len());
    out.extend_from_slice(&(payload.len() as u32 + 1).to_le_bytes());
    out.push(chunk.kind() as u8);
    out.extend_from_slice(&payload);
    out
}

/// The frames a connection carries: a plan's chunks, and the envelope
/// around them.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// One of the current revision's chunks.
    Chunk(Chunk),
    /// A new revision begins: the chunks that follow are a new plan's, from
    /// its preamble. `label` says what changed, for logs.
    Revision {
        /// The server's revision number, rising.
        id: u64,
        /// What the revision is, for logs.
        label: String,
    },
    /// The server's first word on a connection, UTF-8 JSON it chooses. It
    /// is sent at once, so a client's HTTP stack hands over the response
    /// before the first plan is ready.
    Hello(String),
    /// The server will not send this client a plan, and why, as UTF-8.
    Refusal(String),
}

/// What kind an envelope frame is; a chunk's kind is its [`crate::ChunkKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// [`Frame::Revision`].
    Revision = 4,
    /// [`Frame::Hello`].
    Hello = 5,
    /// [`Frame::Refusal`].
    Refusal = 6,
}

/// One envelope frame: anything but a chunk, which [`frame`] writes.
pub fn envelope(frame: &Frame) -> Vec<u8> {
    let (kind, payload) = match frame {
        Frame::Chunk(chunk) => return self::frame(chunk),
        Frame::Revision { id, label } => {
            let mut payload = id.to_le_bytes().to_vec();
            payload.extend_from_slice(label.as_bytes());
            (FrameKind::Revision, payload)
        }
        Frame::Hello(text) => (FrameKind::Hello, text.as_bytes().to_vec()),
        Frame::Refusal(text) => (FrameKind::Refusal, text.as_bytes().to_vec()),
    };
    let mut out = Vec::with_capacity(5 + payload.len());
    out.extend_from_slice(&(payload.len() as u32 + 1).to_le_bytes());
    out.push(kind as u8);
    out.extend_from_slice(&payload);
    out
}

/// Chunks as one byte stream.
pub fn encode_stream(chunks: &[Chunk]) -> Vec<u8> {
    chunks.iter().flat_map(frame).collect()
}

/// Reads chunks from bytes split anywhere.
#[derive(Debug, Default)]
pub struct FrameReader {
    buffer: Vec<u8>,
}

impl FrameReader {
    /// Append bytes as they arrive.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// The next whole chunk, if one has arrived.
    pub fn next_chunk(&mut self) -> Result<Option<Chunk>, StreamError> {
        let Some((kind, len)) = self.head()? else {
            return Ok(None);
        };
        let chunk = Chunk::decode(kind, &self.buffer[5..4 + len]);
        self.buffer.drain(..4 + len);
        chunk.map(Some)
    }

    /// The next whole frame of a connection, if one has arrived.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, StreamError> {
        let Some((kind, len)) = self.head()? else {
            return Ok(None);
        };
        let payload = &self.buffer[5..4 + len];
        let text = || {
            String::from_utf8(payload.to_vec()).map_err(|_| StreamError::Malformed("frame text"))
        };
        let frame = match kind {
            4 => match payload.split_first_chunk::<8>() {
                Some((id, label)) => Ok(Frame::Revision {
                    id: u64::from_le_bytes(*id),
                    label: String::from_utf8_lossy(label).into_owned(),
                }),
                None => Err(StreamError::Malformed("revision frame")),
            },
            5 => text().map(Frame::Hello),
            6 => text().map(Frame::Refusal),
            _ => Chunk::decode(kind, payload).map(Frame::Chunk),
        };
        self.buffer.drain(..4 + len);
        frame.map(Some)
    }

    /// The next frame's kind and length, once all of it has arrived.
    fn head(&self) -> Result<Option<(u8, usize)>, StreamError> {
        let Some(head) = self.buffer.get(..4) else {
            return Ok(None);
        };
        let len = u32::from_le_bytes(head.try_into().expect("four bytes")) as usize;
        if len == 0 {
            return Err(StreamError::Malformed("empty frame"));
        }
        if len > MAX_FRAME {
            return Err(StreamError::FrameTooLarge(len));
        }
        if self.buffer.len() < 4 + len {
            return Ok(None);
        }
        Ok(Some((self.buffer[4], len)))
    }

    /// Bytes received that are not yet a whole frame.
    pub fn buffered(&self) -> usize {
        self.buffer.len()
    }
}
