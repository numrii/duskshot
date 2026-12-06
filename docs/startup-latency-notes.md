# Slow capture start after idle: investigation notes

Started 2026-11-22, revised the same day after two rounds of review. Nothing has been
changed in the code yet: this waits for the pending PR to merge first.

## The symptom

After Duskshot has sat idle for a while, the first capture takes noticeably longer to
appear. First seen on the work PC (restrictive build, integrated GPU only), now also on
the personal PC (personal build, RX 9070 XT plus the Ryzen's integrated Radeon graphics).

**The long delay itself has not been captured in a log yet.** Every run measured so far
falls in a 500-700 ms band.

## How a capture starts

The tray (`daemon.rs`) starts a new `duskshot --capture` process for every capture, and
that process exits when the capture closes. So every capture pays the full start-up
cost: process creation, loading the exe, screen grab, GPU setup, window activation and
first paint.

## Measurements so far (personal PC, 2026-11-22, `--trace`)

| Capture (pid) | Start → captured | Start → shown | CPU at shown | Time in `WM_ACTIVATE` |
|---|---|---|---|---|
| 7848 | 88 ms | 534 ms | 375 ms | 60 ms |
| 19940 (19½ min after the first) | 67 ms | 525 ms | 375 ms | – (trace overwritten) |
| 32184 (~5 min later) | 94 ms | **698 ms** | 406 ms | **153 ms** |
| 17820 | 92 ms | 504 ms | 375 ms | 19.9 ms |
| 27948 | 57 ms | 515 ms | 328 ms | 44 ms |

Detailed phases from the trace log, for the two runs where it was kept:

| Phase | 7848 | 32184 (slow) |
|---|---|---|
| Start → captured | 90 ms | 96 ms |
| Captured → window created | 327 ms | 390 ms |
| Window created → `first frame` | 79 ms | **169 ms** |

What this shows:
- **The screen grab is stable** (57-94 ms), so HDR and screen capture are low on the list
  for these runs.
- **Captured → window created (327-390 ms) is the largest fixed phase.** It covers more
  than GPU probing: wgpu instance, adapter and device setup, the queue, the surface,
  the renderer and the window itself.
- **The time that varies between runs sits mostly in window activation.** In the slow run
  the step from window created to first frame doubled, and `WM_ACTIVATE` went from 60 ms
  to 153 ms, while CPU time barely moved. So the process was waiting, not working.

Caveats:
- The `WM_ACTIVATE` figure is the time inside that one forwarded Windows message
  (measured in the message hook, `overlay.rs` around line 659), including any nested work
  its handler triggers. It is reported before the first screenshot texture upload
  (`overlay.rs:3556`), so the first GPU present comes *after* it and isn't included. It
  can't yet tell whether the wait is keyboard focus, text input services or something
  else.
- The trace's timer starts at `main`, so time *before* the program's own code
  (process creation, exe loading, antivirus) isn't visible yet.

## Suspected causes

### Window activation (best lead for the variation)
At start-up `Overlay::new` (`overlay.rs:1471`) calls `SetWindowPos(HWND_TOPMOST, …)`
(through `cover_desktop`) and `SetForegroundWindow`, and `claim_focus` keeps re-taking
focus from the UI callback for 1.5 s. Activation runs synchronously during the first
frame. Its time ranged from 20 to 153 ms across the runs.

### GPU probing (biggest fixed cost, easiest to test on its own)
The default DX12 path enumerates the GPUs **three** times:
1. Duskshot's `has_dx12_gpu` (`overlay.rs`, after `gpu_options`) creates a throwaway wgpu
   instance and enumerates the adapters.
2. egui-wgpu enumerates them for its `available_adapters` list
   (`egui-wgpu-0.37.0/src/lib.rs:214`).
3. egui-wgpu's `request_adapter` (`lib.rs:235`) makes wgpu enumerate them again.

wgpu's DX12 backend creates a D3D12 device on each adapter just to read its capabilities
(`wgpu-hal-30.0.2/src/dx12/adapter.rs`, `expose`). Direct3D 12 hands back an existing
device for the same adapter only while that device is still alive:
- Pass 1's devices are dropped with the throwaway instance, so pass 2 creates them again.
- Pass 2's list is kept alive, so pass 3 most likely reuses those devices but repeats
  the capability queries.
- That's roughly two real device creations per GPU. On the personal PC there are two
  GPUs with different driver versions (32.0.32029 and 32.0.21045).

egui keeps `available_adapters` in its render state for the overlay's whole lifetime
(`lib.rs:282`), so it holds a device on the integrated GPU while a capture is open.
Whether that keeps the integrated GPU awake is a separate, open question.

### Shader compilation
wgpu's `Dx12Compiler::Auto` falls back to FXC (`d3dcompiler_47.dll`), because static DXC
isn't built in and `dxcompiler.dll` isn't found (DLL search is limited to System32).
wgpu keeps no pipeline cache on DX12, so shaders are compiled again on every launch.
This is part of the fixed GPU setup cost, not the variation.

### Fonts
Segoe UI (0.96 MB, `setup_text`) and Segoe UI Emoji (2.07 MB, `emoji::font_at`, reached
through `emoji::available()` while the overlay is built) are read and parsed
synchronously at start-up. That's small when warm, but these files are read from disk
again after a long idle.

### Disk and antivirus (unmeasured: before `main`)
- The D3D12 runtime, AMD's DX12 driver DLLs and d3dcompiler are only loaded by capture
  processes, and Windows may drop them from memory after a long idle.
- Defender rescans the unsigned exe after each definition update (several a day). The
  work PC probably runs a stricter corporate scanner.

### HDR (only matters when HDR is on)
`hdr.rs` (`duplicate`, line 161) creates a fresh D3D11 device and desktop duplication for
each upright HDR monitor, and waits up to 4 × 60 ms (`AcquireNextFrame`) for a frame with
picture content before falling back to GDI. A quiet desktop could hit those waits. The
current `monitor captured` marker lumps HDR detection, the monitor list and the grab
together. The screen grab was stable in every run above.

### Measurement side-effect
In trace builds, the capture process's `perf::sample("start")` calls `gpu_memory()`,
which loads DXGI and lists the adapters (about 2-2.5 ms, `sample_us` column). This
slightly warms the path being measured. GPU-memory sampling should stay out of start-up.

## Memory

| | Private | Working set | GPU memory |
|---|---|---|---|
| Tray at rest | 3.1 MB | 11.8 MB | – |
| Capture process at start | 2.3 MB | 10 MB | – |
| Screen captured | 31.6 MB | 74 MB | – |
| Capture window on screen | 272-276 MB | 188-221 MB | 184 MB local |
| After the window and GPU resources are freed, process still alive | **160-167 MB** | 71-108 MB | 0 |

A capture process started and left waiting on stdin, before any graphics setup, measured
2.3 MB private and 9.4 MB working set. Most of that working set is exe pages shared with
the tray.

## Keeping a capture process warm: conclusions

- **Fully warm hidden window:** hundreds of MB. Dropped before in favour of handing the
  capture to the tray (see ROADMAP, "a few MB instead of hundreds").
- **Freeing everything but keeping the process alive:** 160-167 MB stays (measured above),
  because driver DLLs and their internal heaps stay loaded and freed heap isn't returned
  to Windows. Freeing the device also throws away the slow part (device creation and
  shader compile). And winit allows only one event loop per process, so this would mean
  restructuring `overlay.rs` to hide and reshow its window. Ending the process is right.
- **Pre-started process waiting with no window:** about 2.3 MB extra. After each capture
  the used process exits and the tray starts a fresh waiting one. It saves only process
  creation, exe loading and any antivirus scan at launch, not the GPU work or activation.
  Windows trims idle processes, so even its pages may be cold after a long idle. It has
  to reload the settings when the shortcut fires. Worth trying only if measurements show
  the delay is before the program's code starts.
- **Pre-creating the GPU device in the waiting process:** probably tens of MB held while
  idle (not measured). That's where the memory tradeoff really starts.

**Preferred direction:** keep killing the process, and make the cold start cheaper.

## Next steps (after the PR merges)

### 1. Better logging (do first)
- **Keep each capture's trace.** The detailed log is overwritten on every capture
  (`File::create` in `trace_sink`, `overlay.rs:53`), which makes the one slow run easy to
  lose. Key it by PID or a launch ID, or append to one file.
- **Add timestamps across the launch, on one clock:**
  - tray: hotkey dispatch, just before and just after `spawn`
  - child: `main` entry (plus its own creation time from `GetProcessTimes`), capture
    done, window activation, first present, keyboard-ready
- Split `monitor captured` into HDR detection, monitor list and grab, and record whether
  HDR capture was used or fell back.
- Keep GPU-memory sampling out of start-up.

### 2. A/B test: Duskshot's own GPU check (no code change needed)
Start the tray with `WGPU_BACKEND=dx12` set. That skips `has_dx12_gpu` (`overlay.rs:301`
only checks when the variable isn't set) while keeping DX12 and both GPUs. Compare
matched runs, including after idle. It removes one of the three passes, not egui's two.

### 3. A/B test: window activation (diagnostic build)
Make the initial `SetWindowPos` non-activating (`SWP_NOACTIVATE`) and defer the explicit
`SetForegroundWindow` / `claim_focus` until after the first paint. Record first present
and keyboard-ready separately, to see whether this saves time or just moves the wait.

### Candidate fixes, depending on results
- Drop `has_dx12_gpu`: try DX12 and fall back to `PRIMARY | GL` only if creating the
  device fails.
- Use eframe's `native_adapter_selector` to pick from the list egui already built,
  skipping `request_adapter`'s extra enumeration.
- Avoid probing the idle integrated GPU, if wgpu allows it.
- Consider wgpu's `static-dxc` feature instead of FXC: faster compiles, but a larger exe.

## How to measure

- Personal build: start the tray with `duskshot.exe --trace`. Every capture inherits the
  flag.
- `%TEMP%\duskshot-perf.log` keeps adding lines: `start`, `captured` and `shown`
  timestamps, CPU time and memory for every capture, plus tray idle samples.
  `scripts/perf-summary.ps1` sums it up.
- `%TEMP%\duskshot-trace.log` has detailed phase and frame timings (the `slowest=` field
  on the first frame lines shows the `WM_ACTIVATE` time), but **each capture overwrites
  it**: copy it right after a slow run.
- Comparing a slow capture with the runs above:
  - A phase's wall time grows but CPU stays about the same: the process was waiting
    (activation, GPU waking up, files read from disk).
  - CPU grows too: more work is being done (for example a slower shader compile).
  - All phases look normal but it still felt slow: the delay is before the program's code
    starts (antivirus, process creation).
- Experiment for the integrated GPU: temporarily disable "AMD Radeon(TM) Graphics" in
  Device Manager and see whether slow starts go away.
- Work PC: on branch `diag/launch-timing` both builds accept `--trace`. The perf log
  now has timing marks (`launch`/`spawned` from the tray, `created`/`main` from each
  process) and `perf-summary.ps1` splits each launch into shortcut → created, time held
  in `spawn`, created → `main`, `main` → start and start → shown. The trace log is
  appended; past 10 MB it is set aside as `duskshot-trace-<time>-<pid>.log` (five kept).
- Pre-started process, to compare: build with `--features prestart` (into
  `target\prestart`). The tray keeps a `--wait` process ready and sends it the mode on
  standard input. In the perf summary those launches show `warm`, with `to_go`
  (shortcut → process got the request) in place of created and `main`. First test on
  the personal PC (`--trace-cycles 3`): warm 360 ms against 385-437 ms cold, so it
  saves the ~10 ms to `main` plus some cold-start work. The real test is whether it
  removes the 10 s on the work PC.
