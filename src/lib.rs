//! Baby Dragon compositor foundation. A separate nested Wayland display,
//! never a login-session installer, with no automatic client launches.
#![deny(missing_docs)]
mod control;
mod input;
pub mod launch;
pub mod nested;
mod popup;
mod protocol;
pub mod server;
mod toplevels;
mod window_state;
mod workspaces;

#[cfg(test)]
#[path = "tests/protocol.rs"]
mod protocol_test;
