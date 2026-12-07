# S4: IddCx driver in a Windows 11 VM

**Question.** Can a minimal IddCx (indirect display) UMDF2 driver, built against the Windows Driver Kit and test-signed inside a throwaway Windows 11 VM, create a virtual monitor with our EDID mode list, survive repeated install/uninstall, and deliver frames to userspace?

**Why it matters.** This is the Windows half of the display backend (`crates/libretab-display`, `driver/windows/`). Until it works, Windows parity (M3) is an unverified assumption.

**Method.**

1. VM harness (`scripts/vm/`): unattended Windows 11 install, UEFI without Secure Boot, software TPM, SATA/e1000e (inbox drivers only), test signing on, OpenSSH for the harness, base image frozen read-only. `just vm-setup win11`, then `just vm-test win11 smoke`.
2. In the guest, install Visual Studio Build Tools (C++ workload) + WDK matching, and build Microsoft's `IddSampleDriver` (or a trimmed copy) for `x64`.
3. Test-sign it with a self-signed certificate (`signtool` + `inf2cat`), install with `pnputil /add-driver ... /install`.
4. Check in the guest: the driver loads (`Get-PnpDevice`), a monitor appears (`Get-CimInstance -Namespace root\wmi -ClassName WmiMonitorID`), the mode list matches what the driver reports, and frames arrive (log from the driver / an ETW or debug output capture).
5. Uninstall and reinstall to prove the monitor arrival/removal path is clean; check Driver Verifier.

**Environment.**

- Host: CachyOS, libvirt/qemu, `scripts/vm/` harness; the VM has 4 vCPU, 6 GB RAM, a 64 GB sparse disk.
- Guest: Windows 11 (edition from the maintainer's ISO), unactivated (fine for testing), 2000x1200@60 target mode.
- Everything is test-signed; Secure Boot is off.

**Result.** Pending. The VM harness and the `smoke` suite are implemented (2026-12-06); the base image, WDK install and driver build are the next steps.

**Recommendation.** Pending.

## Notes

- The harness deliberately does not use virtio: Windows has inbox drivers for SATA and e1000e, so the install needs no second driver ISO. The VMs are for correctness, not performance.
- Windows UEFI install media waits for a keypress; `setup.sh` sends an arrow key for a minute, which satisfies "any key" but cannot press Cancel on Setup's progress screen. Without that the unattended install stalls at the boot prompt (B-028).
- `C:\Windows\System32\drivers\UMDF\IddCx.dll` is the IddCx class extension, hosted by the `WudfRd` reflector. The smoke suite checks both.
