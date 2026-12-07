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

// Number of virtual monitors a single device instance can host. LibreTab
// mirrors one tablet panel, so one connector is enough; the value also has to
// match the INF and the max mode count below.
constexpr UINT kMaxMonitors = 1;

// Per-device state. `caps` and `version` must stay alive for the lifetime of
// the adapter because the endpoint diagnostics strings and version pointers
// refer to them.
struct DeviceContext {
    IDDCX_ADAPTER adapter = nullptr;
    IDDCX_ADAPTER_CAPS caps{};
    IDDCX_ENDPOINT_VERSION version{};
};

WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(DeviceContext, DeviceGetContext)

class SwapChainProcessor;

// Per-monitor state. `swap_chain` is owned by the monitor and only non-null
// between EvtIddCxMonitorAssignSwapChain and EvtIddCxMonitorUnassignSwapChain.
struct MonitorContext {
    IDDCX_MONITOR monitor = nullptr;
    SwapChainProcessor* swap_chain = nullptr;
};

WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(MonitorContext, MonitorGetContext)
