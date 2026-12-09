use lotuspulse_core::{
    Config,
    history::Cause,
    monitor::Snapshot,
    notifications::{Preferences, Refusal},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const MEMORY_COOLDOWN: u64 = 120;

#[derive(Default)]
pub struct Alerts {
    events: BTreeMap<Cause, u64>,
    last_memory: Option<u64>,
    last_disk: Option<u64>,
    seen_disk: bool,
    seen_holds: Option<BTreeSet<String>>,
    last_refusal: Option<u64>,
    helper_online: Option<bool>,
}

impl Alerts {
    pub fn observe(
        &mut self,
        data: &Path,
        snapshot: &Snapshot,
        config: &Config,
        prefs: Preferences,
        mut notify: impl FnMut(&str, &str),
    ) {
        let r = &snapshot.reading;
        let now = r.sampled_at;
        if now == 0 {
            return;
        }

        for event in &snapshot.active_events {
            if !event.active || self.events.insert(event.cause, event.start) == Some(event.start) {
                continue;
            }
            let info = match event.cause {
                Cause::CpuHeat if prefs.heat => r
                    .cpu_temp_c
                    .map(|n| (n, config.cpu_heat_c, " °C", "CPU temperature", "limit")),
                Cause::GpuHeat if prefs.heat => r
                    .gpu
                    .as_ref()
                    .and_then(|g| g.temp_c)
                    .map(|n| (n, config.gpu_heat_c, " °C", "GPU temperature", "limit")),
                Cause::CommitPressure if prefs.memory => r
                    .commit_pct
                    .map(|n| (n, config.limits.commit_pct, "%", "Memory commit", "limit")),
                Cause::VramPressure if prefs.memory => r
                    .gpu
                    .as_ref()
                    .and_then(|g| g.used_gb.zip(g.total_gb))
                    .filter(|(_, total)| *total > 0.)
                    .map(|(used, total)| {
                        (
                            100. * used / total,
                            config.limits.vram_pct,
                            "%",
                            "VRAM",
                            "limit",
                        )
                    }),
                Cause::LowRam if prefs.memory => r.available_gb.map(|n| {
                    (
                        n,
                        config.limits.free_ram_gb,
                        " GiB",
                        "Available RAM",
                        "floor",
                    )
                }),
                _ => None,
            };
            if let Some((n, limit, unit, source, kind)) = info {
                let heat = matches!(event.cause, Cause::CpuHeat | Cause::GpuHeat);
                if heat || cooldown_elapsed(self.last_memory, now) {
                    let digits = usize::from(unit == " GiB");
                    notify(
                        &format!("{} · {n:.digits$}{unit}", event.cause.label()),
                        &format!("{source} reached its {limit:.digits$}{unit} {kind}."),
                    );
                    if !heat {
                        self.last_memory = Some(now);
                    }
                }
            }
        }

        let at = snapshot.disk_alert.last_alert_at;
        if at != self.last_disk
            && snapshot.disk_alert.low
            && (self.seen_disk || at.is_some_and(|time| now.saturating_sub(time) < 10))
            && prefs.disk
        {
            let volume = &r.disk_volume;
            if let Some(free) = r.disk_free_gb {
                notify(
                    &format!("{volume} · {free:.1} GiB free"),
                    &format!(
                        "Free space is below its {:.1} GiB limit.",
                        config.low_disk_gb
                    ),
                );
            }
        }
        self.last_disk = at;
        self.seen_disk = true;

        if self.helper_online == Some(true) && r.cpu_temp_helper_online == Some(false) {
            notify(
                "CPU temperature helper offline",
                "The CPU temperature helper stopped publishing readings.",
            );
        }
        if r.cpu_temp_helper_online.is_some() {
            self.helper_online = r.cpu_temp_helper_online;
        }

        if prefs.slot_granted {
            let holds: BTreeSet<_> = snapshot
                .holders
                .iter()
                .map(|hold| hold.hold_id.clone())
                .collect();
            if let Some(previous) = &self.seen_holds {
                for hold in &snapshot.holders {
                    if !previous.contains(&hold.hold_id) {
                        notify("Slot granted", &format!("{} · {}", hold.agent, hold.reason));
                    }
                }
            }
            self.seen_holds = Some(holds);
        } else {
            self.seen_holds = None;
        }

        if let Ok(Some(refusal)) = Refusal::read(data)
            && Some(refusal.at) != self.last_refusal
        {
            self.last_refusal = Some(refusal.at);
            if prefs.claims && now.saturating_sub(refusal.at) < 10 {
                notify(
                    "Claim refused",
                    &format!("{}: {}", refusal.agent, refusal.reason),
                );
            }
        }
    }
}

fn cooldown_elapsed(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|time| now.saturating_sub(time) >= MEMORY_COOLDOWN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lotuspulse_core::{history::Recorder, sensors::Reading};

    #[test]
    fn memory_cooldown_includes_the_boundary() {
        assert!(cooldown_elapsed(None, 3));
        assert!(!cooldown_elapsed(Some(10), 129));
        assert!(cooldown_elapsed(Some(10), 130));
        assert!(!cooldown_elapsed(Some(10), 9));
    }

    #[test]
    fn active_event_only_notifies_on_its_first_observation() {
        let mut alerts = Alerts::default();
        let dir = tempfile::tempdir().unwrap();
        let mut recorder = Recorder::new(dir.path()).unwrap();
        let reading = Reading {
            sampled_at: 100,
            cpu_temp_c: Some(100.0),
            commit_pct: Some(95.0),
            ..Default::default()
        };
        let config = Config::default();
        recorder
            .observe(&reading, (&Default::default(), &[]), &[], &config)
            .unwrap();
        let snapshot = Snapshot {
            reading,
            active_events: recorder.live_events(),
            ..Default::default()
        };
        let mut titles = Vec::new();
        let mut collect = |title: &str, _: &str| titles.push(title.to_owned());
        for _ in 0..2 {
            alerts.observe(
                dir.path(),
                &snapshot,
                &config,
                Preferences::default(),
                &mut collect,
            );
        }
        assert_eq!(
            titles,
            ["CPU heat · 100 °C", "Memory commit pressure · 95%"]
        );
    }

    #[test]
    fn helper_offline_only_follows_a_fresh_publication() {
        let dir = tempfile::tempdir().unwrap();
        let mut snapshot = Snapshot::default();
        let mut alerts = Alerts::default();
        let mut titles = Vec::new();
        for (tick, online) in [false, true, true, false, false].into_iter().enumerate() {
            snapshot.reading.sampled_at = 100 + tick as u64;
            snapshot.reading.cpu_temp_helper_online = Some(online);
            alerts.observe(
                dir.path(),
                &snapshot,
                &Config::default(),
                Preferences::default(),
                |title, _| titles.push(title.to_owned()),
            );
        }
        assert_eq!(titles, ["CPU temperature helper offline"]);
    }
}
