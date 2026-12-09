use crate::{GIB, Result, now, wide};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::{CStr, c_void},
    mem::{size_of, zeroed},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, GetLastError, HMODULE, LocalFree},
    Storage::FileSystem::GetDiskFreeSpaceExW,
    System::{
        LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        Performance::*,
        Power::PowerGetActiveScheme,
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
    },
};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Gpu {
    pub name: Option<String>,
    pub temp_c: Option<f64>,
    pub power_w: Option<f64>,
    pub utilization_pct: Option<f64>,
    pub used_gb: Option<f64>,
    pub total_gb: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Reading {
    pub sampled_at: u64,
    pub cpu_pct: Option<f64>,
    pub cpu_mhz: Option<f64>,
    pub cpu_temp_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_temp_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_temp_helper_online: Option<bool>,
    pub cpu_stress: Option<String>,
    pub power_plan: Option<String>,
    pub commit_pct: Option<f64>,
    pub commit_gb: Option<f64>,
    pub commit_limit_gb: Option<f64>,
    pub available_gb: Option<f64>,
    pub total_ram_gb: Option<f64>,
    pub gpu: Option<Gpu>,
    pub disk_free_gb: Option<f64>,
    pub disk_total_gb: Option<f64>,
    pub disk_mb_s: Option<f64>,
    pub disk_volume: String,
    pub unavailable: Vec<String>,
}

pub trait CpuTemperatureProvider {
    fn temperature_c(&mut self) -> Option<f64>;

    fn sample(&mut self) -> (Option<f64>, Option<String>) {
        (self.temperature_c(), None)
    }

    fn sample_with_helper_status(&mut self) -> (Option<f64>, Option<String>, Option<bool>) {
        let (temperature, error) = self.sample();
        (temperature, error, None)
    }
}

pub struct UnavailableCpuTemperature;

impl CpuTemperatureProvider for UnavailableCpuTemperature {
    fn temperature_c(&mut self) -> Option<f64> {
        None
    }
}

struct Query {
    handle: PDH_HQUERY,
    missing: Vec<String>,
}

impl Query {
    fn new() -> Result<Self> {
        let mut handle = null_mut();
        let code = unsafe { PdhOpenQueryW(null(), 0, &mut handle) };
        if code != 0 {
            return Err(format!("PdhOpenQueryW failed ({code:#010x})").into());
        }
        Ok(Self {
            handle,
            missing: Vec::new(),
        })
    }

    fn counter(&mut self, path: &str) -> Result<PDH_HCOUNTER> {
        let mut counter = null_mut();
        let code =
            unsafe { PdhAddEnglishCounterW(self.handle, wide(path).as_ptr(), 0, &mut counter) };
        if pdh_denied(code) {
            return Err(
                format!("required PDH sensor refused access: {path} ({code:#010x})").into(),
            );
        }
        if code != 0 {
            self.missing.push(format!("{path} ({code:#010x})"));
        }
        Ok(counter)
    }

    fn collect(&self) -> Result<()> {
        let code = unsafe { PdhCollectQueryData(self.handle) };
        if pdh_denied(code) {
            return Err(format!("required PDH sensor refused access ({code:#010x})").into());
        }
        Ok(())
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.handle);
        }
    }
}

fn pdh_denied(code: u32) -> bool {
    code == ERROR_ACCESS_DENIED || code == 0xc000_0bdb
}

fn scalar(counter: PDH_HCOUNTER) -> Result<Option<f64>> {
    if counter.is_null() {
        return Ok(None);
    }
    let mut value: PDH_FMT_COUNTERVALUE = unsafe { zeroed() };
    let code =
        unsafe { PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE, null_mut(), &mut value) };
    if pdh_denied(code) {
        return Err(format!("required PDH counter refused access ({code:#010x})").into());
    }
    Ok(if code == 0 && value.CStatus <= 1 {
        let number = unsafe { value.Anonymous.doubleValue };
        (number.is_finite() && number >= 0.0).then_some(number)
    } else {
        None
    })
}

pub struct NativeSensors {
    main: Query,
    utility: PDH_HCOUNTER,
    frequency: PDH_HCOUNTER,
    committed: PDH_HCOUNTER,
    commit_limit: PDH_HCOUNTER,
    commit_pct: PDH_HCOUNTER,
    available: PDH_HCOUNTER,
    disk_rate: PDH_HCOUNTER,
    gpu: Option<Nvml>,
    gpu_error: Option<String>,
    cpu_temperature: Box<dyn CpuTemperatureProvider>,
    volume: String,
}

impl NativeSensors {
    pub fn new(data: &Path) -> Result<Self> {
        Self::with_cpu_temperature(Box::new(crate::cpu_temp::FileTemperature::new(data)))
    }

    pub fn with_cpu_temperature(provider: Box<dyn CpuTemperatureProvider>) -> Result<Self> {
        let mut main = Query::new()?;
        let volume = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let utility = main.counter(r"\Processor Information(_Total)\% Processor Utility")?;
        let frequency = main.counter(r"\Processor Information(_Total)\Processor Frequency")?;
        let committed = main.counter(r"\Memory\Committed Bytes")?;
        let commit_limit = main.counter(r"\Memory\Commit Limit")?;
        let commit_pct = main.counter(r"\Memory\% Committed Bytes In Use")?;
        let available = main.counter(r"\Memory\Available Bytes")?;
        let disk_rate = main.counter(&format!(r"\LogicalDisk({volume})\Disk Bytes/sec"))?;
        let (gpu, gpu_error) = match Nvml::new() {
            Ok(gpu) => (Some(gpu), None),
            Err(NvmlError::Denied) => return Err("required NVML sensor refused access".into()),
            Err(NvmlError::Unavailable(reason)) => (None, Some(reason)),
        };
        main.collect()?;
        Ok(Self {
            main,
            utility,
            frequency,
            committed,
            commit_limit,
            commit_pct,
            available,
            disk_rate,
            gpu,
            gpu_error,
            cpu_temperature: provider,
            volume,
        })
    }

    pub fn read(&mut self) -> Result<Reading> {
        self.main.collect()?;
        let mut memory: MEMORYSTATUSEX = unsafe { zeroed() };
        memory.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        let has_memory = unsafe { GlobalMemoryStatusEx(&mut memory) } != 0;
        let commit_gb = scalar(self.committed)?.map(|v| v / GIB);
        let commit_limit_gb = scalar(self.commit_limit)?.map(|v| v / GIB);
        let commit_pct = scalar(self.commit_pct)?.or_else(|| {
            commit_gb
                .zip(commit_limit_gb)
                .filter(|(_, limit)| *limit > 0.0)
                .map(|(used, limit)| used / limit * 100.0)
        });
        let cpu_pct = scalar(self.utility)?;
        let cpu_mhz = scalar(self.frequency)?;
        let cpu_stress = cpu_pct.map(|load| {
            match load {
                v if v >= 85.0 => "High utility",
                v if v >= 55.0 => "Elevated utility",
                _ => "Normal utility",
            }
            .to_owned()
        });
        let (disk_free_gb, disk_total_gb) = self.disk();
        let gpu = self.gpu.as_ref().map(Nvml::read).transpose()?;
        let mut unavailable = self.main.missing.clone();
        unavailable.extend(self.gpu_error.iter().cloned());
        let (cpu_temp_c, cpu_temp_error, cpu_temp_helper_online) =
            self.cpu_temperature.sample_with_helper_status();
        Ok(Reading {
            sampled_at: now(),
            cpu_pct,
            cpu_mhz,
            cpu_temp_c,
            cpu_temp_error,
            cpu_temp_helper_online,
            cpu_stress,
            power_plan: power_plan(),
            commit_pct,
            commit_gb,
            commit_limit_gb,
            available_gb: scalar(self.available)?
                .map(|v| v / GIB)
                .or_else(|| has_memory.then_some(memory.ullAvailPhys as f64 / GIB)),
            total_ram_gb: has_memory.then_some(memory.ullTotalPhys as f64 / GIB),
            gpu,
            disk_free_gb,
            disk_total_gb,
            disk_mb_s: scalar(self.disk_rate)?.map(|v| v / 1_000_000.0),
            disk_volume: self.volume.clone(),
            unavailable,
        })
    }

    fn disk(&self) -> (Option<f64>, Option<f64>) {
        let (mut free, mut total) = (0, 0);
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide(&format!("{}\\", self.volume)).as_ptr(),
                &mut free,
                &mut total,
                null_mut(),
            )
        };
        if ok == 0 {
            return (None, None);
        }
        (Some(free as f64 / GIB), Some(total as f64 / GIB))
    }
}

#[derive(Default)]
pub struct GpuMemoryByPid {
    pub values: BTreeMap<u32, f64>,
    pub rejected: usize,
}

impl GpuMemoryByPid {
    fn record(&mut self, pid: u32, bytes: f64, largest_adapter_gb: Option<f64>) {
        let gb = bytes / GIB;
        if !gb.is_finite() || gb < 0.0 || largest_adapter_gb.is_some_and(|limit| gb > limit) {
            self.rejected += 1;
        } else if gb > 0.0 {
            *self.values.entry(pid).or_default() += gb;
        }
    }
}

pub struct GpuProcesses {
    query: Query,
    dedicated: PDH_HCOUNTER,
}

impl GpuProcesses {
    pub fn new() -> Result<Self> {
        let mut query = Query::new()?;
        let dedicated = query.counter(r"\GPU Process Memory(*)\Dedicated Usage")?;
        Ok(Self { query, dedicated })
    }

    pub fn available(&self) -> bool {
        !self.dedicated.is_null()
    }

    pub fn gpu_by_pid(&self, largest_adapter_gb: Option<f64>) -> Result<GpuMemoryByPid> {
        let mut results = GpuMemoryByPid::default();
        if self.dedicated.is_null() {
            return Ok(results);
        }
        self.query.collect()?;
        let (mut size, mut count) = (0, 0);
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                self.dedicated,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                null_mut(),
            )
        };
        if pdh_denied(status) {
            return Err(format!("GPU process memory PDH refused access ({status:#010x})").into());
        }
        if status != 0x8000_07d2 || size == 0 || size > 16 * 1024 * 1024 {
            return Ok(results);
        }
        let mut buffer = vec![0_u64; (size as usize).div_ceil(size_of::<u64>())];
        let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                self.dedicated,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                items,
            )
        };
        if pdh_denied(status) {
            return Err(format!("GPU process memory PDH refused access ({status:#010x})").into());
        }
        if status != 0 {
            return Ok(results);
        }
        // PDH populates aligned items and null-terminated instance names in the buffer.
        for item in unsafe { std::slice::from_raw_parts(items, count as usize) } {
            if item.szName.is_null() || item.FmtValue.CStatus > 1 {
                continue;
            }
            let name = unsafe {
                let len = (0..).take_while(|i| *item.szName.add(*i) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(item.szName, len))
            };
            let number = unsafe { item.FmtValue.Anonymous.doubleValue };
            if let Some(pid) = name
                .strip_prefix("pid_")
                .and_then(|s| s.split('_').next())
                .and_then(|p| p.parse::<u32>().ok())
            {
                results.record(pid, number, largest_adapter_gb);
            }
        }
        Ok(results)
    }
}

fn power_plan() -> Option<String> {
    let mut guid = null_mut();
    unsafe {
        if PowerGetActiveScheme(null_mut(), &mut guid) != 0 || guid.is_null() {
            return None;
        }
        let scheme = &*guid;
        let name = match scheme.data1 {
            0x381b4222 => "Balanced".into(),
            0x8c5e7fda => "High performance".into(),
            0xa1841308 => "Power saver".into(),
            _ => format!(
                "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{}",
                scheme.data1,
                scheme.data2,
                scheme.data3,
                scheme.data4[0],
                scheme.data4[1],
                scheme.data4[2..]
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            ),
        };
        LocalFree(guid.cast());
        Some(name)
    }
}

type NvDevice = *mut c_void;
type NvStatus = i32;
type Shutdown = unsafe extern "C" fn() -> NvStatus;
type GetScalar = unsafe extern "C" fn(NvDevice, *mut u32) -> NvStatus;

#[repr(C)]
#[derive(Default)]
struct NvMemory {
    total: u64,
    free: u64,
    used: u64,
}

#[repr(C)]
#[derive(Default)]
struct NvUtilization {
    gpu: u32,
    memory: u32,
}

enum NvmlError {
    Unavailable(String),
    Denied,
}

struct Nvml {
    library: HMODULE,
    shutdown: Shutdown,
    device: NvDevice,
    name: Option<String>,
    memory: unsafe extern "C" fn(NvDevice, *mut NvMemory) -> NvStatus,
    temperature: unsafe extern "C" fn(NvDevice, u32, *mut u32) -> NvStatus,
    utilization: unsafe extern "C" fn(NvDevice, *mut NvUtilization) -> NvStatus,
    power: GetScalar,
}

impl Nvml {
    fn new() -> std::result::Result<Self, NvmlError> {
        // Search the system directory so a DLL in the working directory cannot shadow NVML.
        unsafe {
            let library = LoadLibraryExW(
                wide("nvml.dll").as_ptr(),
                null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if library.is_null() {
                let code = GetLastError();
                return if code == ERROR_ACCESS_DENIED {
                    Err(NvmlError::Denied)
                } else {
                    Err(NvmlError::Unavailable(format!(
                        "nvml.dll unavailable ({code})"
                    )))
                };
            }
            let result = Self::bind(library);
            if result.is_err() {
                windows_sys::Win32::Foundation::FreeLibrary(library);
            }
            result
        }
    }

    unsafe fn bind(library: HMODULE) -> std::result::Result<Self, NvmlError> {
        macro_rules! load {
            ($name:literal, $type:ty) => {{
                let symbol = unsafe { GetProcAddress(library, concat!($name, "\0").as_ptr()) }
                    .ok_or_else(|| {
                        NvmlError::Unavailable(concat!("Missing NVML symbol ", $name).into())
                    })?;
                unsafe {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $type>(symbol)
                }
            }};
        }
        let init = load!("nvmlInit_v2", unsafe extern "C" fn() -> NvStatus);
        let shutdown = load!("nvmlShutdown", Shutdown);
        let get_device = load!(
            "nvmlDeviceGetHandleByIndex_v2",
            unsafe extern "C" fn(u32, *mut NvDevice) -> NvStatus
        );
        let get_name = load!(
            "nvmlDeviceGetName",
            unsafe extern "C" fn(NvDevice, *mut i8, u32) -> NvStatus
        );
        let memory = load!(
            "nvmlDeviceGetMemoryInfo",
            unsafe extern "C" fn(NvDevice, *mut NvMemory) -> NvStatus
        );
        let temperature = load!(
            "nvmlDeviceGetTemperature",
            unsafe extern "C" fn(NvDevice, u32, *mut u32) -> NvStatus
        );
        let utilization = load!(
            "nvmlDeviceGetUtilizationRates",
            unsafe extern "C" fn(NvDevice, *mut NvUtilization) -> NvStatus
        );
        let power = load!("nvmlDeviceGetPowerUsage", GetScalar);
        check_nv(unsafe { init() }, "initialization")?;
        let mut device = null_mut();
        if let Err(error) = check_nv(unsafe { get_device(0, &mut device) }, "device discovery") {
            unsafe {
                shutdown();
            }
            return Err(error);
        }
        let mut nvml = Self {
            library,
            shutdown,
            device,
            name: None,
            memory,
            temperature,
            utilization,
            power,
        };
        let mut name = [0_i8; 128];
        if unsafe { get_name(device, name.as_mut_ptr(), name.len() as u32) } == 0 {
            nvml.name = Some(
                unsafe { CStr::from_ptr(name.as_ptr()) }
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        Ok(nvml)
    }

    fn read(&self) -> Result<Gpu> {
        let (mut memory, mut util) = (NvMemory::default(), NvUtilization::default());
        let (mut temp, mut power) = (0, 0);
        let results = unsafe {
            [
                (self.memory)(self.device, &mut memory),
                (self.utilization)(self.device, &mut util),
                (self.temperature)(self.device, 0, &mut temp),
                (self.power)(self.device, &mut power),
            ]
        };
        if results.contains(&4) {
            return Err("required NVML sensor refused access".into());
        }
        Ok(Gpu {
            name: self.name.clone(),
            used_gb: (results[0] == 0).then_some(memory.used as f64 / GIB),
            total_gb: (results[0] == 0 && memory.total > 0).then_some(memory.total as f64 / GIB),
            utilization_pct: (results[1] == 0).then_some(f64::from(util.gpu)),
            temp_c: (results[2] == 0).then_some(f64::from(temp)),
            power_w: (results[3] == 0).then_some(f64::from(power) / 1000.0),
        })
    }
}

fn check_nv(status: NvStatus, phase: &str) -> std::result::Result<(), NvmlError> {
    match status {
        0 => Ok(()),
        4 => Err(NvmlError::Denied),
        _ => Err(NvmlError::Unavailable(format!(
            "NVML {phase} failed ({status})"
        ))),
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
            windows_sys::Win32::Foundation::FreeLibrary(self.library);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_gpu_counter_values_larger_than_the_adapter() {
        let mut pids = GpuMemoryByPid::default();
        pids.record(1, 390.0 * GIB, Some(16.0));
        pids.record(2, 9.5 * GIB, Some(16.0));
        pids.record(2, 0.25 * GIB, Some(16.0));
        assert_eq!(pids.rejected, 1);
        assert!(!pids.values.contains_key(&1));
        assert_eq!(pids.values[&2], 9.75);
    }
}
