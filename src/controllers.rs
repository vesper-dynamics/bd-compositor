//! Read-only Linux evdev capability discovery. Applications may open gamepad
//! devices themselves subject to seat/ACL policy; this does not open event
//! nodes, route events, configure permissions or advertise a Wayland protocol.
use serde::Serialize;
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

/// A kernel input event interface with joystick/gamepad button capabilities.
/// This is a candidate interface, not a verified device or permission grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ControllerCandidate {
    /// Transient event interface name (eventN); no serial or product identity.
    pub event: String,
    /// Whether the controller has standard joystick buttons.
    pub joystick_buttons: bool,
    /// Whether the controller has standard gamepad buttons.
    pub gamepad_buttons: bool,
    /// Whether it has conventional absolute stick axes.
    pub stick_axes: bool,
    /// Whether it has a hat or digital directional-pad capability.
    pub directional_pad: bool,
}
/// Read-only capability snapshot with unreadable entries counted separately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ControllerInventory {
    /// Possible controller event interfaces.
    pub candidates: Vec<ControllerCandidate>,
    /// Entries with missing, malformed or unreadable capability files.
    pub skipped: usize,
}
fn read_bitmap(path: &Path) -> io::Result<Vec<usize>> {
    let mut data = String::new();
    fs::File::open(path)?.take(4097).read_to_string(&mut data)?;
    if data.len() > 4096 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversized capability bitmap",
        ));
    }
    let words = data
        .split_whitespace()
        .rev()
        .map(|word| usize::from_str_radix(word, 16))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if words.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "empty capability bitmap",
        ));
    }
    Ok(words)
}
fn bit(words: &[usize], index: usize) -> bool {
    let width = usize::BITS as usize;
    words
        .get(index / width)
        .is_some_and(|word| word & (1usize << (index % width)) != 0)
}
fn pair(words: &[usize], a: usize, b: usize) -> bool {
    bit(words, a) && bit(words, b)
}
fn classify(event: String, keys: &[usize], axes: &[usize]) -> Option<ControllerCandidate> {
    let joystick_buttons = (0x120..=0x12f).any(|index| bit(keys, index));
    let gamepad_buttons = (0x130..=0x13f).any(|index| bit(keys, index));
    if !joystick_buttons && !gamepad_buttons {
        return None;
    }
    Some(ControllerCandidate {
        event,
        joystick_buttons,
        gamepad_buttons,
        stick_axes: pair(axes, 0, 1) || pair(axes, 3, 4),
        directional_pad: (0x220..=0x223).any(|i| bit(keys, i))
            || (0x10..=0x17).any(|i| bit(axes, i)),
    })
}
impl ControllerInventory {
    /// Read Linux sysfs capability metadata only; not actual device nodes.
    pub fn discover() -> io::Result<Self> {
        Self::from_sysfs(Path::new("/sys/class/input"))
    }
    fn from_sysfs(root: &Path) -> io::Result<Self> {
        let mut candidates = Vec::new();
        let mut skipped = 0;
        for (index, entry) in fs::read_dir(root)?.enumerate() {
            if index >= 1024 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "too many input class entries",
                ));
            }
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !name
                .strip_prefix("event")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            {
                continue;
            }
            let capabilities = entry.path().join("device/capabilities");
            let (Ok(keys), Ok(axes)) = (
                read_bitmap(&capabilities.join("key")),
                read_bitmap(&capabilities.join("abs")),
            ) else {
                skipped += 1;
                continue;
            };
            if let Some(candidate) = classify(name.into(), &keys, &axes) {
                candidates.push(candidate);
            }
        }
        candidates.sort_by(|a, b| a.event.cmp(&b.event));
        Ok(Self {
            candidates,
            skipped,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    fn bitmap(indices: &[usize]) -> String {
        let width = usize::BITS as usize;
        let mut words = vec![0usize; indices.iter().copied().max().unwrap_or(0) / width + 1];
        for i in indices {
            words[i / width] |= 1usize << (i % width);
        }
        words
            .iter()
            .rev()
            .map(|word| format!("{word:x}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
    #[test]
    fn detects_gamepad_without_touching_nodes_or_treating_keyboard_as_controller() {
        let tmp =
            std::env::temp_dir().join(format!("bd-controller-fixture-{}", std::process::id()));
        fs::create_dir(&tmp).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(tmp.clone());
        for (event, keys, axes) in [
            ("event0", vec![30, 31, 32], vec![]),
            ("event1", vec![0x130, 0x131], vec![0, 1, 0x10, 0x11]),
            ("event2", vec![0x120], vec![0, 1]),
            ("event3", vec![0x110], vec![0, 1]),
            ("event4", vec![0x130, 0x220], vec![]),
        ] {
            let caps = tmp.join(event).join("device/capabilities");
            fs::create_dir_all(&caps).unwrap();
            fs::write(caps.join("key"), bitmap(&keys)).unwrap();
            fs::write(caps.join("abs"), bitmap(&axes)).unwrap();
        }
        fs::create_dir(tmp.join("event5")).unwrap();
        let result = ControllerInventory::from_sysfs(&tmp).unwrap();
        assert_eq!(result.skipped, 1);
        assert_eq!(
            result
                .candidates
                .iter()
                .map(|c| c.event.as_str())
                .collect::<Vec<_>>(),
            vec!["event1", "event2", "event4"]
        );
        assert!(
            result.candidates[0].gamepad_buttons
                && result.candidates[0].stick_axes
                && result.candidates[0].directional_pad
        );
        assert!(result.candidates[1].joystick_buttons && !result.candidates[1].directional_pad);
        assert!(result.candidates[2].directional_pad && !result.candidates[2].stick_axes);
    }
}
