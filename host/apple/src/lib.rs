//! The Apple host.
//!
//! @ref LLP 1008 (Apple host v1)
//! @ref LLP 1001 §5–6 (layout is a host call; text measurement is injected)
//! @ref LLP 1002 D2, §4 (every host but the web runs `exact-motion`)
//!
//! The runner and kernel run natively. After each commit the host lays out
//! the kernel tree, seeks motion to the app's clock and emits changed
//! presentation facts. An opted-in iOS presenter omits layout-only wrappers
//! strictly inside quiet virtualized list rows. Their children attach to
//! the nearest presented ancestor at composed frames (LLP 1171 D4).
//! macOS mirrors these boxes; inline runs and SVG elements belong to their
//! paragraph or scene on both hosts.
//!
//! Style rows cross as a typed dictionary keyed by the row's name, so a
//! row added to `schema.json` reaches the presenter with no change here.
//! The UIKit and AppKit presenters know nothing about the app.
//!
//! - [`style`] — style rows → the typed dictionary.
//! - [`batch`] — the JSON the presenter applies.
//! - [`measure`] — the text-measurement callback as a kernel [`TextMeasurer`].
//! - [`host`] — the runner wrapped for a presenter: receipts → batches, layout,
//!   motion, events, timers.
//! - [`store`] — the app's kept secrets (LLP 1018): `ibex2::host::Secrets`
//!   read into a snapshot before boot, written after each commit (kept
//!   answers by their own thread, `store::flush_kept`).
//! - [`delivery`] — optional delivery callbacks supplied by a higher adapter;
//!   the host itself links no update store (LLP 1030 D4).
//! - [`pan_velocity`] — the pan contact's release velocity (AppKit, the iOS agent).
//! - [`abi`] — the C exports: the web's buffer discipline over `extern "C"`.
//!
//! [`TextMeasurer`]: exact_kernel::TextMeasurer

#![deny(unsafe_code)]
#![deny(missing_docs)]
// A record kind two arms of one match both take fails the build, not an arm that never runs
#![deny(unreachable_patterns)]

pub mod abi;
pub mod app_module;
pub mod baked;
pub mod batch;
mod button;
pub mod calc;
mod canvas_exports;
pub mod canvas_text;
pub mod collapse;
pub mod content_region;
pub mod control_text;
pub mod corner;
pub mod decorations;
#[cfg(target_vendor = "apple")]
mod defaults;
pub mod delivery;
mod doc_watch;
pub mod documents;
pub mod executor;
/// The frame-health reducer, shared with the Android host (LLP 1079.000 §5.1).
pub use exact_runner::{frame_health, frame_health_exports};
pub mod geometry;
pub mod gradient;
pub mod host;
mod icon_path;
pub mod launch_preloads;
pub mod link;
mod looks;
pub mod markup;
pub mod material;
pub mod measure;
pub mod pan_velocity;
pub mod panic_note;
pub mod picker;
mod plan_bytes;
pub mod presence_secrets;
pub mod press;
pub mod raster;
mod raster_exports;
pub mod spring_track;
pub mod store;
pub mod style;
pub mod svg_image;
pub mod textflow;
pub mod watch_sync;
pub mod plan_stream;
pub mod woff2;

pub use host::{Host, HostError};

pub mod time;

#[cfg(test)]
mod install_id_tests;

#[cfg(test)]
thread_local! {
    static TEST_BUNDLE_INSTALL_ID: std::cell::RefCell<Option<Option<String>>> =
        const { std::cell::RefCell::new(None) };
}

/// The installed app identity read from the signed Apple bundle (LLP 1211.001 D1):
/// `CFBundleIdentifier` on app bundles and `ExactAppIdentifier` on extensions and
/// watch targets. Returns `None` outside an Apple app/extension bundle so bare
/// executables and test runners fall back to the baked `app.id`.
pub fn bundle_install_id() -> Option<String> {
    #[cfg(test)]
    if let Some(overridden) = TEST_BUNDLE_INSTALL_ID.with(|cell| cell.borrow().clone()) {
        return overridden;
    }
    #[cfg(target_vendor = "apple")]
    {
        defaults::bundle_install_id()
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        None
    }
}

/// The host storage, preference, and Keychain identity for a session whose
/// baked product identity is `app_id`: empty stays empty, otherwise the signed
/// bundle's [`bundle_install_id`] overrides `app_id`.
pub(crate) fn install_id(app_id: &str) -> String {
    if app_id.is_empty() {
        return String::new();
    }
    bundle_install_id().unwrap_or_else(|| app_id.to_owned())
}

#[cfg(test)]
pub(crate) fn with_bundle_install_id<R>(id: Option<&str>, f: impl FnOnce() -> R) -> R {
    struct Reset(Option<Option<String>>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_BUNDLE_INSTALL_ID.with(|cell| *cell.borrow_mut() = self.0.take());
        }
    }
    let previous = TEST_BUNDLE_INSTALL_ID.with(|cell| cell.replace(Some(id.map(str::to_owned))));
    let _reset = Reset(previous);
    f()
}

/// A test's directory, removed when dropped, so a test that fails or panics
/// leaves nothing in the system temp directory.
#[cfg(test)]
pub(crate) struct TempDir(pub(crate) std::path::PathBuf);

#[cfg(test)]
impl std::ops::Deref for TempDir {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(test)]
impl AsRef<std::path::Path> for TempDir {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
