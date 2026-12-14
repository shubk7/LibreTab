# Protocol

Status: draft v0. Anything here marked **(verify)** must be confirmed by a spike before it is relied on. Changes to this file need maintainer sign-off (see AGENTS.md).

## Goals

- One framing protocol over every transport (ADB, AOA, USB tethering, Wi-Fi).
- Authenticated and encrypted always, including over USB.
- Low latency: small chunks, channel priorities, drop-oldest for video.
- Designed so an unreliable datagram path can be added for Wi-Fi without redesign.

## Layers

```
Transport (ADB forward | AOA bulk | tethering TCP | Wi-Fi TCP)   -> ordered reliable bytes
Noise session (encrypt/authenticate)                              -> encrypted records
Framing (channels, chunking, priorities)                          -> logical channels
Messages (control, input, media, deck)                            -> application data
```

## Transports

Each transport provides an ordered reliable byte stream. The Noise **initiator is the side that opened the connection**. Either side can be initiator because both store each other's static keys after pairing.

| Transport | Notes |
|---|---|
| ADB | The host speaks the ADB server protocol (`127.0.0.1:5037`, overridable with `ADB_SERVER_SOCKET`) to select the device and open the Android app's abstract socket `localabstract:libretab`. No `adb forward` child process or port allocation is needed. Requires developer options, so this is the first dev transport but not the best UX. |
| AOA | Host acts as USB accessory host. No developer options needed. |
| USB tethering | Plain TCP over the tethered interface. |
| Wi-Fi | TCP on the local network. The tablet advertises `_libretab._tcp.local.` through DNS-SD (Android `NsdManager`) and the host browses for it; the app also shows the `ip:port` for networks that block multicast (ADR-0035). No wire-format change: the same Noise handshake and framing run over the TCP stream. A UDP datagram path for video/audio is a future addition. |

### Wi-Fi discovery (DNS-SD)

The host discovers tablets with mDNS; the service is informational, not a trust
decision. Pairing and reconnects still use the Noise handshake, and the host
verifies the tablet's static key as usual.

| Field | Value |
|---|---|
| Service type | `_libretab._tcp.local.` |
| Port | the TCP port the app is listening on |
| TXT `v` | protocol version (`major.minor`), informational |
| TXT `fp` | the tablet's static X25519 public key as 64 lowercase hex characters |
| TXT `name` | a human-readable device name |

`fp` exists because the reconnect handshake (`IK`) needs the peer's static key
**before** the first message. The host matches it against its trust store and
uses that key. If it does not match, the host does not fall back silently: the
user must pair, which runs `XX` and the 6-digit code. The key is public by
design (it is also the identity stored after pairing), so advertising it over
mDNS reveals nothing that a reconnect would not. A missing `fp` is allowed;
with exactly one paired tablet the host still reconnects, and with several it
asks the user to pair first rather than probing keys in sequence.

## Noise

- Protocol names: `Noise_XX_25519_ChaChaPoly_BLAKE2s` for pairing and `Noise_IK_25519_ChaChaPoly_BLAKE2s` for reconnects. Cipher suite may change to AES-GCM if hardware acceleration measurements favor it. Record any change in DECISIONS.md.
- Library: `snow` (Rust). One implementation, shared with Android through `libretab-proto`.
- Static keys: one X25519 keypair per device, generated at first run, stored in the platform keystore where possible (Android Keystore wrapping; Linux Secret Service or a file with 0600 permissions; Windows DPAPI). **(verify exact storage choices in the security spike)**
- Handshake payload (inside the encrypted handshake messages): a postcard-encoded `Hello` with protocol version, device name and device capabilities (see below). The payload travels only in encrypted handshake messages, never in the first, plaintext `XX` message. See ADR-0019.

### First pairing (XX)

1. Both sides run `XX`. Static keys are exchanged and bound into the handshake hash.
2. Both sides derive a **6-digit code** from the final handshake hash:
   `code = LE_u32(HKDF-SHA256(IKM = h, salt = none, info = "libretab-sas-v1")[0..4]) mod 1_000_000`, zero-padded.
   `h` is the final 32-byte handshake hash. Both sides compute the same `h` after the last handshake message. See ADR-0020.
3. Both screens show the code. The user confirms they match, like Bluetooth numeric comparison. Mismatch or timeout aborts and stores nothing.
4. On confirmation each side stores the peer's static public key and a name.
5. Pairing attempts are rate-limited, and the tablet shows an explicit "Trust this PC?" prompt.

An active man-in-the-middle ends up with different handshake hashes on each leg, so the codes differ. With 6 digits an attacker has about a 1 in a million chance per attempt, which is why attempts are limited and failures are visible.

### Reconnect (IK) with fallback

- The initiator already knows the responder's static key, so `IK` gives a fast reconnect.
- If `IK` fails (unknown or revoked peer, key changed), fall back to the pairing flow with the numeric code. Never silently trust a new key.
- Unpairing deletes the stored peer key on that side. The other side finds out on its next connect.
- Implementation note (v0): `snow` 0.10 cannot switch an in-flight `XX` responder into `XXfallback`, so the fallback is to close the connection and start a fresh `XX` pairing. The user-visible result is identical; it only costs extra round trips. Use the in-band `XXfallback` once the library supports it.

### Transport encryption

- Noise transport messages are at most 65535 bytes, so large payloads (video frames) are split into chunks before encryption. This also gives natural interleaving points for priorities.
- On a reliable ordered stream, Noise's implicit nonce counter is fine.
- For a future datagram path, packets can arrive out of order or not at all, so it will use **explicit nonces** (snow's stateless transport mode) with its own replay window, and separate keys derived from the session. Do not reuse the stream cipher state for datagrams.
- Rekey long-lived sessions periodically.

## Framing

### Record delimiting

A reliable stream has no message boundaries, so every Noise message is preceded by a 2-byte little-endian length (handshake messages and transport records alike). The protocol maximum of 65535 bytes fits exactly, and a reader can bound its allocation before reading. See ADR-0019.

Each Noise transport record carries exactly one frame chunk:

```
channel   u8     see table
flags     u8     bit0 = FIRST_CHUNK, bit1 = LAST_CHUNK, bit2 = KEYFRAME, bit3 = DISCARDABLE
chunk_len u16    payload bytes in this record (<= 65000)
frame_id  u32    increases per logical frame on this channel
pts_us    u64    media timestamp on the sender's clock (media channels only; 0 otherwise; a
                 steady stream timeline, so repeated idle frames get a fresh timestamp)
payload   bytes
```

All integers little-endian. Unknown flags are ignored; unknown channels close the connection after a log line (do not guess).

A scheduler on the sender picks the next chunk by **channel priority**, so a large keyframe never blocks input or control.

### Channels and priority (highest first)

| ID | Channel | Direction | Notes |
|---|---|---|---|
| 0 | control | both | Session setup, capability exchange, mode changes, keyframe requests, ping/pong, disconnect |
| 1 | input | tablet -> host | Touch, pen (pressure, tilt, hover, buttons), later key events |
| 2 | audio-out | host -> tablet | PC audio to tablet speakers |
| 3 | audio-in | tablet -> host | Tablet mic |
| 4 | video | host -> tablet | Encoded display frames |
| 5 | camera | tablet -> host | Encoded camera frames |
| 6 | deck | both | Stream deck layout sync and button events |

### Back-pressure rules

- Control and input are never dropped.
- Video and camera: if the queue holds more than one frame, drop the oldest non-keyframe and request a keyframe if a reference was lost.
- Audio: small bounded jitter buffer; drop and resync rather than grow latency.

Implementation (`libretab-core::OutgoingQueue`): per-channel byte limits of 1 MiB for control/input/deck, 4 MiB for each audio channel and 8 MiB for video/camera. Control, input and deck return a "full" error instead of dropping, so a bug that floods them is visible. Video and camera drop the oldest non-keyframe (or the oldest keyframe if every frame is one) and set a flag that makes the writer send `KeyframeRequest`. Audio drops the oldest frame. Verified in `just test` and the Tier 1 queue-priority test.

## Control messages (sketch)

Serialized with postcard (ADR-0019). The handshake `Hello` payload (version, device name, capabilities) is the first message a peer sends, inside the encrypted handshake. Control messages: `Capabilities` (re-sent when they change), `StartDisplay`, `SetMode`, `KeyframeRequest`, `Ping`/`Pong`, `Stats`, `Goodbye`.

### Capabilities (tablet -> host)

- Supported display modes: width, height, refresh rate list. Used to build the EDID so every mode appears in OS settings.
- Decoders: codecs, profiles, max resolution, low-latency support.
- Input: touch points, pen support (pressure range, tilt, hover, button count).
- Sensors/devices: camera list, microphone, speakers.
- App and protocol version.

### Version negotiation

Protocol v0 is version `0.2` (`major.minor`). Major versions must match exactly. Minor versions add optional fields, new message variants and new channel payload types; a peer ignores what it does not understand only where the encoding allows it (postcard cannot skip an unknown enum variant, so new variants require a minor bump and are only sent after negotiation). A major mismatch shows a clear "update the app/host" message on both sides. Version `0.2` added the input-channel payload below.

## Input mapping

- Coordinates are normalized to the tablet display (0..65535 or float) and mapped to the virtual output on the host.
- Pen fields: position, pressure (0..1), tilt x/y, hover distance when available, tool type (pen/eraser), button state. The Android side reads them from `MotionEvent`; the host maps to uinput tablet axes or Windows pen pointer info.
- Measured on the Tab S6 Lite (`spikes/s10-spen`): `sec_e-pen` reports real pressure 0..1 (4096 levels), `AXIS_TILT` 0..0.87 rad and `AXIS_ORIENTATION` ±π (both needed for tilt x/y in degrees), hover distance only in `HOVER_*` events (~0.1 mm units, 0..111), one side button (`BUTTON_STYLUS_PRIMARY`), no eraser tool, and ~60 `MotionEvent`s/s that each carry 4–8 historical samples spaced 2–3 ms. Forward the historical samples; sending one position per event would drop most of a stroke.

### Input channel payload (tablet -> host)

One postcard-encoded `InputFrame` per chunk on the input channel — not a control message, so it never queues behind control traffic. Added in version 0.2.

```rust
InputFrame { seq: u32, events: Vec<InputEvent> }      // 1..=64 events
InputEvent { Touch(TouchEvent), Pen(PenEvent), Cancel } // Cancel drops all contacts
TouchEvent { phase: Down|Move|Up|Cancel, points: Vec<TouchPoint>, event_us: u64 }
TouchPoint { id: u8, x: u16, y: u16, pressure: u16, size: u16 }
PenEvent { phase: Down|Move|Up|Hover|Leave,
           x: u16, y: u16, pressure: u16,
           tilt_x: i16, tilt_y: i16,   // hundredths of a degree, -9000..=9000
           distance: u16,              // digitizer units, hover only, 0 when touching
           tool: Pen|Eraser, buttons: u8,  // bit 0 barrel, bit 1 second button
           event_us: u64 }
```

Rules:

- `x`/`y` and `size` are normalized `0..=65535` over the video area; `pressure` is normalized `0..=65535`.
- Send one frame per `MotionEvent` batch, oldest sample first, **including the historical samples**; a batch is always applied in order.
- Input is never dropped by the queue, so a `seq` gap is a bug, not congestion.
- A receiver that cannot decode a frame drops it and keeps the session; malformed input is not worth tearing down a working stream for.

## Latency instrumentation

Every media frame carries `pts_us`. The host also records capture, encode-done and send times; the tablet records receive, decode-done and present times. A `Stats` message reports these aggregated. Clocks are not synchronized: use ping/pong round-trip estimates and, for validation, external measurement (see TESTING.md).

## Security notes

- No unauthenticated mode, not even for development. A dev pairing helper may auto-confirm the numeric code only in a clearly separate test build/flag that is never shipped.
- Never log key material or pairing codes.
- Treat all peer-provided data as untrusted: bounds-check lengths, cap frame sizes, fuzz the parser (`cargo fuzz` target for the framing layer).
- Threat model summary is in SECURITY.md.
