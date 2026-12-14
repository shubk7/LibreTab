# Decisions

Architecture decision records (ADRs), newest at the bottom. Keep each entry short.

**Statuses:** Proposed, Accepted, Superseded by ADR-NNNN.
**To add one:** copy the template at the end, use the next number, and never edit an accepted decision's reasoning. Supersede it with a new ADR instead.

---

## ADR-0001: License is GPL-3.0-only
Status: Accepted
Context: The project must be free and open source and stay that way.
Decision: GPLv3. All dependencies must be GPLv3-compatible (`cargo deny` enforces).
Consequences: Cannot link proprietary code. Contributors agree their work is GPLv3 (DCO sign-off).

## ADR-0002: Languages: Rust host, Kotlin Android, C++ Windows driver
Status: Accepted
Context: Quality and performance matter; the driver ecosystem is C++.
Decision: Rust for the host and the shared protocol core, Kotlin for the Android app, C++ for the IddCx driver only. As far as we know Rust driver tooling lacks mature IddCx support.
Consequences: Three toolchains. Keep the driver tiny and put logic in Rust.

## ADR-0003: Linux virtual display via evdi, behind `DisplayBackend`
Status: Accepted (S1 passed; see the update below)
Context: Wayland has no single standard way to create a virtual monitor. evdi avoids compositor-specific code. Downsides: out-of-tree DKMS module, system-memory copy, hybrid-graphics fragility.
Decision: Use evdi. Hide it behind a `DisplayBackend` trait. A custom EDID carries the tablet's mode list.
Consequences: Packaging must handle DKMS and Secure Boot. If S1 shows unacceptable performance or instability, add a KWin-native backend.
Update (S1, `spikes/s1-evdi/`): evdi 1.15.1 on KWin 6.8.3 Wayland publishes the tablet modes and captures correctly. Because evdi is a platform DRM device with no render node, KWin 6.7+ composites its output with the udmabuf software render device (llvmpipe), costing ~17% of one core at 2000x1200 on top of ~3.3 ms/frame for the copy. KWin 6.7.0 crashed on this path (KDE bug 521668); 6.8.3 is stable. The client must keep an `evdi_request_update` outstanding or KWin reports pageflip timeouts. Consequences: evdi stays the only Linux extend path; KWin's software compositing of evdi is a KWin `GpuManager` issue tracked by R-001, not a reason to add a compositor-specific backend. Decide in M2 how the user-session daemon creates nodes (root-only `/sys/devices/evdi/add`).

## ADR-0004: Windows virtual display via IddCx (C++)
Status: Accepted; implementation shape refined by ADR-0031
Decision: UMDF IddCx driver, minimal. Unsigned/test-signed for now; signing is an open problem (PLATFORMS.md).

## ADR-0005: Transport: custom framing over reliable streams, datagram path designed in
Status: Accepted
Context: Options considered: (A) custom framing over reliable streams, (B) QUIC, (C) A plus an optional later UDP path, (D) WebRTC/RTP/SRT. ADB and AOA are stream transports, which rules out QUIC and UDP-only designs for USB. WebRTC is heavy and a poor fit for USB.
Decision: Option C. The `Transport` trait exposes streams and optionally datagrams. v1 builds streams only.
Consequences: Own multiplexer with channel priorities. Wi-Fi may see TCP head-of-line blocking until the UDP path exists.

## ADR-0006: Noise XX for pairing, IK for reconnect, numeric code verification
Status: Accepted
Decision: `Noise_XX_25519_ChaChaPoly_BLAKE2s` at pairing with a 6-digit code derived from the handshake hash; `IK` for reconnects with `XXfallback` to re-pair. Library: `snow`. Always on, including over USB.
Consequences: Noise messages are capped at 65535 bytes, so frames are chunked. A future datagram path needs explicit nonces.

## ADR-0007: Encoding through FFmpeg behind an `Encoder` trait
Status: Accepted
Decision: FFmpeg bindings for NVENC, VAAPI, QSV, AMF and software. H.264 first; HEVC optional later; AV1 later. Low-latency settings, no B-frames, on-demand IDR or intra-refresh. Direct encoder APIs only where profiling justifies it.

## ADR-0008: Daemon plus thin clients over IPC
Status: Accepted
Decision: `libretabd` owns state and pipelines. CLI and GUI are IPC clients (Unix socket / named pipe). On Windows the daemon runs in the user session, not as a service.
Consequences: IPC API must be versioned. Headless operation makes CI and VM testing straightforward.

## ADR-0009: GUI toolkit is Slint
Status: Accepted
Context: Candidates: Slint, Tauri, egui, iced, Qt, and Rune (anomalyco, a pre-release GPU-rendered Rust UI framework). Consistency across OSes and long-term stability favored Slint (self-rendered, GPLv3 option). Rune was judged too early; Tauri's differing webviews hurt consistency.
Decision: Slint. The GUI is a thin IPC client, so replacing it later is cheap. Re-evaluate Rune when it stabilizes.
Consequences: Tray is handled outside Slint with separate crates (`ksni` on Linux, `tray-icon` on Windows, both driven from the UI thread); stock GNOME lacks tray support. Windows builds default to Slint's software renderer because VMs and RDP sessions often have no OpenGL 2.0 driver; `SLINT_BACKEND=winit-femtovg` selects the GPU renderer instead.

## ADR-0010: Android: minSdk 30, Compose UI, SurfaceView + MediaCodec
Status: Accepted
Decision: minSdk 30 (low-latency decode key), current stable targetSdk. Compose for UI, `SurfaceView` for video, dedicated receive-to-decode thread.

## ADR-0011: Shared Rust core for protocol and crypto
Status: Accepted
Decision: `libretab-proto` is used by the host and compiled for Android through UniFFI and `cargo-ndk`. The protocol and Noise code are implemented once.
Consequences: Android builds need the NDK and Rust toolchain.

## ADR-0012: Latency targets
Status: Accepted
Decision: USB, 60 Hz: p50 <= 40 ms, p95 <= 60 ms (stretch 30 ms). Wi-Fi p50 <= 70 ms. Measured on real hardware only.
Reasoning: At 60 Hz the floor is roughly capture wait (up to ~16 ms), hardware encode (2-5 ms), USB (1-3 ms), decode (3-8 ms) and display vsync (up to ~16 ms).

## ADR-0013: Linux scope is Wayland only, KDE Plasma first
Status: Accepted
Decision: No X11. KDE Plasma is the first supported compositor and the dev environment. Other compositors later.

## ADR-0014: Windows 11 only
Status: Accepted
Context: The Media Foundation virtual camera API requires Windows 11.
Decision: Target Windows 11.

## ADR-0015: Release 1.0 is reached when M6 is complete
Status: Accepted
Context: Needed a concrete definition of 1.0 for planning.
Decision: 1.0 = milestones M1 to M6 of ROADMAP.md: display on Linux and Windows, dashboard, input, all four transports (ADB, AOA, USB tethering, Wi-Fi), and camera/mic/speakers. Drawing tablet mode and the stream deck come after 1.0.
Consequences: Features 4 and 5 are post-1.0 even though they are in the long-term scope. A large surface for one maintainer (R-012); re-scope through a new ADR if needed.

## ADR-0016: Distribution
Status: Accepted
Decision: Linux: a `.tar.gz` bundle now; AUR package, then `.deb` and `.rpm` later. Windows: a `.zip` bundle now; a proper installer later. Bundles are built by `just dist` and by GitHub Actions, and attached to GitHub releases. Flatpak is not an option (kernel modules, udev rules).
Consequences: Linux users install evdi and v4l2loopback from their distro; `libretab doctor` reports what is missing. Windows users run a driver install script with test signing until a signed driver exists.

## ADR-0017: Tooling and workflow
Status: Accepted
Decision: `just` is the single entry point for commands. Agent configuration is `AGENTS.md` only, with the default opencode setup (no custom opencode config in the repo). The maintainer and the agent commit and push straight to `main` and use the `gh` CLI; `just ci` must pass before every push and CI is checked afterwards. `.gitignore` is maintained from day one: ignore regenerable files, commit everything needed to reproduce a build. The agent keeps the `justfile`, scripts and `.gitignore` current as needs arise, and asks before every `sudo` command.
Consequences: No branch protection or review gate on `main`, so CI and `just ci` discipline matter. History on `main` is never rewritten.

## ADR-0018: VM testing approach
Status: Accepted
Decision: libvirt/QEMU VMs, used only to check that things work (never for performance). Each run starts from a clean read-only base image using a throwaway overlay, and is driven only through `just vm-*` recipes that return one JSON result. Images and state live outside the repo; the repo holds only the scripts and templates to rebuild them. The maintainer supplies the Windows 11 ISO. The agent sets the VMs up when first needed, following the runbook in TESTING.md.
Consequences: Fresh state on every run is trivially guaranteed. Initial image builds are slow and need a few privileged steps, each approved by the maintainer.

## ADR-0019: Protocol serialization is postcard, records are u16 length-prefixed
Status: Accepted
Context: PROTOCOL.md left the control-message schema format open (protobuf or postcard). Protobuf would add a compiler, a `build.rs` step and two generated code paths. The Android client does not parse control messages itself: it calls the shared Rust crate through UniFFI (ADR-0011), so the format only has to be readable by Rust. Noise messages are variable length and a byte stream needs message boundaries; PROTOCOL.md did not name a delimiter.
Decision: Serialize control messages and the handshake `Hello` payload with postcard 1.1 (serde). Prefix every Noise message on the wire (handshake and transport) with a 2-byte little-endian length. The maximum Noise message is 65535 bytes, which fits the prefix exactly.
Consequences: No schema compiler, deterministic encoding, and one implementation. Schema evolution is by appending fields and bumping the protocol minor version; fields cannot be reordered or renumbered. Unknown postcard enum variants are a decode error, so adding a variant needs a minor-version bump and a version check. The length prefix adds 2 bytes per record and lets a reader allocate before decrypting; the reader bounds the allocation at 65535 bytes.

## ADR-0020: Pairing code is HKDF-SHA256 over the handshake hash
Status: Accepted
Context: PROTOCOL.md specified `code = int(HKDF(h, "libretab-sas-v1")[0..4]) mod 1_000_000` but left the HKDF hash and byte order open. Both sides must derive bit-identical codes from the final Noise handshake hash.
Decision: `code = LE_u32(HKDF-SHA256(IKM = h, salt = none, info = "libretab-sas-v1")[0..4]) mod 1_000_000`, zero-padded to six digits. `h` is the final 32-byte handshake hash from `snow::HandshakeState::get_handshake_hash()`.
Consequences: Deterministic and easy to reimplement in a test vector. Changing the hash, the info string or the byte order invalidates every stored pairing expectation and needs a protocol major bump. The code is displayed, not secret, but it is never logged.

## ADR-0021: Encoder order and low-latency H.264 settings
Status: Accepted (pending real-content, VAAPI and Windows verification)
Context: Spike S2 measured FFmpeg's `h264_nvenc`, `h264_vaapi` and `libx264` on the dev machine at 2000x1200@60. All three met the 16.7 ms frame budget with no B-frames; NVENC was fastest but had a multi-second cold-start outlier when the dGPU was idle. In the actual pipeline only `h264_nvenc` and `libx264` accept our CPU frames: `h264_vaapi` requires VAAPI hardware frames, and `ffmpeg-next` 9.1 exposes no hardware-frame/device-context API. AMF and QSV are only on Windows and are unverified.
Decision: Use FFmpeg behind the `Encoder` trait (`libretab-encode`, `ffmpeg` feature) and probe `h264_nvenc` (`-preset p1 -tune ll -rc cbr -zerolatency 1 -bf 0 -forced-idr 1 -delay 0`), then `libx264` (`-preset ultrafast -tune zerolatency -bf 0`). Rate control is `b`/`maxrate` at the configured bitrate with `bufsize` at half a second. Convert BGRA to limited-range BT.709 4:2:0 YUV in Rust rather than with swscale (swscale's context is not `Send`, and this avoids an extra copy); tag the bitstream BT.709/MPEG. Force an IDR every two seconds and on request (`pict_type = I`), pre-warm the chosen encoder, and keep the bounded drop-oldest queue in front of it.
Consequences: Every target machine has a working path, including one with no usable hardware encoder. The NVENC cold-start ramp is hidden behind pre-warming and frame dropping rather than growing latency. Adding VAAPI requires a hardware-frame path (possibly a small dedicated FFI wrapper module) and AMF/QSV need Windows hardware before they can join the order. `ffmpeg-next` is WTFPL; linking the system FFmpeg is fine for GPLv3, but a distributed build must use an FFmpeg build whose license (LGPL-2.1+ or GPL-2.0+, and x264's GPL-2.0+) is GPLv3-compatible. Intra-refresh, real-content quality and the glass-to-glass split still need Tier 3 measurements; revisit the order if those favour a different backend.


## ADR-0022: Host key and trust store for M1 use 0600 files in a 0700 directory
Status: Accepted (Secret Service / DPAPI integration deferred to M2/M3)
Context: `PROTOCOL.md` notes that the host static X25519 keypair should live in the platform keystore where possible (Secret Service on Linux, DPAPI on Windows) or a `0600` file. `libretabd` must also run headless in CI and VMs where no desktop D-Bus Secret Service session is unlocked.
Decision: For M1, store the host's static X25519 keypair (`host.key`, 64 bytes private || public) and trusted peer list (`peers.bin`, postcard-encoded) in `$XDG_DATA_HOME/libretab` (fallback `$HOME/.local/share/libretab`) on Linux and `%LOCALAPPDATA%\LibreTab` on Windows. Create the directory with `0700` permissions on Unix, write files atomically with `0600` permissions, reject loading a key file whose permissions allow group or world access, and wipe private key buffers in memory with `zeroize`. Add Linux Secret Service and Windows DPAPI wrapping in M2/M3.
Consequences: Key persistence works identically in interactive desktop sessions, headless daemons, VMs and CI without keyring prompts or extra dependencies. On Linux before M2, access control relies on Unix user file permissions (`0700`/`0600`) rather than a locked session keyring.

## ADR-0023: Local IPC uses versioned postcard envelopes, one request per connection

Status: Accepted
Context: ADR-0008 requires a versioned IPC API but leaves the wire encoding open. IPC is local and same-user, so it needs clear versioning and bounded allocations more than cross-language compatibility. Pairing is interactive: the daemon returns a 6-digit code, the user compares it, then the client confirms, which must not hold the daemon's accept loop.
Decision: Encode requests and responses with postcard inside an envelope that starts with a `u16` schema version, framed by a 4-byte little-endian length capped at 1 MiB. On Linux, bind a `0600` Unix socket in a `0700` directory. On Windows, bind `\\.\pipe\LibreTabDaemon` with a DACL for SYSTEM, Administrators and the logged-on user, `PIPE_REJECT_REMOTE_CLIENTS` so no SMB client is admitted, and `FILE_FLAG_FIRST_PIPE_INSTANCE` so a second daemon fails instead of sharing the name. Serve one request per connection and close it; the Windows listener keeps a second instance listening so a second client gets `ERROR_PIPE_BUSY` only briefly and retries. Pairing is two calls (`Pair` then `ConfirmPair`), with the pending `XX` handshake held in daemon state between them. The Unix socket is probed with a connect to distinguish a live daemon from a stale file; the accept loop ignores probe connections that close without a request.
Consequences: Clients cannot hold a connection open and block other clients. Schema changes are detected with a clear "restart daemon/CLI" error instead of a postcard decode failure. Both transports share the envelope, the version check and the framing code; only accepting and connecting differ. The Windows pipe is same-user, like the Unix socket, and the DACL closes off other users. A probe leaves one short-lived connection in the Unix daemon's accept queue, which the daemon must tolerate.

## ADR-0024: Android uses the Rust session through UniFFI over a duplicated socket fd

Status: Accepted
Context: ADR-0011 requires one protocol implementation shared with Android, but UniFFI cannot express a blocking bidirectional byte stream cheaply, and the receive path must not cross JNI per packet more than necessary. The app also has to keep working when the user pairs again or restarts it.
Decision: `crates/libretab-android` exposes `TabletIdentity`, `PendingPair` and `TabletSession` through UniFFI 0.29 (proc-macros, Kotlin bindings generated by `scripts/android/build-rust.sh`). The app owns the Android `LocalServerSocket` on `localabstract:libretab` and hands Rust a duplicated descriptor (`ParcelFileDescriptor.dup(...).detachFd()`); Rust then owns that descriptor and does all socket I/O with `std::fs::File`. Sessions are split into independent reader/writer halves (the same `Session::into_split` the daemon uses), so a blocked receive never stalls control writes. The identity persists `identity.key` (private || public) and `trusted-host.key` as `0600` files in the app-private directory, and only stores the host key after the user confirms the code. `libretab-core` is feature-split: Android builds with `default-features = false` and gets only the protocol session, transport and queue, not the display/encode/ADB/IPC host code.
Consequences: One protocol implementation, no JNI per-frame copies beyond the payload itself, and no Gradle dependency on Rust at build time (the script produces the `.so` and the bindings, both gitignored). AGP 9's built-in Kotlin is used, so `kotlin-android` is not applied. UniFFI is MPL-2.0, which is GPLv3-compatible; it was added to `deny.toml` with that rationale. Android Keystore wrapping of the identity file is deferred hardening, as is probing real MediaCodec capabilities beyond the low-latency flag (S3).

## ADR-0025: User settings live in a TOML file owned by the daemon

Status: Accepted
Context: The dashboard's remaining M2 work is settings, which need daemon-side configuration first. The daemon currently takes a fixed `PipelineConfig`, so bitrate and keyframe interval can only change by recompiling. There is no configuration file format yet, and clients (`libretab`, `libretab-gui`) are thin IPC clients that must not read or write daemon state directly. Two clients editing the same settings must not race, and a hand-edited file must not send an invalid value to the encoder.
Decision: Settings live in `config.toml` in the daemon data directory next to `host.key`, parsed with `toml` + serde. The file has flat, human-readable fields (`bitrate_mbps`, `keyframe_seconds`) with serde defaults for missing fields; unknown fields are rejected so a typo is an error instead of a silently ignored line. The daemon validates ranges (1-100 Mbit/s, 1-30 s) on load and before saving, writes atomically through a temporary file and rename, and refuses to start if an existing file is invalid. Clients read the current values in `DaemonStatus` and replace them with `IpcRequest::SetSettings` (IPC version 3); the daemon merges nothing, so the writer sends the complete struct. Settings apply to the next session: the encoder is created at session start and a running stream is not reconfigured under the user.
Consequences: The dashboard, `libretab settings` and a text editor all edit one source of truth, and no client needs filesystem access to the daemon's data directory. The TOML dependency is MIT/Apache-2.0. Adding a setting means adding a field with a default and a range check, without changing the IPC envelope layout. Reloading a running daemon is not supported: a file edited while the daemon runs is only read at the next start, and the dashboard shows the in-memory values, so the CLI and dashboard agree while direct edits wait for a restart.

---

## ADR-0026: evdi capture is compositor-bound; do not chase encoder frame rate

Status: Accepted
Context: Spike S3 saw 45-58 fps through the host and the tablet decoding faster, and `libretab status` showed `capture` waiting ~20 ms while `encode` took under 10 ms. The 2026-12-03 measurement (`docs/bench/2026-12-03-evdi-capture-rate.md`) shows the commit rate is `1 / (vblank + 2-3 ms)`: ~50 fps at a 60 Hz virtual output, ~120 fps at 165 Hz, independent of resolution and with neither process CPU-saturated. KWin's commit path copies the composed framebuffer into evdi's buffer synchronously and timestamps the pageflip after the copy, so the copy is counted in every frame interval; KWin's safety margin can absorb at most 3 ms.
Decision: Treat ~50 fps at 60 Hz on evdi as a property of KWin's evdi commit path, not an encoder bug. Do not spend time optimizing H.264/NVENC frame rate for this; the encoder already fits comfortably inside the interval. Keep evdi for extended outputs. The fixes are the pageflip-at-commit evdi patch (ADR-0027, required) and rendering evdi on the primary GPU in KWin (R-001). A host-only higher-refresh virtual mode with "encode the newest frame at the tablet's 60 Hz" is a second option, but it needs the capture cadence decoupled from the stream mode and is not planned yet.
Consequences: Latency work should target capture freshness, queueing and decode, not encoder throughput. Re-run `just evdi-rate` after KWin/evdi updates; if the copy stops being counted per frame, the ceiling disappears and this ADR can be revisited. Because the tablet advertises only 60 Hz modes, a 165 Hz virtual output cannot be selected through the current protocol without a separate design decision.

Update (2026-12-03, same day): a pageflip-at-commit evdi patch removes the copy from the frame-clock critical path and raises the steady-state commit rate to ~65 fps at 60 Hz (`docs/bench/2026-12-03-evdi-capture-rate.md`). A `FrameCadence` gate in the pipeline now encodes at the stream's declared refresh, so the extra capture rate does not over-deliver. ADR-0027 makes the patch required; the higher-refresh capture mode is not planned.

Update (2026-12-03, later): the commit rate is workload-dependent, not a fixed ceiling — 62-65 fps with full-screen 60 fps content, 47-57 with a spinning GL window, ~26 with small terminal damage (KWin misses every other vblank deadline there). The stream follows the compositor. A same-day stock re-measure with the same protocol gave 39-41 fps, so treat the stock ceiling as ~40-50 fps depending on load rather than a flat 50. Separately, the encoder was measured under load (B-014): the three-pass BGRA→YUV conversion took ~7.4 ms/frame and pushed the serial path to ~15 ms; a single-pass conversion brought encode p50 to ~5.1 ms and capture+encode+send to ~7.7 ms. "Do not chase encoder frame rate" still holds — the optimization was about latency headroom and CPU/memory contention with the compositor, and the converter is deliberately single-threaded because a parallel one stalled the NVENC upload.

---

## ADR-0027: Require the pageflip-at-commit evdi patch

Status: Accepted
Context: Stock evdi caps a 60 Hz KWin output at ~50 fps because KWin's render loop takes the pageflip timestamp as the frame's presentation time and the flip is deferred until the client's `grabpix` copy finishes, so the copy extends every frame interval (ADR-0026). A patch that sends the pageflip at commit measured ~65 fps steady state at 60 Hz (`docs/bench/2026-12-03-evdi-capture-rate.md`). `FrameCadence` now gates the encoded stream to the declared refresh, so the extra capture rate is safe. The alternative is a higher-refresh capture mode on stock evdi (works, but KWin composites evdi with llvmpipe, so a 90 Hz output costs more CPU and exposes an extra mode in display settings). Upstreaming the patch is unlikely because the deferral exists to stop the compositor reusing the scanout buffer during the client copy.
Decision: Vendor the patch as `packaging/evdi/0001-pageflip-at-commit.patch`, built with `just evdi-patch` against evdi v1.15.1, and make it the required module for a Linux host. Stock evdi is kept only as the measurement baseline (`just evdi-stock`); the install and test instructions build and load the patched module. Document the buffer-reuse trade-off, the version pin, the need to re-run `just evdi-rate` after evdi/KWin updates, and the unload caveat (Xwayland holds the card and respawns too fast for an in-session swap). Do not ship it as a DKMS package yet.
Consequences: The normal Linux path reaches 60 fps at 60 Hz without changing the virtual output's mode. LibreTab owns a kernel patch that must be rebased when evdi or the kernel APIs change, and the patch is a deliberate deviation from upstream's buffer lifetime rule. The KWin llvmpipe cost is separate and is fixed in KWin (R-001).

---

## ADR-0028: Repeat the last frame to keep a real-monitor stream cadence

Status: Accepted
Context: evdi capture is damage-driven: KWin commits a frame only when something changed, so a static desktop produces no frames and the tablet receives a silent, bursty stream. A real monitor is scanned out continuously — the display engine re-reads the framebuffer at the refresh rate even when nothing changed. The maintainer asked for the tablet to behave like a real monitor. The host pipeline can provide the constant signal now without touching the wire format.
Decision: Add an optional pipeline mode (`duplicate_idle_frames`, default on, exposed as `duplicate_idle_frames` in `config.toml`, `--duplicate-idle-frames` in the CLI and a dashboard checkbox). The pipeline paces on a host-clock grid of one frame per stream interval. When a slot arrives with no fresh capture, it calls `Encoder::encode_last`, which re-sends the picture the encoder already holds with a new timestamp. Duplicates are ordinary coded frames, not still-image signalling, so the tablet decoder treats them like any other update. Encoded timestamps are a synthetic, evenly spaced timeline rather than raw capture timestamps, so jitter and stalls cannot reorder or bunch the decoder's presentation clock. A requested keyframe is repeated off-cadence so recovery does not wait for the next slot. The setting applies to the next session, like the other settings (ADR-0025); `IPC_VERSION` is 5.
Consequences: The stream keeps a steady refresh and the tablet never sits on a frame for longer than one interval while a session is active. New content is still sampled at the stream rate, so this does not make a 26 fps source smooth and does not shorten the capture→display path — it is a presentation-cadence change, not a latency optimization. The cost is continuous encoder and decoder work while the screen is static (a few watts on the host, battery and heat on the tablet), plus the periodic IDR; users can turn it off.
Update (2026-12-14, B-068/B-069): repeats must never displace new content. The first fix delayed a repeat after a recent capture, but that still discarded the early frame itself and could show the older encoded picture at a later slot. The final scheduler has one reusable latest-frame slot: an early dirty capture replaces its contents, each refresh encodes the newest retained picture, and only a slot with no retained or newly arrived picture calls `encode_last`. The buffer is bounded at one frame and its allocation is reused, so this does not add a capture queue. This preserves the static-screen cadence and gives 30 Hz content two presentations per picture and faster content the newest picture at each 60 Hz slot.

---

## ADR-0030: Render display-only platform outputs on the primary GPU in KWin

Status: Accepted (verified end to end on the dev laptop, 2026-12-06)
Context: evdi is a `DRM_BUS_PLATFORM` display device with a primary node but no render node. KWin 6.7+ `GpuManager::findCompatibleRenderDevice()` only pairs a platform display device with a render device on the platform bus. On x86 hybrid graphics the GPUs are PCI devices, so no hardware candidate remains and KWin falls back to its udmabuf/llvmpipe software device: the tablet output is composited on the CPU (S1: 13% of one core idle to 30% driven at 2000x1200). Mutter and wlroots/Aquamarine render on the primary GPU and copy into the virtual output, so KWin is the outlier.
Decision: Carry a small KWin patch (`packaging/kwin/`, built with `just kwin-patch`) that treats a display-only platform device (no `DRM_NODE_RENDER`) as compatible with any render device and prefers the internal GPU, which is normally the compositor's primary device. Require it for the KWin path. Keep evdi as the only Linux extend path; do not add a compositor-specific backend. Upstream the patch when possible and rebase it per KWin release.
Consequences: evdi is rendered on the GPU, matching the other compositors. In the like-for-like measurement (2000x1200@60 mirrored output, full-screen damage, 90 s windows) the output costs 10.9% of one core on llvmpipe and 4.2% with the patch, so the GPU path is about 2.5x cheaper (spike S7). LibreTab requires a patched KWin for GPU compositing, so the packaging notes must say so and `packaging/kwin/README.md` must explain how to build and verify it; `libretab doctor` reports the compositor but cannot tell a patched from a stock KWin, so it does not claim to. The render device also chooses the evdi pixel format: Intel hands us `ABGR8888` (RGBA byte order) where llvmpipe produced `ARGB8888`, so userspace accepts both instead of restricting evdi's plane formats (B-018). The patch is a deliberate deviation from KWin's current device pairing, adds a rebase cost per KWin release and must be re-tested on hybrid and SoC hardware.

---

## ADR-0031: Start the IddCx monitor edid-less; the daemon owns the software device

Status: Accepted (device and monitor verified in the Windows 11 VM, spikes S4 and S5, 2026-12-07)
Context: ADR-0004 picked an IddCx UMDF driver but left its shape open. The S4 spike built Microsoft's sample inside a throwaway Windows 11 26100 VM to answer three questions: whether a test-signed UMDF2 driver installs without kernel-mode code, whether a monitor can be created without synthesizing an EDID first, and whether the OS can switch that monitor to 2000x1200@60 at runtime. IddCx supports both an EDID description and a description-less monitor; for the latter the OS asks the driver for a default mode list through `EvtIddCxMonitorGetDefaultDescriptionModes`. A driver package alone creates no device node when the INF is root-enumerated: something must call `SwDeviceCreate` and keep the handle open.
Decision: The production Windows backend is an IddCx UMDF2 driver in `driver/windows/` with a host-side process that creates and owns the software device. The first version reports the tablet panel as an **edid-less** monitor (`IDDCX_MONITOR_DESCRIPTION_TYPE_EDID`, `DataSize = 0`) and publishes the tablet's mode list through the default-description modes callback plus the same modes as target modes. The daemon, not a sample helper app, creates the device and keeps it alive for the session. Build against the WDK 26100 toolset, installed through the Visual Studio Build Tools component `Component.Microsoft.Windows.DriverKit.BuildTools` (the WDK installer does not register the toolset for Build Tools, B-038). Test signing only, in VMs; production signing stays an open problem (PLATFORMS.md).
Consequences: The driver stays user-mode and small, and the first monitor needs no EDID builder on the Windows side. The OS will use generic monitor metadata until a real EDID is added later (the Linux backend already has an EDID 1.4 builder; the Windows one can reuse the same mode data). Display topology is per session, so automated checks must run in an interactive session (the VM autologons and uses a scheduled task); a process started over SSH dies with the session and leaves a phantom device. S5 verified the production Rust path: `IddCxDevice` creates `SWD\LibreTab\LibreTabIdd` through the `windows` crate, the driver binds and offers 2000x1200@60, and closing the handle removes the monitor. **`SwDeviceCreate` requires administrator access** (`E_ACCESSDENIED` with a limited token), so the unprivileged dashboard cannot own the device; the elevated daemon versus privileged service/helper choice is still open (R-016). The host process is part of the shipped bundle and must survive daemon restarts. The MS-PL sample is only a reference and stays outside the GPLv3 tree; `spikes/s4-iddcx/` records the edits and the build/install/check scripts, and `spikes/s5-swdevice/` records the Rust proof.

---

## ADR-0032: Re-create the IddCx monitor when the mode description must grow

Status: Accepted (verified in the Windows 11 VM, 2026-12-09)
Context: ADR-0031 left the mode list fixed at monitor creation. The OS display list is the **intersection** of the modes returned by `EvtIddCxMonitorGetDefaultDescriptionModes` (the monitor description) and `EvtIddCxMonitorQueryTargetModes` (the target modes). In the VM, description `{2000x1200@60,1920x1080@60,1024x768@60}` with target `{1600x900@60,1280x720@50}` produced no modes at all, and target `{2000x1200@60,1600x900@60}` produced only `2000x1200@60`. `IddCxMonitorUpdateModes` changes the target list but not the description, and the description belongs to the `IDDCX_MONITOR` object. The tablet can advertise a different mode list mid-session, so a fixed description cannot meet the "real monitor" requirement.
Decision: The driver stores the current target list separately from a description union. A host update that stays inside the union calls `IddCxMonitorUpdateModes`. Adding a new mode grows the union and is published by departing the monitor (`IddCxMonitorDeparture`), creating a new one (`IddCxMonitorCreate`) and arriving it (`IddCxMonitorArrival`). The whole lifecycle runs on a WDF work item, never inside the IOCTL, so the request replies promptly and no driver lock is held across IddCx calls (those calls can re-enter the mode callbacks and the monitor cleanup callback synchronously). `IddCxMonitorDeparture` destroys the monitor object, so the driver must not call `WdfObjectDelete` on it. If the union would exceed the ABI maximum of 64 modes, the description restarts from the new target list.
Consequences: Mid-session mode changes behave like unplugging and replugging a monitor: the OS re-enumerates modes, may reflow windows and may assign a new display number, and the swap chain is unassigned/reassigned. Frame delivery must tolerate that. The control IOCTL reports success once the request is recorded; monitor creation is asynchronous, and a later failure is only visible by inspecting the display. Windows exposes a non-integer refresh such as 59.94 Hz as both `@59` and `@60` (the same as a real monitor), so automated checks should use integer rates or accept both aliases. The description union means a mode that was removed from the target list disappears from the OS list but stays in the description until a monitor re-creation, which is harmless because the OS shows the intersection.

---

## ADR-0033: The IddCx driver publishes frames through a shared-memory ring

Status: Accepted (verified in the Windows 11 VM, 2026-12-09)
Context: ADR-0031 left frame delivery to the host open, and PLATFORMS.md said "shared D3D11 textures + IOCTLs". A UMDF driver receives an `IDXGIResource` per acquired swap-chain frame that is valid only until `FinishFrame`, and a D3D11 texture in the WUDF host cannot be handed to another process as an `NT` handle in a supported way. The producer therefore has to copy the pixels somewhere userspace can read. Two further needs shape the copy: a static desktop re-presents the same frame, so publishing every acquire would waste a full-frame copy and a wake-up, and a stopped consumer must not cost a readback per refresh. The desktop image is also sensitive: an ordinary user must not be able to read it.
Decision: The driver copies each new frame into a named section, `Global\LibreTabFrames.<generation>`, and signals an auto-reset event, `Global\LibreTabFramesReady.<generation>`. The generation comes from `GetTickCount64` plus an atomic counter, so a restarted host never reuses a name a consumer still holds; the driver retries a few times when a name is already taken. The section starts with a 4096-byte header (`LibreTabFrameHeader`, ABI version 1) followed by three slots; each slot has a 64-byte header and the BGRA pixels. The driver writes the next slot and publishes it with a seqlock (odd sequence while writing, even when complete); the consumer copies the newest complete slot, re-reads the sequence and discards the copy if it changed. Names, layout and constants live in `driver/windows/Control.h` and are mirrored in `crates/libretab-display/src/windows_frames.rs` with static assertions on both sides.

The driver publishes only when the OS actually changed the picture: a repeated `PresentationFrameNumber` with no dirty or move regions is skipped, and hardware-protected surfaces are dropped (the monitor shows them through the OS, the tablet gets nothing, as with evdi on Linux). `EvtAdapterCommitModes` records the committed refresh rate so the header carries the real mode. A refresh-only change updates the header in place; a size change closes the ring and creates a new generation, and the consumer detects that through the `GET_FRAME_INFO` IOCTL and reattaches.

The consumer proves it is alive by incrementing `consumer_heartbeat`; the driver only copies while that value changed within the last two seconds, and publishes the first frame unconditionally so a consumer can attach to an idle desktop. Both objects use the SDDL `D:P(A;;GA;;;SY)(A;;GA;;;BA)`: SYSTEM and Administrators only, the same boundary as the control interface, so whoever may control the monitor may also read its pixels. The host reads geometry through a new `GET_FRAME_INFO` IOCTL (`0x00226004`, input ABI version, output a 40-byte `LibreTabFrameInfo`) instead of parsing the section.

Consequences: Frame delivery is a local, versioned ABI between two processes on one machine; the tablet wire protocol is unchanged. The cost is one staging-texture readback and one `memcpy` into the section per presented frame: at 2000x1200 the section is 28,807,168 bytes (three 9,601,024-byte slots) and the animated VM desktop delivered 24-31 fps with zero seqlock retries, bounded by the harness's present rate rather than the copy. CPU cost and latency at a full-screen 60 fps desktop on target hardware are still unmeasured (R-017). Because the section is administrator-only, an unprivileged daemon cannot open it by name; ADR-0034 resolves that with a privileged display helper that duplicates the section and event handles into the daemon, so no second frame copy is needed. Idle desktops produce no frames; the host repeats the last frame at the stream rate, matching the Linux idle behavior (ADR-0028).

---

## ADR-0034: A privileged display helper owns the Windows monitor and frame ring

Status: Accepted (shape chosen 2026-12-09; implemented in `crates/libretab-display-host`, the handle transfer is verified by spike S9 and the VM `helper` stage)
Context: R-016 left the Windows privileged host shape open. `SwDeviceCreate` needs administrator access (S5) and the frame section is administrator-only (ADR-0033), while the daemon, protocol stack and networking should stay unprivileged. Two alternatives were rejected: an elevated daemon puts the whole network/session stack in an administrator token, and copying every frame through a second pipe adds a kernel round trip and ~9.6 MB per frame at 2000x1200. ADR-0031 also requires the device owner to survive daemon restarts.
Decision: A small elevated per-session process, `libretab-display-host`, owns the software device (`IddCxDevice`), the mode control IOCTL and access to the frame ring. The unprivileged daemon talks to it over a versioned local named pipe (`\\.\pipe\LibreTabDisplayHost`; handshake, frame info, set modes, attach, shutdown, ABI version 1). On attach, the helper opens the current ring, and duplicates the section handle (map read/write) and event handle (wait) into the daemon process after verifying that the target PID belongs to the same user and session. The daemon maps them and stays the heartbeat consumer, so frames cross without a second copy and no other user can open the section by name. Handle values travel over the pipe only; the objects keep their administrator-only DACL. The installer registers a highest-privileges per-user logon task to start the helper, the same mechanism the VM harness already uses.
Consequences: The daemon, protocol and network code stay unprivileged; the privileged surface is device creation, mode-list validation, one IOCTL and handle duplication into a verified same-user process. The daemon must request new handles after a ring generation change, which it learns from the helper's frame info (`DisplayError::Stale` makes `WindowsDisplayBackend` report an idle frame and re-attach on the next call). The pipe DACL is `D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;<user SID>)`; the helper rejects a target PID from another user or session *before* opening the ring. `--modes WxH[@HZ],...` pre-creates the monitor so the console session has a display before a client connects. The helper also keeps the device across a client disconnect, so a stream restart does not flicker the monitor; `CLOSE` is the only request that removes it. The per-user logon task is a temporary launch mechanism; a service may be needed to serve multiple sessions or start before logon, and that is a packaging decision. The helper is also the natural home for later admin-only display work.

---

## ADR-0035: Wi-Fi uses TCP plus DNS-SD, with the tablet key in the TXT record

Status: Accepted (host and app implemented; hardware validation pending)
Context: M5 needs a transport that works without developer options and a cable. ADR-0005 already fixes the stream contract: the protocol only needs ordered reliable bytes, and `libretab-proto` frames and encrypts them identically on every transport. The host also has no way to name the tablet's static key before a reconnect `IK` handshake, and trying every stored key in turn would tell an observer which tablets a host knows. Two discovery options existed: a fixed port plus manual entry, or mDNS/DNS-SD. Fixed ports collide, cannot follow a DHCP address, and still need manual typing.
Decision: A Wi-Fi session is the existing Noise handshake and framing over a plain `TcpStream`; no wire-format change. The Android app binds an ephemeral TCP port and advertises `_libretab._tcp.local.` through `NsdManager`; the host browses with `mdns-sd` on its own thread. TXT records are `v` (protocol version), `fp` (the tablet's full static X25519 public key in hex) and `name` (device name). The host dials the advertised `ip:port`, matches `fp` against its trust store and uses that key for `IK`; a mismatch means pairing, never silent trust. The app also displays `ip:port` for networks that block multicast, and the daemon accepts a manually typed address. Device selectors become transport-prefixed (`adb:<serial>`, `wifi:<host:port>`), the IPC schema goes to version 6 with `DeviceTarget`, and only ADB sessions record an `adb_serial` in the trust store (a DHCP lease is not an identity). `--no-wifi` disables browsing, and discovery failure is a warning, not a daemon failure.
Consequences: No USB, developer options or port forwarding are needed for the normal path, and DHCP changes are handled by re-resolution rather than a fixed address. `fp` is public (it is the identity the host already stores), so it does not create a new disclosure; an observer still learns that a LibreTab tablet is present, which is inherent to advertising. Multicast is often blocked on guest/corporate networks and by client isolation, so the manual address path and the visible `ip:port` are required, not optional. mDNS is best effort: a host that cannot start the browser keeps ADB working. Wi-Fi adds a dependency (`mdns-sd`) and an Android `INTERNET` permission. Video over Wi-Fi still uses the reliable TCP path; the datagram path for latency-sensitive media remains future work, as does automatic transport switching when both ADB and Wi-Fi are available. A tablet whose Wi-Fi drops cannot send a DNS-SD goodbye, so its row lingers in the host's mDNS cache until the record TTL expires; connecting to it fails after the dial timeout, and the next advert or `just cli devices` after the app restarts re-lists the current port. Hardware network-loss behavior was validated on the Tab S6 Lite (the daemon returns to idle in 16 s, B-064); glass-to-glass latency and loss/stutter over a long session are still unmeasured.

---

## ADR-0036: Input travels on its own channel and is injected as a real pen/touch device

Status: Accepted (Linux implemented; Windows side pending)
Context: M4 needs touch and pen to control the virtual output. The S Pen spike (`spikes/s10-spen`) measured what the tablet can report: real pressure 0..1 (4096 levels), `AXIS_TILT` 0..0.87 rad plus `AXIS_ORIENTATION` ±π, hover distance only in `HOVER_*` events (~0.1 mm units), one barrel button, no eraser, and ~60 `MotionEvent`s/s each carrying 4-8 historical samples at 2-3 ms. The uinput spike (`spikes/s11-uinput-mapping`) showed that a synthetic pen is created without root on the dev machine, that libinput silently ignores it unless `ABS_X`/`ABS_Y` declare a resolution, and that KWin publishes output geometry only as text (`supportInformation`), with no per-device D-Bus input API.
Decision: Input has its own channel (`Channel::Input`) and one postcard `InputFrame` per `MotionEvent` batch; protocol minor goes to 0.2. Coordinates and pressure are normalized `0..=65535`, tilt is carried as `tilt_x`/`tilt_y` in hundredths of a degree (derived on the Rust side from tilt+orientation so Kotlin stays thin), distance is device units and hover-only, buttons are bits, and the historical samples are forwarded in order. A malformed frame is dropped and the session kept; input never tears down a stream and is never dropped by the queue, so a `seq` gap is a bug. Linux creates two uinput devices (pen and touchscreen) with 100 units/mm resolution and processes the events in tablet order. A compositor binds each tablet and touchscreen to a single output, so the daemon assigns both devices to the virtual output through the writable `org.kde.KWin.InputDevice.outputName` D-Bus property (the switch the Input Devices KCM uses), passes the normalized coordinates straight through, and re-asserts the assignment whenever it re-reads the layout (every 30 s, and every 2 s while the output has no layout entry). Contacts are dropped, not injected, while the output is missing, so they never land on the laptop panel. `/dev/uinput` access comes from a bundled udev rule tagging the node `uaccess`, not from running the daemon as root. Windows will inject through `InjectSyntheticPointerInput` in the elevated display helper, chosen over unprivileged `SendInput` mouse events because it carries pressure, tilt and buttons from the first release.
Consequences: Input cannot queue behind control or video traffic, and batching keeps the per-event overhead low. The cost is a protocol minor bump (peers older than 0.2 cannot decode input frames, so the app only sends after the handshake) and a per-platform injection implementation. Linux depends on KWin for two things: `kscreen-doctor --json` for the layout and KWin's D-Bus device interface for the assignment, reached through the `busctl` client; both are checked by `libretab doctor`. Another compositor gets input that follows the active output (pen) or the internal panel (touch), with a warning in the log; a per-device `OutputName` in `kcminputrc` or `MapToWorkspace` are the compositor-specific alternatives. `kcminputrc` is not a delivery mechanism: KWin caches it and reads it only when it adds a device, so a value written by another process has no effect until KWin restarts, while an assignment received over D-Bus is applied immediately and persisted by KWin itself. A device that reports both axes must be split into two uinput devices or libinput treats the fingers as pen contacts. The udev rule is a packaging requirement (no Flatpak) and needs one root action at install time. Lossy transport remains future work: input still shares the reliable TCP path with video, so a Wi-Fi stall delays input as well.
Update (2026-12-14, B-065): the geometry source is `kscreen-doctor --json`, not KWin's `supportInformation`. KWin 6.8.3 reports the primary output's `Geometry` and `Scale` on every screen, so a second output mapped onto the laptop panel.
Update (2026-12-14, B-066): the desktop projection is gone. KWin 6.8 maps a tablet tool onto its device's output (the active output while none is assigned) and a touchscreen onto the output chosen by UUID, name, physical size or the internal panel — never across the desktop — so the projected coordinates were landing on the laptop panel. Assigning the devices lets the compositor do the mapping and removes the geometry arithmetic, the configured fallback rectangle and the two-rounding error it carried.
Update (2026-12-14, B-071): layout refresh and output assignment run on a dedicated input-mapping worker. The query is made on a cloned layout without holding the mapping lock and published only when complete; the session reader uses the cached mapping and never starts `kscreen-doctor` or `busctl`. The old synchronous refresh could stall pen motion for about a second every 30 s.

---

## Template

```
## ADR-NNNN: Title
Status: Proposed | Accepted | Superseded by ADR-NNNN
Context: What forces and facts led here (including alternatives considered).
Decision: What we will do.
Consequences: What gets easier, what gets harder, follow-ups.
```
