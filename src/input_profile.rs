//! Explicit, session-local input preferences. Never writes host configuration.
use serde::{Deserialize, Serialize};
use smithay::{
    input::keyboard::xkb,
    reexports::rustix::fs::{Mode, OFlags, open},
};
use std::{fs::File, io::Read, path::Path};

/// Versioned keyboard and optional native mouse settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputProfile {
    version: u32,
    keyboard: KeyboardProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mouse: Option<MouseProfile>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyboardProfile {
    layouts: Vec<String>,
    #[serde(default)]
    variants: Vec<String>,
    #[serde(default)]
    options: Vec<String>,
    repeat_rate: i32,
    repeat_delay_ms: i32,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Acceleration {
    Flat,
    Adaptive,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MouseProfile {
    pub(crate) acceleration: Acceleration,
    pub(crate) speed: f64,
}
impl Default for InputProfile {
    fn default() -> Self {
        Self {
            version: 1,
            keyboard: KeyboardProfile {
                layouts: vec!["us".into()],
                variants: vec![],
                options: vec![],
                repeat_rate: 25,
                repeat_delay_ms: 200,
            },
            mouse: None,
        }
    }
}
fn token(value: &str, option: bool) -> bool {
    value.len() <= 64
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-') || (option && byte == b':')
        })
}
impl InputProfile {
    /// Read only an explicitly selected, bounded regular file (not a symlink).
    pub fn read(path: &Path) -> Result<Self, String> {
        let file = File::from(
            open(
                path,
                OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| e.to_string())?,
        );
        let metadata = file.metadata().map_err(|e| e.to_string())?;
        if !metadata.is_file() {
            return Err("input profile must be a regular file".into());
        }
        let mut bytes = Vec::new();
        file.take(8193)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > 8192 {
            return Err("input profile exceeds 8 KiB".into());
        }
        let profile: Self = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        profile.keymap()?;
        Ok(profile)
    }

    /// Print the versioned, explicit defaults as JSON.
    pub fn canonical_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    fn keymap(&self) -> Result<String, String> {
        let keyboard = &self.keyboard;
        if self.version != 1
            || !(1..=4).contains(&keyboard.layouts.len())
            || keyboard
                .layouts
                .iter()
                .any(|v| v.is_empty() || !token(v, false))
            || (!keyboard.variants.is_empty() && keyboard.variants.len() != keyboard.layouts.len())
            || keyboard.variants.iter().any(|v| !token(v, false))
            || keyboard.options.len() > 16
            || keyboard
                .options
                .iter()
                .any(|v| v.is_empty() || !token(v, true))
            || !(0..=100).contains(&keyboard.repeat_rate)
            || !(100..=2000).contains(&keyboard.repeat_delay_ms)
            || self.mouse.is_some_and(|m| !(-1.0..=1.0).contains(&m.speed))
        {
            return Err(
                "invalid input profile version, XKB names, repeat settings or mouse speed".into(),
            );
        }
        // Explicit evdev/pc105 and no environment name fallbacks. The server
        // distributes the same compiled keymap to all clients.
        let context = xkb::Context::new(xkb::CONTEXT_NO_ENVIRONMENT_NAMES);
        let keymap = xkb::Keymap::new_from_names(
            &context,
            "evdev",
            "pc105",
            &keyboard.layouts.join(","),
            &keyboard.variants.join(","),
            Some(keyboard.options.join(",")),
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .ok_or("XKB could not compile the requested keyboard profile")?;
        if keymap.num_layouts() as usize != keyboard.layouts.len() {
            return Err("compiled XKB layout count differs from the requested count".into());
        }
        Ok(keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1))
    }

    pub(crate) fn apply_keyboard(
        &self,
        server: &mut crate::server::Server,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let keyboard = server
            .seat
            .get_keyboard()
            .ok_or("missing compositor keyboard")?;
        keyboard.set_keymap_from_string(server, self.keymap()?)?;
        keyboard.change_repeat_info(self.keyboard.repeat_rate, self.keyboard.repeat_delay_ms);
        Ok(())
    }

    pub(crate) fn validate_nested(&self) -> Result<(), String> {
        if self.mouse.is_some() {
            return Err("mouse acceleration is native libinput-only; nested pointer acceleration is controlled by the outer compositor".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn xkb_compiles_real_layouts_and_rejects_invalid_input() {
        let mut profile = InputProfile::default();
        profile.keyboard.layouts = vec!["us".into(), "de".into()];
        profile.keyboard.variants = vec!["dvorak".into(), "".into()];
        profile.keyboard.options = vec!["grp:alt_shift_toggle".into()];
        let keymap = profile.keymap().unwrap();
        let context = xkb::Context::new(xkb::CONTEXT_NO_ENVIRONMENT_NAMES);
        let map =
            xkb::Keymap::new_from_string(&context, keymap, xkb::KEYMAP_FORMAT_TEXT_V1, 0).unwrap();
        assert_eq!(map.num_layouts(), 2);
        assert!(map.layout_get_name(0).contains("Dvorak"));
        assert!(map.layout_get_name(1).contains("German"));
        profile.keyboard.layouts[1] = "../../etc/passwd".into();
        assert!(profile.keymap().is_err());
        profile.keyboard.layouts[1] = "not_a_real_layout".into();
        assert!(profile.keymap().is_err());
        profile.keyboard.layouts[1] = "de".into();
        profile.keyboard.repeat_rate = -1;
        assert!(profile.keymap().is_err());
    }
    #[test]
    fn mouse_native_only_and_bounded() {
        let mut profile = InputProfile {
            mouse: Some(MouseProfile {
                acceleration: Acceleration::Flat,
                speed: 0.5,
            }),
            ..Default::default()
        };
        assert!(profile.keymap().is_ok());
        assert!(profile.validate_nested().is_err());
        profile.mouse.as_mut().unwrap().speed = 1.1;
        assert!(profile.keymap().is_err());
    }
}
