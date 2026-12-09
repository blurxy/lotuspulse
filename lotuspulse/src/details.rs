use crate::{
    connect::Client,
    metric,
    panels::{Action, Line, Tone},
};
use lotuspulse_core::{
    Result,
    history::Event,
    monitor::{Model, Snapshot},
    slots::Store,
    wide,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    ptr::null,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

pub fn heat_log(data: &Path) -> Option<PathBuf> {
    ["heatlog.jsonl", "heatlog.jsonl.1"]
        .into_iter()
        .map(|file| data.join(file))
        .find(|file| file.is_file())
}

pub fn cpu_script() -> Option<PathBuf> {
    let script = std::env::current_exe()
        .ok()?
        .parent()?
        .join(r"scripts\install-cputemp-task.ps1");
    script.is_file().then_some(script)
}

fn can_unload(model: &Model, available: Option<bool>) -> bool {
    available == Some(true)
        && model.runtime == "Ollama"
        && model.pid.is_none()
        && !model.name.is_empty()
}

fn client_for(agent: &str) -> Option<Client> {
    match agent {
        "Claude" => Some(Client::Claude),
        "Codex" => Some(Client::Codex),
        "OpenCode" => Some(Client::OpenCode),
        "T3" => Some(Client::T3),
        _ => None,
    }
}

pub fn lines(
    s: &Snapshot,
    replay: Option<&Event>,
    log_exists: bool,
    has_cpu_setup: bool,
) -> Vec<Line> {
    let m = |value| metric(value, 1);
    let r = &s.reading;
    let data = Line::new("LotusPulse files", "Settings, samples and event history").button(
        "Open folder",
        "Open the LotusPulse data directory.",
        Action::DataFolder,
    );
    let mut lines = Vec::new();
    if let Some(notice) = &s.notice {
        return vec![Line::new("Sampler stopped", notice).tone(Tone::Error), data];
    }
    if r.sampled_at == 0 {
        return vec![Line::new("Waiting for the first sensor sample", ""), data];
    }
    let gpu = r.gpu.as_ref();
    if !s.holders.is_empty() {
        lines.push(Line::section("Resource holds"));
    }
    for hold in &s.holders {
        let minutes = hold.expires_at.saturating_sub(r.sampled_at).div_ceil(60);
        lines.push(
            Line::new(
                format!("{} · {} min left", hold.agent, minutes),
                format!(
                    "{:.1} GiB VRAM  ·  {:.1} GiB RAM  ·  {:.1}% CPU  ·  {}",
                    hold.budget.vram_gb, hold.budget.ram_gb, hold.budget.cpu_pct, hold.reason
                ),
            )
            .button(
                "Release",
                "Release this resource reservation. Live holds ask for confirmation.",
                Action::Release(hold.hold_id.clone()),
            ),
        );
    }
    lines.push(Line::section("Hardware"));
    lines.push(Line::new(
        "CPU package",
        if let Some(temp) = r.cpu_temp_c {
            format!(
                "{temp:.1} °C  ·  {}%  ·  {} MHz",
                m(r.cpu_pct),
                metric(r.cpu_mhz, 0)
            )
        } else {
            r.cpu_temp_error.clone().unwrap_or_else(|| {
                format!("No recent temperature sample  ·  {}% CPU", m(r.cpu_pct))
            })
        },
    ));
    if r.cpu_temp_c.is_none() && has_cpu_setup {
        let cpu = lines.pop().unwrap();
        lines.push(cpu.tone(Tone::Warning).button(
            "Set up",
            "Run the CPU temperature setup with a Windows UAC prompt.",
            Action::CpuSetup,
        ));
    }
    if let Some(plan) = &r.power_plan {
        lines.push(Line::new("Power plan", plan));
    }
    lines.push(Line::new(
        gpu.and_then(|g| g.name.as_deref()).unwrap_or("GPU"),
        format!(
            "{} °C  ·  {} W  ·  {}% utilization",
            m(gpu.and_then(|g| g.temp_c)),
            m(gpu.and_then(|g| g.power_w)),
            m(gpu.and_then(|g| g.utilization_pct)),
        ),
    ));
    lines.push(Line::new(
        "Memory",
        format!(
            "{} GiB RAM free  ·  {}% commit  ·  {} GiB VRAM used",
            m(r.available_gb),
            m(r.commit_pct),
            m(gpu.and_then(|g| g.used_gb)),
        ),
    ));
    lines.push(Line::new(
        r.disk_volume.as_str(),
        format!(
            "{} / {} GiB free  ·  {} MB/s",
            m(r.disk_free_gb),
            m(r.disk_total_gb),
            m(r.disk_mb_s),
        ),
    ));
    if s.disk_alert.low {
        let disk = lines.pop().unwrap();
        lines.push(disk.tone(Tone::Warning).button(
            "Storage settings",
            "Open Windows Storage settings.",
            Action::Storage,
        ));
    }

    lines.push(Line::section("Heat and pressure"));
    let event = s
        .active_events
        .iter()
        .chain(replay)
        .max_by_key(|e| (e.end, e.peak_at));
    let mut heat = match event {
        Some(event) => {
            let time = chrono::DateTime::from_timestamp(event.peak_at as i64, 0)
                .map(|time| {
                    time.with_timezone(&chrono::Local)
                        .format("%H:%M:%S")
                        .to_string()
                })
                .unwrap_or_default();
            Line::new(
                event.cause.label(),
                format!(
                    "Peak at {time}  ·  {} s  ·  {}% commit",
                    event.end.saturating_sub(event.start),
                    m(event.peak.commit_pct)
                ),
            )
        }
        None => Line::new("No pressure events recorded", ""),
    };
    if log_exists {
        heat = heat.button(
            "Heat log",
            "Open the recorded heat and pressure events.",
            Action::HeatLog,
        );
    }
    lines.push(heat);
    if let Some(event) = event {
        if let Some(top) = event.activity.top_memory.first() {
            lines.push(Line::new(
                "Largest process at peak",
                format!("{}  ·  {:.2} GiB", top.name, top.working_set_gb),
            ));
        }
        for model in &event.models {
            lines.push(Line::new(
                &model.name,
                format!("{} GiB VRAM at peak", m(model.vram_gb)),
            ));
        }
    }
    for cause in &s.pressure {
        lines.push(Line::new(cause.label(), "Active now").tone(Tone::Warning));
    }

    if let Some(awake) = &s.keep_awake {
        let state = if awake.error.is_some() {
            "Windows power request failed"
        } else if !awake.active {
            "Idle"
        } else if awake.holding_slots && awake.active_agent {
            "On · holds and agent activity"
        } else if awake.holding_slots {
            "On · active holds"
        } else if awake.active_agent {
            "On · agent activity"
        } else if awake.idle_grace {
            "On · idle grace"
        } else {
            "On"
        };
        lines.push(Line::new("Keep awake", state));
    }

    if !s.models.is_empty() || s.ollama_available == Some(false) {
        lines.push(Line::section("Loaded models"));
    }
    if s.ollama_available == Some(false) {
        lines.push(Line::new("Ollama status unavailable", "").tone(Tone::Muted));
    }
    for model in &s.models {
        let mut line = Line::new(
            &model.name,
            format!("{}  ·  {} GiB VRAM", model.runtime, m(model.vram_gb)),
        );
        if can_unload(model, s.ollama_available) {
            line = line.button(
                "Unload",
                "Ask Ollama to unload this model. Confirmation required.",
                Action::Unload(model.name.clone()),
            );
        }
        lines.push(line);
    }

    lines.push(Line::section("MCP advisor"));
    if let Some(report) = &s.mcp_advisor {
        if report.servers.is_empty() {
            lines.push(Line::new("No recognized MCP server processes", ""));
        }
        for session in &report.sessions {
            lines.push(Line::new(
                format!("{} · PID {}", session.agent, session.pid),
                format!(
                    "{} processes  ·  {:.1} MiB working set",
                    session.total.processes,
                    session.total.working_set_gb * 1024.0,
                ),
            ));
            for duplicate in &session.duplicates {
                let mut row = Line::new(
                    &duplicate.server,
                    format!(
                        "Likely duplicate  ·  {} identical launches",
                        duplicate.instances
                    ),
                )
                .tone(Tone::Warning);
                if let Some(client) = client_for(&session.agent) {
                    row = if duplicate.server == "lotuspulse-mcp" {
                        row.button(
                            "Fix",
                            "Review LotusPulse only for this client in Connect AI apps.",
                            Action::Fix(client),
                        )
                    } else {
                        row.button(
                            "Show config",
                            "Open the detected client’s user config folder.",
                            Action::Config(client),
                        )
                    };
                }
                lines.push(row);
            }
        }
        if let Some(total) = &report.unattributed {
            lines.push(Line::new(
                "Owner unavailable",
                format!(
                    "{} processes  ·  {:.1} MiB working set",
                    total.processes,
                    total.working_set_gb * 1024.0
                ),
            ));
        }
        if !report.servers.is_empty() {
            lines.push(Line::section("MCP working set by server"));
        }
        for server in &report.servers {
            lines.push(Line::new(
                &server.server,
                format!(
                    "{} processes  ·  {:.1} MiB",
                    server.processes,
                    server.working_set_gb * 1024.0
                ),
            ));
        }
    } else {
        lines.push(Line::new("Waiting for the next advisor sample", "").tone(Tone::Muted));
    }
    lines.push(Line::section("Storage and logs"));
    if let Some(storage) = &s.storage {
        if storage.partial {
            lines.push(Line::new("Partial scan · sizes are lower bounds", "").tone(Tone::Muted));
        }
        for folder in &storage.folders {
            lines.push(Line::new(
                &folder.path,
                format!("{:.2} GiB", folder.estimated_gb),
            ));
        }
    } else {
        lines.push(Line::new("Scanning folder sizes…", "").tone(Tone::Muted));
    }
    lines.push(data);
    if !r.unavailable.is_empty() {
        lines.push(Line::section("Unavailable counters"));
        lines.extend(r.unavailable.iter().map(|warning| Line::new(warning, "")));
    }
    lines
}

pub fn hold_present(data: &Path, id: &str) -> Result<bool> {
    Ok(Store::new(data)?
        .status()?
        .iter()
        .any(|hold| hold.hold_id == id))
}

pub fn unload(name: &str) -> Result<()> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(4)))
        .proxy(None)
        .build()
        .new_agent();
    let mut models = agent
        .get("http://127.0.0.1:11434/api/ps")
        .call()
        .map_err(|_| "Ollama did not answer.")?;
    let models: Value = models
        .body_mut()
        .with_config()
        .limit(256 * 1024)
        .read_json()
        .map_err(|_| "Ollama returned an invalid model list.")?;
    let loaded = models
        .get("models")
        .and_then(Value::as_array)
        .is_some_and(|models| {
            models
                .iter()
                .any(|model| model.get("name").and_then(Value::as_str) == Some(name))
        });
    if !loaded {
        return Err("This model is no longer loaded.".into());
    }
    agent
        .post("http://127.0.0.1:11434/api/generate")
        .send_json(json!({"model":name,"keep_alive":0,"stream":false}))
        .map_err(|_| "Ollama could not unload this model.")?;
    Ok(())
}

pub fn open(hwnd: HWND, verb: &str, file: &str, args: Option<&str>) -> Result<()> {
    let args = args.map(wide);
    let result = unsafe {
        ShellExecuteW(
            hwnd,
            wide(verb).as_ptr(),
            wide(file).as_ptr(),
            args.as_ref().map_or(null(), |v| v.as_ptr()),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        Err("Windows could not open this item.".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lotuspulse_core::{
        advisors::Duplicate,
        mcp_advisor::{Report, Session, Total},
    };

    fn actions(snapshot: &Snapshot, log: bool, setup: bool) -> Vec<Action> {
        lines(snapshot, None, log, setup)
            .into_iter()
            .filter_map(|line| line.button.map(|button| button.action))
            .collect()
    }

    fn model(runtime: &str) -> Model {
        Model {
            name: "test-model".into(),
            runtime: runtime.into(),
            pid: None,
            ollama_runner_pids: Vec::new(),
            vram_gb: None,
            expires_at: None,
        }
    }

    #[test]
    fn actions_follow_live_conditions_and_only_lotuspulse_has_fix() {
        let mut snapshot = Snapshot::default();
        assert_eq!(actions(&snapshot, true, true), vec![Action::DataFolder]);
        snapshot.reading.sampled_at = 1;
        assert_eq!(actions(&snapshot, false, false), vec![Action::DataFolder]);
        snapshot.disk_alert.low = true;
        snapshot.models = vec![model("Ollama"), model("llama.cpp")];
        snapshot.ollama_available = Some(true);
        snapshot.mcp_advisor = Some(Report {
            sessions: vec![Session {
                agent: "Codex".into(),
                pid: 45,
                total: Total::default(),
                duplicates: ["lotuspulse-mcp", "other"]
                    .into_iter()
                    .map(|name| Duplicate {
                        server: name.into(),
                        instances: 2,
                        working_set_gb: 1.0,
                    })
                    .collect(),
            }],
            ..Report::default()
        });
        assert_eq!(
            actions(&snapshot, true, true),
            vec![
                Action::CpuSetup,
                Action::Storage,
                Action::HeatLog,
                Action::Unload("test-model".into()),
                Action::Fix(Client::Codex),
                Action::Config(Client::Codex),
                Action::DataFolder,
            ]
        );
        snapshot.holders = serde_json::from_value(json!([{
            "hold_id":"test-hold", "kind":"heavy_build", "agent":"building",
            "reason":"test", "expires_at":61, "claimed_at":1, "pid":null,
            "budget":{"vram_gb":0,"ram_gb":0,"cpu_pct":1}
        }]))
        .unwrap();
        snapshot.reading.cpu_temp_c = Some(62.0);
        snapshot.ollama_available = Some(false);
        let actual = actions(&snapshot, true, true);
        assert!(actual.contains(&Action::Release("test-hold".into())));
        assert!(!actual.contains(&Action::CpuSetup));
        assert!(!actual.contains(&Action::Unload("test-model".into())));
    }
}
