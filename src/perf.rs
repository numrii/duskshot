//! Resource log for `--trace` or the "Write performance logs" setting: memory, CPU,
//! handles and GPU memory, one line per sample, appended to `duskshot-perf.log` in the
//! log folder (see `log_dir`).
//!
//! Made for comparing versions and finding leaks, not for watching the app live, so it
//! samples at moments that can be compared from run to run: the tray at start, after each
//! capture window closes, when a kept capture is let go, and once a minute while idle;
//! the capture window at start, once it is on screen, every 10 seconds while open, and as
//! it closes. Each sample is a handful of system calls (well under a millisecond; the
//! `sample_us` column says how long) and goes straight to the file, so the log keeps
//! nothing in memory.
//!
//! The tray never asks for GPU memory: it holds no GPU resources, and asking would load
//! the graphics libraries into it and change what is being measured.
//!
//! Both builds can log, and only do when started with `--trace` or with the setting on,
//! so a slow start can be measured on the machine where it happens. `--trace-cycles N` (see `daemon::cycles`)
//! opens and closes the capture window N times for numbers that compare across versions;
//! `scripts/perf-summary.ps1` sums a log up.

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HEADER: &str = "time_ms,pid,role,event,private_kb,working_set_kb,peak_working_set_kb,\
                      cpu_ms,handles,gdi_objects,user_objects,gpu_local_kb,gpu_shared_kb,sample_us";

/// How often the capture window samples while it is open.
const OPEN_EVERY: Duration = Duration::from_secs(10);
/// How often the tray samples while idle.
pub const IDLE_EVERY: Duration = Duration::from_secs(60);

/// True when this run logs resources: `--trace`, `--trace-cycles`, or the "Write
/// performance logs" setting.
pub fn enabled() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().any(|a| a == "--trace" || a == "--trace-cycles"))
        || by_setting().load(Ordering::Relaxed)
}

/// True when the capture window writes its detailed trace log too: `--trace`, or the
/// setting. (`--trace-cycles` alone logs resources only.)
pub fn detailed() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().any(|a| a == "--trace")) || by_setting().load(Ordering::Relaxed)
}

/// The "Write performance logs" setting, read once when first needed. The tray, which
/// runs on, is told when it changes (`set_from_settings`); every other process reads it
/// as it starts.
fn by_setting() -> &'static AtomicBool {
    static ON: OnceLock<AtomicBool> = OnceLock::new();
    ON.get_or_init(|| AtomicBool::new(crate::settings::Settings::load().logs))
}

/// The "Write performance logs" setting changed to `on`.
pub fn set_from_settings(on: bool) {
    by_setting().store(on, Ordering::Relaxed);
}

/// Where the logs go: beside the exe, like the settings, or the temp folder if that
/// folder cannot be written (the exe in Program Files, say). Settled once per process,
/// by opening the resource log there.
pub fn log_dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let beside_exe = std::env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from));
        beside_exe
            .filter(|dir| {
                std::fs::OpenOptions::new().create(true).append(true).open(dir.join("duskshot-perf.log")).is_ok()
            })
            .unwrap_or_else(std::env::temp_dir)
    })
}

/// True when the capture window should close by itself once it is on screen
/// (`--trace-cycles` starts it so).
pub fn autoclose() -> bool {
    enabled() && std::env::args().any(|a| a == "--trace-autoclose")
}

fn sink() -> Option<&'static Mutex<File>> {
    static SINK: OnceLock<Option<Mutex<File>>> = OnceLock::new();
    SINK.get_or_init(|| {
        let path = log_dir().join("duskshot-perf.log");
        // Appended, not replaced: the tray and every capture window write to the same
        // log, and a log that spans versions is the point.
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok()?;
        if file.metadata().ok()?.len() == 0 {
            let _ = writeln!(file, "{HEADER}");
        }
        Some(Mutex::new(file))
    })
    .as_ref()
}

/// Which process this is, from its flags.
fn role() -> &'static str {
    static ROLE: OnceLock<&str> = OnceLock::new();
    ROLE.get_or_init(|| {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let has = |f: &str| args.iter().any(|a| a == f);
        if has("--settings") {
            "settings"
        } else if has("--trace-cycles") && !has("--trace-autoclose") {
            "cycles"
        } else if ["--capture", "--reopen", "--clipboard", "--open"].iter().any(|f| has(f))
            || has("--wait")
            || args.iter().any(|a| !a.starts_with("--"))
        {
            "overlay"
        } else {
            "tray"
        }
    })
}

/// Now, on the `time_ms` clock: milliseconds since 1970.
pub fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

/// Log a timing mark, labelled `event` (no commas), that happened at `time_ms` (see
/// `now_ms`). Only the time, process, role and event are filled in, so it costs next to
/// nothing and can be used where a full sample would get in the way of what it times.
pub fn mark_at(event: &str, time_ms: u128) {
    if !enabled() {
        return;
    }
    let Some(sink) = sink() else { return };
    let line = format!("{time_ms},{},{},{event},,,,,,,,,,\n", std::process::id(), role());
    let _ = sink.lock().unwrap().write_all(line.as_bytes());
}

/// Log a timing mark for now (see `mark_at`).
pub fn mark(event: &str) {
    mark_at(event, now_ms());
}

/// When Windows created this process, on the `time_ms` clock. Comparing it with the
/// `main` mark shows how long Windows took to load the program and the libraries it
/// starts with, including any antivirus scan that holds the load up.
pub fn created_ms() -> Option<u128> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    // FILETIME counts 100 ns ticks from 1601; this many milliseconds lie between 1601 and 1970.
    const TO_UNIX_MS: u128 = 11_644_473_600_000;
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) };
    let ticks = (u128::from(created.dwHighDateTime) << 32) | u128::from(created.dwLowDateTime);
    (ok != 0).then(|| (ticks / 10_000).saturating_sub(TO_UNIX_MS))
}

/// Log one sample, labelled `event` (no commas), when logging is on.
pub fn sample(event: &str) {
    if !enabled() {
        return;
    }
    let Some(sink) = sink() else { return };
    // The time the sample was asked for, before measuring, so the sample's own cost
    // falls after it rather than into the phase it ends.
    let time_ms = now_ms();
    let began = Instant::now();
    let p = process();
    // The tray holds no GPU resources, and a capture window has none yet before its
    // graphics are set up: asking would only load the graphics libraries early, into
    // the start-up being timed.
    let no_gpu = role() == "tray" || ["start", "captured"].contains(&event);
    let (gpu_local, gpu_shared) = if no_gpu { (0, 0) } else { gpu_memory() };
    let sample_us = began.elapsed().as_micros();
    let line = format!(
        "{time_ms},{},{},{event},{},{},{},{},{},{},{},{},{},{sample_us}\n",
        std::process::id(),
        role(),
        p.private / 1024,
        p.working_set / 1024,
        p.peak_working_set / 1024,
        p.cpu_ms,
        p.handles,
        p.gdi,
        p.user,
        gpu_local / 1024,
        gpu_shared / 1024,
    );
    // One write per line: with the file opened to append, Windows puts each write whole
    // at the end, so lines from the tray and a capture window never interleave.
    let _ = sink.lock().unwrap().write_all(line.as_bytes());
}

/// Called at the start of every capture-window frame. Samples once the capture is on
/// screen (the second frame: the first one uploads it to the GPU) and every
/// `OPEN_EVERY` after. Returns true when the window should now close (`autoclose`).
pub fn frame(ctx: &eframe::egui::Context) -> bool {
    if !enabled() {
        return false;
    }
    static FRAMES: AtomicU32 = AtomicU32::new(0);
    static LAST_MS: AtomicU64 = AtomicU64::new(0);
    static START: OnceLock<Instant> = OnceLock::new();
    let now_ms = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
    let frame = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    match frame {
        1 => ctx.request_repaint(), // draw the second frame even without input
        2 => {
            sample("shown");
            LAST_MS.store(now_ms, Ordering::Relaxed);
            return autoclose();
        }
        _ if now_ms - LAST_MS.load(Ordering::Relaxed) >= OPEN_EVERY.as_millis() as u64 => {
            sample("open");
            LAST_MS.store(now_ms, Ordering::Relaxed);
        }
        _ => {}
    }
    ctx.request_repaint_after(OPEN_EVERY);
    false
}

#[derive(Default)]
struct Process {
    private: usize,
    working_set: usize,
    peak_working_set: usize,
    cpu_ms: u64,
    handles: u32,
    gdi: u32,
    user: u32,
}

fn process() -> Process {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetGuiResources, GetProcessHandleCount, GetProcessTimes, GR_GDIOBJECTS, GR_USEROBJECTS,
    };
    let mut p = Process::default();
    unsafe {
        let me = GetCurrentProcess();
        let mut mem: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        mem.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        if K32GetProcessMemoryInfo(me, (&raw mut mem).cast(), mem.cb) != 0 {
            p.private = mem.PrivateUsage;
            p.working_set = mem.WorkingSetSize;
            p.peak_working_set = mem.PeakWorkingSetSize;
        }
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        if GetProcessTimes(me, &mut created, &mut exited, &mut kernel, &mut user) != 0 {
            let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
            p.cpu_ms = (ticks(kernel) + ticks(user)) / 10_000; // 100 ns ticks
        }
        GetProcessHandleCount(me, &mut p.handles);
        p.gdi = GetGuiResources(me, GR_GDIOBJECTS);
        p.user = GetGuiResources(me, GR_USEROBJECTS);
    }
    p
}

/// This process's GPU memory in bytes, summed over the adapters: (local, shared).
/// Local is the graphics card's own memory; shared is system memory the GPU uses (all
/// of it, on integrated graphics).
fn gpu_memory() -> (u64, u64) {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter3, IDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
        DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
    };
    let (mut local, mut shared) = (0, 0);
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return (0, 0) };
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(adapter) = adapter.cast::<IDXGIAdapter3>() else { continue };
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            if adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info).is_ok() {
                local += info.CurrentUsage;
            }
            if adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut info).is_ok() {
                shared += info.CurrentUsage;
            }
        }
    }
    (local, shared)
}
