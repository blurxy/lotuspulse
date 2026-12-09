use lotuspulse_core::{
    cpu_temp::Sample,
    ryzen::{Metrics, TemperatureSource},
};
use serde_json::Value;
use std::fs;

#[test]
fn publish_replaces_the_sample_in_the_injected_directory() {
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("cpu_temp.json");
    for (temperature, source, label) in [
        (
            42.5,
            TemperatureSource::Package,
            "amd-ryzen-master-sdk-package",
        ),
        (
            51.0,
            TemperatureSource::HottestCore,
            "amd-ryzen-master-sdk-hottest-core",
        ),
    ] {
        Sample::new(Ok(Metrics {
            temperature,
            package_power: 27.0,
            peak_clock: 4500.0,
            source,
        }))
        .publish(data.path())
        .unwrap();
        let sample: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(sample["cpu_temp_c"], temperature);
        assert_eq!(sample["source"], label);
        assert!(sample["sampled_at"].as_u64().unwrap() > 0);
        assert_eq!(fs::read_dir(data.path()).unwrap().count(), 1);
    }
}
