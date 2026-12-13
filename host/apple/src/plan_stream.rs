//! A plan streamed over a long-lived connection, assembled on the device
//! (`exact-plan-stream`'s [`Connection`]): the host pushes the bytes it
//! receives, hears the connection's events, and takes the newest assembled
//! plan when it is ready to apply one. A plan's requirements manifest, too,
//! so a client can tell a server what the plan it was built with asks.
#![allow(unsafe_code)]

use exact_plan_stream::{Connection, Event, Manifest};
use std::ffi::c_void;

/// Hears one event: its kind, UTF-8 text, and bytes (a plan's), which live
/// only for the call.
pub type EventFn = extern "C" fn(
    ctx: *mut c_void,
    kind: u32,
    text: *const u8,
    text_len: usize,
    bytes: *const u8,
    bytes_len: usize,
);

/// An event's kind, as `exact.h` numbers them.
#[repr(u32)]
enum Kind {
    Manifest = 0,
    Hello = 1,
    Revision = 2,
    Refused = 3,
    Failed = 4,
    Complete = 5,
    Latest = 6,
    Error = 7,
}

/// A new connection's assembler, freed by [`close`].
pub fn open() -> *mut c_void {
    Box::into_raw(Box::new(Connection::new())).cast()
}

/// Free what [`open`] made. A null `stream` does nothing.
///
/// # Safety
/// `stream` is null or [`open`]'s, not yet closed.
pub unsafe fn close(stream: *mut c_void) {
    if !stream.is_null() {
        // SAFETY: the caller hands back `open`'s box once.
        drop(unsafe { Box::from_raw(stream.cast::<Connection>()) });
    }
}

/// Push received bytes; `answer` hears each event but the plans. Returns 1
/// when a plan waits for [`take`], 0 when none does, and 2 when the
/// connection's framing is lost (answered as an error): reconnect.
///
/// # Safety
/// `stream` is [`open`]'s; `bytes` holds `len` readable bytes.
pub unsafe fn push(
    stream: *mut c_void,
    bytes: *const u8,
    len: usize,
    ctx: *mut c_void,
    answer: Option<EventFn>,
) -> u32 {
    let (Some(answer), Some(connection)) =
        (answer, unsafe { stream.cast::<Connection>().as_mut() })
    else {
        return 0;
    };
    if bytes.is_null() && len > 0 {
        return 0;
    }
    // SAFETY: the caller supplies `len` readable bytes.
    let bytes = if len == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(bytes, len) }
    };
    match connection.push(bytes) {
        Ok(events) => {
            for event in events {
                tell(&event, ctx, answer);
            }
            u32::from(connection.has_fresh())
        }
        Err(e) => {
            say(answer, ctx, Kind::Error, &e.to_string(), &[]);
            2
        }
    }
}

/// The newest assembled plan, if chunks arrived since the last take:
/// `answer` hears it as `Latest`, with its revision, label, chunk and
/// placeholder counts and whether it is whole as JSON, and 1 is returned.
/// 0: none waits. 2: it did not assemble (answered as an error).
///
/// # Safety
/// `stream` is [`open`]'s.
pub unsafe fn take(stream: *mut c_void, ctx: *mut c_void, answer: Option<EventFn>) -> u32 {
    let (Some(answer), Some(connection)) =
        (answer, unsafe { stream.cast::<Connection>().as_mut() })
    else {
        return 0;
    };
    match connection.take() {
        Ok(Some(latest)) => {
            let meta = serde_json::json!({
                "revision": latest.revision,
                "label": latest.label,
                "chunks": latest.chunks,
                "pending": latest.pending,
                "done": latest.done,
            });
            say(answer, ctx, Kind::Latest, &meta.to_string(), &latest.plan);
            1
        }
        Ok(None) => 0,
        Err(e) => {
            say(answer, ctx, Kind::Error, &e.to_string(), &[]);
            2
        }
    }
}

/// A plan's requirements manifest as JSON (`Manifest::to_json`), answered as
/// `Manifest`, returning 1; or why the bytes are no plan, as an error,
/// returning 0.
///
/// # Safety
/// `plan` holds `len` readable bytes.
pub unsafe fn manifest(
    plan: *const u8,
    len: usize,
    ctx: *mut c_void,
    answer: Option<EventFn>,
) -> u8 {
    let Some(answer) = answer else { return 0 };
    if plan.is_null() || len > isize::MAX as usize {
        return 0;
    }
    // SAFETY: the caller supplies `len` readable bytes.
    let bytes = unsafe { std::slice::from_raw_parts(plan, len) };
    match exact_plan::Plan::decode(bytes) {
        Ok(plan) => {
            say(
                answer,
                ctx,
                Kind::Manifest,
                &Manifest::of(&plan).to_json(),
                &[],
            );
            1
        }
        Err(e) => {
            say(answer, ctx, Kind::Error, &format!("{e:?}"), &[]);
            0
        }
    }
}

fn tell(event: &Event, ctx: *mut c_void, answer: EventFn) {
    match event {
        Event::Hello(text) => say(answer, ctx, Kind::Hello, text, &[]),
        Event::Refused(text) => say(answer, ctx, Kind::Refused, text, &[]),
        Event::Revision { id, label } => {
            let meta = serde_json::json!({ "id": id, "label": label });
            say(answer, ctx, Kind::Revision, &meta.to_string(), &[]);
        }
        Event::Failed { revision, reason } => {
            let meta = serde_json::json!({ "revision": revision, "reason": reason });
            say(answer, ctx, Kind::Failed, &meta.to_string(), &[]);
        }
        Event::Complete { revision, plan } => {
            let meta = serde_json::json!({ "revision": revision });
            say(answer, ctx, Kind::Complete, &meta.to_string(), plan);
        }
    }
}

fn say(answer: EventFn, ctx: *mut c_void, kind: Kind, text: &str, bytes: &[u8]) {
    answer(
        ctx,
        kind as u32,
        text.as_ptr(),
        text.len(),
        bytes.as_ptr(),
        bytes.len(),
    );
}

/// `exact_plan_stream_*` (`include/exact.h`).
#[macro_export]
macro_rules! plan_stream_exports {
    () => {
        /// A streamed plan's connection (`exact.h`).
        #[no_mangle]
        pub extern "C" fn exact_plan_stream_open() -> *mut ::std::ffi::c_void {
            $crate::plan_stream::open()
        }
        /// # Safety
        /// As [`$crate::plan_stream::close`].
        #[no_mangle]
        pub unsafe extern "C" fn exact_plan_stream_close(stream: *mut ::std::ffi::c_void) {
            // SAFETY: the caller keeps `close`'s contract.
            unsafe { $crate::plan_stream::close(stream) }
        }
        /// # Safety
        /// As [`$crate::plan_stream::push`].
        #[no_mangle]
        pub unsafe extern "C" fn exact_plan_stream_push(
            stream: *mut ::std::ffi::c_void,
            bytes: *const u8,
            len: usize,
            ctx: *mut ::std::ffi::c_void,
            answer: Option<$crate::plan_stream::EventFn>,
        ) -> u32 {
            // SAFETY: the caller keeps `push`'s contract.
            unsafe { $crate::plan_stream::push(stream, bytes, len, ctx, answer) }
        }
        /// # Safety
        /// As [`$crate::plan_stream::take`].
        #[no_mangle]
        pub unsafe extern "C" fn exact_plan_stream_take(
            stream: *mut ::std::ffi::c_void,
            ctx: *mut ::std::ffi::c_void,
            answer: Option<$crate::plan_stream::EventFn>,
        ) -> u32 {
            // SAFETY: the caller keeps `take`'s contract.
            unsafe { $crate::plan_stream::take(stream, ctx, answer) }
        }
        /// # Safety
        /// As [`$crate::plan_stream::manifest`].
        #[no_mangle]
        pub unsafe extern "C" fn exact_plan_manifest(
            plan: *const u8,
            len: usize,
            ctx: *mut ::std::ffi::c_void,
            answer: Option<$crate::plan_stream::EventFn>,
        ) -> u8 {
            // SAFETY: the caller keeps `manifest`'s contract.
            unsafe { $crate::plan_stream::manifest(plan, len, ctx, answer) }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn keep(
        ctx: *mut c_void,
        kind: u32,
        text: *const u8,
        tl: usize,
        bytes: *const u8,
        bl: usize,
    ) {
        // SAFETY: `ctx` is the test's `Vec`; the pointers hold their lengths.
        let kept = unsafe { &mut *ctx.cast::<Vec<(u32, String, Vec<u8>)>>() };
        let text = unsafe { std::slice::from_raw_parts(text, tl) };
        let bytes = if bl == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(bytes, bl) }.to_vec()
        };
        kept.push((kind, String::from_utf8(text.to_vec()).unwrap(), bytes));
    }

    #[test]
    fn pushed_bytes_are_taken_as_the_newest_plan_and_its_whole_plan_told() {
        let plan = contract::compile(
            "component App\n  state on = false\n  view\n    column testId=\"root\"\n      column\n        text \"Hi\"\n",
        )
        .unwrap();
        let chunks = exact_plan_stream::split(&plan, Default::default()).unwrap();
        let mut bytes = exact_plan_stream::envelope(&exact_plan_stream::Frame::Revision {
            id: 3,
            label: "r".into(),
        });
        bytes.extend(exact_plan_stream::encode_stream(&chunks));
        let mut kept: Vec<(u32, String, Vec<u8>)> = Vec::new();
        let ctx = (&raw mut kept).cast();
        let stream = open();
        // SAFETY: `stream` is open; the slices are live.
        unsafe {
            assert_eq!(
                push(stream, bytes.as_ptr(), bytes.len(), ctx, Some(keep)),
                1
            );
            assert_eq!(take(stream, ctx, Some(keep)), 1);
            assert_eq!(take(stream, ctx, Some(keep)), 0);
            close(stream);
        }
        let kinds: Vec<_> = kept.iter().map(|k| k.0).collect();
        assert_eq!(
            kinds,
            [
                Kind::Revision as u32,
                Kind::Complete as u32,
                Kind::Latest as u32
            ]
        );
        assert_eq!(kept[1].2, plan.encode());
        assert_eq!(kept[2].2, plan.encode());
        assert!(kept[2].1.contains("\"done\":true"));
    }
}
