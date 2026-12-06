# VM harness scripts

These scripts run Tier 2 suites in clean, disposable VMs. The contract is in [docs/TESTING.md](../../docs/TESTING.md): every run starts from a read-only base image, leaves no domain or overlay behind, and prints exactly one JSON object on stdout (everything else goes to stderr and the run's log directory).

## Layout

State lives outside the repo, in `$LIBRETAB_VM_DIR` (default `/var/lib/libvirt/images/libretab`, see `local.env.example`):

| Directory | Contents |
|---|---|
| `iso/` | Install media, including the maintainer-provided Windows 11 ISO |
| `base/` | Read-only base disk + NVRAM and a `.meta` file per guest |
| `overlays/` | Throwaway qcow2 overlays and NVRAM copies, one per run |
| `ssh/` | Harness ed25519 key and the guest's random local-account password (mode 0600) |
| `logs/` | One directory per run: suite output, diagnostics, libvirt logs |
| `build/` | Scratch space for the generated answer ISO (removed afterwards) |

## Scripts

| Script | Behavior |
|---|---|
| `lib.sh` | Shared helpers: environment, domain definition, SSH, check parsing, JSON output |
| `setup.sh <vm>` | Unattended install, provisioning, then freeze disk + NVRAM as the base image |
| `test.sh <vm> <suite>` | Boot an overlay, wait for SSH, run the suite, collect diagnostics, print JSON, destroy everything |
| `shell.sh <vm> <cmd...>` | Boot an overlay, run one command, print its output. `LIBRETAB_VM_KEEP=1` leaves the domain running |
| `reset.sh <vm>` | Destroy any harness domains for the guest and delete its overlays |
| `list.sh` | List base images and running harness domains; succeeds when nothing is set up |

Suites live in `suites/<vm>/<suite>.ps1` (Windows) or `.sh` (Linux) and print one line per check:

```
CHECK<TAB>name<TAB>PASS|FAIL<TAB>message
```

`win11/autounattend.xml.tmpl` and `win11/provision.ps1` belong to the Windows install. The answer file is rendered by `render.py` (values XML-escaped) with a random password, then burned onto a small ISO together with the harness public key; Windows Setup finds `autounattend.xml` on removable media, and the first-logon command runs `provision.ps1` from the same ISO.

## Rules

Idempotent, timeouts everywhere, never leave a VM running, never touch real disks or partitions. On harness failure (no DHCP lease, no SSH, no suite output) the JSON has `status: "error"`; a failing product check is `status: "fail"` with entries in `failures`. Real harness defects go in `docs/BUGS.md` (area `vm-harness`).
