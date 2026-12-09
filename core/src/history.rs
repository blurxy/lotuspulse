use crate::monitor::{Activity, Model};
use crate::sensors::Reading;
use crate::slots::Hold;
use crate::{Config, Result, now};
use chrono::{DateTime, Local, NaiveDateTime, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

const EVENT_BYTES: u64 = 2 * 1024 * 1024;
const MINUTE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    GpuHeat,
    CpuHeat,
    CommitPressure,
    VramPressure,
    LowRam,
}

impl Cause {
    pub fn label(self) -> &'static str {
        match self {
            Self::GpuHeat => "GPU heat",
            Self::CpuHeat => "CPU heat",
            Self::CommitPressure => "Memory commit pressure",
            Self::VramPressure => "VRAM pressure",
            Self::LowRam => "Low available RAM",
        }
    }
}

fn metrics(reading: &Reading, config: &Config) -> [(Cause, Option<f64>, f64, f64); 5] {
    let limits = config.limits;
    let gpu = reading.gpu.as_ref();
    let vram = gpu
        .and_then(|gpu| gpu.used_gb.zip(gpu.total_gb))
        .filter(|(_, total)| *total > 0.0)
        .map(|(used, total)| used / total * 100.0);
    [
        (Cause::CpuHeat, reading.cpu_temp_c, config.cpu_heat_c, 4.0),
        (
            Cause::GpuHeat,
            gpu.and_then(|gpu| gpu.temp_c),
            config.gpu_heat_c,
            4.0,
        ),
        (
            Cause::CommitPressure,
            reading.commit_pct,
            limits.commit_pct,
            3.0,
        ),
        (Cause::VramPressure, vram, limits.vram_pct, 3.0),
        // Negation keeps greater values consistently closer to exhaustion.
        (
            Cause::LowRam,
            reading.available_gb.map(|free| -free),
            -limits.free_ram_gb,
            0.5,
        ),
    ]
}

pub fn pressure(reading: &Reading, config: &Config) -> Vec<Cause> {
    metrics(reading, config)
        .into_iter()
        .filter_map(|(cause, value, limit, _)| value.filter(|v| *v >= limit).map(|_| cause))
        .collect()
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Event {
    pub cause: Cause,
    pub start: u64,
    pub end: u64,
    pub active: bool,
    pub peak_at: u64,
    pub peak: Reading,
    pub activity: Activity,
    pub models: Vec<Model>,
    pub holders: Vec<Hold>,
    severity: f64,
}

impl Event {
    fn distance(&self, target: u64) -> u64 {
        target.abs_diff(target.clamp(self.start, self.end))
    }
}

pub struct Recorder {
    directory: PathBuf,
    active: BTreeMap<Cause, Event>,
    minute: Option<Minute>,
    last_active_write: u64,
}

impl Recorder {
    pub fn new(data: &Path) -> Result<Self> {
        fs::create_dir_all(data.join("minutes"))?;
        Ok(Self {
            directory: data.to_owned(),
            active: BTreeMap::new(),
            minute: None,
            last_active_write: 0,
        })
    }

    pub fn live_events(&self) -> Vec<Event> {
        self.active.values().cloned().collect()
    }

    pub fn observe(
        &mut self,
        reading: &Reading,
        detail: (&Activity, &[Model]),
        holds: &[Hold],
        config: &Config,
    ) -> Result<()> {
        let time = reading.sampled_at;
        let event_file = self.directory.join("heatlog.jsonl");
        for (cause, value, limit, margin) in metrics(reading, config) {
            let Some(value) = value else {
                if cause == Cause::CpuHeat
                    && let Some(mut event) = self.active.remove(&cause)
                {
                    event.active = false;
                    append(&event_file, &event, EVENT_BYTES)?;
                }
                continue;
            };
            if let Some(event) = self.active.get_mut(&cause) {
                event.end = time;
                if value < limit - margin {
                    event.active = false;
                    append(&event_file, event, EVENT_BYTES)?;
                    self.active.remove(&cause);
                } else if value > event.severity {
                    *event = Event {
                        end: time,
                        peak_at: time,
                        peak: reading.clone(),
                        activity: detail.0.clone(),
                        models: detail.1.to_vec(),
                        holders: holds.to_vec(),
                        severity: value,
                        ..event.clone()
                    };
                } else if let Some(next_sample) = detail.0.process_sample_at
                    && event.activity.process_sample_at.is_none_or(|previous| {
                        event.peak_at.abs_diff(next_sample) < event.peak_at.abs_diff(previous)
                    })
                {
                    event.activity = detail.0.clone();
                    event.models = detail.1.to_vec();
                }
            } else if value >= limit {
                let event = Event {
                    cause,
                    start: time,
                    end: time,
                    active: true,
                    peak_at: time,
                    peak: reading.clone(),
                    activity: detail.0.clone(),
                    models: detail.1.to_vec(),
                    holders: holds.to_vec(),
                    severity: value,
                };
                append(&event_file, &event, EVENT_BYTES)?;
                self.active.insert(cause, event);
            }
        }
        if time.saturating_sub(self.last_active_write) >= 60 {
            for event in self.active.values() {
                append(&event_file, event, EVENT_BYTES)?;
            }
            self.last_active_write = time;
        }
        let bucket = time - time % 60;
        if self
            .minute
            .as_ref()
            .is_some_and(|minute| minute.at != bucket)
        {
            self.flush_minute()?;
        }
        self.minute
            .get_or_insert_with(|| Minute {
                at: bucket,
                ..Minute::default()
            })
            .observe(reading);
        Ok(())
    }

    fn flush_minute(&mut self) -> Result<()> {
        if let Some(minute) = &self.minute {
            append(
                &self.directory.join("minutes/readings.jsonl"),
                minute,
                MINUTE_BYTES,
            )?;
        }
        self.minute = None;
        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        for event in self.active.values() {
            append(&self.directory.join("heatlog.jsonl"), event, EVENT_BYTES)?;
        }
        self.flush_minute()
    }
}

#[derive(Default, Serialize)]
struct Minute {
    at: u64,
    samples: u32,
    peak_cpu_pct: Option<f64>,
    peak_gpu_temp_c: Option<f64>,
    peak_gpu_w: Option<f64>,
    peak_vram_gb: Option<f64>,
    peak_commit_pct: Option<f64>,
    min_ram_available_gb: Option<f64>,
}

impl Minute {
    fn observe(&mut self, r: &Reading) {
        let max = |a: Option<f64>, b: Option<f64>| a.into_iter().chain(b).reduce(f64::max);
        self.samples += 1;
        self.peak_cpu_pct = max(self.peak_cpu_pct, r.cpu_pct);
        self.peak_commit_pct = max(self.peak_commit_pct, r.commit_pct);
        self.min_ram_available_gb = self
            .min_ram_available_gb
            .into_iter()
            .chain(r.available_gb)
            .reduce(f64::min);
        if let Some(gpu) = &r.gpu {
            self.peak_gpu_temp_c = max(self.peak_gpu_temp_c, gpu.temp_c);
            self.peak_gpu_w = max(self.peak_gpu_w, gpu.power_w);
            self.peak_vram_gb = max(self.peak_vram_gb, gpu.used_gb);
        }
    }
}

fn append(path: &Path, record: &impl Serialize, cap: u64) -> Result<()> {
    let mut bytes = serde_json::to_vec(record)?;
    bytes.push(b'\n');
    if bytes.len() as u64 > cap {
        return Err("history record exceeds rotation cap".into());
    }
    if path
        .metadata()
        .is_ok_and(|file| file.len() + bytes.len() as u64 > cap)
    {
        let archive = path.with_extension("jsonl.1");
        match fs::remove_file(&archive) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        fs::rename(path, archive)?;
    }
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?
        .write_all(&bytes)?;
    Ok(())
}

fn lines<T: DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes
            .split(|b| *b == b'\n')
            .filter_map(|line| serde_json::from_slice(line).ok())
            .collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

pub fn nearest(data: &Path, live: Vec<Event>, input: Option<&str>) -> Result<Option<Event>> {
    let events = lines::<Event>(&data.join("heatlog.jsonl.1"))?
        .into_iter()
        .chain(lines::<Event>(&data.join("heatlog.jsonl"))?)
        .chain(live);
    let mut events: Vec<_> = events.collect();
    let mut seen = BTreeSet::new();
    events.reverse();
    let unique = events
        .into_iter()
        .filter(|event| seen.insert((event.cause, event.start)));
    Ok(match input {
        Some(input) => {
            let target = parse_time(input)?;
            unique.min_by_key(|event| (event.distance(target), std::cmp::Reverse(event.end)))
        }
        None => unique.max_by_key(|event| (event.end, event.peak_at)),
    })
}

fn parse_time(input: &str) -> Result<u64> {
    if let Ok(timestamp) = input.parse::<u64>() {
        return Ok(timestamp);
    }
    if let Ok(timestamp) = DateTime::parse_from_rfc3339(input) {
        return Ok(timestamp.timestamp().try_into()?);
    }
    let local = NaiveDateTime::parse_from_str(input, "%Y-%m-%d %H:%M:%S")
        .ok()
        .or_else(|| {
            let time = NaiveTime::parse_from_str(input, "%H:%M").ok()?;
            Some(Local::now().date_naive().and_time(time))
        });
    local
        .and_then(|date| Local.from_local_datetime(&date).single())
        .and_then(|date| u64::try_from(date.timestamp()).ok())
        .ok_or_else(|| {
            "use HH:mm, YYYY-MM-DD HH:mm:ss, an ISO 8601 offset timestamp, or Unix seconds".into()
        })
}

pub fn age(sampled_at: u64) -> u64 {
    now().saturating_sub(sampled_at)
}
