//! Compositor-owned, versioned shortcut bindings. Configuration contains only
//! named actions and exact Super, Alt or Ctrl+Alt chords; no executable commands or host
//! global bindings are read or modified.
use serde::{Deserialize, Serialize};
use smithay::{
    input::keyboard::{ModifiersState, keysyms},
    reexports::rustix::fs::{Mode, OFlags, open},
};
use std::{fs::File, io::Read, path::Path};

const MAX_CONFIG_BYTES: u64 = 8 * 1024;
const ACTIONS: [&str; 9] = [
    "close",
    "launcher",
    "terminal",
    "fullscreen",
    "cycle",
    "snap_left",
    "snap_right",
    "maximize",
    "minimize",
];
const KEYS: [&str; 33] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S",
    "T", "U", "V", "W", "X", "Y", "Z", "Space", "Enter", "Tab", "Left", "Right", "Up", "Down",
];
const RESERVED: [&str; 8] = [
    "Alt+F4",
    "Super+1..4",
    "Super+Shift+1..4",
    "Super+Shift+W",
    "Super+Shift+T",
    "Media keys",
    "Ctrl+Alt+Esc",
    "Ctrl+Alt+F1..F12",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Close,
    Launcher,
    Terminal,
    Fullscreen,
    Cycle,
    SnapLeft,
    SnapRight,
    Maximize,
    Minimize,
}
const ACTION_VALUES: [Action; 9] = [
    Action::Close,
    Action::Launcher,
    Action::Terminal,
    Action::Fullscreen,
    Action::Cycle,
    Action::SnapLeft,
    Action::SnapRight,
    Action::Maximize,
    Action::Minimize,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Modifier {
    Super,
    Alt,
    CtrlAlt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Chord {
    modifier: Modifier,
    key: u32,
}
impl Chord {
    fn parse(value: &str) -> Result<Self, String> {
        let (modifier, key) = value
            .rsplit_once('+')
            .ok_or("Expected Super+Key, Alt+Key or Ctrl+Alt+Key")?;
        let modifier = match modifier {
            "Super" => Modifier::Super,
            "Alt" => Modifier::Alt,
            "Ctrl+Alt" => Modifier::CtrlAlt,
            _ => return Err("Only Super, Alt and Ctrl+Alt are configurable modifiers".into()),
        };
        let key = match key.as_bytes() {
            [letter @ b'A'..=b'Z'] => u32::from(letter.to_ascii_lowercase()),
            _ => match key {
                "Space" => keysyms::KEY_space,
                "Enter" => keysyms::KEY_Return,
                "Tab" => keysyms::KEY_Tab,
                "Left" => keysyms::KEY_Left,
                "Right" => keysyms::KEY_Right,
                "Up" => keysyms::KEY_Up,
                "Down" => keysyms::KEY_Down,
                _ => {
                    return Err(
                        "Allowed keys are A–Z, Space, Enter, Tab, Left, Right, Up, Down".into(),
                    );
                }
            },
        };
        Ok(Self { modifier, key })
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Bindings {
    close: String,
    launcher: String,
    terminal: String,
    fullscreen: String,
    cycle: String,
    snap_left: String,
    snap_right: String,
    maximize: String,
    minimize: String,
}
impl Bindings {
    fn values(&self) -> [&str; 9] {
        [
            &self.close,
            &self.launcher,
            &self.terminal,
            &self.fullscreen,
            &self.cycle,
            &self.snap_left,
            &self.snap_right,
            &self.maximize,
            &self.minimize,
        ]
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Config {
    version: u8,
    bindings: Bindings,
}

/// Validated, complete compositor shortcut configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcuts {
    wire: Config,
    chords: [Chord; 9],
}
impl Default for Shortcuts {
    fn default() -> Self {
        let wire = Config {
            version: 1,
            bindings: Bindings {
                close: "Super+Q".into(),
                launcher: "Super+Space".into(),
                terminal: "Ctrl+Alt+T".into(),
                fullscreen: "Super+F".into(),
                cycle: "Alt+Tab".into(),
                snap_left: "Super+Left".into(),
                snap_right: "Super+Right".into(),
                maximize: "Super+Up".into(),
                minimize: "Super+Down".into(),
            },
        };
        Self::validate(wire).expect("built-in shortcuts are valid")
    }
}
impl Shortcuts {
    fn validate(wire: Config) -> Result<Self, String> {
        if wire.version != 1 {
            return Err("Unsupported shortcut configuration version (expected 1)".into());
        }
        let mut chords = Vec::with_capacity(ACTIONS.len());
        for (i, value) in wire.bindings.values().into_iter().enumerate() {
            let chord = Chord::parse(value).map_err(|e| format!("{}: {e}", ACTIONS[i]))?;
            if let Some(previous) = chords.iter().position(|c| *c == chord) {
                return Err(format!(
                    "Duplicate shortcut {value} for {} and {}",
                    ACTIONS[previous], ACTIONS[i]
                ));
            }
            chords.push(chord);
        }
        let chords = chords.try_into().map_err(|_| "Incomplete shortcut map")?;
        Ok(Self { wire, chords })
    }

    /// Parse the full version-1 map. Unknown/missing/duplicate fields and
    /// duplicate bindings are errors; the grammar makes reserved keys invalid.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() as u64 > MAX_CONFIG_BYTES {
            return Err("Shortcut configuration exceeds 8 KiB".into());
        }
        let wire =
            serde_json::from_slice(bytes).map_err(|e| format!("Invalid shortcuts JSON: {e}"))?;
        Self::validate(wire)
    }

    /// Read only an explicitly chosen regular file, without following a final
    /// symbolic link or blocking on a FIFO. Bound both metadata and actual read.
    pub fn read(path: &Path) -> Result<Self, String> {
        let fd = open(
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| format!("Cannot open shortcuts file: {e}"))?;
        let file = File::from(fd);
        let metadata = file.metadata().map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.len() > MAX_CONFIG_BYTES {
            return Err("Shortcuts must be a regular file of at most 8 KiB".into());
        }
        let mut bytes = Vec::new();
        file.take(MAX_CONFIG_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        Self::parse(&bytes)
    }

    /// Serialize only the validated, complete canonical configuration.
    pub fn canonical_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(&self.wire)
    }

    /// Stable capability description for a settings editor, no display needed.
    pub fn describe() -> serde_json::Result<String> {
        serde_json::to_string_pretty(&serde_json::json!({
            "version": 1,
            "defaults": Self::default().wire,
            "actions": ACTIONS,
            "modifiers": ["Super", "Alt", "Ctrl+Alt"],
            "keys": &KEYS[..],
            "reserved": RESERVED,
            "activation": "restart",
        }))
    }

    /// Match exactly one configured chord; Shift, AltGr, level-5 and any
    /// other added modifier suppress configurable shortcuts. Caps/Num Lock are not
    /// extra chord modifiers. Reserved shortcuts are handled separately.
    pub(crate) fn match_key(&self, modifiers: &ModifiersState, symbol: u32) -> Option<Action> {
        if modifiers.shift || modifiers.iso_level3_shift || modifiers.iso_level5_shift {
            return None;
        }
        let modifier = match (modifiers.logo, modifiers.ctrl, modifiers.alt) {
            (true, false, false) => Modifier::Super,
            (false, false, true) => Modifier::Alt,
            (false, true, true) => Modifier::CtrlAlt,
            _ => return None,
        };
        // XKB may supply the uppercase key with Caps Lock (Shift remains false).
        let key = if (u32::from(b'A')..=u32::from(b'Z')).contains(&symbol) {
            symbol + u32::from(b'a' - b'A')
        } else {
            symbol
        };
        let chord = Chord { modifier, key };
        self.chords
            .iter()
            .position(|c| *c == chord)
            .map(|i| ACTION_VALUES[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn defaults_value() -> serde_json::Value {
        serde_json::from_str(&Shortcuts::default().canonical_json().unwrap()).unwrap()
    }
    fn parse_value(value: &serde_json::Value) -> Result<Shortcuts, String> {
        Shortcuts::parse(&serde_json::to_vec(value).unwrap())
    }
    #[test]
    fn schema_defaults_and_editor_contract() {
        let defaults = Shortcuts::default();
        assert_eq!(
            Shortcuts::parse(defaults.canonical_json().unwrap().as_bytes()).unwrap(),
            defaults
        );
        let describe: serde_json::Value =
            serde_json::from_str(&Shortcuts::describe().unwrap()).unwrap();
        assert_eq!(describe["version"], 1);
        assert_eq!(describe["defaults"], defaults_value());
        assert_eq!(describe["actions"], serde_json::json!(ACTIONS));
        assert_eq!(describe["keys"].as_array().unwrap().len(), 33);
        assert_eq!(describe["activation"], "restart");
    }
    #[test]
    fn invalid_and_reserved_chords_are_rejected() {
        for invalid in [
            "Q",
            "Ctrl+Alt+Esc",
            "Ctrl+Alt+F1",
            "Alt+F4",
            "Super+1",
            "Super+Shift+1",
            "Super+XF86AudioPlay",
            "Super+F1",
            "Super+Escape",
            "Alt+q",
            "Alt+Super+Q",
            "Super+Ctrl+Q",
            "Ctrl+Q",
            "Alt+Ctrl+Q",
            "Ctrl+Alt+1",
            "Super+ Q",
            "Super+Q;command",
            "Super+",
            "Alt+Tab ",
        ] {
            let mut value = defaults_value();
            value["bindings"]["close"] = serde_json::json!(invalid);
            assert!(parse_value(&value).is_err(), "{invalid}");
        }
        let mut value = defaults_value();
        value["bindings"]["close"] = serde_json::json!("Alt+Tab");
        assert!(
            parse_value(&value)
                .unwrap_err()
                .contains("Duplicate shortcut")
        );
        let mut value = defaults_value();
        value["bindings"].as_object_mut().unwrap().remove("close");
        assert!(parse_value(&value).is_err());
        value = defaults_value();
        value["bindings"]["command"] = serde_json::json!("evil");
        assert!(parse_value(&value).is_err());
        value = defaults_value();
        value["version"] = serde_json::json!(2);
        assert!(parse_value(&value).is_err());
        let doubled = Shortcuts::default()
            .canonical_json()
            .unwrap()
            .replace("\"close\":", "\"close\": \"Super+Z\", \"close\":");
        assert!(Shortcuts::parse(doubled.as_bytes()).is_err());
    }
    #[test]
    fn exact_matching_and_reassignment() {
        let super_only = ModifiersState {
            logo: true,
            ..Default::default()
        };
        let alt_only = ModifiersState {
            alt: true,
            ..Default::default()
        };
        let defaults = Shortcuts::default();
        assert_eq!(
            defaults.match_key(&super_only, keysyms::KEY_q),
            Some(Action::Close)
        );
        assert_eq!(
            defaults.match_key(&alt_only, keysyms::KEY_Tab),
            Some(Action::Cycle)
        );
        assert_eq!(
            defaults.match_key(&super_only, keysyms::KEY_Left),
            Some(Action::SnapLeft)
        );
        assert_eq!(
            defaults.match_key(
                &ModifiersState {
                    caps_lock: true,
                    ..super_only
                },
                keysyms::KEY_Q
            ),
            Some(Action::Close)
        );
        for modifier in [
            ModifiersState {
                ctrl: true,
                ..super_only
            },
            ModifiersState {
                shift: true,
                ..super_only
            },
            ModifiersState {
                alt: true,
                ..super_only
            },
            ModifiersState {
                iso_level3_shift: true,
                ..super_only
            },
            ModifiersState {
                iso_level5_shift: true,
                ..super_only
            },
            ModifiersState::default(),
        ] {
            assert_eq!(defaults.match_key(&modifier, keysyms::KEY_q), None)
        }
        for reserved in [
            keysyms::KEY_1,
            keysyms::KEY_4,
            keysyms::KEY_Escape,
            keysyms::KEY_F1,
            keysyms::KEY_XF86AudioPlay,
        ] {
            assert_eq!(defaults.match_key(&super_only, reserved), None);
            assert_eq!(defaults.match_key(&alt_only, reserved), None);
        }
        let ctrl_alt = ModifiersState {
            ctrl: true,
            ..alt_only
        };
        let t = keysyms::KEY_t;
        assert_eq!(defaults.match_key(&ctrl_alt, t), Some(Action::Terminal));
        assert_eq!(defaults.match_key(&alt_only, t), None);
        assert_eq!(defaults.match_key(&ctrl_alt, keysyms::KEY_Escape), None);
        let mut value = defaults_value();
        value["bindings"]["terminal"] = serde_json::json!("Super+Enter");
        let changed = parse_value(&value).unwrap();
        assert_eq!(changed.match_key(&ctrl_alt, t), None);
        assert_eq!(
            changed.match_key(&super_only, keysyms::KEY_Return),
            Some(Action::Terminal)
        );
        let mut value = defaults_value();
        value["bindings"]["close"] = serde_json::json!("Alt+X");
        let custom = parse_value(&value).unwrap();
        assert_eq!(
            custom.match_key(&alt_only, keysyms::KEY_x),
            Some(Action::Close)
        );
        assert_eq!(custom.match_key(&super_only, keysyms::KEY_q), None);
    }
    #[test]
    fn bounded_regular_file_read() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let path = std::env::temp_dir().join(format!(
            "bd-shortcuts-fixture-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        let config = path.join("shortcuts.json");
        let mut custom = defaults_value();
        custom["bindings"]["close"] = serde_json::json!("Alt+X");
        std::fs::write(&config, serde_json::to_vec(&custom).unwrap()).unwrap();
        let validated = Shortcuts::read(&config).unwrap();
        assert_eq!(validated, parse_value(&custom).unwrap());
        let args = vec![
            "--shortcuts".to_owned(),
            config.to_str().unwrap().to_owned(),
        ];
        let launch = crate::launch::LaunchConfig::parse(&args).unwrap();
        assert_eq!(launch.shortcuts, validated);
        assert!(
            crate::launch::LaunchConfig::parse(&[args.clone(), args.clone()].concat()).is_err()
        );
        #[cfg(feature = "drm")]
        assert!(crate::native::Config::parse(&args).is_ok());
        let link = path.join("link");
        std::os::unix::fs::symlink(&config, &link).unwrap();
        assert!(Shortcuts::read(&link).is_err());
        assert!(Shortcuts::read(&path).is_err());
        std::fs::write(&config, vec![b' '; MAX_CONFIG_BYTES as usize + 1]).unwrap();
        assert!(Shortcuts::read(&config).is_err());
        // Create only a synthetic FIFO; nonblocking open must fail its type check.
        let fifo = path.join("fifo");
        smithay::reexports::rustix::fs::mknodat(
            smithay::reexports::rustix::fs::CWD,
            &fifo,
            smithay::reexports::rustix::fs::FileType::Fifo,
            Mode::RUSR | Mode::WUSR,
            0,
        )
        .unwrap();
        assert!(Shortcuts::read(&fifo).is_err());
        std::fs::remove_dir_all(path).unwrap();
    }
}
