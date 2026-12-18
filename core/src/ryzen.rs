#[cfg(ryzen_monitoring)]
use std::{ffi::c_void, ptr::NonNull};

#[cfg(ryzen_monitoring)]
unsafe extern "C" {
    fn lotus_ryzen_create() -> *mut c_void;
    fn lotus_ryzen_stage(
        stage: Stage,
        reader: *mut c_void,
        metrics: &mut Metrics,
        exception: &mut u32,
    ) -> i32;
    fn lotus_ryzen_destroy(reader: *mut c_void);
}

#[repr(C)]
#[derive(Default)]
pub struct Metrics {
    pub temperature: f64,
    pub package_power: f64,
    pub peak_clock: f64,
    pub source: TemperatureSource,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TemperatureSource {
    #[default]
    Unavailable,
    Package,
    HottestCore,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Version = 1,
    Driver,
    Load,
    Platform,
    Init,
    DeviceManager,
    Device,
    Read,
    Uninit,
    Unload,
}

impl Stage {
    const SAMPLE: [Self; 8] = [
        Self::Version,
        Self::Driver,
        Self::Load,
        Self::Platform,
        Self::Init,
        Self::DeviceManager,
        Self::Device,
        Self::Read,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Version => "SDK version check",
            Self::Driver => "driver check",
            Self::Load => "LoadLibraryEx",
            Self::Platform => "GetPlatform",
            Self::Init => "Init",
            Self::DeviceManager => "GetIDeviceManager",
            Self::Device => "GetDevice",
            Self::Read => "GetCPUParameters",
            Self::Uninit => "UnInit",
            Self::Unload => "FreeLibrary",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct StageError {
    stage: Stage,
    status: i32,
    exception: u32,
    detail: Option<&'static str>,
}

impl StageError {
    fn local(stage: Stage, detail: &'static str) -> Self {
        Self {
            stage,
            status: 0,
            exception: 0,
            detail: Some(detail),
        }
    }
}

impl std::fmt::Display for StageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let stage = self.stage.label();
        if self.exception != 0 {
            return write!(f, "AMD SDK {stage} fault (0x{:08X})", self.exception);
        }
        if let Some(detail) = self.detail {
            return write!(f, "AMD SDK {stage}: {detail}");
        }
        let detail = match self.stage {
            Stage::Version if self.status == 1 => "expected version 3.1.1.5478",
            Stage::Driver if self.status == 1062 => "service is stopped",
            _ => return write!(f, "AMD SDK {stage} failed (status {})", self.status),
        };
        write!(f, "AMD SDK {stage}: {detail} (status {})", self.status)
    }
}

pub enum StageEvent {
    Begin,
    Success,
    Failed(StageError),
    Skipped,
}

#[derive(Default)]
pub struct RyzenTemperature {
    #[cfg(ryzen_monitoring)]
    reader: Option<NonNull<c_void>>,
    fault: Option<StageError>,
}

impl RyzenTemperature {
    pub fn sample(&mut self) -> Result<Metrics, StageError> {
        let result = self.sample_with(|_, _| {});
        if result.as_ref().is_err_and(|error| error.detail.is_none()) {
            let _ = self.close_with(|_, _| {});
        }
        result
    }

    pub fn sample_with(
        &mut self,
        mut observe: impl FnMut(Stage, StageEvent),
    ) -> Result<Metrics, StageError> {
        let mut metrics = Metrics::default();
        let mut result = self.fault.map_or(Ok(()), Err);
        let stages: &[Stage] = if self.is_open() {
            std::slice::from_ref(&Stage::Read)
        } else {
            &Stage::SAMPLE[..]
        };
        for &stage in stages {
            if result.is_err() {
                observe(stage, StageEvent::Skipped);
            } else {
                result = self.observe_stage(stage, &mut metrics, &mut observe);
            }
        }
        result.map(|()| metrics)
    }

    pub fn close_with(
        &mut self,
        mut observe: impl FnMut(Stage, StageEvent),
    ) -> Result<(), StageError> {
        let mut metrics = Metrics::default();
        let mut result = Ok(());
        for stage in [Stage::Uninit, Stage::Unload] {
            if self.fault.is_some() || !self.is_open() {
                observe(stage, StageEvent::Skipped);
            } else {
                let step = self.observe_stage(stage, &mut metrics, &mut observe);
                result = result.and(step);
            }
        }
        #[cfg(ryzen_monitoring)]
        if let Some(reader) = self.reader.take() {
            // A module that faulted stays mapped until this process exits.
            unsafe { lotus_ryzen_destroy(reader.as_ptr()) };
        }
        result
    }

    fn observe_stage(
        &mut self,
        stage: Stage,
        metrics: &mut Metrics,
        observe: &mut impl FnMut(Stage, StageEvent),
    ) -> Result<(), StageError> {
        observe(stage, StageEvent::Begin);
        let result = self.run_stage(stage, metrics).and_then(|()| {
            if stage == Stage::Read && metrics.source == TemperatureSource::Unavailable {
                Err(StageError::local(stage, "no valid temperatures"))
            } else {
                Ok(())
            }
        });
        match result {
            Ok(()) => observe(stage, StageEvent::Success),
            Err(error) => {
                if error.exception != 0 {
                    self.fault = Some(error);
                }
                observe(stage, StageEvent::Failed(error));
            }
        }
        result
    }

    #[cfg(ryzen_monitoring)]
    fn is_open(&self) -> bool {
        self.reader.is_some()
    }

    #[cfg(not(ryzen_monitoring))]
    fn is_open(&self) -> bool {
        false
    }

    #[cfg(ryzen_monitoring)]
    fn run_stage(&mut self, stage: Stage, metrics: &mut Metrics) -> Result<(), StageError> {
        if stage == Stage::Version {
            self.reader = NonNull::new(unsafe { lotus_ryzen_create() });
        }
        let reader = self
            .reader
            .ok_or_else(|| StageError::local(stage, "could not allocate reader"))?;
        let mut exception = 0;
        let status = unsafe { lotus_ryzen_stage(stage, reader.as_ptr(), metrics, &mut exception) };
        if status == 0 && exception == 0 {
            Ok(())
        } else {
            Err(StageError {
                stage,
                status,
                exception,
                detail: None,
            })
        }
    }

    #[cfg(not(ryzen_monitoring))]
    fn run_stage(&mut self, stage: Stage, _metrics: &mut Metrics) -> Result<(), StageError> {
        Err(StageError::local(stage, "built without SDK headers"))
    }
}

impl Drop for RyzenTemperature {
    fn drop(&mut self) {
        let _ = self.close_with(|_, _| {});
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_errors_identify_the_call_and_status() {
        let labels = [
            "SDK version check",
            "driver check",
            "LoadLibraryEx",
            "GetPlatform",
            "Init",
            "GetIDeviceManager",
            "GetDevice",
            "GetCPUParameters",
            "UnInit",
            "FreeLibrary",
        ];
        for (index, (stage, label)) in Stage::SAMPLE
            .into_iter()
            .chain([Stage::Uninit, Stage::Unload])
            .zip(labels)
            .enumerate()
        {
            assert_eq!(stage as usize, index + 1);
            let mut error = StageError {
                stage,
                status: -3,
                exception: 0,
                detail: None,
            };
            assert_eq!(
                error.to_string(),
                format!("AMD SDK {label} failed (status -3)")
            );
            error.exception = 0xC0000005;
            assert_eq!(
                error.to_string(),
                format!("AMD SDK {label} fault (0xC0000005)")
            );
        }
    }

    #[cfg(ryzen_monitoring)]
    #[test]
    fn temperature_prefers_package_then_the_hottest_valid_core() {
        unsafe extern "C" {
            fn lotus_ryzen_select_temperature(
                package: f64,
                cores: *const f64,
                length: u32,
                selected: &mut f64,
            ) -> TemperatureSource;
        }
        let cores = [f64::NAN, 0.0, 34.0, 50.0, 126.0, 46.5];
        let select = |package, cores, length| {
            let mut metrics = Metrics::default();
            metrics.source = unsafe {
                lotus_ryzen_select_temperature(package, cores, length, &mut metrics.temperature)
            };
            (metrics.source, metrics.temperature)
        };
        assert_eq!(
            select(40.5, cores.as_ptr(), 6),
            (TemperatureSource::Package, 40.5)
        );
        for package in [f64::NAN, 0.0, -1.0, 300.0] {
            assert_eq!(
                select(package, cores.as_ptr(), 6),
                (TemperatureSource::HottestCore, 50.0)
            );
        }
        assert_eq!(
            select(0.0, cores.as_ptr(), 3),
            (TemperatureSource::HottestCore, 34.0)
        );
        assert_eq!(
            select(0.0, cores.as_ptr(), 0),
            (TemperatureSource::Unavailable, 0.0)
        );
        assert_eq!(
            select(0.0, cores.as_ptr(), 2),
            (TemperatureSource::Unavailable, 0.0)
        );
        assert_eq!(
            select(0.0, std::ptr::null(), 6),
            (TemperatureSource::Unavailable, 0.0)
        );
    }

    #[cfg(ryzen_monitoring)]
    #[test]
    fn native_access_violation_returns_to_rust() {
        let mut sdk = RyzenTemperature {
            reader: NonNull::new(unsafe { lotus_ryzen_create() }),
            ..Default::default()
        };
        // Init has no live platform during this test and faults in the guarded call.
        let mut metrics = Metrics::default();
        let error = sdk
            .observe_stage(Stage::Init, &mut metrics, &mut |_, _| {})
            .unwrap_err();
        assert_eq!(error.exception, 0xC0000005);
        assert_eq!(sdk.sample().err().unwrap().stage, Stage::Init);
    }
}
