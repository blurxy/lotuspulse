use crate::sensors::Reading;
use crate::{Result, now, read_json, write_json};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    fs::OpenOptions,
    mem::zeroed,
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, FILETIME, GetLastError,
    },
    System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    },
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Limits {
    pub vram_pct: f64,
    pub commit_pct: f64,
    pub free_ram_gb: f64,
    pub cpu_pct: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            vram_pct: 90.0,
            commit_pct: 90.0,
            free_ram_gb: 4.0,
            cpu_pct: 85.0,
        }
    }
}

impl Limits {
    pub(crate) fn validate(self) -> Result<()> {
        if [self.vram_pct, self.commit_pct, self.cpu_pct]
            .iter()
            .any(|p| !(1.0..=100.0).contains(p))
            || !self.free_ram_gb.is_finite()
            || self.free_ram_gb < 0.0
        {
            return Err("invalid headroom limits".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    GpuModel,
    HeavyBuild,
}

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize)]
pub struct Budget {
    pub vram_gb: f64,
    pub ram_gb: f64,
    pub cpu_pct: f64,
}

impl Budget {
    pub fn for_request(
        kind: Kind,
        vram_gb: Option<f64>,
        ram_gb: Option<f64>,
        cpu_pct: Option<f64>,
    ) -> Self {
        if [vram_gb, ram_gb, cpu_pct].iter().all(Option::is_none) {
            return match kind {
                Kind::GpuModel => Self {
                    vram_gb: 2.0,
                    ram_gb: 1.0,
                    cpu_pct: 10.0,
                },
                Kind::HeavyBuild => Self {
                    vram_gb: 0.0,
                    ram_gb: 2.0,
                    cpu_pct: 25.0,
                },
            };
        }
        Self {
            vram_gb: vram_gb.unwrap_or_default(),
            ram_gb: ram_gb.unwrap_or_default(),
            cpu_pct: cpu_pct.unwrap_or_default(),
        }
    }

    fn validate(self) -> Result<()> {
        let values = [self.vram_gb, self.ram_gb, self.cpu_pct];
        if values.iter().any(|v| !v.is_finite() || *v < 0.0)
            || values.iter().all(|v| *v == 0.0)
            || self.cpu_pct > 100.0
        {
            return Err(
                "provide a positive budget with finite, nonnegative weights and CPU at most 100%"
                    .into(),
            );
        }
        Ok(())
    }

    fn plus(self, other: Self) -> Self {
        Self {
            vram_gb: self.vram_gb + other.vram_gb,
            ram_gb: self.ram_gb + other.ram_gb,
            cpu_pct: self.cpu_pct + other.cpu_pct,
        }
    }
}

#[derive(Debug)]
pub struct Request {
    pub kind: Kind,
    pub agent: String,
    pub reason: String,
    pub minutes: u64,
    pub pid: Option<u32>,
    pub budget: Budget,
    /// Optional caller-chosen ID, echoed in the reply and in the refusal notice.
    pub request_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Hold {
    pub hold_id: String,
    pub kind: Kind,
    pub agent: String,
    pub reason: String,
    pub expires_at: u64,
    pub claimed_at: u64,
    pub pid: Option<u32>,
    pub budget: Budget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    process_start: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Claim {
    Held {
        hold: Hold,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    Busy {
        reasons: Vec<String>,
        holders: Vec<Hold>,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
}

fn active_holds(holds: Vec<Hold>, time: u64, identity: impl Fn(u32) -> Identity) -> Vec<Hold> {
    holds
        .into_iter()
        .filter(|hold| {
            hold.expires_at > time
                && hold.pid.is_none_or(|pid| match identity(pid) {
                    Identity::Live(start) => hold.process_start == Some(start),
                    Identity::Gone => false,
                    Identity::Unknown => true,
                })
        })
        .collect()
}

fn reasons(limits: Limits, reading: &Reading, budget: Budget) -> Vec<String> {
    let mut reasons = Vec::new();
    let check_max = |reasons: &mut Vec<String>,
                     name,
                     current: Option<f64>,
                     add: f64,
                     max: Option<f64>,
                     unit| {
        // A request only competes for the resources it asks for: a CPU build with no VRAM
        // budget must not be refused because a resident model already fills the GPU.
        if add <= 0.0 {
            return;
        }
        match current.zip(max) {
            Some((current, max)) if current + add > max => {
                reasons.push(format!(
                    "{name}: projected {:.2} {unit} exceeds {:.2} {unit}",
                    current + add,
                    max
                ));
            }
            None => reasons.push(format!("{name}: reading unavailable")),
            _ => {}
        }
    };
    check_max(
        &mut reasons,
        "VRAM",
        reading.gpu.as_ref().and_then(|gpu| gpu.used_gb),
        budget.vram_gb,
        reading
            .gpu
            .as_ref()
            .and_then(|gpu| gpu.total_gb)
            .map(|v| v * limits.vram_pct / 100.0),
        "GiB",
    );
    check_max(
        &mut reasons,
        "Commit",
        reading.commit_gb,
        budget.ram_gb,
        reading
            .commit_limit_gb
            .map(|v| v * limits.commit_pct / 100.0),
        "GiB",
    );
    match reading.available_gb {
        _ if budget.ram_gb <= 0.0 => {}
        Some(free) if free - budget.ram_gb < limits.free_ram_gb => reasons.push(format!(
            "Free RAM: projected {:.2} GiB below {:.2} GiB",
            free - budget.ram_gb,
            limits.free_ram_gb
        )),
        None => reasons.push("Free RAM: reading unavailable".into()),
        _ => {}
    }
    check_max(
        &mut reasons,
        "CPU",
        reading.cpu_pct,
        budget.cpu_pct,
        Some(limits.cpu_pct),
        "%",
    );
    reasons
}

pub struct Store {
    directory: PathBuf,
}

impl Store {
    pub fn new(data: &Path) -> Result<Self> {
        let directory = data.join("slots");
        fs::create_dir_all(&directory)?;
        Ok(Self { directory })
    }

    pub fn status(&self) -> Result<Vec<Hold>> {
        self.load(now())
    }

    pub fn claim(&self, limits: Limits, reading: &Reading, request: Request) -> Result<Claim> {
        self.claim_at(limits, reading, request, now())
    }

    fn claim_at(
        &self,
        limits: Limits,
        reading: &Reading,
        request: Request,
        time: u64,
    ) -> Result<Claim> {
        request.budget.validate()?;
        let reason = validate_text(&request.reason, 240)?;
        let agent = validate_text(&request.agent, 80)?;
        let request_id = request
            .request_id
            .as_deref()
            .map(|id| validate_text(id, 80))
            .transpose()?;
        if request.minutes == 0 {
            return Err("minutes must be a positive integer".into());
        }
        let (process_start, pid) = match request.pid {
            Some(pid) => match identity(pid) {
                Identity::Live(start) => (Some(start), Some(pid)),
                _ => return Err("pid must identify a live, readable process".into()),
            },
            None => (None, None),
        };
        let _lock = self.lock()?;
        let mut holds = self.load(time)?;
        let reserved = holds
            .iter()
            .fold(request.budget, |total, hold| total.plus(hold.budget));
        let reasons = reasons(limits, reading, reserved);
        if !reasons.is_empty() {
            if let Some(data) = self.directory.parent() {
                let _ = crate::notifications::Refusal::record(
                    data,
                    agent,
                    request_id.clone(),
                    &reasons,
                );
            }
            return Ok(Claim::Busy {
                reasons,
                holders: holds,
                request_id,
            });
        }
        // Use the OS-backed temporary filename generator for an opaque release token.
        let token = tempfile::Builder::new()
            .prefix("")
            .rand_bytes(24)
            .tempfile_in(&self.directory)?;
        let hold = Hold {
            hold_id: format!(
                "hold:{}",
                token.path().file_name().unwrap().to_string_lossy()
            ),
            kind: request.kind,
            agent,
            reason,
            expires_at: time + request.minutes.min(240) * 60,
            claimed_at: time,
            pid,
            budget: request.budget,
            process_start,
        };
        holds.push(hold.clone());
        self.save(&holds)?;
        Ok(Claim::Held { hold, request_id })
    }

    /// Extend a live hold to `minutes` from now (capped at 240) without re-checking admission:
    /// the holder's own resident usage is already in the reading, so a fresh claim would count it twice.
    /// Returns None when the hold is unknown or has already expired; the caller must claim again.
    pub fn renew(&self, id: &str, minutes: u64) -> Result<Option<Hold>> {
        self.renew_at(id, minutes, now())
    }

    fn renew_at(&self, id: &str, minutes: u64, time: u64) -> Result<Option<Hold>> {
        if minutes == 0 {
            return Err("minutes must be a positive integer".into());
        }
        let _lock = self.lock()?;
        let mut holds = self.load(time)?;
        let Some(hold) = holds.iter_mut().find(|hold| hold.hold_id == id) else {
            return Ok(None);
        };
        hold.expires_at = time + minutes.min(240) * 60;
        let renewed = hold.clone();
        self.save(&holds)?;
        Ok(Some(renewed))
    }

    pub fn release(&self, id: &str) -> Result<bool> {
        let _lock = self.lock()?;
        let mut holds = self.load(now())?;
        let count = holds.len();
        holds.retain(|hold| hold.hold_id != id);
        if holds.len() == count {
            return Ok(false);
        }
        self.save(&holds)?;
        Ok(true)
    }

    fn load(&self, time: u64) -> Result<Vec<Hold>> {
        let holds = read_json(&self.directory.join("holds.json"))?.unwrap_or_default();
        Ok(active_holds(holds, time, identity))
    }

    fn save(&self, holds: &Vec<Hold>) -> Result<()> {
        write_json(&self.directory.join("holds.json"), holds)
    }

    fn lock(&self) -> Result<fs::File> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.directory.join("admission.lock"))?;
        lock.lock()?;
        Ok(lock)
    }
}

fn validate_text(value: &str, limit: usize) -> Result<String> {
    let value = value.trim();
    if value.is_empty()
        || value.chars().count() > limit
        || value
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(format!(
            "agent and reason must be single lines, at most {limit} characters for this field"
        )
        .into());
    }
    Ok(value.to_owned())
}

#[derive(Debug)]
enum Identity {
    Live(u64),
    Gone,
    Unknown,
}

fn identity(pid: u32) -> Identity {
    if pid == 0 {
        return Identity::Gone;
    }
    // A creation timestamp makes a reused PID a different identity.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return match GetLastError() {
                ERROR_INVALID_PARAMETER => Identity::Gone,
                ERROR_ACCESS_DENIED => Identity::Unknown,
                _ => Identity::Unknown,
            };
        }
        let (mut creation, mut exit, mut kernel, mut user): (FILETIME, _, _, _) =
            (zeroed(), zeroed(), zeroed(), zeroed());
        let mut exit_code = 0;
        let times = GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user);
        let code = GetExitCodeProcess(handle, &mut exit_code);
        CloseHandle(handle);
        if times == 0 || code == 0 {
            return Identity::Unknown;
        }
        if exit.dwHighDateTime != 0 || exit.dwLowDateTime != 0 || exit_code != 259 {
            return Identity::Gone;
        }
        Identity::Live(
            (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime),
        )
    }
}

pub(crate) fn process_alive(pid: u32) -> bool {
    matches!(identity(pid), Identity::Live(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sensors::Gpu;
    use std::sync::{Arc, Barrier};

    fn reading() -> Reading {
        Reading {
            cpu_pct: Some(20.0),
            commit_gb: Some(10.0),
            commit_limit_gb: Some(40.0),
            available_gb: Some(20.0),
            gpu: Some(Gpu {
                used_gb: Some(4.0),
                total_gb: Some(10.0),
                ..Gpu::default()
            }),
            ..Reading::default()
        }
    }

    fn request(agent: &str) -> Request {
        Request {
            kind: Kind::GpuModel,
            agent: agent.into(),
            reason: "test contention".into(),
            minutes: 60,
            pid: None,
            budget: Budget {
                vram_gb: 3.0,
                ram_gb: 1.0,
                cpu_pct: 20.0,
            },
            request_id: None,
        }
    }

    #[test]
    fn admits_under_and_refuses_over_budget() {
        assert!(reasons(Limits::default(), &reading(), request("a").budget).is_empty());
        let mut full = reading();
        full.commit_gb = Some(36.0);
        full.available_gb = Some(4.0);
        full.cpu_pct = Some(70.0);
        let busy = reasons(Limits::default(), &full, request("a").budget);
        assert_eq!(busy.len(), 3);
    }

    #[test]
    fn cpu_build_ignores_a_full_gpu_but_gpu_claims_do_not() {
        let mut gpu_full = reading();
        gpu_full.gpu = Some(Gpu {
            used_gb: Some(9.8),
            total_gb: Some(10.0),
            ..Gpu::default()
        });
        let build = Budget {
            vram_gb: 0.0,
            ram_gb: 1.5,
            cpu_pct: 30.0,
        };
        assert!(reasons(Limits::default(), &gpu_full, build).is_empty());
        let model = reasons(Limits::default(), &gpu_full, request("a").budget);
        assert!(model.iter().any(|r| r.starts_with("VRAM")));
    }

    #[test]
    fn simultaneous_claims_one_winner_and_release() {
        let data = tempfile::tempdir().unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let clients: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|agent| {
                let barrier = barrier.clone();
                let store = Store::new(data.path()).unwrap();
                std::thread::spawn(move || {
                    barrier.wait();
                    store
                        .claim(Limits::default(), &reading(), request(agent))
                        .unwrap()
                })
            })
            .collect();
        let results: Vec<_> = clients.into_iter().map(|t| t.join().unwrap()).collect();
        let hold = results
            .iter()
            .find_map(|r| match r {
                Claim::Held { hold, .. } => Some(hold),
                _ => None,
            })
            .unwrap();
        let busy = results
            .iter()
            .find_map(|r| match r {
                Claim::Busy {
                    reasons, holders, ..
                } => Some((reasons, holders)),
                _ => None,
            })
            .unwrap();
        assert!(busy.0[0].contains("VRAM"));
        assert_eq!(busy.1[0].hold_id, hold.hold_id);
        let store = Store::new(data.path()).unwrap();
        assert!(store.release(&hold.hold_id).unwrap());
        assert!(matches!(
            store
                .claim(Limits::default(), &reading(), request("retry"))
                .unwrap(),
            Claim::Held { .. }
        ));
    }

    #[test]
    fn deadline_pid_exit_and_pid_reuse_expire_holds() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::new(data.path()).unwrap();
        let mut request = request("a");
        request.pid = Some(std::process::id());
        request.minutes = 999;
        let Claim::Held { hold, .. } = store
            .claim_at(Limits::default(), &reading(), request, 100)
            .unwrap()
        else {
            panic!("expected admission");
        };
        assert_eq!(hold.expires_at, 100 + 240 * 60);
        assert_eq!(store.load(hold.expires_at - 1).unwrap().len(), 1);
        assert!(store.load(hold.expires_at).unwrap().is_empty());
        assert!(active_holds(vec![hold.clone()], 101, |_| Identity::Gone).is_empty());
        let other_start = hold.process_start.unwrap() + 1;
        assert!(active_holds(vec![hold], 101, |_| Identity::Live(other_start)).is_empty());
    }

    /// The holder's model is now resident, so the reading already contains its usage.
    fn reading_with_own_model_loaded() -> Reading {
        let mut loaded = reading();
        loaded.gpu = Some(Gpu {
            used_gb: Some(8.0),
            total_gb: Some(10.0),
            ..Gpu::default()
        });
        loaded
    }

    #[test]
    fn renew_extends_a_live_hold_that_a_fresh_claim_would_count_twice() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::new(data.path()).unwrap();
        let mut first = request("copilot");
        first.minutes = 10;
        let Claim::Held { hold, .. } = store
            .claim_at(Limits::default(), &reading(), first, 100)
            .unwrap()
        else {
            panic!("expected admission");
        };
        // A fresh claim against the loaded reading counts the resident model twice and is refused.
        let mut again = request("copilot");
        again.minutes = 10;
        assert!(matches!(
            store
                .claim_at(
                    Limits::default(),
                    &reading_with_own_model_loaded(),
                    again,
                    400
                )
                .unwrap(),
            Claim::Busy { .. }
        ));
        // Renewal keeps the same hold and moves its deadline, with no admission check.
        let renewed = store
            .renew_at(&hold.hold_id, 30, 500)
            .unwrap()
            .expect("live hold renews");
        assert_eq!(renewed.hold_id, hold.hold_id);
        assert_eq!(renewed.expires_at, 500 + 30 * 60);
        assert_eq!(store.load(501).unwrap().len(), 1);
        assert_eq!(
            store
                .renew_at(&hold.hold_id, 999, 600)
                .unwrap()
                .unwrap()
                .expires_at,
            600 + 240 * 60
        );
    }

    #[test]
    fn renew_refuses_expired_unknown_and_zero_minutes() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::new(data.path()).unwrap();
        let mut short = request("a");
        short.minutes = 1;
        let Claim::Held { hold, .. } = store
            .claim_at(Limits::default(), &reading(), short, 100)
            .unwrap()
        else {
            panic!("expected admission");
        };
        assert!(store.renew_at(&hold.hold_id, 0, 120).is_err());
        assert!(store.renew_at("hold:unknown", 10, 120).unwrap().is_none());
        assert!(store.renew_at(&hold.hold_id, 10, 160).unwrap().is_none());
        assert!(store.load(160).unwrap().is_empty());
    }

    #[test]
    fn request_id_is_echoed_and_recorded_on_refusal() {
        let root = tempfile::tempdir().unwrap();
        let slots = root.path().join("slots");
        let store = Store::new(&slots).unwrap();
        let mut first = request("a");
        first.request_id = Some("req-1".into());
        match store
            .claim_at(Limits::default(), &reading(), first, 100)
            .unwrap()
        {
            Claim::Held { request_id, .. } => assert_eq!(request_id.as_deref(), Some("req-1")),
            other => panic!("expected admission, got {other:?}"),
        }
        let mut second = request("b");
        second.request_id = Some("req-2".into());
        match store
            .claim_at(Limits::default(), &reading(), second, 101)
            .unwrap()
        {
            Claim::Busy {
                request_id,
                reasons,
                ..
            } => {
                assert_eq!(request_id.as_deref(), Some("req-2"));
                let notice = crate::notifications::Refusal::read(store.directory.parent().unwrap())
                    .unwrap()
                    .expect("refusal recorded");
                assert_eq!(notice.request_id.as_deref(), Some("req-2"));
                assert_eq!(notice.reasons, reasons);
            }
            other => panic!("expected busy, got {other:?}"),
        }
        let mut bad = request("c");
        bad.request_id = Some("two\nlines".into());
        assert!(
            store
                .claim_at(Limits::default(), &reading(), bad, 102)
                .is_err()
        );
    }
}
