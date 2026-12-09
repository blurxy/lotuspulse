use crate::{Result, now, read_json, write_json};
use serde::{Deserialize, Serialize};
use std::path::Path;

const REFUSAL_COOLDOWN: u64 = 120;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Preferences {
    pub heat: bool,
    pub memory: bool,
    pub disk: bool,
    pub claims: bool,
    pub slot_granted: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            heat: true,
            memory: true,
            disk: true,
            claims: true,
            slot_granted: false,
        }
    }
}

impl Preferences {
    pub fn read(data: &Path) -> Result<Self> {
        Ok(read_json(&data.join("notifications.json"))?.unwrap_or_default())
    }

    pub fn save(&self, data: &Path) -> Result<()> {
        write_json(&data.join("notifications.json"), self)
    }
}

#[derive(Deserialize, Serialize)]
pub struct Refusal {
    pub at: u64,
    pub agent: String,
    pub reason: String,
}

impl Refusal {
    pub fn read(data: &Path) -> Result<Option<Self>> {
        read_json(&data.join("claim-refused.json"))
    }

    // The caller holds the admission lock, so concurrent refusals share this cooldown.
    pub(crate) fn record(data: &Path, agent: String, reason: &str) -> Result<()> {
        Self::record_at(data, agent, reason, now())
    }

    fn record_at(data: &Path, agent: String, reason: &str, at: u64) -> Result<()> {
        if Self::read(data)?.is_some_and(|last| {
            at.checked_sub(last.at)
                .is_some_and(|age| age < REFUSAL_COOLDOWN)
        }) {
            return Ok(());
        }
        write_json(
            &data.join("claim-refused.json"),
            &Self {
                at,
                agent,
                reason: reason.into(),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_share_one_cooldown() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        Refusal::record_at(data, "first".into(), "memory", 100).unwrap();
        Refusal::record_at(data, "second".into(), "cpu", 219).unwrap();
        assert_eq!(Refusal::read(data).unwrap().unwrap().agent, "first");
        Refusal::record_at(data, "second".into(), "cpu", 220).unwrap();
        assert_eq!(Refusal::read(data).unwrap().unwrap().agent, "second");
    }
}
