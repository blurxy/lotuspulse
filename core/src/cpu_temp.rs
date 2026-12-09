use crate::{
    Result, now, read_json,
    ryzen::{Metrics, StageError, TemperatureSource},
    sensors::CpuTemperatureProvider,
    write_json,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod windows;
pub use windows::SampleDirectory;

const FILE: &str = "cpu_temp.json";
const SOURCE: &str = "amd-ryzen-master-sdk";
const PACKAGE_SOURCE: &str = "amd-ryzen-master-sdk-package";
const CORE_SOURCE: &str = "amd-ryzen-master-sdk-hottest-core";
const VERSION: &str = "3.1.1.5478";

#[derive(Deserialize, Serialize)]
pub struct Sample {
    cpu_temp_c: Option<f64>,
    sampled_at: u64,
    source: String,
    sdk_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_package_power_w: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_peak_clock_mhz: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Sample {
    pub fn new(reading: std::result::Result<Metrics, StageError>) -> Self {
        let mut sample = Self {
            cpu_temp_c: None,
            sampled_at: now(),
            source: SOURCE.into(),
            sdk_version: VERSION.into(),
            cpu_package_power_w: None,
            cpu_peak_clock_mhz: None,
            error: None,
        };
        match reading {
            Ok(metrics) => {
                sample.cpu_temp_c = Some(metrics.temperature);
                sample.source = match metrics.source {
                    TemperatureSource::Package => PACKAGE_SOURCE,
                    TemperatureSource::HottestCore => CORE_SOURCE,
                    TemperatureSource::Unavailable => SOURCE,
                }
                .into();
                sample.cpu_package_power_w = positive(metrics.package_power);
                sample.cpu_peak_clock_mhz = positive(metrics.peak_clock);
            }
            Err(error) => sample.error = Some(error.to_string()),
        }
        sample
    }

    pub fn publish(&self, data: &Path) -> Result<()> {
        write_json(&data.join(FILE), self)
    }
}

fn positive(value: f64) -> Option<f64> {
    (value.is_finite() && value > 0.0).then_some(value)
}

pub(crate) fn valid_temperature(value: f64) -> Option<f64> {
    positive(value).filter(|c| *c <= 125.0)
}

pub(crate) fn read_temperature(data: &Path) -> (Option<f64>, Option<String>, Option<bool>) {
    FileTemperature::new(data).sample_with_helper_status()
}

fn sample_at(path: &Path, now: u64) -> Option<std::result::Result<f64, String>> {
    let sample = read_json::<Sample>(path).ok().flatten()?;
    if now.checked_sub(sample.sampled_at)? >= 10
        || !matches!(
            sample.source.as_str(),
            SOURCE | PACKAGE_SOURCE | CORE_SOURCE
        )
        || sample.sdk_version != VERSION
    {
        return None;
    }
    match sample.error {
        Some(error) => Some(Err(error)),
        None => sample.cpu_temp_c.and_then(valid_temperature).map(Ok),
    }
}

pub(crate) struct FileTemperature {
    shared: Option<PathBuf>,
    legacy: PathBuf,
}

impl FileTemperature {
    pub(crate) fn new(data: &Path) -> Self {
        Self {
            shared: windows::program_data().ok(),
            legacy: data.join(FILE),
        }
    }

    fn reading_at(&self, timestamp: u64) -> Option<std::result::Result<f64, String>> {
        self.shared
            .as_deref()
            .and_then(|path| {
                let _directory = windows::open_checked(path, 0).ok()?;
                sample_at(&path.join(FILE), timestamp)
            })
            .or_else(|| sample_at(&self.legacy, timestamp))
    }
}

impl CpuTemperatureProvider for FileTemperature {
    fn temperature_c(&mut self) -> Option<f64> {
        self.sample().0
    }

    fn sample(&mut self) -> (Option<f64>, Option<String>) {
        let (temperature, error, _) = self.sample_with_helper_status();
        (temperature, error)
    }

    fn sample_with_helper_status(&mut self) -> (Option<f64>, Option<String>, Option<bool>) {
        match self.reading_at(now()) {
            Some(Ok(temperature)) => (Some(temperature), None, Some(true)),
            Some(Err(error)) => (None, Some(error), Some(true)),
            None => (None, None, Some(false)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temperature_at(path: &Path, timestamp: u64) -> Option<f64> {
        sample_at(path, timestamp)?.ok()
    }

    fn sample(path: &Path, timestamp: u64, temperature: Option<f64>, error: Option<&str>) {
        write_json(
            path,
            &Sample {
                cpu_temp_c: temperature,
                sampled_at: timestamp,
                source: SOURCE.into(),
                sdk_version: VERSION.into(),
                cpu_package_power_w: None,
                cpu_peak_clock_mhz: None,
                error: error.map(str::to_owned),
            },
        )
        .unwrap();
    }

    #[test]
    fn fresh_sample_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        sample(&path, 91, Some(42.5), None);
        assert_eq!(temperature_at(&path, 100), Some(42.5));
    }

    #[test]
    fn stale_and_future_samples_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        for timestamp in [90, 101] {
            sample(&path, timestamp, Some(42.5), None);
            assert_eq!(temperature_at(&path, 100), None);
        }
    }

    #[test]
    fn missing_and_malformed_samples_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert_eq!(temperature_at(&path, 100), None);
        std::fs::write(&path, "{").unwrap();
        assert_eq!(temperature_at(&path, 100), None);
    }

    #[test]
    fn error_and_invalid_samples_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        for temp in [None, Some(42.5)] {
            sample(&path, 100, temp, Some("SDK error"));
            assert_eq!(temperature_at(&path, 100), None);
            assert_eq!(sample_at(&path, 100), Some(Err("SDK error".into())));
            assert_eq!(sample_at(&path, 110), None);
        }
        for invalid in [0.0, -1.0, 300.0] {
            sample(&path, 100, Some(invalid), None);
            assert_eq!(temperature_at(&path, 100), None);
        }
    }
    #[test]
    fn cpu_heat_uses_the_configured_temperature_threshold() {
        use crate::{
            Config,
            history::{Cause, Recorder, pressure},
            sensors::Reading,
        };
        let mut config = Config::default();
        let dir = tempfile::tempdir().unwrap();
        let mut recorder = Recorder::new(dir.path()).unwrap();
        let detail = crate::monitor::Activity::default();
        let mut reading = Reading {
            sampled_at: 100,
            cpu_pct: Some(100.0),
            ..Reading::default()
        };
        assert!(pressure(&reading, &config).is_empty());
        reading.cpu_temp_c = Some(89.0);
        assert!(pressure(&reading, &config).is_empty());
        config.cpu_heat_c = 89.0;
        assert_eq!(pressure(&reading, &config), vec![Cause::CpuHeat]);
        recorder
            .observe(&reading, (&detail, &[]), &[], &config)
            .unwrap();
        assert_eq!(recorder.live_events()[0].peak.cpu_temp_c, Some(89.0));
        reading.sampled_at = 111;
        reading.cpu_temp_c = None;
        recorder
            .observe(&reading, (&detail, &[]), &[], &config)
            .unwrap();
        assert!(recorder.live_events().is_empty());
    }
}
