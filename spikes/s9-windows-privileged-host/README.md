# S9: Cross-process frame handles from an elevated helper

**Question.** Can a small elevated process hand the driver's administrator-only
frame section and event to an unprivileged daemon by duplicating the handles,
so the daemon maps the ring directly (no second copy) even though its token
cannot open the objects by name? Can that run as a highest-privileges
per-user scheduled task alongside a limited task in the same console session?

**Why it matters.** R-016 chose a privileged display helper over an elevated
daemon: `SwDeviceCreate` needs administrator access and the frame section is
administrator-only (ADR-0033), but the daemon and its network stack should stay
unprivileged. The helper therefore has to transfer frames without making the
section readable by other users and without copying 9.6 MB per frame at
2000x1200. Passing duplicated section/event handles is the candidate, and
whether `DuplicateHandle` into a limited process works with the object DACL
unchanged is the load-bearing assumption (ADR-0034).

**Method.**

1. `host.exe` (run as an elevated scheduled task in the console session)
   creates `Global\S9ProbeFrames` and `Global\S9ProbeReady` with SDDL
   `D:P(A;;GA;;;SY)(A;;GA;;;BA)`, maps the section and writes a magic value.
2. It opens the target PID with `PROCESS_DUP_HANDLE` and duplicates the section
   handle with `SECTION_MAP_READ | SECTION_MAP_WRITE` and the event handle with
   `SYNCHRONIZE` into that process. The resulting handle values are written to
   a file in `%TEMP%`.
3. `client.exe` (run as a limited scheduled task in the same console session)
   reads the handle values, maps the duplicated section, reads the magic,
   waits on the duplicated event, counts wake-ups and writes a heartbeat into
   the section.
4. The client also tries `OpenFileMappingW("Global\\S9ProbeFrames")` and fails
   the probe if it succeeds: that would mean the DACL, not the duplicated
   handle, let it in.
5. The host sends 30 events and reads the heartbeat back.

**Environment.**

- Host: CachyOS, libvirt/qemu, the persistent `win11` dev overlay.
- Guest: Windows 11 build 26300, same user in both tasks, console session 1
  (the VM autologons; SSH is session 0 and was only used to start tasks).
- Two Rust binaries built in the guest against `windows` 0.62.2.

**Result. Works (2026-12-09).**

- The limited client reported `named open was denied, as intended`, then
  `wakes=30 last_counter=30`; the host reported `heartbeat=30` after 30 events.
- Both scheduled tasks exited 0. Handle values were small process-local
  values, confirming the client used the duplicated handles rather than a
  name lookup.
- The whole probe builds in ~10-17 s in the VM (the `windows` crate is cached
  from the workspace build).

**Recommendation.** Use duplicated section and event handles as the frame
transfer in `libretab-display-host` (ADR-0034). The section keeps its
administrator-only DACL and the daemon maps the driver's ring directly.

Remaining for the production helper, not covered here:

- The named pipe RPC and its DACL: it must accept only the console user and
  SYSTEM/Administrators, and the helper must verify that a target PID belongs
  to the same user and session before duplicating handles into it.
- The launch mechanism: a highest-privileges per-user logon task registered by
  the installer is the starting point; a service is a later packaging decision.
- Re-attaching after a ring generation change and the daemon-side
  `DisplayBackend` plumbing.
