//! Baby Dragon compositor foundation. A separate nested Wayland display,
//! never a login-session installer, with no automatic client launches.
#![deny(missing_docs)]
mod input;
pub mod nested;
mod protocol;
pub mod server;
