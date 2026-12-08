use crate::{Config, GIB, now};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    os::windows::fs::MetadataExt,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Duplicate {
    pub server: String,
    pub instances: usize,
    pub working_set_gb: f64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct StorageReport {
    pub sampled_at: u64,
    pub partial: bool,
    pub folders: Vec<Folder>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Folder {
    pub path: String,
    pub estimated_gb: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DiskAlert {
    pub low: bool,
    armed: bool,
    pub last_alert_at: Option<u64>,
}

impl Default for DiskAlert {
    fn default() -> Self {
        Self {
            low: false,
            armed: true,
            last_alert_at: None,
        }
    }
}

impl DiskAlert {
    pub fn observe(&mut self, free: f64, time: u64, config: &Config) -> bool {
        if free >= config.low_disk_gb + config.disk_rearm_gb {
            self.armed = true;
            self.low = false;
        } else if free < config.low_disk_gb {
            self.low = true;
        }
        let ready = self.armed
            && free < config.low_disk_gb
            && self
                .last_alert_at
                .is_none_or(|last| time.saturating_sub(last) >= config.disk_cooldown_secs);
        if ready {
            self.armed = false;
            self.last_alert_at = Some(time);
        }
        ready
    }
}

pub(crate) fn scan_home() -> StorageReport {
    let sampled_at = now();
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else {
        return StorageReport {
            sampled_at,
            partial: true,
            folders: Vec::new(),
        };
    };
    let Ok(entries) = fs::read_dir(&home) else {
        return StorageReport {
            sampled_at,
            partial: true,
            folders: Vec::new(),
        };
    };
    let started = Instant::now();
    let mut queue = VecDeque::new();
    let mut sizes = BTreeMap::<String, u64>::new();
    let mut partial = false;
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            queue.push_back((
                entry.path(),
                format!("~/{}", entry.file_name().to_string_lossy()),
                0,
            ));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        && local.starts_with(&home)
        && let Ok(entries) = fs::read_dir(&local)
    {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                queue.push_back((
                    entry.path(),
                    format!("~/AppData/Local/{}", entry.file_name().to_string_lossy()),
                    0,
                ));
            }
        }
    }
    let mut visited = 0;
    'scan: while let Some((directory, label, depth)) = queue.pop_front() {
        if directory == home.join("AppData/Local") {
            continue;
        }
        // Avoid following junctions, mounted volumes or cloud placeholders.
        if !fs::symlink_metadata(&directory).is_ok_and(|m| m.file_attributes() & 0x400 == 0) {
            partial = true;
            continue;
        }
        let Ok(entries) = fs::read_dir(directory) else {
            partial = true;
            continue;
        };
        for entry in entries {
            if visited >= 80_000 || started.elapsed() >= Duration::from_secs(3) {
                partial = true;
                break 'scan;
            }
            visited += 1;
            let Ok(entry) = entry else {
                partial = true;
                continue;
            };
            let Ok(metadata) = entry.metadata() else {
                partial = true;
                continue;
            };
            if metadata.file_attributes() & 0x400 != 0 {
                partial = true;
                continue;
            }
            if metadata.is_file() {
                let total = sizes.entry(label.clone()).or_default();
                *total = total.saturating_add(metadata.len());
            } else if metadata.is_dir() {
                if depth < 6 {
                    queue.push_back((entry.path(), label.clone(), depth + 1));
                } else {
                    partial = true;
                }
            }
        }
    }
    let mut folders: Vec<_> = sizes
        .into_iter()
        .map(|(path, bytes)| Folder {
            path,
            estimated_gb: bytes as f64 / GIB,
        })
        .collect();
    folders.sort_by(|a, b| {
        b.estimated_gb
            .total_cmp(&a.estimated_gb)
            .then(a.path.cmp(&b.path))
    });
    folders.truncate(8);
    StorageReport {
        sampled_at,
        partial,
        folders,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_alert_requires_rearm_and_cooldown() {
        let config = Config {
            disk_cooldown_secs: 100,
            ..Config::default()
        };
        let mut alert = DiskAlert::default();
        assert!(alert.observe(9.0, 0, &config));
        assert!(!alert.observe(8.0, 200, &config));
        assert!(!alert.observe(11.0, 201, &config));
        assert!(!alert.observe(9.0, 202, &config));
        assert!(!alert.observe(12.0, 203, &config));
        assert!(alert.observe(9.0, 204, &config));
        assert!(!alert.observe(12.0, 205, &config));
        assert!(!alert.observe(9.0, 206, &config));
        assert!(alert.observe(9.0, 304, &config));
        assert_eq!(alert.last_alert_at, Some(304));
    }
}
