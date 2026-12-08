use crate::sensors::CpuTemperatureProvider;
use std::time::{Duration, Instant};

#[cfg(ryzen_monitoring)]
unsafe extern "C" {
    fn lotus_ryzen_open() -> *mut std::ffi::c_void;
    fn lotus_ryzen_read(reader: *mut std::ffi::c_void) -> f64;
    fn lotus_ryzen_close(reader: *mut std::ffi::c_void);
}

#[derive(Default)]
pub struct RyzenTemperature {
    #[cfg(ryzen_monitoring)]
    reader: Option<std::ptr::NonNull<std::ffi::c_void>>,
    last: Option<Instant>,
    cached: Option<f64>,
}

impl RyzenTemperature {
    fn sample(&mut self) -> Option<f64> {
        #[cfg(ryzen_monitoring)]
        unsafe {
            if self.reader.is_none() {
                self.reader = std::ptr::NonNull::new(lotus_ryzen_open());
            }
            let reader = self.reader?;
            let value = valid(lotus_ryzen_read(reader.as_ptr()));
            if value.is_none() {
                lotus_ryzen_close(reader.as_ptr());
                self.reader = None;
            }
            value
        }
        #[cfg(not(ryzen_monitoring))]
        {
            None
        }
    }
}

#[cfg(any(test, ryzen_monitoring))]
fn valid(c: f64) -> Option<f64> {
    (c.is_finite() && c > 0.0 && c <= 125.0).then_some(c)
}

impl CpuTemperatureProvider for RyzenTemperature {
    fn temperature_c(&mut self) -> Option<f64> {
        let interval = Duration::from_secs(if self.cached.is_some() { 1 } else { 60 });
        if self.last.is_none_or(|t| t.elapsed() >= interval) {
            self.cached = self.sample();
            self.last = Some(Instant::now());
        }
        self.cached
    }
}

#[cfg(ryzen_monitoring)]
impl Drop for RyzenTemperature {
    fn drop(&mut self) {
        if let Some(reader) = self.reader.take() {
            unsafe {
                lotus_ryzen_close(reader.as_ptr());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_or_invalid_sensor_never_becomes_a_temperature() {
        for value in [0.0, -1.0, f64::NAN, f64::INFINITY, 300.0] {
            assert_eq!(valid(value), None);
        }
        assert_eq!(valid(42.5), Some(42.5));
        let mut waiting = RyzenTemperature::default();
        waiting.last = Some(Instant::now());
        assert_eq!(waiting.temperature_c(), None);
    }
}
