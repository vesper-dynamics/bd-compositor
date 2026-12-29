use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

/// Kernel connector status, including an indeterminate read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorStatus {
    /// Connected physical sink.
    Connected,
    /// No connected physical sink.
    Disconnected,
    /// The kernel cannot determine connector status.
    Unknown,
}

/// Advertised resolution name dimensions. Sysfs does not expose refresh or
/// distinguish all timing flags; this is not a validated KMS mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resolution {
    /// Physical width.
    pub width: u32,
    /// Physical height.
    pub height: u32,
}
impl Resolution {
    pub(super) fn valid(self) -> bool {
        (1..=32768).contains(&self.width) && (1..=32768).contains(&self.height)
    }
    fn parse(s: &str) -> Option<Self> {
        let (w, h) = s.split_once('x')?;
        let size = Self {
            width: w.parse().ok()?,
            height: h.parse().ok()?,
        };
        size.valid().then_some(size)
    }
}

/// Connector identified by device topology and connector name, not card number.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connector {
    /// Stable while the GPU remains at the same kernel device topology path.
    pub id: String,
    /// Current transient DRM node name (cardN).
    pub card: String,
    /// Current kernel connector name (e.g. DP-1).
    pub name: String,
    /// Physical connection status.
    pub status: ConnectorStatus,
    /// Reported resolution names, with duplicate dimensions removed.
    pub resolutions: Vec<Resolution>,
}
/// Read-only snapshot. Entries without reliable stable identity are not guessed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inventory {
    /// Current connector observations.
    pub connectors: Vec<Connector>,
    /// Connector entries skipped due to incomplete/ambiguous identity.
    pub skipped: usize,
}
pub(crate) fn valid_id(s: &str) -> bool {
    let Some((device, connector)) = s.split_once('#') else {
        return false;
    };
    !device.is_empty()
        && !connector.is_empty()
        && s.len() <= 512
        && device.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        })
        && connector
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !connector.starts_with("Writeback-")
}
fn card_name(s: &str) -> bool {
    s.strip_prefix("card")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}
pub(super) fn read_small(path: &Path, limit: usize) -> io::Result<String> {
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "sysfs attribute exceeds bound",
        ));
    }
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
fn device_path(card: &Path, devices: &Path) -> Option<PathBuf> {
    let canonical = card.join("device").canonicalize().ok()?;
    Some(canonical.strip_prefix(devices).ok()?.to_owned())
}
impl Inventory {
    /// Read Linux sysfs only; no DRM device open, modeset, EDID or credentials.
    pub fn discover() -> io::Result<Self> {
        Self::from_sysfs(Path::new("/sys/class/drm"), Path::new("/sys/devices"))
    }
    pub(super) fn from_sysfs(class: &Path, devices: &Path) -> io::Result<Self> {
        let mut connectors = Vec::new();
        let mut skipped = 0;
        let mut ids = BTreeSet::new();
        let mut ambiguous = BTreeSet::new();
        for (index, entry) in fs::read_dir(class)?.enumerate() {
            if index >= 512 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "too many DRM class entries",
                ));
            }
            let entry = entry?;
            let filename = entry.file_name();
            let Some((card, name)) = filename.to_str().and_then(|f| f.split_once('-')) else {
                continue;
            };
            if !card_name(card) || name.starts_with("Writeback-") {
                continue;
            }
            let Some(device) = device_path(&class.join(card), devices) else {
                skipped += 1;
                continue;
            };
            let Some(device) = device.to_str() else {
                skipped += 1;
                continue;
            };
            let id = format!("{device}#{name}");
            if !valid_id(&id) {
                skipped += 1;
                continue;
            }
            if !ids.insert(id.clone()) {
                ambiguous.insert(id);
                skipped += 1;
                continue;
            }
            let status = match read_small(&entry.path().join("status"), 64)
                .as_deref()
                .map(str::trim)
            {
                Ok("connected") => ConnectorStatus::Connected,
                Ok("disconnected") => ConnectorStatus::Disconnected,
                _ => ConnectorStatus::Unknown,
            };
            let resolutions = if status == ConnectorStatus::Connected {
                read_small(&entry.path().join("modes"), 64 * 1024)
                    .unwrap_or_default()
                    .lines()
                    .filter_map(Resolution::parse)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect()
            } else {
                Vec::new()
            };
            if connectors.len() == 128 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "too many connectors",
                ));
            }
            connectors.push(Connector {
                id,
                card: card.into(),
                name: name.into(),
                status,
                resolutions,
            });
        }
        let previous_count = connectors.len();
        connectors.retain(|connector| !ambiguous.contains(&connector.id));
        skipped += previous_count - connectors.len();
        connectors.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(Self {
            connectors,
            skipped,
        })
    }

    pub(super) fn lookup(&self, id: &str) -> Option<&Connector> {
        let mut matches = self.connectors.iter().filter(|c| c.id == id);
        let found = matches.next()?;
        matches.next().is_none().then_some(found)
    }

    /// Resolve an observed connected connector by topology ID. The runtime
    /// must additionally verify the selected seat and actual advertised mode.
    pub fn connected(&self, id: &str) -> Option<&Connector> {
        self.lookup(id)
            .filter(|c| c.status == ConnectorStatus::Connected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn connector_identity_survives_card_renumber_and_disconnect() {
        let tmp =
            std::env::temp_dir().join(format!("bd-topology-inventory-{}", std::process::id()));
        fs::create_dir(&tmp).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(tmp.clone());
        let class = tmp.join("class");
        let devices = tmp.join("devices");
        let gpu = devices.join("pci0000:00/0000:0a:00.0");
        fs::create_dir_all(&gpu).unwrap();
        fs::create_dir(&class).unwrap();
        fs::create_dir(class.join("card0")).unwrap();
        symlink(&gpu, class.join("card0/device")).unwrap();
        let output = class.join("card0-DP-1");
        fs::create_dir(&output).unwrap();
        fs::write(output.join("status"), "connected\n").unwrap();
        fs::write(
            output.join("modes"),
            "3440x1440\n3440x1440\n1920x1080\ninvalid\n",
        )
        .unwrap();
        let first = Inventory::from_sysfs(&class, &devices).unwrap();
        assert_eq!(first.connectors.len(), 1);
        let id = "pci0000:00/0000:0a:00.0#DP-1";
        assert_eq!(first.connected(id).unwrap().resolutions.len(), 2);
        fs::rename(class.join("card0"), class.join("card2")).unwrap();
        fs::rename(output, class.join("card2-DP-1")).unwrap();
        let new = Inventory::from_sysfs(&class, &devices).unwrap();
        assert_eq!(new.connected(id).unwrap().card, "card2");
        fs::write(class.join("card2-DP-1/status"), "disconnected\n").unwrap();
        let new = Inventory::from_sysfs(&class, &devices).unwrap();
        assert_eq!(new.connectors[0].id, id);
        assert_eq!(new.connectors[0].status, ConnectorStatus::Disconnected);
        assert!(new.connected(id).is_none());
        fs::remove_file(class.join("card2-DP-1/status")).unwrap();
        assert_eq!(
            Inventory::from_sysfs(&class, &devices).unwrap().connectors[0].status,
            ConnectorStatus::Unknown
        );
    }
}
