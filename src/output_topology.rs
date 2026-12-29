//! Independently usable display inventory and topology planner. This is not
//! a multi-output KMS backend: plans do not enable or reconfigure devices.
mod inventory;
mod layout;
#[cfg(feature = "drm")]
pub(crate) use inventory::valid_id;
pub use inventory::{Connector, ConnectorStatus, Inventory, Resolution};
pub use layout::{HotplugDelta, Layout, OutputPlacement, PlannedOutput, Rotation};
