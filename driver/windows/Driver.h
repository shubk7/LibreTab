// LibreTab indirect display driver: WDF context types.
//
// One device instance hosts one virtual monitor. The contexts below are the
// only state the driver keeps: the adapter handle (owned by WDF once
// IddCxAdapterInitAsync completes) and the monitor handle.

#pragma once

// Order matters: the UMDF/WDF headers expect the Windows user-mode types to be
// defined first. WDF's own headers only pull in the WDM subset, so including
// iddcx.h (which reaches winioctl.h and DXGI) without windows.h leaves DWORD and
// friends undefined.
#include <windows.h>
#include <wudfwdm.h>
#include <wdf.h>
#include <iddcx.h>

#include "Control.h"

// Number of virtual monitors a single device instance can host. LibreTab
// mirrors one tablet panel, so one connector is enough; the value also has to
// match the INF and the max mode count below.
constexpr UINT kMaxMonitors = 1;

// SRW locks are appropriate here: the mode list is read on every mode query,
// while host updates and monitor arrival are infrequent. These wrappers make
// every early return release the lock.
class SharedLock {
public:
    explicit SharedLock(SRWLOCK* lock) : lock_(lock) { AcquireSRWLockShared(lock_); }
    ~SharedLock() { ReleaseSRWLockShared(lock_); }

    SharedLock(const SharedLock&) = delete;
    SharedLock& operator=(const SharedLock&) = delete;

private:
    SRWLOCK* lock_;
};

class ExclusiveLock {
public:
    explicit ExclusiveLock(SRWLOCK* lock) : lock_(lock) { AcquireSRWLockExclusive(lock_); }
    ~ExclusiveLock() { ReleaseSRWLockExclusive(lock_); }

    ExclusiveLock(const ExclusiveLock&) = delete;
    ExclusiveLock& operator=(const ExclusiveLock&) = delete;

private:
    SRWLOCK* lock_;
};

// Per-device state.
//
// `caps` and `version` must stay alive for the lifetime of the adapter because
// the endpoint diagnostics strings and version pointers refer to them.
//
// `lock` protects every mutable field below. It is never held across an IddCx
// call: those calls can synchronously invoke the mode callbacks (which take
// the same lock) or monitor cleanup (which takes it too).
//
// `modes` is the current target list (the tablet's modes right now).
// `description_modes` is the union of every mode this monitor has been asked
// to expose. IddCx builds the effective display list from the intersection of
// the monitor description and target modes, so a mode that is not in the
// description can never be selected. Growing the description requires a
// monitor departure/arrival; changing only the target list does not.
// `description_generation` is bumped whenever the description changes, so the
// refresh worker can tell whether the live monitor still matches it.
struct DeviceContext {
    IDDCX_ADAPTER adapter = nullptr;
    IDDCX_ADAPTER_CAPS caps{};
    IDDCX_ENDPOINT_VERSION version{};
    SRWLOCK lock = SRWLOCK_INIT;
    LibreTabMode modes[LIBRETAB_IDD_MAX_MODES]{};
    UINT mode_count = 0;
    LibreTabMode description_modes[LIBRETAB_IDD_MAX_MODES]{};
    UINT description_count = 0;
    UINT description_generation = 1;
    UINT monitor_description_generation = 0;
    IDDCX_MONITOR monitor = nullptr;
    WDFWORKITEM refresh_work = nullptr;
    // Published to the host over LIBRETAB_IDD_IOCTL_GET_FRAME_INFO. Zero when
    // no swap chain is assigned; updated by the swap-chain worker.
    LibreTabFrameInfo frame_info{};
    // Active refresh rate from the last committed path, in millihertz. The
    // frame header carries it so the host can report the right mode.
    UINT32 refresh_mhz = 60'000;
    bool update_pending = false;
    // WDF may run a second callback for the same work item while the first is
    // still executing, so the worker claims this flag before touching IddCx.
    bool worker_running = false;
    bool adapter_ready = false;
    bool shutting_down = false;
};

WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(DeviceContext, DeviceGetContext)

// The adapter-init callback needs the WDF device to find the context above.
struct AdapterContext {
    WDFDEVICE device = nullptr;
};

WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(AdapterContext, AdapterGetContext)

class SwapChainProcessor;

// Per-monitor state. `swap_chain` is owned by the monitor and only non-null
// between EvtIddCxMonitorAssignSwapChain and EvtIddCxMonitorUnassignSwapChain.
struct MonitorContext {
    IDDCX_MONITOR monitor = nullptr;
    DeviceContext* device_context = nullptr;
    SwapChainProcessor* swap_chain = nullptr;
};

WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(MonitorContext, MonitorGetContext)
