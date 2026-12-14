# Architecture

Status: proposed. Change it through DECISIONS.md.

## Overview

```
PC (host)                                              Tablet (Android)
+---------------------------------------+               +------------------------------+
| libretab (CLI)   libretab-gui (Slint) |  thin clients |  Compose UI (settings, deck) |
|        \            /                 |               |                              |
|         IPC (socket / named pipe)     |               |  SurfaceView <- MediaCodec   |
|              |                        |               |  Camera / Mic / Speaker svc  |
|        libretabd (daemon)             |               |  Input capture (touch, pen)  |
|   session | pairing | transports      | <== framed,   |            |                 |
|   display -> capture -> encode -------|== encrypted ==|-> decode   |                 |
|   input injection <-------------------|<== Noise =====|-- input events               |
|   virtual camera / audio              |               | libretab-proto (Rust, UniFFI)|
+---------------------------------------+               +------------------------------+
        |                |
   OS display layer   Windows driver (IddCx, C++)
   (evdi on Linux)
```

## Process model

- **`libretabd`** is the daemon. It owns devices, sessions, pairing, transports and pipelines.
- **`libretab`** (CLI) and **`libretab-gui`** (Slint dashboard + tray) are thin clients that talk to the daemon over local IPC (Unix socket on Linux, named pipe on Windows). IPC messages are versioned.
- On Windows the daemon runs as a normal user-session background app, **not** a service: pointer injection and screen capture need the interactive session.
- The daemon is headless-capable, which is what makes CI and VM testing possible.

Local IPC lives in `libretab-core::ipc`: postcard envelopes with an explicit schema version, framed by a 4-byte length prefix, over a `0600` Unix socket in a `0700` directory, or a same-user named pipe (`\\.\pipe\LibreTabDaemon`) on Windows. The daemon handles **one request per connection** and closes it, so a slow or idle client cannot block the single-threaded accept loop. Pairing is two calls: `Pair` returns a `PairChallenge` (device name, fingerprint and 6-digit code) and `ConfirmPair` accepts or rejects it, so the CLI can show the code and wait for the user without holding the daemon.

The host keypair and trusted-peer list live in user-private files (`host.key`, `peers.bin`) with `0600` permissions, written atomically (ADR-0022). Secret Service/DPAPI are deferred until the GUI needs them.

## Daemon (`libretab-daemon`)

`libretabd` opens the trust store and IPC socket, then serves requests. Each streaming session gets two threads: a writer that runs the capture -> encode -> queue pipeline, and a reader that answers `Ping`, handles `KeyframeRequest` and notices `Goodbye`. Both halves share the Noise transport behind a short-lived mutex, so neither holds the cipher lock during blocking socket I/O. `Disconnect` sets a stop flag and shuts the socket down to unblock both threads; the pipeline always destroys its virtual output on the way out.

The Noise handshake runs with a read/write timeout on the ADB socket; the timeout is cleared before the session starts so long video pauses are not mistaken for failures. Pairing failures and rejections set a short cooldown to rate-limit attempts.

`DisplayKind` picks the backend per daemon run: `FakeDisplay` (default, headless) or `EvdiBackend` (a real virtual monitor on Linux). Both sit behind the same `DisplayBackend` trait and `DisplayPipeline`, so the daemon integration test exercises the production path (ADB, Noise, FFmpeg H.264, dirty-rect skipping, bounded queue, IPC, trust store) without a kernel module.

`EvdiBackend` (`libretab-display/src/evdi.rs`) dlopens `libevdi.so.1` rather than linking it, so evdi is a runtime dependency, not a build one. Each output owns one evdi node, one registered 32-bit buffer (BGRA or RGBA, whichever the compositor's render device picks, B-018) and a small event state machine: poll the DRM fd, apply mode changes, and keep an `evdi_request_update` outstanding (B-002). Mode changes arrive on the next grabbed frame, which is what makes `DisplayPipeline` recreate the encoder and send `SetMode`.

## Components

### Shared core: `libretab-proto`
Framing, message types, Noise sessions, pairing logic. One Rust crate used by the host and compiled for Android (via UniFFI and `cargo-ndk`) so the security-critical protocol is implemented once.

### Transport (`libretab-core`)
```rust
trait Transport {
    // Ordered, reliable byte stream (ADB forward, AOA bulk, tethering TCP, Wi-Fi TCP).
    fn stream(&self) -> Box<dyn ByteStream>;
    // Optional unreliable datagrams (future Wi-Fi UDP path for video/audio).
    fn datagrams(&self) -> Option<Box<dyn DatagramChannel>>;
}
```
v1 implements only streams. Datagram support is designed in but not built (DECISIONS ADR-0005).

`libretab-core::wifi` adds LAN discovery on top of that contract: a background
thread browses `_libretab._tcp.local.` with `mdns-sd` and keeps a snapshot of
the tablets it has seen, and `wifi::connect` dials a numeric `host:port` with a
bounded timeout and `TCP_NODELAY`. The Android app advertises through
`NsdManager` and binds an ephemeral TCP port; the host needs neither ADB nor
`adb forward` for a Wi-Fi session (ADR-0035). Discovery is best effort and can
be turned off with `libretabd --no-wifi`; an unreachable mDNS daemon logs a
warning and leaves ADB working.

### Display (`libretab-display`)
```rust
trait DisplayBackend {
    fn create_output(&mut self, name: &str, modes: &[DisplayMode], preferred: DisplayMode) -> Result<OutputId>;
    fn next_frame(&mut self, id: OutputId, timeout: Duration) -> Result<Option<CapturedFrame<'_>>>;
    fn active_mode(&self, id: OutputId) -> Result<Option<DisplayMode>>;
    fn destroy_output(&mut self, id: OutputId) -> Result<()>;
}
```
- Pure-Rust EDID 1.4 builder (`build_edid`) converts the tablet's mode list into Detailed Timing Descriptors (CVT Reduced Blanking) plus Standard Timings and a DisplayID 1.3 Type I extension when needed.
- `FakeDisplay` generates deterministic moving BGRA frames, dirty rects, timeouts, and mode switches in memory so the host pipeline runs headless in CI.
- Linux: evdi (`EvdiBackend`). Custom EDID carries the tablet's mode list. evdi is the Linux extend path; there is no compositor-native fallback (ADR-0003). KWin 6.7+ composites the evdi output with llvmpipe unless it is patched, so `packaging/kwin/` carries a small `GpuManager` fix (ADR-0030); the display backend itself stays compositor-agnostic.
- Windows: `WindowsDisplayBackend` talks to the elevated `libretab-display-host` over a local pipe, sets the monitor's modes through it and receives the IddCx ring's section/event as handles duplicated into the daemon (ADR-0034). The ring stays administrator-only; a generation change makes the backend re-attach.

### Encode (`libretab-encode`)
`Encoder` trait with an FFmpeg backend (ADR-0021). The trait takes a borrowed BGRA or RGBA frame (stride-aware, no copy), writes zero or more `EncodedPacket`s into a caller-owned `Vec`, and has an explicit `flush`. It is `Send`, so the encoder can live on the writer thread.

v0 converts BGRA or RGBA to limited-range BT.709 4:2:0 YUV in Rust (not swscale), then encodes H.264 with `h264_nvenc` or `libx264`, no B-frames, CBR and on-demand IDR. The FFmpeg backend is behind the `ffmpeg` feature so a protocol-only build needs no FFmpeg headers. VAAPI needs hardware frames (`ffmpeg-next` does not expose them yet), and AMF/QSV are untested, so Linux falls back to libx264 until that is built. Direct NVENC/VAAPI backends may follow where profiling justifies it. Encode only when dirty rects say something changed.

### Input (`libretab-input`)
- The transport is one `InputFrame` per `MotionEvent` batch on the input channel, with normalized coordinates and pressure, tilt X/Y in hundredths of a degree, hover distance, tool and button bits (ADR-0036, `docs/PROTOCOL.md`).
- Linux: two uinput devices (a pen tablet and a touchscreen), because libinput classifies a device by its capabilities. KWin binds each tablet and touchscreen to one output, so the daemon assigns both devices to the virtual output through KWin's D-Bus device interface (B-066); tablet coordinates are then passed straight through. `kscreen-doctor --json` is read only to tell whether the output is enabled. `InputSink` keeps the encoders testable without a device.
- Windows: `InjectSyntheticPointerInput` through the elevated `libretab-display-host`, so pen pressure, tilt and buttons work from day one (not implemented yet).

### Media (`libretab-media`)
- Linux: v4l2loopback for camera, PipeWire virtual nodes for audio.
- Windows: Media Foundation virtual camera (Windows 11), virtual audio driver.

### Windows driver (`driver/windows`)
Minimal C++ IddCx UMDF driver: create monitors, publish modes, pass swap-chain frames to the host. Logic stays in Rust.

The first production cut is `Driver.cpp` (`driver/windows/README.md` has build and install steps). It is edid-less (ADR-0031): `EvtIddCxMonitorGetDefaultDescriptionModes` returns the compiled-in list from `Modes.h` (`2000x1200@60` preferred, `1920x1080@60`, `1024x768@60`), so no EDID is synthesized and the OS does not need a CEA descriptor parser. The INF is a root-enumerated UMDF 2.25 IddCx package with `IndirectKmd` as an upper filter. `IddCxDevice` in `libretab-display` owns the `SwDeviceCreate` handle that binds it; the daemon will hold that value directly, while the VM harness currently uses the same wrapper through `examples/swdevice.rs`. Creating the device requires an elevated host (R-016).

`SwapChainProcessor` consumes the swap chain on a worker thread: it creates a D3D11 device on the swap chain's render adapter, binds it with `IddCxSwapChainSetDevice`, and acquires, copies, publishes and finishes every frame. IddCx kills the driver host if a presented frame is not finished within 10 seconds, so accepting the chain without consuming it is not an option (B-045). The pixels are copied into an administrator-only shared ring (`FrameSink`, `Control.h`) that the Rust `WindowsFrameSource` reads; idle re-presents and protected surfaces are skipped (ADR-0033). The versioned mode control channel is implemented (`Control.h`), so the remaining M3 steps are the Windows `DisplayBackend`/daemon integration and the user-facing install flow.

### Android app (`android/`)
Kotlin, Compose for settings and the stream deck editor. Video via `SurfaceView` + `MediaCodec` (`KEY_LOW_LATENCY`). Receive-to-decode on a dedicated thread. Foreground services for camera/mic as required by recent Android versions.

The protocol is not reimplemented in Kotlin (ADR-0011). `crates/libretab-android` exposes the Rust session through UniFFI (`liblibretab_android.so`, built by `scripts/android/build-rust.sh`, which also generates the Kotlin bindings). The app listens on the abstract socket `localabstract:libretab` with a `LocalServerSocket`, then hands Rust a duplicated descriptor (`ParcelFileDescriptor.dup(...).detachFd()`), so the Noise handshake, framing and message decoding are the same code the daemon uses. `TabletIdentity` persists `identity.key` and `trusted-host.key` (0600) in the app-private directory, and `TabletSession` has independent reader/writer halves so a blocked receive never stalls a `Ping` or `KeyframeRequest`.

`LinkController` owns the accept thread, the pairing flow and the receive thread; `VideoDecoder` owns one `MediaCodec` per surface and drops frames rather than queueing them when the decoder is behind. AGP 9's built-in Kotlin support is used, so the `kotlin-android` plugin is deliberately not applied.

## Data flow: display

1. Tablet connects, pairs (first time) or reconnects, reports its supported modes and codecs.
2. Daemon builds an EDID from the mode list and creates the virtual output.
3. OS lays out the display. User picks mode/mirror/extend in OS settings.
4. Daemon captures frames, encodes, sends chunked encrypted frames on the video channel.
5. Tablet decodes straight to its Surface. Touch/pen events flow back on the input channel and are injected on the host.

## Cross-cutting rules

- Back-pressure: bounded queues (`libretab-core::OutgoingQueue`); video drops oldest; control and input are never starved (channel priorities).
- Every stage records timestamps so glass-to-glass latency can be measured and traced.
- Clocks: do not assume synchronized clocks between host and tablet. Use round-trip measurement.
- Errors from the OS layer are surfaced to clients as typed errors, never swallowed.

## Repository layout (proposed)

```
Cargo.toml                  workspace (Cargo.lock is committed)
rust-toolchain.toml         pinned toolchain
crates/                     see AGENTS.md table
android/                    Gradle project (wrapper committed)
driver/windows/             C++ IddCx driver
docs/                       this folder
scripts/                    helper scripts (bash); scripts/windows/ (PowerShell); scripts/vm/ (VM harness)
spikes/                     throwaway experiments (never imported by real code)
.github/workflows/          CI and release workflows
justfile                    single entry point for commands
.gitignore, .gitattributes  ignore regenerable files; normalize line endings
```
