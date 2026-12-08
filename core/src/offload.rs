use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const PROBE: &str = "LC_ALL=C awk '$1 == \"MemAvailable:\" {mem=$2} FNR == 1 && NF == 5 {load=$1} END {if (mem && load != \"\") print mem, load; else exit 1}' /proc/meminfo /proc/loadavg";
const DEADLINE: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub name: String,
    #[serde(rename = "sshHost")]
    pub ssh_host: String,
    #[serde(default, rename = "approvedHost")]
    pub approved_host: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Job {
    Ffmpeg,
    Node,
    Python,
    GpuModel,
    HeavyBuild,
    Other,
}

impl Job {
    fn light(self) -> bool {
        matches!(self, Self::Ffmpeg | Self::Node | Self::Python)
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct RemoteLoad {
    pub available_gb: f64,
    pub load_1m: f64,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub decision: &'static str,
    pub reason: &'static str,
    pub target: Option<Target>,
    pub remote_load: Option<RemoteLoad>,
    pub checked_at: Option<u64>,
}

impl Check {
    fn local(reason: &'static str) -> Self {
        Self {
            decision: "local",
            reason,
            target: None,
            remote_load: None,
            checked_at: None,
        }
    }
}

fn is_approved(destination: &str, approved: Option<&str>) -> bool {
    let (user, host) = destination.rsplit_once('@').unwrap_or(("", destination));
    let valid = |s: &str| {
        !s.starts_with('-')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    valid(user)
        && (!destination.contains('@') || !user.is_empty())
        && valid(host)
        && !host.is_empty()
        && approved.is_some_and(|pin| host.eq_ignore_ascii_case(pin))
}

pub fn check(target: Option<&Target>, job: Job, portable: bool, trading_data: bool) -> Check {
    gate(target, job, portable, trading_data, run_probe)
}

fn gate(
    target: Option<&Target>,
    job: Job,
    portable: bool,
    trading_data: bool,
    probe: impl FnOnce(&Target) -> Option<RemoteLoad>,
) -> Check {
    if !job.light() || !portable || trading_data {
        return Check::local("Only light, portable CPU work without trading data is eligible.");
    }
    let Some(target) = target else {
        return Check::local("Offload has no configured CPU host.");
    };
    if !is_approved(&target.ssh_host, target.approved_host.as_deref()) {
        return Check::local("The destination must match the explicitly approved SSH host.");
    }
    let metrics = probe(target);
    let result = match metrics {
        Some(load) if load.available_gb >= 4.0 && load.load_1m < 8.0 => Check {
            decision: "offload",
            reason: "Current CPU host headroom meets the gate.",
            target: None,
            remote_load: None,
            checked_at: None,
        },
        Some(_) => Check::local(
            "The CPU host requires at least 4 GiB available and 1-minute load below 8.",
        ),
        None => Check::local("Batch SSH failed, timed out, or returned invalid metrics."),
    };
    Check {
        target: Some(target.clone()),
        remote_load: metrics,
        checked_at: Some(crate::now()),
        ..result
    }
}

fn parse_metrics(output: &[u8]) -> Option<RemoteLoad> {
    let mut fields = std::str::from_utf8(output).ok()?.split_whitespace();
    let available_kib: u64 = fields.next()?.parse().ok()?;
    let load_1m: f64 = fields.next()?.parse().ok()?;
    if fields.next().is_some() || !load_1m.is_finite() || load_1m < 0.0 {
        return None;
    }
    Some(RemoteLoad {
        available_gb: available_kib as f64 / 1_048_576.0,
        load_1m,
    })
}

fn run_probe(target: &Target) -> Option<RemoteLoad> {
    let deadline = Instant::now() + DEADLINE;
    let ssh = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32/OpenSSH/ssh.exe");
    let mut child = Command::new(ssh)
        .args([
            "-n",
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=3",
            "-o",
            "ConnectionAttempts=1",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "PermitLocalCommand=no",
            "-o",
            "ProxyCommand=none",
            "-o",
            "ClearAllForwardings=yes",
            "--",
            &target.ssh_host,
            PROBE,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn()
        .ok()?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result: io::Result<_> = stdout
            .take(4097)
            .read_to_end(&mut bytes)
            .map(|n| (n, bytes));
        let _ = send.send(result);
    });
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => {
                let (size, bytes) = receive
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .ok()?
                    .ok()?;
                return (status.success() && size <= 4096)
                    .then(|| parse_metrics(&bytes))
                    .flatten();
            }
            Ok(None) => std::thread::sleep(
                Duration::from_millis(20).min(deadline.saturating_duration_since(Instant::now())),
            ),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_network_if_disabled_invalid_or_ineligible() {
        let unused = |_: &Target| panic!("must not probe");
        let target = Target {
            name: "CPU host".into(),
            ssh_host: "worker".into(),
            approved_host: Some("worker".into()),
        };
        assert!(!is_approved("worker", None));
        assert!(!is_approved("other", Some("worker")));
        let invalid = Target {
            ssh_host: "-oProxyCommand=bad@worker".into(),
            ..target.clone()
        };
        assert_eq!(
            gate(None, Job::Python, true, false, unused).decision,
            "local"
        );
        assert_eq!(
            gate(Some(&invalid), Job::Python, true, false, unused).decision,
            "local"
        );
        assert_eq!(
            gate(Some(&target), Job::GpuModel, true, false, unused).decision,
            "local"
        );
        assert_eq!(
            gate(Some(&target), Job::Ffmpeg, true, true, unused).decision,
            "local"
        );
        assert_eq!(
            gate(Some(&target), Job::Node, false, false, unused).decision,
            "local"
        );
    }

    #[test]
    fn live_gate_requires_both_limits_and_valid_probe() {
        let target = Target {
            name: "CPU host".into(),
            ssh_host: "worker".into(),
            approved_host: Some("worker".into()),
        };
        let check = |metrics| gate(Some(&target), Job::Ffmpeg, true, false, |_| metrics).decision;
        assert_eq!(check(parse_metrics(b"4194304 7.99\n")), "offload");
        assert_eq!(check(parse_metrics(b"4194303 7.99")), "local");
        assert_eq!(check(parse_metrics(b"4194304 8.00")), "local");
        assert_eq!(check(parse_metrics(b"4194304 NaN")), "local");
        assert_eq!(check(parse_metrics(b"reauthenticate")), "local");
        assert_eq!(check(None), "local");
    }
}
