//! What this computer is doing, for the visualizer (`ui/visualizer.rs`): how busy the
//! processor and the graphics card are, how full memory is, and how fast the drives
//! and the network move data. A sampler thread reads the kernel's counters once a
//! second while the visualizer shows, and stops when it's hidden. Linux only for now:
//! elsewhere nothing is measured.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Whether this platform can be measured.
pub const SUPPORTED: bool = cfg!(target_os = "linux");

/// Something measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metric {
    Cpu,
    Ram,
    Gpu,
    Nvme,
    Ssd,
    Net,
}

impl Metric {
    pub const ALL: [Metric; 6] = [
        Metric::Cpu,
        Metric::Ram,
        Metric::Gpu,
        Metric::Nvme,
        Metric::Ssd,
        Metric::Net,
    ];

    /// The name in commands and saved settings.
    pub fn id(self) -> &'static str {
        match self {
            Metric::Cpu => "cpu",
            Metric::Ram => "ram",
            Metric::Gpu => "gpu",
            Metric::Nvme => "nvme",
            Metric::Ssd => "ssd",
            Metric::Net => "net",
        }
    }

    pub fn parse(text: &str) -> Option<Metric> {
        let text = text.trim().to_lowercase();
        Some(match text.as_str() {
            "cpu" | "processor" => Metric::Cpu,
            "ram" | "memory" | "mem" => Metric::Ram,
            "gpu" | "graphics" => Metric::Gpu,
            "nvme" => Metric::Nvme,
            "ssd" | "sata" | "disk" | "hdd" => Metric::Ssd,
            "net" | "network" => Metric::Net,
            _ => return None,
        })
    }

    pub fn title(self) -> &'static str {
        match self {
            Metric::Cpu => "CPU",
            Metric::Ram => "RAM",
            Metric::Gpu => "GPU",
            Metric::Nvme => "NVMe",
            Metric::Ssd => "SSD",
            Metric::Net => "Network",
        }
    }

    /// What is measured, in a sentence.
    pub fn meaning(self) -> &'static str {
        match self {
            Metric::Cpu => "how busy the processor is, with its clock speed",
            Metric::Ram => "how much memory is in use",
            Metric::Gpu => "how busy the busiest graphics card is, with its clock speed",
            Metric::Nvme => "how fast the NVMe drives read and write",
            Metric::Ssd => "how fast the other drives (SATA SSDs and disks) read and write",
            Metric::Net => "how fast the network sends and receives",
        }
    }
}

/// One reading. `None` is something this computer doesn't have or doesn't report.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    /// The share of processor time spent working, 0 to 1.
    pub cpu: Option<f32>,
    /// The fastest core's clock.
    pub cpu_mhz: Option<f32>,
    /// Memory in use and in all, in bytes.
    pub ram: Option<(u64, u64)>,
    /// The busiest graphics card, 0 to 1.
    pub gpu: Option<f32>,
    pub gpu_mhz: Option<f32>,
    /// Bytes read and written a second, over all NVMe drives.
    pub nvme: Option<f64>,
    /// The same over every other drive.
    pub ssd: Option<f64>,
    /// Bytes received and sent a second.
    pub net: Option<(f64, f64)>,
}

/// Where `rate` (bytes a second) sits between `low` and `high`, on a scale where each
/// step is ten times the last: a trickle still shows, and a flood doesn't hide it.
fn log_level(rate: f64, low: f64, high: f64) -> f32 {
    if rate <= low {
        return 0.;
    }
    ((rate / low).log10() / (high / low).log10()).clamp(0., 1.) as f32
}

impl Sample {
    /// How lively `metric` is, 0 (idle) to 1 (flat out); `None` when it isn't measured.
    pub fn level(&self, metric: Metric) -> Option<f32> {
        match metric {
            Metric::Cpu => self.cpu,
            Metric::Ram => self
                .ram
                .filter(|(_, total)| *total > 0)
                .map(|(used, total)| (used as f64 / total as f64) as f32),
            Metric::Gpu => self.gpu,
            // 32 KB/s up to 2 GB/s, 500 MB/s, and a gigabit link.
            Metric::Nvme => self.nvme.map(|r| log_level(r, 32e3, 2e9)),
            Metric::Ssd => self.ssd.map(|r| log_level(r, 32e3, 5e8)),
            Metric::Net => self.net.map(|(down, up)| log_level(down + up, 2e3, 1.25e8)),
        }
    }

    /// The reading in a few characters: "cpu 12% 4.1GHz".
    pub fn readout(&self, metric: Metric) -> String {
        let name = metric.id();
        let percent = |v: f32| format!("{:.0}%", v * 100.);
        let clock = |mhz: Option<f32>| match mhz {
            Some(mhz) if mhz >= 1000. => format!(" {:.1}GHz", mhz / 1000.),
            Some(mhz) if mhz > 0. => format!(" {mhz:.0}MHz"),
            _ => String::new(),
        };
        match metric {
            Metric::Cpu => match self.cpu {
                Some(v) => format!("{name} {}{}", percent(v), clock(self.cpu_mhz)),
                None => format!("{name} –"),
            },
            Metric::Gpu => match self.gpu {
                Some(v) => format!("{name} {}{}", percent(v), clock(self.gpu_mhz)),
                None => format!("{name} –"),
            },
            Metric::Ram => match self.ram {
                Some((used, total)) if total > 0 => format!(
                    "{name} {} of {:.0}G",
                    percent((used as f64 / total as f64) as f32),
                    total as f64 / 1073741824.
                ),
                _ => format!("{name} –"),
            },
            Metric::Nvme => match self.nvme {
                Some(rate) => format!("{name} {}/s", bytes(rate)),
                None => format!("{name} –"),
            },
            Metric::Ssd => match self.ssd {
                Some(rate) => format!("{name} {}/s", bytes(rate)),
                None => format!("{name} –"),
            },
            Metric::Net => match self.net {
                Some((down, up)) => format!("{name} ↓{} ↑{}", bytes(down), bytes(up)),
                None => format!("{name} –"),
            },
        }
    }
}

/// A byte count in a few characters: "0", "12K", "3.4M", "1.2G".
fn bytes(n: f64) -> String {
    if n < 1e3 {
        "0".into()
    } else if n < 1e6 {
        format!("{:.0}K", n / 1e3)
    } else if n < 1e9 {
        format!("{:.1}M", n / 1e6)
    } else {
        format!("{:.1}G", n / 1e9)
    }
}

/// Reads the computer once a second on its own thread until dropped.
pub struct Sampler {
    latest: Arc<Mutex<Sample>>,
    alive: Arc<AtomicBool>,
}

impl Sampler {
    pub fn start() -> Sampler {
        let latest = Arc::new(Mutex::new(Sample::default()));
        let alive = Arc::new(AtomicBool::new(true));
        #[cfg(target_os = "linux")]
        {
            let (latest, alive) = (latest.clone(), alive.clone());
            let spawned = std::thread::Builder::new()
                .name("vitals".into())
                .spawn(move || linux::run(&latest, &alive));
            if let Err(error) = spawned {
                tracing::warn!(%error, "couldn't start the vitals sampler");
            }
        }
        Sampler { latest, alive }
    }

    /// The last reading (all `None` until the first one lands).
    pub fn latest(&self) -> Sample {
        *self.latest.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

/// `/proc/stat`'s first line: jiffies spent working, and in all.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_cpu(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().next()?.strip_prefix("cpu ")?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .filter_map(|f| f.parse().ok())
        .collect();
    if fields.len() < 5 {
        return None;
    }
    // user nice system idle iowait irq softirq steal; guest time is already in user.
    let total: u64 = fields.iter().take(8).sum();
    let idle = fields[3] + fields[4];
    Some((total.saturating_sub(idle), total))
}

/// `/proc/meminfo`: bytes in use (not available to programs), and in all.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_meminfo(meminfo: &str) -> Option<(u64, u64)> {
    let field = |name: &str| {
        meminfo
            .lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
    };
    let total = field("MemTotal")?;
    let available = field("MemAvailable")?;
    Some((total.saturating_sub(available) * 1024, total * 1024))
}

/// Whether `name` is a whole drive (not a partition or a virtual device), and if so
/// whether it's NVMe.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn whole_drive(name: &str) -> Option<bool> {
    let all = |text: &str, test: fn(char) -> bool| !text.is_empty() && text.chars().all(test);
    if let Some(rest) = name.strip_prefix("nvme") {
        // nvme0n1 is a drive; nvme0n1p2 a partition.
        return (!rest.contains('p')).then_some(true);
    }
    if let Some(rest) = name.strip_prefix("mmcblk") {
        return all(rest, |c| c.is_ascii_digit()).then_some(false);
    }
    ["xvd", "sd", "vd", "hd"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .filter(|rest| all(rest, |c| c.is_ascii_lowercase()))
        .map(|_| false)
}

/// `/proc/diskstats`: bytes read and written so far by NVMe drives and by the others,
/// each `None` when there's no such drive.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_diskstats(diskstats: &str) -> (Option<u64>, Option<u64>) {
    let (mut nvme, mut other) = (None, None);
    for line in diskstats.lines() {
        let mut fields = line.split_whitespace().skip(2);
        let Some(is_nvme) = fields.next().and_then(whole_drive) else {
            continue;
        };
        // After the name: reads, merged, sectors read, ms, writes, merged, sectors written.
        let rest: Vec<u64> = fields.take(7).filter_map(|f| f.parse().ok()).collect();
        if rest.len() < 7 {
            continue;
        }
        let slot = if is_nvme { &mut nvme } else { &mut other };
        *slot = Some(slot.unwrap_or(0) + (rest[2] + rest[6]) * 512);
    }
    (nvme, other)
}

/// `/proc/net/dev`: bytes received and sent so far, over the real interfaces (not the
/// loopback, nor bridges and container links that would count traffic twice).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_netdev(netdev: &str) -> Option<(u64, u64)> {
    let mut sums = None;
    for line in netdev.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name == "lo"
            || ["veth", "docker", "br-", "virbr"]
                .iter()
                .any(|p| name.starts_with(p))
        {
            continue;
        }
        let fields: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|f| f.parse().ok())
            .collect();
        if fields.len() < 9 {
            continue;
        }
        let (down, up) = sums.unwrap_or((0, 0));
        sums = Some((down + fields[0], up + fields[8]));
    }
    sums
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    /// The counters a rate is worked out from, as last read.
    #[derive(Default)]
    struct Counters {
        cpu: Option<(u64, u64)>,
        nvme: Option<u64>,
        other: Option<u64>,
        net: Option<(u64, u64)>,
    }

    /// Reads `path` into `buffer` (reused, so a reading allocates nothing new).
    fn read<'a>(path: &str, buffer: &'a mut String) -> &'a str {
        use std::io::Read;
        buffer.clear();
        if let Ok(mut file) = std::fs::File::open(path) {
            let _ = file.read_to_string(buffer);
        }
        buffer
    }

    /// Up to sixteen of the processor's clock-speed files, spread over its cores:
    /// enough to catch the fastest without opening hundreds of files a second.
    fn clock_files() -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = std::fs::read_dir("/sys/devices/system/cpu/cpufreq")
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join("scaling_cur_freq"))
            .filter(|p| p.exists())
            .collect();
        files.sort();
        let step = files.len().div_ceil(16).max(1);
        files.into_iter().step_by(step).collect()
    }

    pub(super) fn run(latest: &Mutex<Sample>, alive: &AtomicBool) {
        let clocks = clock_files();
        let mut gpu = Gpu::find();
        let mut buffer = String::with_capacity(16 * 1024);
        let mut before = Counters::default();
        let mut read_at = Instant::now();
        let mut first = true;
        while alive.load(Ordering::Relaxed) {
            let now = Instant::now();
            let seconds = now.duration_since(read_at).as_secs_f64().max(0.05);
            read_at = now;
            let mut sample = Sample::default();

            let cpu = parse_cpu(read("/proc/stat", &mut buffer));
            if let (Some((busy, total)), Some((busy_before, total_before))) = (cpu, before.cpu) {
                let spent = total.saturating_sub(total_before);
                if spent > 0 {
                    let share = busy.saturating_sub(busy_before) as f32 / spent as f32;
                    sample.cpu = Some(share.clamp(0., 1.));
                }
            }
            sample.cpu_mhz = clocks
                .iter()
                .filter_map(|path| {
                    let khz: f32 = std::fs::read_to_string(path).ok()?.trim().parse().ok()?;
                    Some(khz / 1000.)
                })
                .reduce(f32::max);
            sample.ram = parse_meminfo(read("/proc/meminfo", &mut buffer));

            let (nvme, other) = parse_diskstats(read("/proc/diskstats", &mut buffer));
            let rate = |now: Option<u64>, before: Option<u64>| match (now, before) {
                (Some(now), Some(before)) => Some(now.saturating_sub(before) as f64 / seconds),
                // A drive is there, but there's nothing to compare with yet.
                (Some(_), None) => Some(0.),
                _ => None,
            };
            sample.nvme = rate(nvme, before.nvme);
            sample.ssd = rate(other, before.other);

            let net = parse_netdev(read("/proc/net/dev", &mut buffer));
            sample.net = match (net, before.net) {
                (Some((down, up)), Some((down_before, up_before))) => Some((
                    down.saturating_sub(down_before) as f64 / seconds,
                    up.saturating_sub(up_before) as f64 / seconds,
                )),
                (Some(_), None) => Some((0., 0.)),
                _ => None,
            };
            before = Counters {
                cpu,
                nvme,
                other,
                net,
            };
            if let Some((busy, mhz)) = gpu.as_mut().and_then(Gpu::read) {
                sample.gpu = Some(busy);
                sample.gpu_mhz = mhz;
            }
            *latest.lock().unwrap_or_else(|e| e.into_inner()) = sample;

            // The first rates come after a short wait, so the scene wakes up quickly;
            // after that, once a second, in short sleeps so a hidden visualizer's
            // thread ends promptly.
            let naps = if std::mem::take(&mut first) { 1 } else { 4 };
            for _ in 0..naps {
                if !alive.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }

    /// Where graphics-card readings come from.
    enum Gpu {
        /// NVIDIA's management library, loaded when it's installed.
        Nvidia(Nvml),
        /// The kernel's own figure (AMD cards): files holding a percentage.
        Sysfs(Vec<PathBuf>),
    }

    impl Gpu {
        fn find() -> Option<Gpu> {
            if let Some(nvml) = Nvml::load() {
                return Some(Gpu::Nvidia(nvml));
            }
            let files: Vec<PathBuf> = std::fs::read_dir("/sys/class/drm")
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path().join("device/gpu_busy_percent"))
                .filter(|p| p.exists())
                .collect();
            (!files.is_empty()).then_some(Gpu::Sysfs(files))
        }

        /// The busiest card (0 to 1), and its clock when it's known.
        fn read(&mut self) -> Option<(f32, Option<f32>)> {
            match self {
                Gpu::Nvidia(nvml) => nvml.read(),
                Gpu::Sysfs(files) => files
                    .iter()
                    .filter_map(|path| {
                        let percent: f32 =
                            std::fs::read_to_string(path).ok()?.trim().parse().ok()?;
                        Some((percent / 100.).clamp(0., 1.))
                    })
                    .reduce(f32::max)
                    .map(|busy| (busy, None)),
            }
        }
    }

    /// `nvmlUtilization_t`.
    #[repr(C)]
    #[derive(Default)]
    struct Utilization {
        gpu: libc::c_uint,
        memory: libc::c_uint,
    }

    type Device = *mut libc::c_void;

    /// libnvidia-ml, opened by name at run time so mage needs nothing from NVIDIA to
    /// build or to start. Asking it costs far less than running `nvidia-smi`.
    struct Nvml {
        devices: Vec<Device>,
        utilization: unsafe extern "C" fn(Device, *mut Utilization) -> libc::c_int,
        clock: Option<unsafe extern "C" fn(Device, libc::c_int, *mut libc::c_uint) -> libc::c_int>,
    }

    impl Nvml {
        fn load() -> Option<Nvml> {
            // SAFETY: the library is opened once and never closed, so the functions
            // found in it stay valid; each is called with the signature NVML documents.
            unsafe {
                let library = libc::dlopen(c"libnvidia-ml.so.1".as_ptr(), libc::RTLD_NOW);
                if library.is_null() {
                    return None;
                }
                let symbol = |name: &std::ffi::CStr| {
                    let found = libc::dlsym(library, name.as_ptr());
                    (!found.is_null()).then_some(found)
                };
                let init: unsafe extern "C" fn() -> libc::c_int =
                    std::mem::transmute(symbol(c"nvmlInit_v2")?);
                let count: unsafe extern "C" fn(*mut libc::c_uint) -> libc::c_int =
                    std::mem::transmute(symbol(c"nvmlDeviceGetCount_v2")?);
                let handle: unsafe extern "C" fn(libc::c_uint, *mut Device) -> libc::c_int =
                    std::mem::transmute(symbol(c"nvmlDeviceGetHandleByIndex_v2")?);
                let utilization = std::mem::transmute::<
                    *mut libc::c_void,
                    unsafe extern "C" fn(Device, *mut Utilization) -> libc::c_int,
                >(symbol(c"nvmlDeviceGetUtilizationRates")?);
                let clock = symbol(c"nvmlDeviceGetClockInfo").map(|found| {
                    std::mem::transmute::<
                        *mut libc::c_void,
                        unsafe extern "C" fn(Device, libc::c_int, *mut libc::c_uint) -> libc::c_int,
                    >(found)
                });
                if init() != 0 {
                    return None;
                }
                let mut cards: libc::c_uint = 0;
                if count(&mut cards) != 0 {
                    return None;
                }
                let devices: Vec<Device> = (0..cards)
                    .filter_map(|index| {
                        let mut device: Device = std::ptr::null_mut();
                        (handle(index, &mut device) == 0 && !device.is_null()).then_some(device)
                    })
                    .collect();
                (!devices.is_empty()).then_some(Nvml {
                    devices,
                    utilization,
                    clock,
                })
            }
        }

        fn read(&self) -> Option<(f32, Option<f32>)> {
            let mut busiest: Option<(f32, Device)> = None;
            for device in &self.devices {
                let mut reading = Utilization::default();
                // SAFETY: `device` came from NVML, and `reading` is the struct it fills.
                if unsafe { (self.utilization)(*device, &mut reading) } != 0 {
                    continue;
                }
                let busy = (reading.gpu as f32 / 100.).clamp(0., 1.);
                if busiest.is_none_or(|(most, _)| busy > most) {
                    busiest = Some((busy, *device));
                }
            }
            let (busy, device) = busiest?;
            let mhz = self.clock.and_then(|clock| {
                let mut mhz: libc::c_uint = 0;
                // SAFETY: as above; 0 is NVML_CLOCK_GRAPHICS.
                (unsafe { clock(device, 0, &mut mhz) } == 0 && mhz > 0).then_some(mhz as f32)
            });
            Some((busy, mhz))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processor_time_is_split_into_working_and_all() {
        let stat = "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4 5 6 7 8 9 10\n";
        assert_eq!(parse_cpu(stat), Some((150, 1000)));
        assert_eq!(parse_cpu("intr 1 2 3"), None);
    }

    #[test]
    fn memory_in_use_is_what_isnt_available() {
        let meminfo = "MemTotal:       16000000 kB\nMemFree:         1000000 kB\nMemAvailable:   12000000 kB\n";
        assert_eq!(
            parse_meminfo(meminfo),
            Some((4_000_000 * 1024, 16_000_000 * 1024))
        );
    }

    #[test]
    fn drives_are_counted_whole_and_by_kind() {
        assert_eq!(whole_drive("nvme0n1"), Some(true));
        assert_eq!(whole_drive("nvme0n1p2"), None);
        assert_eq!(whole_drive("sda"), Some(false));
        assert_eq!(whole_drive("sda1"), None);
        assert_eq!(whole_drive("mmcblk0"), Some(false));
        assert_eq!(whole_drive("mmcblk0p1"), None);
        assert_eq!(whole_drive("loop0"), None);
        assert_eq!(whole_drive("dm-0"), None);
        let diskstats = "\
 259       0 nvme0n1 10 0 1000 5 20 0 3000 9 0 0 0
 259       1 nvme0n1p1 10 0 1000 5 20 0 3000 9 0 0 0
   8       0 sda 1 0 10 1 1 0 6 1 0 0 0
   8       1 sda1 1 0 10 1 1 0 6 1 0 0 0
   7       0 loop0 5 0 50 0 0 0 0 0 0 0 0
";
        assert_eq!(
            parse_diskstats(diskstats),
            (Some(4000 * 512), Some(16 * 512))
        );
        assert_eq!(parse_diskstats(""), (None, None));
    }

    #[test]
    fn network_traffic_skips_the_loopback_and_container_links() {
        let netdev = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 999 1 0 0 0 0 0 0 999 1 0 0 0 0 0 0
  eth0: 1000 1 0 0 0 0 0 0 200 1 0 0 0 0 0 0
docker0: 50 1 0 0 0 0 0 0 50 1 0 0 0 0 0 0
 wlan0: 30 1 0 0 0 0 0 0 4 1 0 0 0 0 0 0
";
        assert_eq!(parse_netdev(netdev), Some((1030, 204)));
    }

    #[test]
    fn levels_run_from_idle_to_flat_out() {
        let sample = Sample {
            cpu: Some(0.25),
            cpu_mhz: Some(4100.),
            ram: Some((8 << 30, 32 << 30)),
            nvme: Some(0.),
            ssd: Some(5e8),
            net: Some((1.5e6, 2e4)),
            ..Sample::default()
        };
        assert_eq!(sample.level(Metric::Cpu), Some(0.25));
        assert_eq!(sample.level(Metric::Ram), Some(0.25));
        assert_eq!(sample.level(Metric::Gpu), None);
        assert_eq!(sample.level(Metric::Nvme), Some(0.));
        assert_eq!(sample.level(Metric::Ssd), Some(1.));
        let net = sample.level(Metric::Net).unwrap();
        assert!(net > 0.5 && net < 0.7, "{net}");
        assert_eq!(sample.readout(Metric::Cpu), "cpu 25% 4.1GHz");
        assert_eq!(sample.readout(Metric::Ram), "ram 25% of 32G");
        assert_eq!(sample.readout(Metric::Gpu), "gpu –");
        assert_eq!(sample.readout(Metric::Ssd), "ssd 500.0M/s");
        assert_eq!(sample.readout(Metric::Net), "net ↓1.5M ↑20K");
    }

    #[test]
    fn metrics_parse_by_their_names() {
        for metric in Metric::ALL {
            assert_eq!(Metric::parse(metric.id()), Some(metric));
        }
        assert_eq!(Metric::parse("Memory"), Some(Metric::Ram));
        assert_eq!(Metric::parse("fan"), None);
    }
}
