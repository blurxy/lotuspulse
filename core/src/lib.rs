pub mod advisors;
pub mod cpu_temp;
pub mod fleet;
pub mod history;
pub mod instance;
pub mod mcp_advisor;
pub mod monitor;
pub mod notifications;
pub mod offload;
pub mod ryzen;
pub mod sensors;
pub mod slots;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use slots::Limits;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

pub const GIB: f64 = 1_073_741_824.0;
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub theme: Theme,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skin: Option<SkinId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<Theme>,
    pub sample_seconds: u64,
    pub limits: Limits,
    pub cpu_heat_c: f64,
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

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SkinId {
    FluentSovereign,
    PhosphorLedger,
    NeedleAndLamp,
    #[default]
    #[serde(other)]
    LotusInInk,
}

#[derive(Deserialize, Serialize)]
struct Appearance {
    skin: Option<SkinId>,
    mode: Option<Theme>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            skin: None,
            mode: None,
            sample_seconds: 4,
            limits: Limits::default(),
            cpu_heat_c: 90.0,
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
        config.with_overrides(directory)
    }

    pub fn skin(&self) -> SkinId {
        self.skin.unwrap_or_default()
    }

    pub fn mode(&self) -> Theme {
        self.mode.unwrap_or(self.theme)
    }

    fn with_overrides(mut self, directory: &Path) -> Result<Self> {
        self.validate()?;
        if let Some(appearance) = read_json::<Appearance>(&directory.join("appearance.json"))? {
            self.skin = appearance.skin.or(self.skin);
            self.mode = appearance.mode.or(self.mode);
        }
        if let Some(threshold) = read_json(&directory.join("cpu-heat.json"))? {
            if !(1.0..=120.0).contains(&threshold) {
                return Err("invalid CPU heat threshold in cpu-heat.json".into());
            }
            self.cpu_heat_c = threshold;
        }
        Ok(self)
    }

    fn validate(&self) -> Result<()> {
        self.limits.validate()?;
        if !(1..=10).contains(&self.sample_seconds)
            || !(1.0..=120.0).contains(&self.cpu_heat_c)
            || !(1.0..=120.0).contains(&self.gpu_heat_c)
            || !self.low_disk_gb.is_finite()
            || self.low_disk_gb <= 0.0
            || !self.disk_rearm_gb.is_finite()
            || self.disk_rearm_gb <= 0.0
        {
            return Err("invalid heat or disk policy in config.json".into());
        }
        Ok(())
    }

    pub fn update(directory: &Path, edit: impl FnOnce(&mut Self)) -> Result<Self> {
        let path = directory.join("config.json");
        let mut document = read_json::<Value>(&path)?.unwrap_or_else(|| Value::Object(Map::new()));
        let before = serde_json::from_value::<Self>(document.clone())?.with_overrides(directory)?;
        let mut after = before.clone();
        edit(&mut after);
        after.validate()?;

        // Installed pre-packaging MCP binaries reject new keys in the shared file.
        let mut shared = after.clone();
        shared.cpu_heat_c = before.cpu_heat_c;
        shared.skin = before.skin;
        shared.mode = before.mode;
        let old = serde_json::to_value(&before)?;
        let new = serde_json::to_value(&shared)?;
        if old != new {
            apply_config_changes(&mut document, &old, &new);
            write_json(&path, &document)?;
        }
        if before.cpu_heat_c != after.cpu_heat_c {
            write_json(&directory.join("cpu-heat.json"), &after.cpu_heat_c)?;
        }
        if before.skin != after.skin || before.mode != after.mode {
            let path = directory.join("appearance.json");
            let mut appearance =
                read_json::<Value>(&path)?.unwrap_or_else(|| Value::Object(Map::new()));
            apply_config_changes(
                &mut appearance,
                &serde_json::json!({ "skin": before.skin, "mode": before.mode }),
                &serde_json::json!({ "skin": after.skin, "mode": after.mode }),
            );
            write_json(&path, &appearance)?;
        }
        Ok(after)
    }
}

fn apply_config_changes(document: &mut Value, before: &Value, after: &Value) {
    if let (Some(before), Some(after)) = (before.as_object(), after.as_object()) {
        if !document.is_object() {
            *document = Value::Object(Map::new());
        }
        let document = document.as_object_mut().unwrap();
        for (key, value) in after {
            match before.get(key) {
                Some(previous) if previous == value => {}
                Some(previous) => apply_config_changes(
                    document.entry(key.clone()).or_insert(Value::Null),
                    previous,
                    value,
                ),
                None => {
                    document.insert(key.clone(), value.clone());
                }
            }
        }
    } else {
        *document = after.clone();
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn newer_and_earlier_readers_accept_each_others_config() {
        #[derive(Deserialize)]
        struct EarlierConfig {
            sample_seconds: u64,
        }

        let data = tempfile::tempdir().unwrap();
        let path = data.path().join("config.json");
        fs::write(&path, r#"{"sample_seconds":8}"#).unwrap();
        let config = Config::read(data.path()).unwrap();
        assert_eq!(config.sample_seconds, 8);
        assert_eq!(config.cpu_heat_c, 90.0);

        fs::write(&path, r#"{"sample_seconds":8,"cpu_heat_c":95,"future":1}"#).unwrap();
        assert_eq!(
            read_json::<EarlierConfig>(&path)
                .unwrap()
                .unwrap()
                .sample_seconds,
            8
        );
        assert_eq!(Config::read(data.path()).unwrap().cpu_heat_c, 95.0);
    }

    #[test]
    fn appearance_uses_legacy_mode_and_round_trips_without_new_shared_keys() {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Legacy {
            theme: Theme,
        }

        let data = tempfile::tempdir().unwrap();
        let config = data.path().join("config.json");
        fs::write(&config, r#"{"theme":"dark"}"#).unwrap();
        let old = Config::read(data.path()).unwrap();
        assert_eq!(old.skin(), SkinId::LotusInInk);
        assert_eq!(old.mode(), Theme::Dark);
        Config::update(data.path(), |cfg| {
            cfg.skin = Some(SkinId::PhosphorLedger);
            cfg.mode = Some(Theme::Light);
            cfg.theme = Theme::Light;
        })
        .unwrap();
        assert_eq!(
            read_json::<Legacy>(&config).unwrap().unwrap().theme,
            Theme::Light
        );
        let appearance = data.path().join("appearance.json");
        assert_eq!(
            read_json::<Value>(&appearance).unwrap().unwrap(),
            serde_json::json!({"skin": "phosphor-ledger", "mode": "light"})
        );
        fs::write(
            &appearance,
            r#"{"skin":"phosphor-ledger","mode":"light","unknown":true}"#,
        )
        .unwrap();
        let new = Config::read(data.path()).unwrap();
        assert_eq!(new.skin(), SkinId::PhosphorLedger);
        assert_eq!(new.mode(), Theme::Light);
        Config::update(data.path(), |cfg| cfg.skin = Some(SkinId::NeedleAndLamp)).unwrap();
        assert_eq!(
            read_json::<Value>(&appearance).unwrap().unwrap(),
            serde_json::json!({"skin": "needle-and-lamp", "mode": "light", "unknown": true})
        );
    }

    #[test]
    fn no_op_and_cpu_heat_updates_preserve_the_shared_legacy_document() {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct StrictLegacyConfig {
            sample_seconds: u64,
        }

        let data = tempfile::tempdir().unwrap();
        let path = data.path().join("config.json");
        let original = r#"{ "sample_seconds": 4 }"#;
        fs::write(&path, original).unwrap();
        Config::update(data.path(), |config| config.sample_seconds = 4).unwrap();
        assert!(!data.path().join("cpu-heat.json").exists());
        Config::update(data.path(), |config| config.cpu_heat_c = 85.0).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert_eq!(Config::read(data.path()).unwrap().cpu_heat_c, 85.0);

        Config::update(data.path(), |config| config.sample_seconds = 8).unwrap();
        assert_eq!(
            read_json::<StrictLegacyConfig>(&path)
                .unwrap()
                .unwrap()
                .sample_seconds,
            8
        );
        assert_eq!(Config::read(data.path()).unwrap().cpu_heat_c, 85.0);
    }

    #[test]
    fn updates_keep_future_keys_and_validate_known_values() {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join("config.json");
        let original = serde_json::json!({
            "future": ["keep"],
            "limits": {"future_limit": 3},
            "offload": {"name": "Host", "sshHost": "host", "future_option": true}
        });
        write_json(&path, &original).unwrap();
        Config::update(data.path(), |config| config.limits.commit_pct = 95.0).unwrap();
        let mut expected = original;
        expected["limits"]["commit_pct"] = Value::from(95.0);
        assert_eq!(read_json::<Value>(&path).unwrap(), Some(expected));

        assert!(Config::update(data.path(), |config| config.sample_seconds = 0).is_err());
        assert!(Config::update(data.path(), |config| config.cpu_heat_c = 121.0).is_err());
        fs::write(&path, r#"{"limits":{"commit_pct":101},"future":true}"#).unwrap();
        assert!(Config::read(data.path()).is_err());
    }
}

pub fn data_directory() -> Result<PathBuf> {
    data_directory_from(env::args_os().skip(1))
}

pub fn data_directory_from(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<PathBuf> {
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
    {
        use std::io::{BufWriter, Write};
        let mut writer = BufWriter::new(temp.as_file_mut());
        serde_json::to_writer(&mut writer, value)?;
        writer.flush()?;
    }
    temp.persist(path)?;
    Ok(())
}

pub(crate) fn now() -> u64 {
    chrono::Utc::now().timestamp().max(0) as u64
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
