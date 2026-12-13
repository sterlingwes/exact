//! What rows reference in the pools, and which pool entries a stream has
//! already carried.

use crate::layout::{read_u32, Codec, Table};
use exact_plan::bytes::Reader;
use exact_plan::{Opcode, Operand};
use std::collections::BTreeSet;

/// The pool entries a set of rows needs: string ids, and code and data
/// ranges as (offset, length).
#[derive(Debug, Default)]
pub(crate) struct Needs {
    pub strings: BTreeSet<u32>,
    pub code: Vec<(u32, u32)>,
    pub data: Vec<(u32, u32)>,
}

impl Needs {
    /// Add one row's references: its string fields, its code ranges and the
    /// strings their instructions name, and its data ranges.
    pub(crate) fn row(&mut self, table: &Table, row: &[u8], code: &[u8]) {
        for field in table.fields {
            let at = field.offset;
            match field.codec {
                Codec::Str => {
                    self.strings.insert(read_u32(row, at));
                }
                Codec::Code => {
                    let (offset, len) = (read_u32(row, at), read_u32(row, at + 4));
                    self.code.push((offset, len));
                    let start = offset as usize;
                    each_operand(&code[start..start + len as usize], &mut |_, operand, v| {
                        if operand == Operand::Str {
                            self.strings.insert(v);
                        }
                    });
                }
                Codec::Bytes => self.data.push((read_u32(row, at), read_u32(row, at + 4))),
                _ => {}
            }
        }
    }
}

/// Call `f` with each instruction's 32-bit operands in validated bytecode.
pub(crate) fn each_operand(bytes: &[u8], f: &mut dyn FnMut(Opcode, Operand, u32)) {
    let mut r = Reader::new(bytes);
    while let Ok(byte) = r.u8() {
        let Some(op) = Opcode::from_wire(byte) else {
            return;
        };
        for &operand in op.operands() {
            let read = match operand {
                Operand::U8 | Operand::Enum(_) => r.u8().map(|_| ()),
                Operand::U16 => r.u16().map(|_| ()),
                Operand::F64 => r.f64().map(|_| ()),
                Operand::U32 | Operand::Str | Operand::Idx(_) => r.u32().map(|v| f(op, operand, v)),
            };
            if read.is_err() {
                return;
            }
        }
    }
}

/// The entries a stream has carried so far, and the pieces it still owes.
#[derive(Debug)]
pub(crate) struct Sent {
    strings: Vec<bool>,
    code: Vec<bool>,
    data: Vec<bool>,
}

/// Pool entries carried by one chunk.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Pieces {
    pub strings: Vec<(u32, String)>,
    pub code: Vec<(u32, Vec<u8>)>,
    pub data: Vec<(u32, Vec<u8>)>,
}

impl Sent {
    pub(crate) fn new(strings: usize, code: usize, data: usize) -> Sent {
        Sent {
            strings: vec![false; strings],
            code: vec![false; code],
            data: vec![false; data],
        }
    }

    /// The needed entries not yet carried, marked carried.
    pub(crate) fn take(
        &mut self,
        needs: &Needs,
        strings: &[String],
        code: &[u8],
        data: &[u8],
    ) -> Pieces {
        let mut pieces = Pieces::default();
        for &id in &needs.strings {
            if !std::mem::replace(&mut self.strings[id as usize], true) {
                pieces.strings.push((id, strings[id as usize].clone()));
            }
        }
        pieces.code = take_runs(&mut self.code, &needs.code, code);
        pieces.data = take_runs(&mut self.data, &needs.data, data);
        pieces
    }

    /// Everything not yet carried.
    pub(crate) fn rest(&mut self, strings: &[String], code: &[u8], data: &[u8]) -> Pieces {
        let needs = Needs {
            strings: (0..strings.len() as u32).collect(),
            code: vec![(0, code.len() as u32)],
            data: vec![(0, data.len() as u32)],
        };
        self.take(&needs, strings, code, data)
    }
}

/// The bytes of `ranges` not yet marked in `sent`, as contiguous runs.
fn take_runs(sent: &mut [bool], ranges: &[(u32, u32)], pool: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut wanted: Vec<(usize, usize)> = ranges
        .iter()
        .map(|&(o, l)| (o as usize, o as usize + l as usize))
        .collect();
    wanted.sort_unstable();
    let mut runs: Vec<(u32, Vec<u8>)> = Vec::new();
    for (start, end) in wanted {
        for i in start..end {
            if std::mem::replace(&mut sent[i], true) {
                continue;
            }
            match runs.last_mut() {
                Some((at, bytes)) if *at as usize + bytes.len() == i => bytes.push(pool[i]),
                _ => runs.push((i as u32, vec![pool[i]])),
            }
        }
    }
    runs
}
