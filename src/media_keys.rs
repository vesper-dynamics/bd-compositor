//! Deliberate compositor media keystrokes for the explicitly configured shell.
//! No D-Bus or player dependency in the compositor; stale requests are dropped.
use serde::Serialize;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MediaKey {
    Toggle,
    Pause,
    Previous,
    Next,
    Stop,
    VolumeUp,
    VolumeDown,
    VolumeMute,
}
#[derive(Default)]
pub(crate) struct MediaKeys(VecDeque<(Instant, MediaKey)>);
impl MediaKeys {
    pub fn push(&mut self, key: MediaKey) {
        self.0
            .retain(|(at, _)| at.elapsed() <= Duration::from_secs(1));
        if self.0.len() < 8 {
            self.0.push_back((Instant::now(), key));
        }
    }
    pub fn drain(&mut self) -> Vec<MediaKey> {
        self.0
            .drain(..)
            .filter_map(|(at, key)| (at.elapsed() <= Duration::from_secs(1)).then_some(key))
            .collect()
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
}
#[test]
fn bounded_and_consumed_once() {
    let mut keys = MediaKeys::default();
    keys.0
        .push_back((Instant::now() - Duration::from_secs(2), MediaKey::Stop));
    for _ in 0..10 {
        keys.push(MediaKey::Next);
    }
    assert_eq!(keys.drain(), vec![MediaKey::Next; 8]);
    assert!(keys.drain().is_empty());
    keys.push(MediaKey::Previous);
    keys.clear();
    assert!(keys.drain().is_empty());
}

#[test]
fn volume_keys_are_serialized_and_consumed_once() {
    let mut keys = MediaKeys::default();
    for key in [
        MediaKey::VolumeUp,
        MediaKey::VolumeDown,
        MediaKey::VolumeMute,
    ] {
        keys.push(key);
    }
    assert_eq!(
        serde_json::to_value(keys.drain()).unwrap(),
        serde_json::json!(["volume_up", "volume_down", "volume_mute"])
    );
    assert!(keys.drain().is_empty());
}
