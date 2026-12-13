//! Framing: each chunk is a little-endian u32 length, then that many bytes:
//! the chunk's kind byte and its payload. A chunked HTTP body keeps no
//! message boundaries, so a reader needs a length either way; binary
//! frames carry the plan's row bytes as they are, where NDJSON would cost a
//! base64 pass and a third more bytes for the same self-delimiting.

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
        let chunk = Chunk::decode(self.buffer[4], &self.buffer[5..4 + len]);
        self.buffer.drain(..4 + len);
        chunk.map(Some)
    }

    /// Bytes received that are not yet a whole frame.
    pub fn buffered(&self) -> usize {
        self.buffer.len()
    }
}
