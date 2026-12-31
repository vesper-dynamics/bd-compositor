//! Baby Dragon compositor. Explicit nested or native Wayland display,
//! never a login-session installer, with no automatic client launches.
#![deny(missing_docs)]
mod activation;
mod bridge;
mod control;
pub mod controllers;
mod focus;
mod fractional_scale;
mod fullscreen;
mod idle;
mod idle_visibility;
mod input;
pub mod input_profile;
pub mod launch;
mod layer_focus;
mod media_keys;
#[cfg(feature = "drm")]
pub mod native;
pub mod nested;
mod nested_scale;
pub mod output_topology;
mod pointer_extensions;
mod popup;
mod protocol;
mod scene;
mod scene_layout;
mod screencopy;
mod selection;
pub mod server;
mod session_lock;
mod shell_restart;
pub mod shortcuts;
mod snap;
mod tiling;
mod toplevels;
mod window_state;
mod workspaces;
mod x11_frame;
mod xwayland;

#[cfg(test)]
#[path = "tests/protocol.rs"]
mod protocol_test;
#[cfg(test)]
#[path = "tests/shm.rs"]
mod shm_fixture;

#[cfg(test)]
#[path = "tests/selection.rs"]
mod selection_test;

#[cfg(test)]
#[path = "tests/session_lock.rs"]
mod lock_test;

#[cfg(test)]
#[path = "tests/input_extensions.rs"]
mod input_extensions_test;

#[cfg(test)]
#[path = "tests/fractional_scale.rs"]
mod fractional_scale_test;
#[cfg(test)]
#[path = "tests/idle.rs"]
mod idle_protocol_test;
