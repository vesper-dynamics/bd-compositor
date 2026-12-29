use super::inventory::{ConnectorStatus, Inventory, Resolution, valid_id};
use serde::{Deserialize, Serialize};
use smithay::reexports::rustix::fs::{Mode, OFlags, open};
use std::{collections::BTreeSet, fs::File, io::Read, path::Path};

/// Clockwise rotation from the unrotated physical framebuffer to the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rotation {
    /// No rotation.
    Normal,
    /// 90 degrees clockwise.
    Clockwise90,
    /// 180 degrees clockwise.
    Clockwise180,
    /// 270 degrees clockwise.
    Clockwise270,
}
/// Explicit desired position and resolution for a stable connector identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputPlacement {
    /// Stable connector ID from the inventory.
    pub id: String,
    /// Physical unrotated framebuffer dimensions.
    pub resolution: Resolution,
    /// Scale in units of 1/120 (120–360).
    pub scale_120: u16,
    /// Desktop output orientation.
    pub rotation: Rotation,
    /// Signed desktop logical left coordinate.
    pub x: i32,
    /// Signed desktop logical top coordinate.
    pub y: i32,
}
impl OutputPlacement {
    /// Logical dimensions, with nearest rounding as used by xdg-output.
    pub fn logical_size(&self) -> (i32, i32) {
        let (mut w, mut h) = (self.resolution.width, self.resolution.height);
        if matches!(
            self.rotation,
            Rotation::Clockwise90 | Rotation::Clockwise270
        ) {
            std::mem::swap(&mut w, &mut h);
        }
        let scaled = |n: u32| {
            ((u64::from(n) * 120 + u64::from(self.scale_120) / 2)
                / u64::from(self.scale_120.max(1)))
            .clamp(1, i32::MAX as u64) as i32
        };
        (scaled(w), scaled(h))
    }
    fn valid(&self) -> bool {
        valid_id(&self.id)
            && self.resolution.valid()
            && (120..=360).contains(&self.scale_120)
            && (-1_000_000..=1_000_000).contains(&self.x)
            && (-1_000_000..=1_000_000).contains(&self.y)
    }
    /// True only inside this half-open logical output rectangle.
    pub fn contains(&self, x: f64, y: f64) -> bool {
        if !self.valid() {
            return false;
        }
        let (w, h) = self.logical_size();
        x >= f64::from(self.x)
            && x < f64::from(self.x + w)
            && y >= f64::from(self.y)
            && y < f64::from(self.y + h)
    }
    /// Map an unrotated framebuffer pixel to the placed logical output.
    /// Fractional edge pixels are clamped within the advertised rectangle.
    pub fn physical_to_logical(&self, x: u32, y: u32) -> Option<(f64, f64)> {
        let (w, h) = (self.resolution.width, self.resolution.height);
        if !self.valid() || x >= w || y >= h {
            return None;
        }
        let (u, v) = match self.rotation {
            Rotation::Normal => (x, y),
            Rotation::Clockwise90 => (h - 1 - y, x),
            Rotation::Clockwise180 => (w - 1 - x, h - 1 - y),
            Rotation::Clockwise270 => (y, w - 1 - x),
        };
        let (lw, lh) = self.logical_size();
        let scale = f64::from(self.scale_120) / 120.;
        Some((
            f64::from(self.x) + (f64::from(u) / scale).min(f64::from(lw) - 0.000001),
            f64::from(self.y) + (f64::from(v) / scale).min(f64::from(lh) - 0.000001),
        ))
    }
    /// Map a desktop coordinate back to the corresponding unrotated pixel.
    /// For fractional rounding, the final pixel may cover a partial logical unit.
    pub fn logical_to_physical(&self, x: f64, y: f64) -> Option<(u32, u32)> {
        if !self.contains(x, y) {
            return None;
        }
        let scale = f64::from(self.scale_120) / 120.;
        let (w, h) = (self.resolution.width, self.resolution.height);
        // Map by nearest pixel anchor with clamping to valid image extent.
        // This preserves exact anchor round trips except collapsed edge pixels.
        let u = ((x - f64::from(self.x)) * scale).round() as u32;
        let v = ((y - f64::from(self.y)) * scale).round() as u32;
        Some(match self.rotation {
            Rotation::Normal => (u.min(w - 1), v.min(h - 1)),
            Rotation::Clockwise90 => (v.min(w - 1), h - 1 - u.min(h - 1)),
            Rotation::Clockwise180 => (w - 1 - u.min(w - 1), h - 1 - v.min(h - 1)),
            Rotation::Clockwise270 => (w - 1 - v.min(w - 1), u.min(h - 1)),
        })
    }
}

/// Versioned desired topology: no automatic placement or overlap/mirroring.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    /// Current format version (1).
    pub version: u32,
    /// Explicit placements, including remembered disconnected outputs.
    pub outputs: Vec<OutputPlacement>,
}
/// Status of a desired output in a read-only plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PlannedOutput {
    /// Connected connector advertising the requested resolution name.
    Available {
        /// Stable connector ID.
        id: String,
        /// Transient card node name.
        card: String,
        /// Logical placement left, top, width, height.
        logical: (i32, i32, i32, i32),
    },
    /// Absent/disconnected, indeterminate, or resolution unavailable.
    Unavailable {
        /// Stable connector ID.
        id: String,
        /// Why the output is not available.
        reason: String,
    },
}
impl PlannedOutput {
    fn id(&self) -> &str {
        match self {
            Self::Available { id, .. } | Self::Unavailable { id, .. } => id,
        }
    }
}
/// Explicit availability transitions; renumbering does not count as
/// disconnect/reconnect, but changed card mapping is reported separately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotplugDelta {
    /// Previously unavailable or absent outputs now available.
    pub appeared: Vec<String>,
    /// Previously available outputs no longer available.
    pub disappeared: Vec<String>,
    /// Outputs available in both snapshots with changed card/placement.
    pub changed: Vec<String>,
}
impl Layout {
    /// Read and validate an explicitly chosen regular nonsymlink JSON file.
    pub fn read(path: &Path) -> Result<Self, String> {
        let file = File::from(
            open(
                path,
                OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| e.to_string())?,
        );
        if !file.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err("output layout must be a regular file".into());
        }
        let mut bytes = Vec::new();
        file.take(32769)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > 32768 {
            return Err("output layout exceeds 32 KiB".into());
        }
        let layout: Self = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        layout.validate()?;
        Ok(layout)
    }

    /// Reject excessive or malformed configurations and overlapping
    /// rectangles, even when outputs are presently disconnected.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 || self.outputs.len() > 32 {
            return Err("layout must be version 1 with at most 32 outputs".into());
        }
        let mut ids = BTreeSet::new();
        for (i, a) in self.outputs.iter().enumerate() {
            if !a.valid() || !ids.insert(&a.id) {
                return Err(format!("invalid or duplicate placement at index {i}"));
            }
            let (aw, ah) = a.logical_size();
            for b in &self.outputs[..i] {
                let (bw, bh) = b.logical_size();
                if a.x < b.x + bw && b.x < a.x + aw && a.y < b.y + bh && b.y < a.y + ah {
                    return Err(format!("overlapping outputs: {} and {}", a.id, b.id));
                }
            }
        }
        Ok(())
    }
    /// Determine current availability from inventory without applying a mode or
    /// changing desired placements. A newly seen, unconfigured display remains
    /// unassigned; a missing display keeps its desired placement for reconnect.
    pub fn plan(&self, inventory: &Inventory) -> Result<Vec<PlannedOutput>, String> {
        self.validate()?;
        Ok(self
            .outputs
            .iter()
            .map(|output| {
                let match_connector = inventory.lookup(&output.id);
                let reason = match match_connector {
                    None => "absent",
                    Some(c) if c.status == ConnectorStatus::Disconnected => "disconnected",
                    Some(c) if c.status != ConnectorStatus::Connected => "unknown",
                    Some(c) if !c.resolutions.contains(&output.resolution) => {
                        "resolution_unavailable"
                    }
                    Some(c) => {
                        let (w, h) = output.logical_size();
                        return PlannedOutput::Available {
                            id: output.id.clone(),
                            card: c.card.clone(),
                            logical: (output.x, output.y, w, h),
                        };
                    }
                };
                PlannedOutput::Unavailable {
                    id: output.id.clone(),
                    reason: reason.into(),
                }
            })
            .collect())
    }
    /// Hit-test only outputs deemed available by this inventory. Gaps stay
    /// gaps, no implicit warp or output relocation.
    pub fn hit(
        &self,
        inventory: &Inventory,
        x: f64,
        y: f64,
    ) -> Result<Option<&OutputPlacement>, String> {
        self.validate()?;
        Ok(self.outputs.iter().find(|output| {
            output.contains(x, y)
                && inventory
                    .connected(&output.id)
                    .is_some_and(|c| c.resolutions.contains(&output.resolution))
        }))
    }
}
impl HotplugDelta {
    /// Compare two planner observations. No devices are accessed or changed.
    pub fn between(before: &[PlannedOutput], after: &[PlannedOutput]) -> Self {
        let available = |p: &PlannedOutput| matches!(p, PlannedOutput::Available { .. });
        let mut delta = Self {
            appeared: vec![],
            disappeared: vec![],
            changed: vec![],
        };
        for p in after.iter().filter(|p| available(p)) {
            match before.iter().find(|b| b.id() == p.id() && available(b)) {
                None => delta.appeared.push(p.id().into()),
                Some(b) if b != p => delta.changed.push(p.id().into()),
                _ => {}
            }
        }
        for p in before.iter().filter(|p| available(p)) {
            if !after.iter().any(|a| a.id() == p.id() && available(a)) {
                delta.disappeared.push(p.id().into());
            }
        }
        delta
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output_topology::Connector;
    fn output(
        name: &str,
        x: i32,
        y: i32,
        rotation: Rotation,
        scale_120: u16,
        resolution: Resolution,
    ) -> OutputPlacement {
        OutputPlacement {
            id: format!("pci0000:00/0000:0a:00.0#{name}"),
            resolution,
            scale_120,
            rotation,
            x,
            y,
        }
    }
    fn conn(p: &OutputPlacement, card: &str, status: ConnectorStatus) -> Connector {
        Connector {
            id: p.id.clone(),
            card: card.into(),
            name: p.id.rsplit_once('#').unwrap().1.into(),
            status,
            resolutions: vec![p.resolution],
        }
    }
    #[test]
    fn mixed_dpi_negative_origin_rotation_hotplug_and_gaps() {
        let primary = output(
            "DP-1",
            0,
            0,
            Rotation::Normal,
            150,
            Resolution {
                width: 3440,
                height: 1440,
            },
        );
        let portrait = output(
            "DP-2",
            -1080,
            0,
            Rotation::Clockwise90,
            120,
            Resolution {
                width: 1920,
                height: 1080,
            },
        );
        let layout = Layout {
            version: 1,
            outputs: vec![primary.clone(), portrait.clone()],
        };
        let initial = Inventory {
            connectors: vec![
                conn(&primary, "card0", ConnectorStatus::Connected),
                conn(&portrait, "card0", ConnectorStatus::Connected),
            ],
            skipped: 0,
        };
        assert_eq!(primary.logical_size(), (2752, 1152));
        assert_eq!(portrait.logical_size(), (1080, 1920));
        assert_eq!(layout.hit(&initial, -1., 1919.).unwrap(), Some(&portrait));
        assert_eq!(layout.hit(&initial, 0., 1500.).unwrap(), None);
        assert_eq!(portrait.physical_to_logical(0, 0), Some((-1., 0.)));
        assert_eq!(portrait.logical_to_physical(-1., 0.), Some((0, 0)));
        assert_eq!(primary.physical_to_logical(100, 125), Some((80., 100.)));
        let before = layout.plan(&initial).unwrap();
        let mut removed = initial.clone();
        removed.connectors[1].status = ConnectorStatus::Disconnected;
        removed.connectors[0].card = "card3".into();
        let after = layout.plan(&removed).unwrap();
        let delta = HotplugDelta::between(&before, &after);
        assert_eq!(delta.disappeared, vec![portrait.id.clone()]);
        assert_eq!(delta.changed, vec![primary.id.clone()]);
        assert_eq!(layout.hit(&removed, -100., 1.).unwrap(), None);
        assert_eq!(
            HotplugDelta::between(&after, &before).appeared,
            vec![portrait.id.clone()]
        );
        let mut changed = initial.clone();
        changed.connectors[0].resolutions.clear();
        assert_eq!(
            HotplugDelta::between(&before, &layout.plan(&changed).unwrap()).disappeared,
            vec![primary.id]
        );
        let mut overlapping = layout;
        overlapping.outputs[1].x = -10;
        assert!(overlapping.validate().is_err());
    }
    #[test]
    fn rotations_and_fractional_edges_remain_inside() {
        for rotation in [
            Rotation::Normal,
            Rotation::Clockwise90,
            Rotation::Clockwise180,
            Rotation::Clockwise270,
        ] {
            let p = output(
                "DP-1",
                -10,
                100,
                rotation,
                150,
                Resolution {
                    width: 1279,
                    height: 767,
                },
            );
            for (x, y) in [(0, 0), (1278, 766), (500, 200)] {
                let point = p.physical_to_logical(x, y).unwrap();
                assert!(p.contains(point.0, point.1));
                let mapped = p.logical_to_physical(point.0, point.1).unwrap();
                assert!(mapped.0.abs_diff(x) <= 1 && mapped.1.abs_diff(y) <= 1);
            }
            assert!(p.logical_to_physical(f64::NAN, 1.).is_none());
            assert!(p.physical_to_logical(1279, 0).is_none());
        }
    }
}
