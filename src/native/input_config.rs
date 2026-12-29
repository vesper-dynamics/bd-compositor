//! Per-session libinput context preferences, applied to every newly added
//! supported device, including devices re-created after seat resume.
use crate::input_profile::{Acceleration, MouseProfile};
use smithay::reexports::input::{AccelProfile, Device};

pub(super) fn apply_mouse(device: &mut Device, config: MouseProfile) {
    if !device.config_accel_is_available() {
        return;
    }
    let profile = match config.acceleration {
        Acceleration::Flat => AccelProfile::Flat,
        Acceleration::Adaptive => AccelProfile::Adaptive,
    };
    if !device.config_accel_profiles().contains(&profile) {
        eprintln!(
            "Requested mouse acceleration profile is unsupported by one session device; leaving its settings unchanged"
        );
        return;
    }
    let previous = device.config_accel_profile();
    if device.config_accel_set_profile(profile).is_err() {
        eprintln!("Unable to set acceleration profile on one session device");
        return;
    }
    if device.config_accel_set_speed(config.speed).is_err() {
        if let Some(previous) = previous
            && device.config_accel_set_profile(previous).is_err()
        {
            eprintln!("Unable to restore previous acceleration profile on one session device");
        }
        eprintln!("Unable to set acceleration speed on one session device");
    }
}
