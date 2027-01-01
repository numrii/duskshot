// Duskshot: a privacy-first screenshot tool. No network code, ever:
// a capture can only leave the app via the clipboard or a file on disk.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod annotate;
mod appicon;
#[cfg(feature = "autostart")]
mod autostart;
mod clipboard;
mod cursor;
mod daemon;
mod effects;
mod emoji;
mod handoff;
mod help;
mod hold;
mod keys;
mod hdr;
mod icons;
#[cfg(feature = "open-with")]
mod openwith;
mod overlay;
mod perf;
mod picker;
mod read;
mod save;
mod settings;
mod settings_window;
mod snap;
mod text;
mod theme;
mod tools;
#[cfg(feature = "free-shortcut")]
mod winkeys;

type AnyResult<T> = Result<T, Box<dyn std::error::Error>>;

/// `duskshot`              sits in the tray and waits for the hotkey.
/// `duskshot --capture`    takes one capture right now and exits.
/// `duskshot --settings`   opens the settings window.
/// `duskshot picture.png`  opens an image to edit (also: dragging it onto the exe).
/// `duskshot --open`       asks which image to edit.
/// `duskshot --clipboard`  edits the image on the clipboard.
/// `duskshot --reopen`     reopens a kept capture, read from standard input (the tray's
///                         Reopen last capture; see `handoff`).
/// Add `--trace` to either to log frame timings to `duskshot-trace.log` and memory, CPU
/// and GPU use to `duskshot-perf.log`, both in the temp folder (see `perf`).
/// `duskshot --trace-cycles 20` opens and closes the capture window 20 times, logging
///                         resources after each, for numbers to compare across versions.
fn main() -> AnyResult<()> {
    // Read the clock first thing, to time how long the process took to get here.
    let main_ms = perf::now_ms();

    // Load DLLs only from System32, never from the exe's own folder or the current
    // directory, so a DLL planted next to a portable duskshot.exe is not picked up.
    // This covers DLLs loaded at run time (graphics and dialog libraries); the linker
    // flag /DEPENDENTLOADFLAG in .cargo/config.toml covers those loaded at start.
    use windows_sys::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };

    // With `--trace`: when Windows created this process and when it reached `main`. The
    // gap is loading the program and its libraries, including any antivirus scan.
    if perf::enabled() {
        if let Some(created) = perf::created_ms() {
            perf::mark_at("created", created);
        }
        perf::mark_at("main", main_ms);
    }

    #[allow(unused_mut)]
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // `--wait` (the `prestart` build): started ahead of time by the tray, wait here
    // until it sends the mode to start in, one line on standard input. Ending input
    // without one (the tray quit) ends this process.
    #[cfg(feature = "prestart")]
    if args.iter().any(|a| a == "--wait") {
        // Windows shows the busy "app starting" pointer for a new program until it
        // checks its message queue or two seconds pass. Check it once now, so waiting
        // here does not show as busy.
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_NOREMOVE};
            let mut msg: MSG = std::mem::zeroed();
            PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
        }
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        let mode = line.trim();
        if !["--capture", "--reopen", "--clipboard", "--open"].contains(&mode) {
            return Ok(());
        }
        perf::mark("go");
        args.push(mode.to_owned());
    }
    let flag = |name: &str| args.iter().any(|a| a == name);
    let cycles = args.iter().position(|a| a == "--trace-cycles");
    let file = args
        .iter()
        .enumerate()
        .find(|&(i, a)| !a.starts_with("--") && cycles.is_none_or(|c| i != c + 1))
        .map(|(_, a)| std::path::PathBuf::from(a));
    if let Some(c) = cycles.filter(|_| perf::enabled() && !flag("--trace-autoclose")) {
        let n = args.get(c + 1).and_then(|n| n.parse().ok()).unwrap_or(20);
        daemon::cycles(n)
    } else if flag("--capture") {
        overlay::run(overlay::Source::Capture)
    } else if flag("--reopen") {
        overlay::run(overlay::Source::Kept)
    } else if flag("--settings") {
        settings_window::run()
    } else if flag("--clipboard") {
        overlay::run(overlay::Source::Clipboard)
    } else if flag("--open") || file.is_some() {
        overlay::run(overlay::Source::File(file))
    } else {
        daemon::run()
    }
}
