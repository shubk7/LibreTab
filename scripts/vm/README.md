# VM harness scripts

The scripts here are **stubs** until the VMs are set up. They already honor the contract (a JSON object with `status: "error"`), so `just vm-test` never gives a misleading result.

To set up the VMs, follow the **VM setup runbook** in [docs/TESTING.md](../../docs/TESTING.md). Replace the stubs with real implementations as you go and keep these rules:

| Script | Behavior |
|---|---|
| `list.sh` | Print available VM names and their base images |
| `test.sh <vm> <suite>` | Create a throwaway overlay on the clean base image, boot, wait for SSH, copy artifacts, run the suite, collect logs, destroy the VM and overlay. Print exactly one JSON object (schema in docs/TESTING.md) on stdout; everything else goes to stderr or log files |
| `reset.sh <vm>` | Stop the VM and discard its overlay/state |
| `shell.sh <vm> <cmd...>` | Run one command in a fresh/clean guest or the running one and print its output |

Rules: idempotent, timeouts everywhere, never leave a VM running, never touch real disks or partitions, store images outside the repo (`$LIBRETAB_VM_DIR`), read settings from `scripts/vm/local.env` (gitignored; template in `local.env.example`).
