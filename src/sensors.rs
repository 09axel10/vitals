//! Reads every value the dashboard shows. Anything unavailable stays `None`.
use crate::any_gpu::AnyGpu;
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_void, CStr};
use std::time::Instant;
use windows::core::{s, w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::*;

pub const HISTORY: usize = 60;

#[derive(Default)]
pub struct History(pub VecDeque<f32>);
impl History {
    pub fn push(&mut self, v: f32) {
        if self.0.len() == HISTORY {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }
}

#[derive(Default)]
pub struct Cpu {
    pub name: String,
    pub usage: f32,
    pub cores: Vec<f32>,
    pub ghz: Option<f32>,
    pub temp: Option<f32>,
    /// Highest temperature since Vitals started.
    pub peak: Option<f32>,
    pub temp_supported: bool,
    pub watts: Option<f32>,
    pub history: History,
}

#[derive(Default)]
pub struct Gpu {
    pub name: String,
    pub usage: Option<f32>,
    pub temp: Option<f32>,
    pub peak: Option<f32>,
    pub watts: Option<f32>,
    pub mhz: Option<u32>,
    /// Share of the power limit, where watts aren't available.
    pub power_percent: Option<f32>,
    pub fan: Option<u32>,
    pub fan_rpm: Option<u32>,
    pub mem_used: u64,
    pub mem_total: u64,
    /// Integrated graphics that borrow system memory.
    pub mem_shared: bool,
    pub history: History,
}

pub struct Drive {
    pub letter: char,
    pub free: u64,
    pub total: u64,
}

pub struct Process {
    pub name: String,
    pub cpu: f32,
    pub mem: u64,
}

#[derive(Default)]
pub struct Stats {
    pub cpu: Cpu,
    pub gpu: Option<Gpu>,
    pub ram_used: u64,
    pub ram_total: u64,
    pub net_name: String,
    /// Bytes per second.
    pub net_down: f64,
    pub net_up: f64,
    pub net_history: History,
    pub disk_read: f64,
    pub disk_write: f64,
    pub drives: Vec<Drive>,
    pub processes: Vec<Process>,
    pub uptime_secs: u64,
}

pub struct Sensors {
    pub stats: Stats,
    pdh: Option<Pdh>,
    nvml: Option<Nvml>,
    any_gpu: Option<AnyGpu>,
    cpu: Option<CpuDriver>,
    net_prev: Option<(u32, u64, u64, Instant)>,
    procs: ProcessSampler,
    tick: u64,
}

impl Sensors {
    pub fn new() -> Self {
        // For checking the vendor-neutral readings on a PC with an NVIDIA card.
        let skip_nvml = std::env::args().any(|a| a == "--windows-gpu");
        let nvml = if skip_nvml { None } else { Nvml::open() };
        let any_gpu = if nvml.is_none() { AnyGpu::open() } else { None };
        let mut s = Sensors {
            stats: Stats::default(),
            pdh: Pdh::open(),
            nvml,
            any_gpu,
            cpu: CpuDriver::open(),
            net_prev: None,
            procs: ProcessSampler::default(),
            tick: 0,
        };
        s.stats.cpu.name = cpu_name();
        s.stats.cpu.temp_supported = cpu_temp_supported();
        s.sample(true);
        s
    }

    /// Called once per second. Listing the running apps is the slowest part, so only when it shows.
    pub fn sample(&mut self, list_apps: bool) {
        let st = &mut self.stats;
        if let Some(p) = &mut self.pdh {
            p.sample(st);
        }
        // Rate counters have no value until the second sample.
        if self.tick > 0 {
            let usage = st.cpu.usage;
            st.cpu.history.push(usage);
        }
        if let Some(a) = &mut self.cpu {
            a.sample(&mut st.cpu);
        }
        if let Some(n) = &self.nvml {
            n.sample(st.gpu.get_or_insert_with(Gpu::default), self.tick % 4 == 0);
        }
        if let Some(g) = &mut self.any_gpu {
            g.sample(st.gpu.get_or_insert_with(Gpu::default));
        }
        st.cpu.peak = hottest(st.cpu.peak, st.cpu.temp);
        if let Some(g) = &mut st.gpu {
            g.peak = hottest(g.peak, g.temp);
        }
        unsafe {
            let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            let _ = GlobalMemoryStatusEx(&mut m);
            st.ram_total = m.ullTotalPhys;
            st.ram_used = m.ullTotalPhys - m.ullAvailPhys;
            st.uptime_secs = GetTickCount64() / 1000;
        }
        sample_net(st, &mut self.net_prev);
        if self.tick % 30 == 0 {
            st.drives = drives();
        }
        if list_apps && self.tick % 2 == 0 {
            self.procs.sample(&mut st.processes);
        }
        self.tick += 1;
    }
}

fn hottest(a: Option<f32>, b: Option<f32>) -> Option<f32> {
    a.into_iter().chain(b).reduce(f32::max)
}

fn cpu_name() -> String {
    let mut buf = [0u16; 128];
    let mut len = size_of_val(&buf) as u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        );
    }
    let s = from_wide(&buf);
    s.split(" w/").next().unwrap_or("").trim().to_string()
}

pub fn from_wide(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
}

fn sample_net(st: &mut Stats, prev: &mut Option<(u32, u64, u64, Instant)>) {
    unsafe {
        // Looks up which adapter routes to the internet. Sends no traffic.
        let mut index = 0u32;
        if GetBestInterface(u32::from_ne_bytes([1, 1, 1, 1]), &mut index) != 0 {
            *prev = None;
            st.net_name.clear();
            st.net_down = 0.0;
            st.net_up = 0.0;
            st.net_history.push(0.0);
            return;
        }
        let mut row = MIB_IF_ROW2 { InterfaceIndex: index, ..Default::default() };
        if GetIfEntry2(&mut row).0 != 0 {
            return;
        }
        let now = Instant::now();
        if let Some((i, rx, tx, t)) = *prev {
            let dt = (now - t).as_secs_f64();
            if i == index && dt > 0.05 {
                st.net_down = row.InOctets.saturating_sub(rx) as f64 / dt;
                st.net_up = row.OutOctets.saturating_sub(tx) as f64 / dt;
                st.net_history.push(st.net_down as f32);
            }
        }
        st.net_name = from_wide(&row.Alias);
        *prev = Some((index, row.InOctets, row.OutOctets, now));
    }
}

fn drives() -> Vec<Drive> {
    let mut out = Vec::new();
    unsafe {
        let mask = GetLogicalDrives();
        for i in 0..26u8 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i) as char;
            let root: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
            let root = PCWSTR(root.as_ptr());
            const FIXED: u32 = 3;
            if GetDriveTypeW(root) != FIXED {
                continue;
            }
            let (mut free, mut total) = (0u64, 0u64);
            if GetDiskFreeSpaceExW(root, None, Some(&mut total), Some(&mut free)).is_ok() && total > 0 {
                out.push(Drive { letter, free, total });
            }
        }
    }
    out
}

// ---------------------------------------------------------------- PDH counters

#[repr(C)]
struct PdhValue {
    status: u32,
    value: f64,
}
#[repr(C)]
struct PdhItem {
    name: *const u16,
    v: PdhValue,
}
#[link(name = "pdh", kind = "raw-dylib")]
extern "system" {
    fn PdhOpenQueryW(src: *const u16, user: usize, query: *mut isize) -> u32;
    fn PdhAddEnglishCounterW(query: isize, path: PCWSTR, user: usize, counter: *mut isize) -> u32;
    fn PdhCollectQueryData(query: isize) -> u32;
    fn PdhGetFormattedCounterValue(counter: isize, fmt: u32, ty: *mut u32, v: *mut PdhValue) -> u32;
    fn PdhGetFormattedCounterArrayW(c: isize, fmt: u32, size: *mut u32, count: *mut u32, items: *mut PdhItem) -> u32;
}
const PDH_FMT_DOUBLE: u32 = 0x200;

struct Pdh {
    query: isize,
    util: isize,
    perf: isize,
    freq: isize,
    read: isize,
    write: isize,
    buf: Vec<u64>,
}

impl Pdh {
    fn open() -> Option<Self> {
        unsafe {
            let mut query = 0;
            if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                return None;
            }
            let add = |path| {
                let mut c = 0;
                PdhAddEnglishCounterW(query, path, 0, &mut c);
                c
            };
            Some(Pdh {
                query,
                // "Utility" is the counter Task Manager shows.
                util: add(w!("\\Processor Information(*)\\% Processor Utility")),
                perf: add(w!("\\Processor Information(_Total)\\% Processor Performance")),
                freq: add(w!("\\Processor Information(0,0)\\Processor Frequency")),
                read: add(w!("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec")),
                write: add(w!("\\PhysicalDisk(_Total)\\Disk Write Bytes/sec")),
                buf: Vec::new(),
            })
        }
    }

    fn value(c: isize) -> Option<f64> {
        let mut v = PdhValue { status: 0, value: 0.0 };
        const NOCAP100: u32 = 0x8000;
        let r = unsafe { PdhGetFormattedCounterValue(c, PDH_FMT_DOUBLE | NOCAP100, std::ptr::null_mut(), &mut v) };
        (r == 0 && v.status <= 1).then_some(v.value)
    }

    fn sample(&mut self, st: &mut Stats) {
        unsafe {
            PdhCollectQueryData(self.query);
            st.disk_read = Self::value(self.read).unwrap_or(0.0);
            st.disk_write = Self::value(self.write).unwrap_or(0.0);
            st.cpu.ghz = match (Self::value(self.perf), Self::value(self.freq)) {
                (Some(p), Some(f)) => Some((p / 100.0 * f / 1000.0) as f32),
                _ => None,
            };

            let (mut size, mut count) = (0u32, 0u32);
            PdhGetFormattedCounterArrayW(self.util, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut());
            self.buf.resize(size as usize / 8 + 1, 0);
            size = (self.buf.len() * 8) as u32;
            let items = self.buf.as_mut_ptr().cast::<PdhItem>();
            if PdhGetFormattedCounterArrayW(self.util, PDH_FMT_DOUBLE, &mut size, &mut count, items) != 0 {
                return;
            }
            let mut cores: Vec<(u32, u32, f32)> = Vec::with_capacity(count as usize);
            for it in std::slice::from_raw_parts(items, count as usize) {
                let name = PCWSTR(it.name).to_string().unwrap_or_default();
                let v = it.v.value.clamp(0.0, 100.0) as f32;
                if name == "_Total" {
                    st.cpu.usage = v;
                } else if let Some((g, c)) = name.split_once(',') {
                    if let (Ok(g), Ok(c)) = (g.parse(), c.parse()) {
                        cores.push((g, c, v));
                    }
                }
            }
            cores.sort_by_key(|c| (c.0, c.1));
            st.cpu.cores = cores.into_iter().map(|c| c.2).collect();
        }
    }
}

// ---------------------------------------------------------------- NVIDIA GPU

type Dev = *mut c_void;
struct Nvml {
    dev: Dev,
    name: String,
    util: unsafe extern "C" fn(Dev, *mut [u32; 2]) -> i32,
    temp: unsafe extern "C" fn(Dev, u32, *mut u32) -> i32,
    mem: unsafe extern "C" fn(Dev, *mut [u64; 3]) -> i32,
    power: unsafe extern "C" fn(Dev, *mut u32) -> i32,
    clock: unsafe extern "C" fn(Dev, u32, *mut u32) -> i32,
    fan: unsafe extern "C" fn(Dev, *mut u32) -> i32,
}

impl Nvml {
    fn open() -> Option<Self> {
        unsafe {
            let lib = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            macro_rules! f {
                ($n:literal) => {
                    std::mem::transmute(GetProcAddress(lib, s!($n))?)
                };
            }
            let init: unsafe extern "C" fn() -> i32 = f!("nvmlInit_v2");
            let get: unsafe extern "C" fn(u32, *mut Dev) -> i32 = f!("nvmlDeviceGetHandleByIndex_v2");
            let get_name: unsafe extern "C" fn(Dev, *mut c_char, u32) -> i32 = f!("nvmlDeviceGetName");
            let mut dev = std::ptr::null_mut();
            if init() != 0 || get(0, &mut dev) != 0 {
                return None;
            }
            let mut name = [0 as c_char; 96];
            get_name(dev, name.as_mut_ptr(), 95);
            Some(Nvml {
                dev,
                name: CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned(),
                util: f!("nvmlDeviceGetUtilizationRates"),
                temp: f!("nvmlDeviceGetTemperature"),
                mem: f!("nvmlDeviceGetMemoryInfo"),
                power: f!("nvmlDeviceGetPowerUsage"),
                clock: f!("nvmlDeviceGetClockInfo"),
                fan: f!("nvmlDeviceGetFanSpeed"),
            })
        }
    }

    fn sample(&self, g: &mut Gpu, read_fan: bool) {
        unsafe {
            if g.name.is_empty() {
                g.name = self.name.clone();
            }
            let read = |r: i32, v: u32| (r == 0).then_some(v);
            let mut u = [0u32; 2];
            g.usage = ((self.util)(self.dev, &mut u) == 0).then_some(u[0] as f32);
            let mut v = 0;
            let r = (self.temp)(self.dev, 0, &mut v);
            g.temp = read(r, v).map(|t| t as f32);
            let mut v = 0;
            let r = (self.power)(self.dev, &mut v);
            g.watts = read(r, v).map(|mw| mw as f32 / 1000.0);
            let mut v = 0;
            let r = (self.clock)(self.dev, 0, &mut v);
            g.mhz = read(r, v);
            // Slower to read than all the rest together.
            if read_fan {
                let mut v = 0;
                let r = (self.fan)(self.dev, &mut v);
                g.fan = read(r, v);
            }
            let mut m = [0u64; 3]; // total, free, used
            if (self.mem)(self.dev, &mut m) == 0 {
                g.mem_total = m[0];
                g.mem_used = m[2];
            }
            g.history.push(g.usage.unwrap_or(0.0));
        }
    }
}

// ------------------------------------------- CPU temperature and power (PawnIO)

const AMD_MODULE: &[u8] = include_bytes!("../assets/AMDFamily17.bin");
const INTEL_MODULE: &[u8] = include_bytes!("../assets/IntelMSR.bin");

#[derive(Clone, Copy)]
enum Vendor {
    Amd,
    Intel,
}
impl Vendor {
    fn detect() -> Option<Self> {
        #[allow(unused_unsafe)]
        let r = unsafe { std::arch::x86_64::__cpuid(0) };
        let id = [r.ebx, r.edx, r.ecx].map(u32::to_le_bytes).concat();
        match &id[..] {
            b"AuthenticAMD" => Some(Vendor::Amd),
            b"GenuineIntel" => Some(Vendor::Intel),
            _ => None,
        }
    }
}

/// Intel reports degrees below the chip's limit, not the temperature itself.
fn intel_temp(target: u64, status: u64) -> Option<f32> {
    let limit = (target >> 16 & 0xFF) as f32;
    let below = (status >> 16 & 0x7F) as f32;
    (limit > 0.0 && status != 0).then_some(limit - below)
}

type PawnExecute =
    unsafe extern "system" fn(HANDLE, *const c_char, *const u64, usize, *mut u64, usize, *mut usize) -> i32;

struct CpuDriver {
    vendor: Vendor,
    handle: HANDLE,
    execute: PawnExecute,
    pci_lock: Option<HANDLE>,
    joules_per_unit: Option<f64>,
    energy_prev: Option<(u32, Instant)>,
}

/// Whether admin rights would make the CPU temperature readable on this PC.
pub fn cpu_temp_supported() -> bool {
    Vendor::detect().is_some() && std::path::Path::new(PAWNIO_DLL).exists()
}
const PAWNIO_DLL: &str = "C:\\Program Files\\PawnIO\\PawnIOLib.dll";

impl CpuDriver {
    /// Fails (and the UI hides the values) without the driver or admin rights.
    fn open() -> Option<Self> {
        let vendor = Vendor::detect()?;
        let (module, unit_reg) = match vendor {
            Vendor::Amd => (AMD_MODULE, 0xC001_0299),
            Vendor::Intel => (INTEL_MODULE, 0x606),
        };
        unsafe {
            let path: Vec<u16> = PAWNIO_DLL.encode_utf16().chain([0]).collect();
            let lib = LoadLibraryW(PCWSTR(path.as_ptr())).ok()?;
            let open: unsafe extern "system" fn(*mut HANDLE) -> i32 =
                std::mem::transmute(GetProcAddress(lib, s!("pawnio_open"))?);
            let load: unsafe extern "system" fn(HANDLE, *const u8, usize) -> i32 =
                std::mem::transmute(GetProcAddress(lib, s!("pawnio_load"))?);
            let execute: PawnExecute = std::mem::transmute(GetProcAddress(lib, s!("pawnio_execute"))?);
            let mut handle = HANDLE::default();
            if open(&mut handle) < 0 || load(handle, module.as_ptr(), module.len()) < 0 {
                return None;
            }
            let mut a = CpuDriver {
                vendor,
                handle,
                execute,
                // Shared by convention between hardware monitors, so reads don't interleave.
                pci_lock: CreateMutexW(None, false, w!("Global\\Access_PCI")).ok(),
                joules_per_unit: None,
                energy_prev: None,
            };
            a.joules_per_unit = a.read(c"ioctl_read_msr", unit_reg).map(|v| 0.5f64.powi((v >> 8 & 0x1F) as i32));
            Some(a)
        }
    }

    fn read(&self, func: &CStr, reg: u64) -> Option<u64> {
        let (mut out, mut n) = (0u64, 0usize);
        let r = unsafe { (self.execute)(self.handle, func.as_ptr(), &reg, 1, &mut out, 1, &mut n) };
        (r >= 0 && n == 1).then_some(out)
    }

    fn read_temp(&self) -> Option<f32> {
        match self.vendor {
            Vendor::Amd => self.amd_temp(),
            Vendor::Intel => {
                let target = self.read(c"ioctl_read_msr", 0x1A2)?;
                intel_temp(target, self.read(c"ioctl_read_msr", 0x1B1)?)
            }
        }
    }

    fn amd_temp(&self) -> Option<f32> {
        unsafe {
            if let Some(m) = self.pci_lock {
                let w = WaitForSingleObject(m, 20);
                if w != WAIT_OBJECT_0 && w != WAIT_ABANDONED {
                    return None;
                }
            }
            let v = self.read(c"ioctl_read_smn", 0x0005_9800);
            if let Some(m) = self.pci_lock {
                let _ = ReleaseMutex(m);
            }
            let v = v? as u32;
            // Bit 19, or both bits 16-17, select the range that starts at -49 degrees.
            let offset = if v & (1 << 19) != 0 || v & 0x30000 == 0x30000 { 49.0 } else { 0.0 };
            Some((v >> 21) as f32 * 0.125 - offset)
        }
    }

    fn sample(&mut self, cpu: &mut Cpu) {
        // Keep the last reading if another monitor briefly holds the lock.
        if let Some(t) = self.read_temp() {
            cpu.temp = Some(t);
        }
        let energy_reg = match self.vendor {
            Vendor::Amd => 0xC001_029B,
            Vendor::Intel => 0x611,
        };
        if let (Some(j), Some(e)) = (self.joules_per_unit, self.read(c"ioctl_read_msr", energy_reg)) {
            let (e, now) = (e as u32, Instant::now());
            if let Some((pe, pt)) = self.energy_prev {
                let dt = (now - pt).as_secs_f64();
                if dt > 0.05 {
                    cpu.watts = Some((e.wrapping_sub(pe) as f64 * j / dt) as f32);
                }
            }
            self.energy_prev = Some((e, now));
        }
    }
}

// ---------------------------------------------------------------- processes

#[link(name = "ntdll", kind = "raw-dylib")]
extern "system" {
    fn NtQuerySystemInformation(class: u32, buf: *mut c_void, len: u32, needed: *mut u32) -> i32;
}

#[derive(Default)]
struct ProcessSampler {
    buf: Vec<u64>,
    prev: HashMap<usize, u64>,
    at: Option<Instant>,
}

impl ProcessSampler {
    /// Fills `out` with the busiest apps, adding up processes that share a name.
    fn sample(&mut self, out: &mut Vec<Process>) {
        unsafe {
            loop {
                let mut need = 0;
                let len = (self.buf.len() * 8) as u32;
                let r = NtQuerySystemInformation(5, self.buf.as_mut_ptr().cast(), len, &mut need);
                if r == 0 {
                    break;
                }
                if need <= len {
                    return;
                }
                self.buf.resize(need as usize / 8 + 8192, 0);
            }
            let now = Instant::now();
            let cpus = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
            // Process times are in 100 ns units.
            let span = self.at.map(|t| (now - t).as_secs_f64() * 1e7 * cpus);
            self.at = Some(now);

            let mut times = HashMap::with_capacity(self.prev.len() + 16);
            let mut apps: HashMap<&[u16], (f32, u64)> = HashMap::new();
            let mut p = self.buf.as_ptr().cast::<u8>();
            loop {
                // Offsets into SYSTEM_PROCESS_INFORMATION (64-bit).
                let next = p.cast::<u32>().read();
                let private_ws = p.add(8).cast::<u64>().read();
                let time = p.add(40).cast::<u64>().read() + p.add(48).cast::<u64>().read();
                let name_len = p.add(56).cast::<u16>().read() as usize / 2;
                let name_ptr = p.add(64).cast::<*const u16>().read();
                let pid = p.add(80).cast::<usize>().read();
                if pid != 0 && !name_ptr.is_null() {
                    // Points into `buf`, so only the names that end up on screen are copied.
                    let name = std::slice::from_raw_parts(name_ptr, name_len);

                    let used = match (span, self.prev.get(&pid)) {
                        (Some(s), Some(&t)) if s > 0.0 => (time.saturating_sub(t) as f64 / s * 100.0) as f32,
                        _ => 0.0,
                    };
                    let a = apps.entry(name).or_default();
                    a.0 += used;
                    a.1 += private_ws;
                    times.insert(pid, time);
                }
                if next == 0 {
                    break;
                }
                p = p.add(next as usize);
            }
            self.prev = times;
            let mut apps: Vec<_> = apps.into_iter().collect();
            apps.sort_unstable_by(|(_, a), (_, b)| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
            out.clear();
            out.extend(apps.iter().take(12).map(|&(name, (cpu, mem))| {
                let name = String::from_utf16_lossy(name);
                Process { name: name.strip_suffix(".exe").unwrap_or(&name).to_string(), cpu, mem }
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_only_rises() {
        assert_eq!(hottest(None, None), None);
        assert_eq!(hottest(None, Some(50.0)), Some(50.0));
        assert_eq!(hottest(Some(60.0), Some(50.0)), Some(60.0));
        assert_eq!(hottest(Some(60.0), None), Some(60.0));
    }

    #[test]
    fn intel_temperature_counts_down_from_the_limit() {
        // 100 degree limit, 42 below it, with the "valid" bit set as on real chips.
        assert_eq!(intel_temp(100 << 16, 1 << 31 | 42 << 16), Some(58.0));
        // Other bits in both registers must not leak in.
        assert_eq!(intel_temp(0x0F69_0000, 0x8805_2A8C), Some(100.0));
        assert_eq!(intel_temp(0, 0), None);
    }

    /// Needs an NVIDIA card: checks the vendor-neutral readings against NVIDIA's own.
    #[test]
    fn windows_gpu_readings_match_nvml() {
        let (Some(nv), Some(mut any)) = (Nvml::open(), AnyGpu::open()) else { return };
        let (mut a, mut b) = (Gpu::default(), Gpu::default());
        any.sample(&mut b);
        let (mut ua, mut ub, n) = (0.0, 0.0, 12);
        for _ in 0..n {
            std::thread::sleep(std::time::Duration::from_secs(1));
            nv.sample(&mut a, true);
            any.sample(&mut b);
            ua += a.usage.unwrap() / n as f32;
            ub += b.usage.unwrap() / n as f32;
        }
        let gb = |v: u64| v as f64 / (1u64 << 30) as f64;
        for (g, u) in [(&a, ua), (&b, ub)] {
            println!(
                "{} | usage {u:.1} | {:?} C | {:?} MHz | {:?} W {:?}% | fan {:?}% {:?} rpm | {:.2}/{:.2} GB",
                g.name, g.temp, g.mhz, g.watts, g.power_percent, g.fan, g.fan_rpm, gb(g.mem_used), gb(g.mem_total)
            );
        }
        assert!((a.temp.unwrap() - b.temp.unwrap()).abs() <= 3.0);
        assert!((ua - ub).abs() <= 15.0);
        assert!((gb(a.mem_total) - gb(b.mem_total)).abs() < 0.5);
        assert!((gb(a.mem_used) - gb(b.mem_used)).abs() < 1.0);
    }
}
