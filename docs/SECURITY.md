# Security model

Threat model and the mechanisms that implement it. For how to report a
vulnerability, see [../SECURITY.md](../SECURITY.md). For the wire format, see
[PROTOCOL.md](PROTOCOL.md); for key storage decisions, ADR-0020 and ADR-0022 in
[DECISIONS.md](DECISIONS.md).

## What we protect

1. **The tablet's screen content and its input events.** A captured desktop and
   injected keystrokes are sensitive, so every transport is encrypted and
   authenticated, even USB.
2. **Pairing.** Only a tablet the user explicitly paired may open a session,
   and only the host it paired with may drive it.
3. **The host's long-term key and the trusted-peer list.** Losing the private
   key lets an attacker impersonate this host to every paired tablet.

## What we assume

- The host OS account and the Android device are not already compromised. Root
  on either side wins; nothing here defends against that.
- The crypto implementation (`snow`, and through it `ring`) is correct.
- On the ADB transport, the ADB server on `127.0.0.1:5037` is the user's own and
  the tablet has authorized this computer. ADB's own pairing/authorization is a
  precondition, not a substitute for LibreTab pairing.
- The local machine is single-user for the purposes of IPC: another process
  running as the same user is trusted (it could read the key files anyway).

## Transport security

- Pairing uses `Noise_XX_25519_ChaChaPoly_BLAKE2s`; reconnects use
  `Noise_IK_25519_ChaChaPoly_BLAKE2s` with the peer's stored static key.
  Both sides authenticate each other; there is no anonymous session.
- The `Hello` payload (protocol version, device name, capabilities) travels
  only inside encrypted handshake messages, never in the plaintext first XX
  message.
- On reconnect the peer's static key must match the stored one. A changed key
  is an error (`PeerKeyMismatch`), never a silent re-pairing, so a
  man-in-the-middle cannot take over an existing pairing.
- The protocol version is checked during the handshake; an incompatible peer is
  rejected before any session exists.

### First pairing and the six-digit code

- Both devices display the same six-digit code, derived from the handshake with
  HKDF-SHA256 (ADR-0020). The user compares them and confirms on the host.
- This is numeric-comparison pairing: it authenticates the handshake, it is not
  a password. Six digits is ~20 bits of entropy, which is why the code is only
  meaningful while the user is looking at both screens.
- Nothing is stored until the user confirms. Rejecting drops the pending
  handshake and stores no key.
- A failed or rejected pairing starts a five-second cooldown to slow down
  brute-force or nuisance attempts.
- Handshakes have a timeout, so a peer that stops answering cannot hold a
  session slot forever.

## Local storage and IPC

- `host.key` and `peers.bin` live in a `0700` directory with `0600` files,
  written atomically, and the parent directory is fsynced (ADR-0022). Files
  with group/world permissions are refused on open rather than silently
  trusted.
- Private key buffers are zeroized on drop.
- The IPC socket is `0600` inside a `0700` directory, and the listener refuses
  a group/world-writable parent directory so another user cannot replace the
  socket and impersonate the daemon.
- Pairing codes and keys never appear in logs: `PairChallenge`'s `Debug`
  implementation masks the code, and log messages carry only short public-key
  fingerprints.

## Parser and resource hardening

- Control messages are length-prefixed and size-capped (1 MiB for IPC, the
  protocol's frame limit for the wire), and decoding validates modes, sizes
  and enum values before anything is allocated or acted on.
- The framing and message parsers have fuzz targets (`fuzz/`), run briefly on
  every CI push.
- Video frames are dropped, never queued without bound, so a slow tablet
  cannot exhaust host memory.
- evdi rectangles from the kernel are validated and clamped before use.

## Out of scope

- Denial of service (a tablet or local process can always refuse to work).
- Physical access, evil-maid attacks, malicious USB firmware.
- Protecting a session from the OS user who owns it.
- Secure Boot / DKMS module signing for evdi and v4l2loopback (a packaging
  concern, tracked as R-002).

## Revocation

- `libretab unpair <selector>` removes a tablet from the trusted-peer list and
  ends its active session. The tablet must pair again to reconnect.
- Deleting `host.key` generates a new host identity on the next start, which
  invalidates every existing pairing; tablets will need to pair again.
