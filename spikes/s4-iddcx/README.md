# S4: IddCx driver in a Windows 11 VM

**Question.** Can a minimal IddCx (indirect display) UMDF2 driver, built against the Windows Driver Kit and test-signed inside a throwaway Windows 11 VM, create a virtual monitor with our EDID mode list, survive repeated install/uninstall, and deliver frames to userspace?

**Why it matters.** This is the Windows half of the display backend (`crates/libretab-display`, `driver/windows/`). Until it works, Windows parity (M3) is an unverified assumption.

**Method.**

1. VM harness (`scripts/vm/`): unattended Windows 11 install, UEFI without Secure Boot, software TPM, SATA/e1000e (inbox drivers only), test signing on, OpenSSH for the harness, base image frozen read-only. `just vm-setup win11`, then `just vm-test win11 smoke`.
2. In the guest, install Visual Studio Build Tools (C++ workload) + the Windows SDK and WDK 26100 with `just vm-toolchain win11`. The WDK's own installer does not register its MSBuild toolset for Build Tools; `scripts/vm/win11/toolchain.ps1` adds the `Component.Microsoft.Windows.DriverKit.BuildTools` and Spectre runtime components through the Visual Studio installer (B-038, B-039).
3. Modify Microsoft's `IddSampleDriver` sample for a single edid-less 2000x1200 monitor (see "Sample changes" below) and build it for `x64` with `build.ps1`.
4. Test-sign the DLL and catalog with a self-signed certificate (`install.ps1`), install with `pnputil /add-driver ... /install`, and start the sample's `SwDeviceCreate` host app from a scheduled task so it outlives the SSH session.
5. Check the display in an interactive session: the monitor must appear as a second display, its mode list must contain 2000x1200@60, and switching to that mode must succeed (`check.ps1`).
6. Uninstall and reinstall to prove the monitor arrival/removal path is clean.

**Environment.**

- Host: CachyOS, libvirt/qemu, `scripts/vm/` harness; the VM has 4 vCPU, 6 GB RAM, a 64 GB sparse disk.
- Guest: Windows 11 build 26100 (unactivated, fine for testing), Visual Studio Build Tools 17.14, SDK/WDK 10.0.26100.6584.
- Everything is test-signed; Secure Boot is off.

**Result.** **Works (2026-12-07).** On a Windows 11 26100 guest:

- The driver package installs and the software device starts:
  `IddSampleDriver Device` → `SWD\IDDSAMPLEDRIVER\IDDSAMPLEDRIVER`, status OK, `CM_PROB_NONE`.
- The adapter creates one monitor (`DISPLAY\DEFAULT_MONITOR\1&46e56d1&0&UID256`), and `QueryDisplayConfig` reports it as an active path with `outputTechnology = HDMI`.
- The OS exposes exactly the target modes: `1024x768@60`, `1920x1080@60`, `2000x1200@60`.
- `ChangeDisplaySettingsEx` to 2000x1200@60 passes both the test and apply calls, and the display reports `current 2000x1200@60` afterwards.
- Uninstall (`pnputil /delete-driver ... /uninstall`) followed by a reinstall recreates the monitor; Windows remembers 2000x1200@60 across the cycle.

Not yet verified: frames reaching userspace. `AssignSwapChain` is wired in the sample but nothing consumes the swap-chain yet; that is the next step (M3, `crates/libretab-display`), and it needs the production driver, not the sample.

**Recommendation.** Build the production Windows backend on IddCx with a UMDF2 driver and a small host-side control process, exactly as this spike does. Two things are settled:

- The edid-less path (`IDDCX_MONITOR_DESCRIPTION_TYPE_EDID` with `DataSize = 0` plus `EvtIddCxMonitorGetDefaultDescriptionModes`) is enough to get a monitor with our mode list; the production driver can start there and synthesize a real EDID later for better OS metadata.
- Test signing, `pnputil` and a scheduled-task host process are sufficient for automated VM testing. No kernel-mode code and no Secure Boot changes are needed.

## Sample changes

Microsoft's `IddSampleDriver` is MS-PL and is **not** copied into this GPLv3 tree. Keep it outside the repo (the VM build directory) and apply these edits; the scripts here only build, sign, install and check.

- `Driver.cpp`: `IDD_SAMPLE_MONITOR_COUNT = 1`.
- `Driver.cpp`: `s_SampleDefaultModes` = `{2000,1200,60}`, `{1920,1080,60}`, `{1024,768,60}` (first mode preferred).
- `Driver.cpp`, `IndirectDeviceContext::FinishInit`: report `MonitorDescription.Type = IDDCX_MONITOR_DESCRIPTION_TYPE_EDID`, `DataSize = 0`, `pData = nullptr`.
- `Driver.cpp`, `IddSampleMonitorQueryModes`: target modes `2000x1200@60`, `1920x1080@60`, `1024x768@60`.
- `IddSampleApp/main.cpp`: replace the `_getch()` wait with `Sleep(INFINITE)`; the app runs without a console and must hold `SwDeviceCreate` open.

## Notes

- The harness deliberately does not use virtio: Windows has inbox drivers for SATA and e1000e, so the install needs no second driver ISO. The VMs are for correctness, not performance.
- Windows UEFI install media waits for a keypress; `setup.sh` sends an arrow key for a minute, which satisfies "any key" but cannot press Cancel on Setup's progress screen. Without that the unattended install stalls at the boot prompt (B-028).
- `C:\Windows\System32\drivers\UMDF\IddCx.dll` is the IddCx class extension, hosted by the `WudfRd` reflector. The smoke suite checks both.
- Display topology is per session. SSH runs in session 0, where `EnumDisplayDevices` sees no displays and `QueryDisplayConfig` sees no paths. The VM uses autologon (`autologon.ps1`, with the harness guest password copied to `C:\idd\guest-password.txt`), and the checks run from a scheduled task with an interactive principal. A monitor attached while only session 0 exists is not in the console session's topology.
- `WmiMonitorID` / `WmiMonitorListedSupportedSourceModes` are empty for an edid-less monitor (and for this VM's basic display adapter), so they are not a usable check here. `EnumDisplaySettings` on `\\.\DISPLAYn` and `QueryDisplayConfig` are.
- A process started directly over SSH dies with the SSH session, which removes the software device and leaves a phantom node. `install.ps1` starts the app from a scheduled task for that reason.
- The WDK build logs `INF verification exception: Unable to load DLL 'x86\InfVerif.dll'` on this kit layout, then still generates and signs the catalog. It does not fail the build; the catalog is regenerated and re-signed by `install.ps1` anyway.
- `Inf2Cat.exe` only ships in the `bin\10.0.26100.0\x86` kit directory, not `x64`.
