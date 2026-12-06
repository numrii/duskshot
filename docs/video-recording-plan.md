# Video recording: implementation plan

Looked into in December 2026. Screen recording to MP4 with optional sound and basic
trimming, using only what Windows provides: no new crates, only more features of the
`windows` crate already in the build (`Win32_Media_MediaFoundation`, `Win32_Media_Audio`,
`Win32_System_Com_StructuredStorage`; all present in `windows` 0.62.2). Media
Foundation's DLLs are in System32, so they load under the System32-only DLL search set
at the start of `main`.

## What the code already decides

- **The recording runs in the same process and event loop as the overlay.** winit 0.30
  allows one event loop per process, and `overlay::run` owns it. The recording controls
  and the trim editor cannot open a second eframe window after the overlay returns;
  they have to be stages of the same app.
- **A second shortcut press while a capture is open brings it forward**
  (`daemon::start_overlay`). That is where "stop recording" hooks in.
- **`R` is the Rectangle tool**, so Record is a toolbar button and Ctrl+R.

## Windows APIs

| Job | API | Why |
| --- | --- | --- |
| Frames | DXGI desktop duplication, 8-bit (`DuplicateOutput1` with `B8G8R8A8`) | Already used by `hdr`. No yellow border, unlike Windows.Graphics.Capture, whose border cannot be turned off on Windows 10. Timestamps on the same clock as audio. |
| Cursor | Drawn onto each frame with GDI through a GDI-compatible texture (`IDXGISurface1::GetDC` + `DrawIconEx`) | The same approach as `cursor`, so inverting cursors look right. |
| Keeping controls out of the video | `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` | Windows 10 2004 and later. |
| Encoding | Media Foundation Sink Writer: H.264 and AAC in MP4, on the graphics card's encoder where there is one (`MF_SINK_WRITER_D3D_MANAGER`, `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS`) | Part of Windows, no licence to add. Frames stay on the graphics card. |
| Recording in memory | `CreateStreamOnHGlobal` → `MFCreateMFByteStreamOnStream`, container type `MFTranscodeContainerType_MPEG4` | No temp file, so "only the clipboard or a file you choose" still holds. About 5–20 MB a minute. |
| Trim preview and export | Media Foundation Source Reader over the same bytes (`MFCreateSourceReaderFromByteStream`, video processing on for RGB32), feeding a Sink Writer | Decodes, seeks and re-encodes with the same tools. |
| Sound | WASAPI shared mode: loopback on the default output device for system sound, the default microphone for the mic | Part of Windows; positions on the same clock as the video. |

Left out: WinRT `MediaComposition` (Windows.Media.Editing) for trimming, which needs a
`StorageFile` on disk and so breaks the in-memory rule.

## Steps

### 0. Spike (about 2 days)

A hidden `--trace-record 5`: duplicate the main monitor for 5 s, encode to memory and
write an MP4 with `save::write`. Run it on several machines and a Windows "N" edition.
It answers early:

- whether the hardware encoder loads under the System32-only DLL rule (drivers'
  encoders live in DriverStore and are loaded by full path, so it should);
- whether ARGB32 input is accepted, or needs converting to NV12 on the graphics card;
- what a missing Media Foundation looks like, for a clear message.

### 1. `src/record/capture.rs` (about 3 days)

Shares the device and output code in `hdr` (`capture_at`, `duplicate`) rather than
copying it.

- One thread calls `AcquireNextFrame` at the chosen rate (15, 30 or 60 fps).
- Each frame: `CopySubresourceRegion` into a texture the size of the region (width and
  height rounded down to even numbers, as H.264 needs), then the cursor is drawn on.
- When the screen has not changed, the last frame is sent again, for a steady frame
  rate. H.264 makes repeats nearly free, and a steady rate keeps trimming and other
  editors happy.
- The duplication is recreated after `DXGI_ERROR_ACCESS_LOST` (lock screen, UAC
  prompt, mode change).
- The region must be on one monitor; the overlay keeps it there when recording.
- Left out at first: rotated monitors, and HDR (which may look washed out, as
  screenshots did before `hdr`).

### 2. `src/record/encode.rs` (about 3 days)

- A Sink Writer with the DXGI device manager writes into the in-memory stream.
- Each frame goes in as a sample made with `MFCreateDXGISurfaceBuffer`, timed by
  `LastPresentTime` from the start of the recording.
- Through `ICodecAPI`: a keyframe every second (quicker trimming), and quality-based
  rate control, with a fixed bitrate where the encoder does not support it.
- On stop: `Finalize`, then take the bytes out of the HGlobal.
- Limits: a maximum length from Settings (say 10 minutes) and a memory cap; recording
  stops on its own at either.

### 3. Recording flow in the overlay process (5–6 days; the riskiest part)

- A small wrapper app holds the stages Overlay → Recording → Trim and passes `update`
  to the current one, so `overlay` only learns to return "record this region".
- A Record button and Ctrl+R on the overlay toolbar.
- While recording:
  - the full-screen overlay window is hidden;
  - a click-through Win32 layered window (`WS_EX_LAYERED | WS_EX_TRANSPARENT |
    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`) draws a border just outside the region, with
    `tiny-skia`;
  - a small egui viewport beside the region shows the timer, Stop and Cancel;
  - both are excluded from capture.
- Stopping from the tray: the capture process creates a named event,
  `Local\Duskshot.Stop.<pid>`. In `start_overlay`, when a capture is already running,
  the tray also signals it; a process that is not recording ignores it. The shortcut
  and a tray click then both stop a recording, and nothing changes for screenshots.

### 4. Saving (1–2 days)

- `save::write`'s safe write path takes bytes as well as an image; a new `Mp4` format
  uses the same folder and file-name template.
- No clipboard copy: pasting a video needs a file.
- Optional: after saving, put the saved file on the clipboard (`CF_HDROP`), so Ctrl+V
  pastes it into a chat app or Explorer. It uses only the file the user chose.

### 5. Basic trimming (5–7 days)

After Stop, the main window comes back as a centred editor with:

- a preview frame, decoded by the Source Reader with `SetCurrentPosition` and shown as
  an egui texture;
- a timeline of thumbnails (about 20 frames decoded up front);
- start and end handles, Play/Pause, and Space, ←/→ and Home/End;
- Save: the bytes as they are when nothing was trimmed; otherwise the chosen range
  re-encoded (Source Reader to Sink Writer, on the graphics card), so the cut lands on
  the exact frame, with a progress bar.

Later: a quick export that copies frames without re-encoding, its cuts snapped to the
nearest keyframe (at most 1 s off).

### 6. Sound, optional (4–5 days)

- Settings: Sound off / System sound / Microphone, off by default. One source at a time
  for now; mixing both later.
- A WASAPI capture thread reads every 10 ms and converts the float mix format to 16-bit
  PCM for the AAC encoder (48 kHz stereo), on a second Sink Writer stream.
- Loopback sends nothing while nothing plays, so silence is filled in from the
  timestamps (`GetBuffer`'s QPC position), which also keeps sound and picture in sync.
- With the microphone chosen, the control bar shows it while recording.

### 7. Finishing (2–3 days)

- Settings: frame rate, quality, sound, maximum length.
- Help strip and F1 entries.
- A `record` cargo feature, so the restrictive build can leave recording out.
- `--trace` timings: frames dropped, time per encode.
- README and ROADMAP.
- Tests for encoding and trimming on the software rendering device
  (`D3D_DRIVER_TYPE_WARP`) and Windows' software H.264 encoder, skipped where Media
  Foundation is missing (possibly GitHub's Windows runners).

## Effort

| Scope | Estimate |
| --- | --- |
| Steps 0–4: record and save, no sound | ~3–3.5 weeks |
| + step 5, trimming | ~4–5 weeks |
| + step 6, sound | ~5–6 weeks |

The main risks are the recording flow (step 3) and differences between graphics card
encoders (step 0 is there to find them early).
