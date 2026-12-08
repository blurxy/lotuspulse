pub mod advisors;
pub mod history;
pub mod monitor;
pub mod offload;
mod ryzen;
pub mod sensors;
pub mod slots;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use slots::Limits;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

pub const GIB: f64 = 1_073_741_824.0;
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub theme: Theme,
    pub sample_seconds: u64,
    pub limits: Limits,
    pub gpu_heat_c: f64,
    pub low_disk_gb: f64,
    pub disk_rearm_gb: f64,
    pub disk_cooldown_secs: u64,
    pub offload: Option<offload::Target>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            sample_seconds: 4,
            limits: Limits::default(),
            gpu_heat_c: 85.0,
            low_disk_gb: 10.0,
            disk_rearm_gb: 2.0,
            disk_cooldown_secs: 3600,
            offload: None,
        }
    }
}

impl Config {
    pub fn read(directory: &Path) -> Result<Self> {
        let config = read_json::<Self>(&directory.join("config.json"))?.unwrap_or_default();
        config.limits.validate()?;
        if !(1..=10).contains(&config.sample_seconds)
            || !(1.0..=120.0).contains(&config.gpu_heat_c)
            || !config.low_disk_gb.is_finite()
            || config.low_disk_gb <= 0.0
            || !config.disk_rearm_gb.is_finite()
            || config.disk_rearm_gb <= 0.0
        {
            return Err("invalid heat or disk policy in config.json".into());
        }
        Ok(config)
    }

    pub fn save(&self, directory: &Path) -> Result<()> {
        write_json(&directory.join("config.json"), self)
    }
}

pub fn data_directory() -> Result<PathBuf> {
    let mut args = env::args_os().skip(1);
    let directory = match args.next() {
        None => PathBuf::from(env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is unavailable")?)
            .join("LotusPulse"),
        Some(arg) if arg == "--data-directory" => PathBuf::from(
            args.next()
                .filter(|arg| !arg.is_empty())
                .ok_or("expected a data directory")?,
        ),
        _ => return Err("usage: [--data-directory PATH]".into()),
    };
    if args.next().is_some() {
        return Err("usage: [--data-directory PATH]".into());
    }
    fs::create_dir_all(&directory)?;
    Ok(directory.canonicalize()?)
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().ok_or("missing parent directory")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(temp.as_file_mut(), value)?;
    temp.persist(path)?;
    Ok(())
}

pub(crate) fn now() -> u64 {
    chrono::Utc::now().timestamp().max(0) as u64
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
