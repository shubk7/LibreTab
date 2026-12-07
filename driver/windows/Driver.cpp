// LibreTab indirect display (IddCx) driver.
//
// The driver publishes one virtual monitor: the tablet panel. It deliberately
// reports no EDID (ADR-0031). IddCx then asks
// EvtIddCxMonitorGetDefaultDescriptionModes for the mode list, so the mode
// data lives here instead of in a synthesized descriptor.
//
// Scope of this file: WDF/IddCx plumbing and the mode list. Frame delivery is
// handled by SwapChainProcessor, which consumes the swap chain and (for now)
// drops the pixels; forwarding them to the daemon over the control channel is
// a later step. The daemon-side control channel will also push the tablet's
// real mode list to replace the compiled-in one.
//
// The driver is user-mode (UMDF 2). Nothing here needs kernel privileges,
// which is why test-signed packages are enough during development.

#include "Driver.h"
#include "Modes.h"
#include "SwapChainProcessor.h"

// A stable container ID for the virtual monitor. Windows groups a display with
// its companion devices (audio, touch) by container; LibreTab has no such
// companions yet, so one fixed GUID is enough. Do not reuse this value for
// other device types.
static constexpr GUID kMonitorContainerId = {
    0x6f1f4b1e, 0x9a2c, 0x4a59, {0x8b, 0x3d, 0x2e, 0x61, 0x74, 0x0c, 0x55, 0x90}
};

// Copy the monitor-mode form of the list into the caller's buffer.
//
// IddCx first calls with a zero capacity to learn the count, then again with a
// buffer of that size. A capacity larger than the list is allowed; only the
// list is filled and its length is returned.
static UINT CopyMonitorModes(UINT capacity, IDDCX_MONITOR_MODE* modes)
{
    if (capacity == 0 || modes == nullptr) {
        return kModeCount;
    }

    const UINT count = capacity < kModeCount ? capacity : kModeCount;
    for (UINT i = 0; i < count; ++i) {
        IDDCX_MONITOR_MODE& mode = modes[i];
        mode = {};
        mode.Size = sizeof(mode);
        mode.Origin = IDDCX_MONITOR_MODE_ORIGIN_DRIVER;
        FillSignalInfo(mode.MonitorVideoSignalInfo, kModes[i], true);
    }
    return count;
}

// Same as CopyMonitorModes, for the target-mode form used on the wire.
static UINT CopyTargetModes(UINT capacity, IDDCX_TARGET_MODE* modes)
{
    if (capacity == 0 || modes == nullptr) {
        return kModeCount;
    }

    const UINT count = capacity < kModeCount ? capacity : kModeCount;
    for (UINT i = 0; i < count; ++i) {
        IDDCX_TARGET_MODE& mode = modes[i];
        mode = {};
        mode.Size = sizeof(mode);
        mode.RequiredBandwidth = 0;
        FillSignalInfo(mode.TargetVideoSignalInfo.targetVideoSignalInfo, kModes[i], false);
    }
    return count;
}

// ---------------------------------------------------------------------------
// IddCx callbacks

// The monitor description is empty, so IddCx should never call this. It is
// wired up anyway because the client config's callback table must be complete;
// if a future version does provide a descriptor (a synthesized EDID), the mode
// list stays the same.
static NTSTATUS EvtParseMonitorDescription(
    const IDARG_IN_PARSEMONITORDESCRIPTION* in,
    IDARG_OUT_PARSEMONITORDESCRIPTION* out)
{
    out->MonitorModeBufferOutputCount =
        CopyMonitorModes(in->MonitorModeBufferInputCount, in->pMonitorModes);
    out->PreferredMonitorModeIdx = 0;
    return STATUS_SUCCESS;
}

static NTSTATUS EvtMonitorGetDefaultDescriptionModes(
    IDDCX_MONITOR monitor,
    const IDARG_IN_GETDEFAULTDESCRIPTIONMODES* in,
    IDARG_OUT_GETDEFAULTDESCRIPTIONMODES* out)
{
    UNREFERENCED_PARAMETER(monitor);
    out->DefaultMonitorModeBufferOutputCount =
        CopyMonitorModes(in->DefaultMonitorModeBufferInputCount, in->pDefaultMonitorModes);
    out->PreferredMonitorModeIdx = 0;
    return STATUS_SUCCESS;
}

static NTSTATUS EvtMonitorQueryTargetModes(
    IDDCX_MONITOR monitor,
    const IDARG_IN_QUERYTARGETMODES* in,
    IDARG_OUT_QUERYTARGETMODES* out)
{
    UNREFERENCED_PARAMETER(monitor);
    out->TargetModeBufferOutputCount =
        CopyTargetModes(in->TargetModeBufferInputCount, in->pTargetModes);
    return STATUS_SUCCESS;
}

// Hand the swap chain to a worker that consumes its frames. The callback must
// return promptly (IddCx allows it 5 seconds); the worker loads D3D and talks
// to the GPU.
static NTSTATUS EvtMonitorAssignSwapChain(
    IDDCX_MONITOR monitor,
    const IDARG_IN_SETSWAPCHAIN* in)
{
    MonitorContext* context = MonitorGetContext(monitor);

    // A monitor has one swap chain at a time. Replacing it here is defensive:
    // the OS unassigns the old chain before assigning a new one.
    delete context->swap_chain;
    context->swap_chain = nullptr;

    SwapChainProcessor* processor =
        SwapChainProcessor::Start(in->hSwapChain, in->RenderAdapterLuid, in->hNextSurfaceAvailable);
    if (processor == nullptr) {
        // IddCx bugchecks the driver if this callback returns an error code
        // other than ABANDON. Telling it to abandon the chain is the only
        // graceful answer when the worker cannot start.
        return STATUS_GRAPHICS_INDIRECT_DISPLAY_ABANDON_SWAPCHAIN;
    }

    context->swap_chain = processor;
    return STATUS_SUCCESS;
}

// Destroying the processor stops and joins the worker. That has to happen
// before returning, because IddCx invalidates the swap chain and its
// hNextSurfaceAvailable event once this callback returns.
static NTSTATUS EvtMonitorUnassignSwapChain(IDDCX_MONITOR monitor)
{
    MonitorContext* context = MonitorGetContext(monitor);
    delete context->swap_chain;
    context->swap_chain = nullptr;
    return STATUS_SUCCESS;
}

// Last-resort cleanup: the monitor can be torn down without an unassign call
// (device removal, driver host shutdown), and a worker left running would then
// use an invalid swap chain after the DLL is unloaded.
static VOID EvtMonitorCleanup(WDFOBJECT object)
{
    MonitorContext* context = MonitorGetContext(object);
    delete context->swap_chain;
    context->swap_chain = nullptr;
}

// The OS calls this once when adapter initialization has finished (it is
// asynchronous). Create the monitor here, after checking that the adapter is
// actually usable.
static NTSTATUS EvtAdapterInitFinished(
    IDDCX_ADAPTER adapter,
    const IDARG_IN_ADAPTER_INIT_FINISHED* in)
{
    if (!NT_SUCCESS(in->AdapterInitStatus)) {
        return in->AdapterInitStatus;
    }

    IDDCX_MONITOR_INFO info = {};
    info.Size = sizeof(info);
    // The transport is not HDMI, but the OS has no "virtual" output technology
    // and uses this only for display metadata.
    info.MonitorType = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI;
    info.ConnectorIndex = 0;
    info.MonitorContainerId = kMonitorContainerId;
    info.MonitorDescription.Size = sizeof(info.MonitorDescription);
    info.MonitorDescription.Type = IDDCX_MONITOR_DESCRIPTION_TYPE_EDID;
    // DataSize 0 with a null pointer is how IddCx requests an edid-less
    // monitor; the OS falls back to the default mode list above.
    info.MonitorDescription.DataSize = 0;
    info.MonitorDescription.pData = nullptr;

    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, MonitorContext);
    attributes.EvtCleanupCallback = EvtMonitorCleanup;

    IDARG_IN_MONITORCREATE create = {};
    create.ObjectAttributes = &attributes;
    create.pMonitorInfo = &info;

    IDARG_OUT_MONITORCREATE created = {};
    NTSTATUS status = IddCxMonitorCreate(adapter, &create, &created);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    MonitorGetContext(created.MonitorObject)->monitor = created.MonitorObject;

    IDARG_OUT_MONITORARRIVAL arrival = {};
    return IddCxMonitorArrival(created.MonitorObject, &arrival);
}

// Mode changes are informational for now: there is no physical link to
// program. The handler exists so the OS gets a definite success and so the
// active mode can be tracked here when frame delivery needs it.
static NTSTATUS EvtAdapterCommitModes(
    IDDCX_ADAPTER adapter,
    const IDARG_IN_COMMITMODES* in)
{
    UNREFERENCED_PARAMETER(adapter);
    UNREFERENCED_PARAMETER(in);
    return STATUS_SUCCESS;
}

// ---------------------------------------------------------------------------
// WDF plumbing

static NTSTATUS EvtDeviceD0Entry(
    WDFDEVICE device,
    WDF_POWER_DEVICE_STATE previous_state)
{
    UNREFERENCED_PARAMETER(previous_state);

    DeviceContext* context = DeviceGetContext(device);
    if (context->adapter != nullptr) {
        // D0 can be entered more than once (idle power-down); the adapter is
        // created once and lives as long as the device.
        return STATUS_SUCCESS;
    }

    IDDCX_ADAPTER_CAPS& caps = context->caps;
    caps = {};
    caps.Size = sizeof(caps);
    caps.MaxMonitorsSupported = kMaxMonitors;
    caps.EndPointDiagnostics.Size = sizeof(caps.EndPointDiagnostics);
    caps.EndPointDiagnostics.GammaSupport = IDDCX_FEATURE_IMPLEMENTATION_NONE;
    caps.EndPointDiagnostics.TransmissionType = IDDCX_TRANSMISSION_TYPE_WIRED_OTHER;
    caps.EndPointDiagnostics.pEndPointFriendlyName = L"LibreTab virtual display";
    caps.EndPointDiagnostics.pEndPointManufacturerName = L"LibreTab";
    caps.EndPointDiagnostics.pEndPointModelName = L"LibreTab IddCx";

    IDDCX_ENDPOINT_VERSION& version = context->version;
    version = {};
    version.Size = sizeof(version);
    version.MajorVer = 0;
    version.MinorVer = 1;
    caps.EndPointDiagnostics.pHardwareVersion = &version;
    caps.EndPointDiagnostics.pFirmwareVersion = &version;

    IDARG_IN_ADAPTER_INIT init = {};
    init.WdfDevice = device;
    init.pCaps = &caps;

    IDARG_OUT_ADAPTER_INIT out = {};
    NTSTATUS status = IddCxAdapterInitAsync(&init, &out);
    if (NT_SUCCESS(status)) {
        // AdapterInitAsync completes asynchronously (EvtAdapterInitFinished),
        // but the adapter object is valid as soon as the call returns. Store it
        // so a later D0 entry (idle power-down) does not create a second
        // adapter for the same device.
        context->adapter = out.AdapterObject;
    }
    return status;
}

static NTSTATUS EvtDeviceAdd(
    WDFDRIVER driver,
    PWDFDEVICE_INIT device_init)
{
    UNREFERENCED_PARAMETER(driver);

    IDD_CX_CLIENT_CONFIG config;
    IDD_CX_CLIENT_CONFIG_INIT(&config);
    config.EvtIddCxParseMonitorDescription = EvtParseMonitorDescription;
    config.EvtIddCxAdapterInitFinished = EvtAdapterInitFinished;
    config.EvtIddCxAdapterCommitModes = EvtAdapterCommitModes;
    config.EvtIddCxMonitorGetDefaultDescriptionModes = EvtMonitorGetDefaultDescriptionModes;
    config.EvtIddCxMonitorQueryTargetModes = EvtMonitorQueryTargetModes;
    config.EvtIddCxMonitorAssignSwapChain = EvtMonitorAssignSwapChain;
    config.EvtIddCxMonitorUnassignSwapChain = EvtMonitorUnassignSwapChain;

    NTSTATUS status = IddCxDeviceInitConfig(device_init, &config);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    WDF_PNPPOWER_EVENT_CALLBACKS power;
    WDF_PNPPOWER_EVENT_CALLBACKS_INIT(&power);
    power.EvtDeviceD0Entry = EvtDeviceD0Entry;
    WdfDeviceInitSetPnpPowerEventCallbacks(device_init, &power);

    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, DeviceContext);

    WDFDEVICE device;
    status = WdfDeviceCreate(&device_init, &attributes, &device);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    return IddCxDeviceInitialize(device);
}

extern "C" DRIVER_INITIALIZE DriverEntry;

extern "C" NTSTATUS DriverEntry(
    PDRIVER_OBJECT driver_object,
    PUNICODE_STRING registry_path)
{
    WDF_DRIVER_CONFIG config;
    WDF_DRIVER_CONFIG_INIT(&config, EvtDeviceAdd);

    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);

    return WdfDriverCreate(driver_object, registry_path, &attributes, &config, WDF_NO_HANDLE);
}
