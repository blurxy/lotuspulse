use crate::{Config, GIB, Result, now, read_json, wide, write_json};
use crate::{
    advisors::{DiskAlert, Duplicate, StorageReport, scan_home},
    history::{self, Cause, Event, Recorder},
    mcp_advisor,
    sensors::{GpuProcesses, NativeSensors, Reading},
    slots::{Hold, Store, process_alive},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::mpsc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Power::{
            PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
        },
        SystemServices::POWER_REQUEST_CONTEXT_VERSION,
        Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT},
    },
};

const CLOSED_INTERVAL: Duration = Duration::from_secs(4);
const OPEN_INTERVAL: Duration = Duration::from_secs(1);
const DISCOVERY_INTERVAL: Duration = Duration::from_secs(20);
const MCP_ADVISOR_INTERVAL: Duration = Duration::from_secs(30);
const IDLE_GRACE: Duration = Duration::from_secs(45);
const FRESH_SECS: u64 = 10;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Model {
    pub name: String,
    pub runtime: String,
    pub pid: Option<u32>,
    /// Runner PIDs shared by the Ollama model group when attribution is ambiguous.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ollama_runner_pids: Vec<u32>,
    pub vram_gb: Option<f64>,
    pub expires_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Leader {
    pub pid: u32,
    pub name: String,
    pub cpu_pct: f64,
    pub working_set_gb: f64,
    pub gpu_dedicated_gb: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Activity {
    pub process_sample_at: Option<u64>,
    pub gpu_process_sample_at: Option<u64>,
    #[serde(default)]
    pub gpu_counter_values_rejected: usize,
    pub top_cpu: Vec<Leader>,
    pub top_memory: Vec<Leader>,
    pub top_gpu_memory: Vec<Leader>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct KeepAwake {
    pub active: bool,
    pub active_agent: bool,
    pub holding_slots: bool,
    pub idle_grace: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Snapshot {
    pub sampler_pid: u32,
    pub source: String,
    pub reading: Reading,
    pub sample_age_secs: u64,
    pub activity: Activity,
    pub models: Vec<Model>,
    pub ollama_available: Option<bool>,
    pub holders: Vec<Hold>,
    pub keep_awake: Option<KeepAwake>,
    pub active_events: Vec<Event>,
    pub pressure: Vec<Cause>,
    pub duplicates: Vec<Duplicate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_advisor: Option<mcp_advisor::Report>,
    pub storage: Option<StorageReport>,
    pub disk_alert: DiskAlert,
    pub notice: Option<String>,
}

impl Snapshot {
    pub fn cached(data: &Path) -> Result<Option<Self>> {
        let cache = read_json::<Self>(&data.join("latest.json"))?;
        Ok(cache
            .filter(|cache| {
                cache.source == "tray"
                    && cache.sampler_pid != 0
                    && fresh_sample(cache.reading.sampled_at, now())
                    && process_alive(cache.sampler_pid)
            })
            .map(|mut cache| {
                (
                    cache.reading.cpu_temp_c,
                    cache.reading.cpu_temp_error,
                    cache.reading.cpu_temp_helper_online,
                ) = crate::cpu_temp::read_temperature(data);
                cache
            }))
    }

    pub fn status(data: &Path) -> Result<Self> {
        let mut snapshot = match Self::sampling_source(data)? {
            Some(cache) => cache,
            None => {
                let mut sensors = NativeSensors::new(data)?;
                thread::sleep(Duration::from_millis(275));
                let reading = sensors.read()?;
                let gpu_total = reading.gpu.as_ref().and_then(|gpu| gpu.total_gb);
                let discovery =
                    Discovery::new().refresh(&GpuProcesses::new()?, gpu_total, false)?;
                Self {
                    source: "direct".into(),
                    reading,
                    activity: discovery.activity,
                    models: discovery.models,
                    ollama_available: discovery.ollama_available,
                    disk_alert: read_json(&data.join("disk-alert.json"))?.unwrap_or_default(),
                    ..Self::default()
                }
            }
        };
        snapshot.pressure = history::pressure(&snapshot.reading, &Config::read(data)?);
        snapshot.sample_age_secs = history::age(snapshot.reading.sampled_at);
        snapshot.holders = Store::new(data)?.status()?;
        Ok(snapshot)
    }

    pub fn for_admission(data: &Path) -> Result<Reading> {
        if let Some(cache) = Self::sampling_source(data)? {
            return Ok(cache.reading);
        }
        let mut sensors = NativeSensors::new(data)?;
        thread::sleep(Duration::from_millis(275));
        sensors.read()
    }

    fn sampling_source(data: &Path) -> Result<Option<Self>> {
        if let Some(snapshot) = Self::cached(data)? {
            return Ok(Some(snapshot));
        }
        if crate::instance::Instance::running(data)? || legacy_sampler_running(data)? {
            Err("LotusPulse tray is running. Wait for a fresh sample and retry.".into())
        } else {
            Ok(None)
        }
    }
}

fn fresh_sample(sampled_at: u64, at: u64) -> bool {
    sampled_at != 0
        && at
            .checked_sub(sampled_at)
            .is_some_and(|age| age < FRESH_SECS)
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn cached_sampling_rejects_missing_future_and_ten_second_old_readings() {
        assert!(fresh_sample(100, 100));
        assert!(fresh_sample(100, 109));
        assert!(!fresh_sample(100, 110));
        assert!(!fresh_sample(101, 100));
        assert!(!fresh_sample(0, 0));
    }

    #[test]
    fn running_instance_with_missing_cache_never_selects_direct_sampling() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().canonicalize().unwrap();
        assert!(Snapshot::sampling_source(&data).unwrap().is_none());
        let _tray = crate::instance::Instance::start(&data).unwrap().unwrap();
        assert!(Snapshot::sampling_source(&data).is_err());
    }
}

fn legacy_sampler_running(data: &Path) -> Result<bool> {
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .open(data.join("monitor.lock"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

enum Control {
    Configure(Config),
    Panel(Option<bool>),
    Stop,
}

pub struct Monitor {
    control: mpsc::Sender<Control>,
    snapshots: mpsc::Receiver<Snapshot>,
    worker: Option<JoinHandle<Result<()>>>,
}

impl Monitor {
    pub fn start(data: PathBuf, on_update: impl Fn() + Send + 'static) -> Result<Self> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(data.join("monitor.lock"))?;
        lock.try_lock()
            .map_err(|e| format!("Could not acquire the tray sampler lock: {e}"))?;
        let config = Config::read(&data)?;
        let (control_send, control_receive) = mpsc::channel();
        let (snapshot_send, snapshots) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("LotusPulse sampler".into())
            .spawn(move || {
                let result = run(
                    data,
                    config,
                    lock,
                    control_receive,
                    &snapshot_send,
                    &on_update,
                );
                if let Err(error) = &result {
                    let _ = snapshot_send.try_send(Snapshot {
                        notice: Some(error.to_string()),
                        ..Snapshot::default()
                    });
                    on_update();
                }
                result
            })?;
        Ok(Self {
            control: control_send,
            snapshots,
            worker: Some(worker),
        })
    }

    pub fn panel(&self, details_if_open: Option<bool>) {
        let _ = self.control.send(Control::Panel(details_if_open));
    }
    pub fn latest(&self) -> Option<Snapshot> {
        self.snapshots.try_iter().last()
    }
    pub fn configure(&self, config: Config) {
        let _ = self.control.send(Control::Configure(config));
    }

    pub fn stop(&mut self) -> Result<()> {
        let _ = self.control.send(Control::Stop);
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| "sampler thread panicked")??;
        }
        Ok(())
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn run(
    data: PathBuf,
    mut config: Config,
    _lock: File,
    control: mpsc::Receiver<Control>,
    snapshots: &mpsc::SyncSender<Snapshot>,
    on_update: &impl Fn(),
) -> Result<()> {
    let fleet = crate::fleet::Fleet::start_reported(&data);
    let mut sensors = NativeSensors::new(&data)?;
    let discovery_worker = DiscoveryWorker::new()?;
    let mut discovery = DiscoveryReport::default();
    thread::sleep(Duration::from_millis(275));
    let mut recorder = Recorder::new(&data)?;
    let store = Store::new(&data)?;
    let alert_file = data.join("disk-alert.json");
    let mut alert: DiskAlert = read_json(&alert_file)?.unwrap_or_default();
    let mut awake = PowerRequest::default();
    let mut panel = None;
    let mut last_discovery: Option<Instant> = None;
    let mut last_storage: Option<Instant> = None;
    let mut last_agent_activity: Option<Instant> = None;
    let mut last_awake_needed: Option<Instant> = None;
    let mut storage = None;
    let mut storage_task: Option<JoinHandle<StorageReport>> = None;
    let mut previous_pressure = Vec::new();

    loop {
        let started = Instant::now();
        let reading = sensors.read()?;
        let pressure = history::pressure(&reading, &config);
        let discovery_due = last_discovery.is_none_or(|last| last.elapsed() >= DISCOVERY_INTERVAL)
            || pressure
                .iter()
                .any(|cause| !previous_pressure.contains(cause));
        if discovery_due {
            discovery_worker.request(
                reading.gpu.as_ref().and_then(|gpu| gpu.total_gb),
                panel != Some(false),
            );
            last_discovery = Some(Instant::now());
        }
        if let Some(report) = discovery_worker.latest()? {
            discovery = report;
            if discovery.agent_active {
                last_agent_activity = Some(Instant::now());
            }
        }
        previous_pressure.clone_from(&pressure);
        if storage_task.as_ref().is_some_and(|task| task.is_finished())
            && let Some(task) = storage_task.take()
        {
            storage = task.join().ok();
        }
        if storage_task.is_none()
            && last_storage.is_none_or(|last| last.elapsed() >= Duration::from_secs(1800))
        {
            storage_task = Some(
                thread::Builder::new()
                    .name("LotusPulse storage advisor".into())
                    .spawn(scan_home)?,
            );
            last_storage = Some(Instant::now());
        }

        let holders = store.status()?;
        let agent = last_agent_activity
            .is_some_and(|last| last.elapsed() < DISCOVERY_INTERVAL + CLOSED_INTERVAL);
        let need_awake = agent || !holders.is_empty();
        if need_awake {
            last_awake_needed = Some(Instant::now());
        }
        let grace =
            !need_awake && last_awake_needed.is_some_and(|last| last.elapsed() < IDLE_GRACE);
        let error = awake
            .update(need_awake || grace)
            .err()
            .map(|err| err.to_string());
        let keep_awake = KeepAwake {
            active: !awake.handle.is_null(),
            active_agent: agent,
            holding_slots: !holders.is_empty(),
            idle_grace: grace,
            error,
        };
        let was_low = alert.low;
        let was_armed = alert.last_alert_at;
        let notify_low = reading
            .disk_free_gb
            .is_some_and(|free| alert.observe(free, reading.sampled_at, &config));
        if notify_low
            || was_low != alert.low
            || was_armed != alert.last_alert_at
            || !alert_file.exists()
        {
            write_json(&alert_file, &alert)?;
        }
        recorder.observe(
            &reading,
            (&discovery.activity, &discovery.models),
            &holders,
            &config,
        )?;
        let snapshot = Snapshot {
            sampler_pid: std::process::id(),
            source: "tray".into(),
            sample_age_secs: history::age(reading.sampled_at),
            reading,
            activity: discovery.activity.clone(),
            models: discovery.models.clone(),
            ollama_available: discovery.ollama_available,
            holders,
            keep_awake: Some(keep_awake),
            active_events: recorder.live_events(),
            pressure,
            duplicates: discovery
                .mcp_advisor
                .iter()
                .flat_map(|report| &report.sessions)
                .flat_map(|session| &session.duplicates)
                .cloned()
                .collect(),
            mcp_advisor: discovery.mcp_advisor.clone(),
            storage: storage.clone(),
            disk_alert: alert.clone(),
            notice: None,
        };
        write_json(&data.join("latest.json"), &snapshot)?;
        if let Some(fleet) = &fleet {
            fleet.publish(&snapshot.reading, &snapshot.holders);
        }
        let _ = snapshots.try_send(snapshot);
        on_update();

        let interval = if panel.is_some() {
            OPEN_INTERVAL
        } else {
            Duration::from_secs(config.sample_seconds)
        };
        match control.recv_timeout(interval.saturating_sub(started.elapsed())) {
            Ok(Control::Configure(updated)) => config = updated,
            Ok(Control::Panel(open)) => panel = open,
            Ok(Control::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    drop(awake);
    if let Some(task) = storage_task {
        let _ = task.join();
    }
    recorder.finish()
}

#[derive(Default)]
struct DiscoveryReport {
    activity: Activity,
    models: Vec<Model>,
    agent_active: bool,
    mcp_advisor: Option<mcp_advisor::Report>,
    ollama_available: Option<bool>,
}

struct DiscoveryWorker {
    request: Option<mpsc::SyncSender<(Option<f64>, bool)>>,
    reports: mpsc::Receiver<Result<DiscoveryReport>>,
    thread: Option<JoinHandle<()>>,
}

impl DiscoveryWorker {
    fn new() -> Result<Self> {
        let (request, refresh) = mpsc::sync_channel(1);
        let (publish, reports) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("LotusPulse process discovery".into())
            .spawn(move || {
                let mut discovery = Discovery::new();
                let gpu = match GpuProcesses::new() {
                    Ok(gpu) => gpu,
                    Err(error) => {
                        let _ = publish.send(Err(error));
                        return;
                    }
                };
                while let Ok((gpu_total, run_advisor)) = refresh.recv() {
                    let report = discovery.refresh(&gpu, gpu_total, run_advisor);
                    let failed = report.is_err();
                    if publish.send(report).is_err() || failed {
                        return;
                    }
                }
            })?;
        Ok(Self {
            request: Some(request),
            reports,
            thread: Some(thread),
        })
    }

    fn request(&self, gpu_total: Option<f64>, run_advisor: bool) {
        if let Some(request) = &self.request {
            let _ = request.try_send((gpu_total, run_advisor));
        }
    }

    fn latest(&self) -> Result<Option<DiscoveryReport>> {
        self.reports.try_iter().last().transpose()
    }
}

impl Drop for DiscoveryWorker {
    fn drop(&mut self) {
        self.request.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Discovery {
    system: System,
    http: ureq::Agent,
    mcp_advisor: Option<(Instant, mcp_advisor::Report)>,
}

impl Discovery {
    fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_millis(450)))
            .build();
        Self {
            system: System::new(),
            http: config.into(),
            mcp_advisor: None,
        }
    }

    fn refresh(
        &mut self,
        gpu: &GpuProcesses,
        gpu_total: Option<f64>,
        run_advisor: bool,
    ) -> Result<DiscoveryReport> {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_cmd(UpdateKind::OnlyIfNotSet),
        );
        let time = now();
        let gpu_memory = gpu.gpu_by_pid(gpu_total)?;
        let cpus = thread::available_parallelism().map_or(1.0, |cpus| cpus.get() as f64);
        let mut leaders = Vec::new();
        let mut signature_models = Vec::new();
        let mut agents = HashSet::<Pid>::new();
        let processes = self.system.processes();

        for (pid, process) in processes {
            let name = process.name().to_string_lossy().to_ascii_lowercase();
            let is_script = matches!(
                name.as_str(),
                "node.exe"
                    | "python.exe"
                    | "pythonw.exe"
                    | "uvx.exe"
                    | "pwsh.exe"
                    | "powershell.exe"
                    | "cmd.exe"
                    | "bun.exe"
            );
            let arguments = if is_script {
                process
                    .cmd()
                    .iter()
                    .map(|arg| arg.to_string_lossy().to_ascii_lowercase())
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let contains = |signature: &str| {
                name.contains(signature) || arguments.iter().any(|arg| arg.contains(signature))
            };
            if matches!(
                name.as_str(),
                "claude.exe"
                    | "codex.exe"
                    | "opencode.exe"
                    | "t3.exe"
                    | "t3code.exe"
                    | "t3 code.exe"
            ) || ["claude-code", "codex.js", "opencode", "t3code"]
                .iter()
                .any(|signature| contains(signature))
            {
                agents.insert(*pid);
            }
            let runtime = if contains("llama-server") {
                Some("llama.cpp")
            } else if contains("whisper") {
                Some("Whisper")
            } else if contains("piper.exe") || contains("kokoro-tts") {
                Some("Speech synthesis")
            } else if contains("comfyui") {
                Some("ComfyUI")
            } else {
                None
            };
            let pid_value = pid.as_u32();
            let gpu_dedicated_gb = gpu_memory.values.get(&pid_value).copied();
            if let Some(runtime) = runtime {
                let parent_name = process
                    .parent()
                    .and_then(|pid| processes.get(&pid))
                    .filter(|parent| parent.start_time() <= process.start_time())
                    .map(Process::name);
                signature_models.push(signature_model(
                    runtime,
                    pid_value,
                    gpu_dedicated_gb,
                    parent_name,
                ));
            }
            leaders.push(Leader {
                pid: pid_value,
                name: process
                    .name()
                    .to_string_lossy()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(80)
                    .collect(),
                cpu_pct: f64::from(process.cpu_usage().max(0.0)) / cpus,
                working_set_gb: process.memory() as f64 / GIB,
                gpu_dedicated_gb,
            });
        }
        let agent_active = processes
            .values()
            .any(|process| liveness(process, processes, &agents));
        if run_advisor
            && self
                .mcp_advisor
                .as_ref()
                .is_none_or(|(last, _)| last.elapsed() >= MCP_ADVISOR_INTERVAL)
        {
            self.mcp_advisor = Some((Instant::now(), mcp_advisor::collect(&self.system)));
        }
        let top = |value: fn(&Leader) -> f64| {
            let mut leaders = leaders.clone();
            leaders.retain(|process| value(process) > 0.0);
            leaders.sort_by(|a, b| value(b).total_cmp(&value(a)));
            leaders.truncate(6);
            leaders
        };
        let activity = Activity {
            process_sample_at: Some(time),
            gpu_process_sample_at: gpu.available().then_some(time),
            gpu_counter_values_rejected: gpu_memory.rejected,
            top_cpu: top(|p| p.cpu_pct),
            top_memory: top(|p| p.working_set_gb),
            top_gpu_memory: top(|p| p.gpu_dedicated_gb.unwrap_or_default()),
        };
        let ollama = self.ollama();
        let ollama_available = Some(ollama.is_some());
        let models = merge_models(ollama.unwrap_or_default(), signature_models);
        Ok(DiscoveryReport {
            activity,
            models,
            agent_active,
            mcp_advisor: self.mcp_advisor.as_ref().map(|(_, report)| report.clone()),
            ollama_available,
        })
    }

    fn ollama(&self) -> Option<Vec<Model>> {
        let mut response = self
            .http
            .get(&format!(
                "http://{}:11434/api/ps",
                std::net::Ipv4Addr::LOCALHOST
            ))
            .call()
            .ok()?;
        let running: Running = response
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_json()
            .ok()?;
        Some(
            running
                .models
                .into_iter()
                .take(24)
                .map(|model| Model {
                    name: model
                        .name
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(120)
                        .collect(),
                    runtime: "Ollama".into(),
                    pid: None,
                    ollama_runner_pids: Vec::new(),
                    vram_gb: model.size_vram.map(|v| v as f64 / GIB),
                    expires_at: model.expires_at,
                })
                .collect(),
        )
    }
}

const OLLAMA_RUNNER: &str = "Ollama runner";

fn signature_model(
    name: &str,
    pid: u32,
    vram_gb: Option<f64>,
    parent_name: Option<&OsStr>,
) -> Model {
    let runtime = if name == "llama.cpp"
        && parent_name.is_some_and(|parent| parent.eq_ignore_ascii_case(OsStr::new("ollama.exe")))
    {
        OLLAMA_RUNNER
    } else {
        "process signature"
    };
    Model {
        name: name.into(),
        runtime: runtime.into(),
        pid: Some(pid),
        ollama_runner_pids: Vec::new(),
        vram_gb,
        expires_at: None,
    }
}

fn merge_models(mut models: Vec<Model>, mut signatures: Vec<Model>) -> Vec<Model> {
    if !models.is_empty() {
        let mut runner_pids = Vec::new();
        signatures.retain(|model| {
            if model.runtime == OLLAMA_RUNNER {
                runner_pids.extend(model.pid);
                false
            } else {
                true
            }
        });
        runner_pids.sort_unstable();
        if let ([model], [pid]) = (models.as_mut_slice(), runner_pids.as_slice()) {
            model.pid = Some(*pid);
        } else if !runner_pids.is_empty() {
            // /api/ps supplies no mapping from runner PIDs to individual models.
            for model in &mut models {
                model.ollama_runner_pids.clone_from(&runner_pids);
            }
        }
    }
    models.extend(signatures);
    models.truncate(32);
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ollama_model(name: &str) -> Model {
        Model {
            name: name.into(),
            runtime: "Ollama".into(),
            pid: None,
            ollama_runner_pids: Vec::new(),
            vram_gb: Some(8.0),
            expires_at: None,
        }
    }

    #[test]
    fn merges_ollama_child_runner() {
        let runner = signature_model("llama.cpp", 42, Some(9.0), Some(OsStr::new("Ollama.exe")));
        let models = merge_models(vec![ollama_model("qwen")], vec![runner]);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].name, "qwen");
        assert_eq!(models[0].pid, Some(42));
        assert_eq!(models[0].vram_gb, Some(8.0));
    }

    #[test]
    fn keeps_standalone_llama_server() {
        let runner = signature_model("llama.cpp", 42, Some(9.0), Some(OsStr::new("pwsh.exe")));
        let models = merge_models(vec![ollama_model("qwen")], vec![runner]);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].pid, None);
        assert_eq!(models[1].runtime, "process signature");
        assert_eq!(models[1].pid, Some(42));
    }

    #[test]
    fn keeps_ollama_runner_without_api_models() {
        let runner = signature_model("llama.cpp", 42, Some(9.0), Some(OsStr::new("ollama.exe")));
        let models = merge_models(Vec::new(), vec![runner]);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].runtime, "Ollama runner");
        assert_eq!(models[0].pid, Some(42));
        assert_eq!(models[0].vram_gb, Some(9.0));
    }

    #[test]
    fn records_shared_runner_pids_for_multiple_ollama_models() {
        let parent = Some(OsStr::new("ollama.exe"));
        let models = merge_models(
            vec![ollama_model("qwen"), ollama_model("gemma")],
            vec![
                signature_model("llama.cpp", 43, None, parent),
                signature_model("llama.cpp", 42, None, parent),
            ],
        );
        assert_eq!(models.len(), 2);
        for model in models {
            assert_eq!(model.pid, None);
            assert_eq!(model.ollama_runner_pids, [42, 43]);
        }
    }
}

fn liveness(
    process: &Process,
    processes: &std::collections::HashMap<Pid, Process>,
    agents: &HashSet<Pid>,
) -> bool {
    if process.cpu_usage() < 0.15 {
        return false;
    }
    let mut current = Some(process);
    for _ in 0..24 {
        let Some(process) = current else {
            return false;
        };
        if agents.contains(&process.pid()) {
            return true;
        }
        current = process
            .parent()
            .and_then(|parent| processes.get(&parent))
            .filter(|parent| parent.start_time() <= process.start_time());
    }
    false
}

#[derive(Deserialize)]
struct Running {
    models: Vec<RunningModel>,
}

#[derive(Deserialize)]
struct RunningModel {
    name: String,
    size_vram: Option<u64>,
    expires_at: Option<String>,
}

struct PowerRequest {
    handle: HANDLE,
}

impl Default for PowerRequest {
    fn default() -> Self {
        Self { handle: null_mut() }
    }
}

impl PowerRequest {
    fn update(&mut self, active: bool) -> std::io::Result<()> {
        if active && self.handle.is_null() {
            let mut reason = wide("LotusPulse is monitoring an active agent or resource hold");
            let mut context = REASON_CONTEXT {
                Version: POWER_REQUEST_CONTEXT_VERSION,
                Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                ..unsafe { std::mem::zeroed() }
            };
            context.Reason.SimpleReasonString = reason.as_mut_ptr();
            let handle = unsafe { PowerCreateRequest(&context) };
            if handle == INVALID_HANDLE_VALUE || handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            if unsafe { PowerSetRequest(handle, PowerRequestSystemRequired) } == 0 {
                let error = std::io::Error::last_os_error();
                unsafe {
                    CloseHandle(handle);
                }
                return Err(error);
            }
            self.handle = handle;
        } else if !active {
            self.clear();
        }
        Ok(())
    }

    fn clear(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                PowerClearRequest(self.handle, PowerRequestSystemRequired);
                CloseHandle(self.handle);
            }
            self.handle = null_mut();
        }
    }
}

impl Drop for PowerRequest {
    fn drop(&mut self) {
        self.clear();
    }
}
