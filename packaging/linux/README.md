# LibreTab for Linux

This bundle contains the host side of LibreTab:

| Path | What |
|---|---|
| `bin/libretabd` | the daemon: virtual display, encoder, encryption, pairing store |
| `bin/libretab` | the CLI: `status`, `devices`, `pair`, `connect`, `disconnect`, `settings`, `doctor` |
| `bin/libretab-gui` | the dashboard: devices, pairing, live status |
| `lib/systemd/user/libretab.service` | user unit that runs `libretabd --display evdi` |
| `share/applications/libretab.desktop` | menu entry for the dashboard |
| `share/icons/hicolor/scalable/apps/libretab.svg` | dashboard icon |
| `install.sh`, `uninstall.sh` | copy/remove the files above under a prefix |

## Install

```
./install.sh                 # ~/.local (no sudo)
./install.sh --prefix /usr/local   # system-wide, run with sudo
```

Then, optionally, start the daemon in the background:

```
systemctl --user daemon-reload
systemctl --user enable --now libretab.service
```

## Requirements

- A Wayland session under KWin (Plasma 6.8 or newer). X11 and other
  compositors are not supported yet.
- The `evdi` kernel module and its `libevdi.so.1` library, installed from your
  distribution as a DKMS module. LibreTab does not bundle them (they are
  kernel modules).
- The patched evdi module and `libevdi`, built from `packaging/evdi/` with
  `just evdi-patch` (ADR-0027). Stock evdi commits at ~50 fps on KWin, so the
  patch is required; the release bundle does not ship it.
- A KWin built with the GPU-rendering fix from `packaging/kwin/` (`just
  kwin-patch`, ADR-0030). KWin 6.7+ composites evdi outputs with llvmpipe
  because evdi has no render node; the patch pairs it with the internal GPU.
  Without it the stream works but the compositor burns CPU. The release bundle
  does not ship KWin.
- A tablet running the LibreTab Android app.

Load evdi with at least one pre-created node, because creating one at runtime
needs root:

```
sudo modprobe evdi initial_device_count=1
```

Then check the host:

```
libretab doctor
```

It reports the session, compositor, evdi module and node permissions,
`libevdi`, DRM nodes, the data directory, the daemon and ADB, and every
failure names the fix.

## Run by hand

```
libretabd --display evdi      # terminal 1: keeps the IPC socket open
libretab-gui                  # terminal 2: dashboard (or launch it from the menu)
libretab pair                 # ... or pair from the CLI
libretab connect              # start streaming to a paired tablet
libretab status               # session, pipeline counters, latency
libretab settings             # bitrate and keyframe interval
libretab settings --bitrate-mbps 25   # change the next session's bitrate
```

The dashboard refreshes once a second and works with or without a running
daemon; use it for devices, pairing (it shows the six-digit code), live
pipeline timings and streaming settings. It also adds a tray icon with the daemon state, Open
dashboard, Disconnect and Quit. Run it with `--tray` to start hidden, for
example from your desktop's autostart list; closing the window then hides it
and Quit in the tray exits.

`libretab doctor` works without the daemon. Logs go to stderr; set `RUST_LOG`
for more detail (never contains keys or pairing codes).

Settings are stored in `~/.local/share/libretab/config.toml` (or under
`--data-dir`) and apply when the next session starts. Editing the file by hand
while the daemon runs needs a daemon restart; `libretab settings` and the
dashboard go through the daemon and take effect on the next connection.

Bugs and limitations are tracked in the repository's `docs/BUGS.md`, including
the KWin mirroring caveat when the laptop and virtual display modes differ in
both dimensions.
