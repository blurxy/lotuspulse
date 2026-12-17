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
    /// The first reason, kept for the tray toast and older readers.
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
}

impl Refusal {
    pub fn read(data: &Path) -> Result<Option<Self>> {
        read_json(&data.join("claim-refused.json"))
    }

    // The caller holds the admission lock, so concurrent refusals share this cooldown.
    pub(crate) fn record(
        data: &Path,
        agent: String,
        request_id: Option<String>,
        reasons: &[String],
    ) -> Result<()> {
        Self::record_at(data, agent, request_id, reasons, now())
    }

    fn record_at(
        data: &Path,
        agent: String,
        request_id: Option<String>,
        reasons: &[String],
        at: u64,
    ) -> Result<()> {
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
                reason: reasons.first().cloned().unwrap_or_default(),
                request_id,
                reasons: reasons.to_vec(),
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
        let one = |r: &str| vec![r.to_string()];
        Refusal::record_at(data, "first".into(), None, &one("memory"), 100).unwrap();
        Refusal::record_at(data, "second".into(), None, &one("cpu"), 219).unwrap();
        assert_eq!(Refusal::read(data).unwrap().unwrap().agent, "first");
        Refusal::record_at(data, "second".into(), None, &one("cpu"), 220).unwrap();
        assert_eq!(Refusal::read(data).unwrap().unwrap().agent, "second");
    }

    #[test]
    fn refusal_keeps_request_id_and_every_reason() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let reasons = vec!["VRAM".to_string(), "Commit".to_string()];
        Refusal::record_at(data, "copilot".into(), Some("req-7".into()), &reasons, 100).unwrap();
        let saved = Refusal::read(data).unwrap().unwrap();
        assert_eq!(saved.request_id.as_deref(), Some("req-7"));
        assert_eq!(saved.reasons, reasons);
        assert_eq!(saved.reason, "VRAM");
    }

    #[test]
    fn older_refusal_files_still_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("claim-refused.json"),
            r#"{"at":5,"agent":"a","reason":"cpu"}"#,
        )
        .unwrap();
        let saved = Refusal::read(dir.path()).unwrap().unwrap();
        assert!(saved.request_id.is_none() && saved.reasons.is_empty());
    }
}
