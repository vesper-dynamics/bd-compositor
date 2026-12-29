//! Baby Dragon compositor. Explicit nested or native Wayland display,
//! never a login-session installer, with no automatic client launches.
#![deny(missing_docs)]
mod activation;
mod control;
mod focus;
mod input;
pub mod launch;
mod media_keys;
#[cfg(feature = "drm")]
pub mod native;
pub mod nested;
mod pointer_extensions;
mod popup;
mod protocol;
mod scene;
mod screencopy;
mod selection;
pub mod server;
mod session_lock;
pub mod shortcuts;
mod toplevels;
mod window_state;
mod workspaces;
mod xwayland;

#[cfg(test)]
#[path = "tests/protocol.rs"]
mod protocol_test;

#[cfg(test)]
#[path = "tests/selection.rs"]
mod selection_test;

#[cfg(test)]
#[path = "tests/session_lock.rs"]
mod lock_test;

#[cfg(test)]
#[path = "tests/input_extensions.rs"]
mod input_extensions_test;
