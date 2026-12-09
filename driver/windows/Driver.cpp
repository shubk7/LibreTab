// LibreTab indirect display (IddCx) driver.
//
// The driver publishes one virtual monitor: the tablet panel. It deliberately
// reports no EDID (ADR-0031). IddCx then asks
// EvtIddCxMonitorGetDefaultDescriptionModes for the mode list, so the mode
// data lives here instead of in a synthesized descriptor.
//
// Scope of this file: WDF/IddCx plumbing, the dynamic mode list and the local
// control interface. Frame delivery is handled by SwapChainProcessor, which
// consumes the swap chain and (for now) drops the pixels; forwarding them to
// the daemon is a later step.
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
static UINT CopyMonitorModes(
    const ModeSpec* available,
    UINT available_count,
    UINT capacity,
    IDDCX_MONITOR_MODE* modes)
{
    if (capacity == 0 || modes == nullptr) {
        return available_count;
    }

    const UINT count = capacity < available_count ? capacity : available_count;
    for (UINT i = 0; i < count; ++i) {
        IDDCX_MONITOR_MODE& mode = modes[i];
        mode = {};
        mode.Size = sizeof(mode);
        mode.Origin = IDDCX_MONITOR_MODE_ORIGIN_DRIVER;
        FillSignalInfo(mode.MonitorVideoSignalInfo, available[i], true);
    }
    return count;
}

// Same as CopyMonitorModes, for the target-mode form used by IddCx.
static UINT CopyTargetModes(
    const ModeSpec* available,
    UINT available_count,
    UINT capacity,
    IDDCX_TARGET_MODE* modes)
{
    if (capacity == 0 || modes == nullptr) {
        return available_count;
    }

    const UINT count = capacity < available_count ? capacity : available_count;
    for (UINT i = 0; i < count; ++i) {
        IDDCX_TARGET_MODE& mode = modes[i];
        mode = {};
        mode.Size = sizeof(mode);
        mode.RequiredBandwidth = 0;
        FillSignalInfo(mode.TargetVideoSignalInfo.targetVideoSignalInfo, available[i], false);
    }
    return count;
}

static bool SameMode(const ModeSpec& left, const ModeSpec& right)
{
    return left.width == right.width && left.height == right.height &&
           left.refresh_mhz == right.refresh_mhz;
}

static bool ContainsMode(const ModeSpec* list, UINT count, const ModeSpec& mode)
{
    for (UINT i = 0; i < count; ++i) {
        if (SameMode(list[i], mode)) {
            return true;
        }
    }
    return false;
}

// Append the modes that `list` does not already contain. Returns false if the
// union no longer fits, in which case the caller starts the description over
// from the new target list.
static bool ExtendDescription(
    LibreTabMode* list,
    UINT* count,
    const LibreTabMode* additions,
    UINT addition_count,
    bool* changed)
{
    *changed = false;
    for (UINT i = 0; i < addition_count; ++i) {
        if (ContainsMode(list, *count, additions[i])) {
            continue;
        }
        if (*count >= LIBRETAB_IDD_MAX_MODES) {
            return false;
        }
        list[(*count)++] = additions[i];
        *changed = true;
    }
    return true;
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
    // This callback has no device/monitor handle, so it cannot reach the
    // per-device list. The production monitor is edid-less and never calls it.
    out->MonitorModeBufferOutputCount = CopyMonitorModes(
        kDefaultModes,
        kDefaultModeCount,
        in->MonitorModeBufferInputCount,
        in->pMonitorModes);
    out->PreferredMonitorModeIdx = 0;
    return STATUS_SUCCESS;
}

static NTSTATUS EvtMonitorGetDefaultDescriptionModes(
    IDDCX_MONITOR monitor,
    const IDARG_IN_GETDEFAULTDESCRIPTIONMODES* in,
    IDARG_OUT_GETDEFAULTDESCRIPTIONMODES* out)
{
    DeviceContext* context = MonitorGetContext(monitor)->device_context;
    SharedLock lock(&context->lock);
    out->DefaultMonitorModeBufferOutputCount = CopyMonitorModes(
        context->description_modes,
        context->description_count,
        in->DefaultMonitorModeBufferInputCount,
        in->pDefaultMonitorModes);
    out->PreferredMonitorModeIdx = 0;
    return STATUS_SUCCESS;
}

static NTSTATUS EvtMonitorQueryTargetModes(
    IDDCX_MONITOR monitor,
    const IDARG_IN_QUERYTARGETMODES* in,
    IDARG_OUT_QUERYTARGETMODES* out)
{
    DeviceContext* context = MonitorGetContext(monitor)->device_context;
    SharedLock lock(&context->lock);
    out->TargetModeBufferOutputCount = CopyTargetModes(
        context->modes,
        context->mode_count,
        in->TargetModeBufferInputCount,
        in->pTargetModes);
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

    SwapChainProcessor* processor = SwapChainProcessor::Start(
        in->hSwapChain,
        in->RenderAdapterLuid,
        in->hNextSurfaceAvailable,
        context->device_context);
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
//
// IddCx destroys the monitor object as part of IddCxMonitorDeparture, so this
// runs while that call is in flight. It must not be called with `lock` held.
static VOID EvtMonitorCleanup(WDFOBJECT object)
{
    MonitorContext* context = MonitorGetContext(object);
    if (context->device_context != nullptr) {
        DeviceContext* device = context->device_context;
        ExclusiveLock lock(&device->lock);
        if (device->monitor == reinterpret_cast<IDDCX_MONITOR>(object)) {
            device->monitor = nullptr;
        }
    }

    delete context->swap_chain;
    context->swap_chain = nullptr;
}

// Create a monitor object for the current adapter. The description itself is
// read by the callbacks from DeviceContext, so there is nothing to pass here
// beyond the fixed monitor info.
static NTSTATUS CreateMonitorObject(DeviceContext* context, IDDCX_MONITOR* monitor_out)
{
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
    // monitor; the OS falls back to the driver's default mode list.
    info.MonitorDescription.DataSize = 0;
    info.MonitorDescription.pData = nullptr;

    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, MonitorContext);
    attributes.EvtCleanupCallback = EvtMonitorCleanup;

    IDARG_IN_MONITORCREATE create = {};
    create.ObjectAttributes = &attributes;
    create.pMonitorInfo = &info;

    IDARG_OUT_MONITORCREATE created = {};
    NTSTATUS status = IddCxMonitorCreate(context->adapter, &create, &created);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    MonitorContext* monitor_context = MonitorGetContext(created.MonitorObject);
    monitor_context->monitor = created.MonitorObject;
    monitor_context->device_context = context;

    *monitor_out = created.MonitorObject;
    return STATUS_SUCCESS;
}

// Release the worker claim and queue another pass if a request arrived while
// this callback was finishing. Callers must not hold `lock`.
static VOID FinishRefresh(DeviceContext* context)
{
    bool pending = false;
    {
        ExclusiveLock lock(&context->lock);
        context->worker_running = false;
        pending = context->update_pending && context->adapter_ready && !context->shutting_down;
    }
    if (pending) {
        WdfWorkItemEnqueue(context->refresh_work);
    }
}

// Monitor (re)creation worker.
//
// IddCx builds the OS display mode list from the intersection of the monitor
// description and the target modes, and the description is fixed for the
// lifetime of a monitor object. Exposing a mode that was not in the original
// description therefore requires an actual unplug/replug: depart the monitor,
// create a new one, and let it arrive with the expanded description. Target
// changes that stay inside the existing description only need
// IddCxMonitorUpdateModes.
//
// This runs on a WDF worker thread so the IOCTL returns promptly and so no
// driver lock has to be held across the IddCx calls. Those calls can invoke
// the mode callbacks and EvtMonitorCleanup synchronously; all of them take
// `lock`, which is never held here across a call.
//
// WDF may start a second callback for a work item that is re-enqueued while
// the first is still running, so `worker_running` serializes the body.
static VOID EvtRefreshWork(WDFWORKITEM work_item)
{
    DeviceContext* context = DeviceGetContext(
        reinterpret_cast<WDFDEVICE>(WdfWorkItemGetParentObject(work_item)));

    {
        ExclusiveLock lock(&context->lock);
        if (context->worker_running) {
            // The active callback re-checks update_pending before it exits.
            return;
        }
        context->worker_running = true;
    }

    for (;;) {
        IDDCX_MONITOR monitor = nullptr;
        bool recreate = false;
        UINT generation = 0;
        LibreTabMode targets[LIBRETAB_IDD_MAX_MODES];
        UINT target_count = 0;
        {
            ExclusiveLock lock(&context->lock);
            if (!context->update_pending || !context->adapter_ready || context->shutting_down) {
                context->update_pending = false;
                context->worker_running = false;
                return;
            }
            context->update_pending = false;
            monitor = context->monitor;
            generation = context->description_generation;
            recreate = monitor == nullptr ||
                       context->monitor_description_generation != generation;
            target_count = context->mode_count;
            for (UINT i = 0; i < target_count; ++i) {
                targets[i] = context->modes[i];
            }
        }

        if (monitor == nullptr) {
            IDDCX_MONITOR created = nullptr;
            if (!NT_SUCCESS(CreateMonitorObject(context, &created))) {
                // Leave the device without a monitor; the next host update
                // queues the work item and tries again.
                FinishRefresh(context);
                return;
            }
            {
                ExclusiveLock lock(&context->lock);
                context->monitor = created;
                context->monitor_description_generation = generation;
            }
            IDARG_OUT_MONITORARRIVAL arrival = {};
            // The arrival may synchronously query the mode callbacks, so the
            // monitor is published before this call.
            if (!NT_SUCCESS(IddCxMonitorArrival(created, &arrival))) {
                // Do not keep a never-arrived object as the live monitor.
                ExclusiveLock lock(&context->lock);
                if (context->monitor == created) {
                    context->monitor = nullptr;
                }
            }
            // Apply any update that arrived while this monitor was starting.
            continue;
        }

        if (recreate) {
            NTSTATUS status = IddCxMonitorDeparture(monitor);
            {
                ExclusiveLock lock(&context->lock);
                if (NT_SUCCESS(status)) {
                    // EvtMonitorCleanup normally clears this; keep the state
                    // correct even if the framework ran it later.
                    if (context->monitor == monitor) {
                        context->monitor = nullptr;
                    }
                    // The departed monitor is gone, but this iteration already
                    // consumed the update: ask the loop for one more pass so it
                    // creates the replacement.
                    context->update_pending = true;
                } else if (context->monitor == nullptr) {
                    // Departure failed, so the object is still usable.
                    context->monitor = monitor;
                    FinishRefresh(context);
                    return;
                }
            }
            continue;
        }

        IDDCX_TARGET_MODE target_modes[LIBRETAB_IDD_MAX_MODES];
        CopyTargetModes(targets, target_count, target_count, target_modes);

        IDARG_IN_UPDATEMODES update = {};
        update.Reason = IDDCX_UPDATE_REASON_CONFIGURATION_CONSTRAINTS;
        update.TargetModeCount = target_count;
        update.pTargetModes = target_modes;
        IddCxMonitorUpdateModes(monitor, &update);
    }
}

// The OS calls this once when adapter initialization has finished (it is
// asynchronous). Queue monitor creation through the same worker that handles
// later description changes, so there is exactly one monitor lifecycle path.
static NTSTATUS EvtAdapterInitFinished(
    IDDCX_ADAPTER adapter,
    const IDARG_IN_ADAPTER_INIT_FINISHED* in)
{
    if (!NT_SUCCESS(in->AdapterInitStatus)) {
        return in->AdapterInitStatus;
    }

    DeviceContext* context = DeviceGetContext(AdapterGetContext(adapter)->device);
    {
        ExclusiveLock lock(&context->lock);
        context->adapter_ready = true;
        context->update_pending = true;
    }
    WdfWorkItemEnqueue(context->refresh_work);
    return STATUS_SUCCESS;
}

// There is no physical link to program, but the active refresh rate is part
// of the frame header the host receives, so record it here. A path can be
// inactive (monitor off); only an active path with a real rate updates it.
static NTSTATUS EvtAdapterCommitModes(
    IDDCX_ADAPTER adapter,
    const IDARG_IN_COMMITMODES* in)
{
    if (in->PathCount == 0 || in->pPaths == nullptr) {
        return STATUS_SUCCESS;
    }

    DeviceContext* context = DeviceGetContext(AdapterGetContext(adapter)->device);
    const DISPLAYCONFIG_RATIONAL rate = in->pPaths[0].TargetVideoSignalInfo.vSyncFreq;
    if (rate.Denominator == 0) {
        return STATUS_SUCCESS;
    }
    const UINT64 refresh_mhz =
        static_cast<UINT64>(rate.Numerator) * 1000 / rate.Denominator;
    if (refresh_mhz < 1000 || refresh_mhz > 1'000'000) {
        return STATUS_SUCCESS;
    }

    ExclusiveLock lock(&context->lock);
    context->refresh_mhz = static_cast<UINT32>(refresh_mhz);
    return STATUS_SUCCESS;
}

// Validate and record a host mode list, then queue the monitor worker.
//
// The target list is stored for the target-mode callback. The description is
// the union of everything the OS has been shown, so it always contains the
// target list; if adding a new mode overflows the fixed array, the description
// starts over from the new list (the OS re-enumerates modes on the resulting
// monitor re-creation anyway).
static NTSTATUS ApplyModes(DeviceContext* context, const LibreTabSetModesRequest* request)
{
    if (request->version != LIBRETAB_IDD_CONTROL_VERSION || request->count == 0 ||
        request->count > LIBRETAB_IDD_MAX_MODES) {
        return STATUS_INVALID_PARAMETER;
    }
    for (UINT32 i = 0; i < request->count; ++i) {
        if (!CanRepresentMode(request->modes[i])) {
            return STATUS_INVALID_PARAMETER;
        }
    }

    {
        ExclusiveLock lock(&context->lock);
        if (context->shutting_down) {
            return STATUS_DEVICE_NOT_READY;
        }

        LibreTabMode description[LIBRETAB_IDD_MAX_MODES];
        UINT description_count = context->description_count;
        for (UINT i = 0; i < description_count; ++i) {
            description[i] = context->description_modes[i];
        }

        bool changed = false;
        if (!ExtendDescription(
                description,
                &description_count,
                request->modes,
                request->count,
                &changed)) {
            description_count = request->count;
            for (UINT32 i = 0; i < request->count; ++i) {
                description[i] = request->modes[i];
            }
            changed = true;
        }

        for (UINT32 i = 0; i < request->count; ++i) {
            context->modes[i] = request->modes[i];
        }
        context->mode_count = request->count;

        if (changed) {
            for (UINT i = 0; i < description_count; ++i) {
                context->description_modes[i] = description[i];
            }
            context->description_count = description_count;
            ++context->description_generation;
        }

        context->update_pending = true;
    }

    WdfWorkItemEnqueue(context->refresh_work);
    return STATUS_SUCCESS;
}

static VOID EvtDeviceIoControl(
    WDFDEVICE device,
    WDFREQUEST request,
    size_t output_buffer_length,
    size_t input_buffer_length,
    ULONG io_control_code)
{
    UNREFERENCED_PARAMETER(output_buffer_length);
    UNREFERENCED_PARAMETER(input_buffer_length);

    if (io_control_code == LIBRETAB_IDD_IOCTL_GET_FRAME_INFO) {
        UINT32* version = nullptr;
        NTSTATUS status = WdfRequestRetrieveInputBuffer(
            request, sizeof(*version), reinterpret_cast<void**>(&version), nullptr);
        if (!NT_SUCCESS(status)) {
            WdfRequestComplete(request, status);
            return;
        }
        if (*version != LIBRETAB_IDD_FRAME_ABI_VERSION) {
            WdfRequestComplete(request, STATUS_REVISION_MISMATCH);
            return;
        }

        LibreTabFrameInfo* output = nullptr;
        status = WdfRequestRetrieveOutputBuffer(
            request, sizeof(*output), reinterpret_cast<void**>(&output), nullptr);
        if (!NT_SUCCESS(status)) {
            WdfRequestComplete(request, status);
            return;
        }
        {
            SharedLock lock(&DeviceGetContext(device)->lock);
            *output = DeviceGetContext(device)->frame_info;
        }
        WdfRequestCompleteWithInformation(request, STATUS_SUCCESS, sizeof(*output));
        return;
    }

    if (io_control_code != LIBRETAB_IDD_IOCTL_SET_MODES) {
        WdfRequestComplete(request, STATUS_INVALID_DEVICE_REQUEST);
        return;
    }

    LibreTabSetModesRequest* input = nullptr;
    NTSTATUS status = WdfRequestRetrieveInputBuffer(
        request,
        sizeof(*input),
        reinterpret_cast<void**>(&input),
        nullptr);
    if (NT_SUCCESS(status)) {
        status = ApplyModes(DeviceGetContext(device), input);
    }
    WdfRequestComplete(request, status);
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
        // created once and lives as long as the device. Re-queue a refresh so
        // a monitor lost across a stop/restart is re-created with the current
        // mode list, and so a previous EvtDeviceReleaseHardware teardown does
        // not leave the worker permanently disabled.
        {
            ExclusiveLock lock(&context->lock);
            context->shutting_down = false;
            context->update_pending = true;
        }
        WdfWorkItemEnqueue(context->refresh_work);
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

    WDF_OBJECT_ATTRIBUTES adapter_attributes;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&adapter_attributes, AdapterContext);

    IDARG_IN_ADAPTER_INIT init = {};
    init.WdfDevice = device;
    init.pCaps = &caps;
    init.ObjectAttributes = &adapter_attributes;

    IDARG_OUT_ADAPTER_INIT out = {};
    NTSTATUS status = IddCxAdapterInitAsync(&init, &out);
    if (NT_SUCCESS(status)) {
        // AdapterInitAsync completes asynchronously (EvtAdapterInitFinished),
        // but the adapter object is valid as soon as the call returns. Store it
        // so a later D0 entry (idle power-down) does not create a second
        // adapter for the same device.
        context->adapter = out.AdapterObject;
        AdapterGetContext(out.AdapterObject)->device = device;
    }
    return status;
}

// Called during device removal, before the adapter and its monitor children
// are torn down. Stop the monitor worker first so it cannot call IddCx while
// the framework is deleting the objects it operates on.
static NTSTATUS EvtDeviceReleaseHardware(
    WDFDEVICE device,
    WDFCMRESLIST resources)
{
    UNREFERENCED_PARAMETER(resources);

    DeviceContext* context = DeviceGetContext(device);
    {
        ExclusiveLock lock(&context->lock);
        context->shutting_down = true;
        context->update_pending = false;
    }
    if (context->refresh_work != nullptr) {
        WdfWorkItemFlush(context->refresh_work);
    }
    return STATUS_SUCCESS;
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
    config.EvtIddCxDeviceIoControl = EvtDeviceIoControl;

    NTSTATUS status = IddCxDeviceInitConfig(device_init, &config);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    WDF_PNPPOWER_EVENT_CALLBACKS power;
    WDF_PNPPOWER_EVENT_CALLBACKS_INIT(&power);
    power.EvtDeviceD0Entry = EvtDeviceD0Entry;
    power.EvtDeviceReleaseHardware = EvtDeviceReleaseHardware;
    WdfDeviceInitSetPnpPowerEventCallbacks(device_init, &power);

    // The control interface changes OS display state and must not be writable
    // by every user. UMDF drivers cannot call WdfDeviceInitAssignSDDLString;
    // the equivalent SDDL lives in LibreTabIdd.inf ("Security" under the
    // hardware key) and covers the device interface as well.

    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, DeviceContext);

    WDFDEVICE device;
    status = WdfDeviceCreate(&device_init, &attributes, &device);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    DeviceContext* context = DeviceGetContext(device);
    InitializeSRWLock(&context->lock);
    for (UINT i = 0; i < kDefaultModeCount; ++i) {
        context->modes[i] = kDefaultModes[i];
        context->description_modes[i] = kDefaultModes[i];
    }
    context->mode_count = kDefaultModeCount;
    context->description_count = kDefaultModeCount;
    context->description_generation = 1;

    WDF_WORKITEM_CONFIG work_config;
    WDF_WORKITEM_CONFIG_INIT(&work_config, EvtRefreshWork);
    WDF_OBJECT_ATTRIBUTES work_attributes;
    WDF_OBJECT_ATTRIBUTES_INIT(&work_attributes);
    work_attributes.ParentObject = device;
    status = WdfWorkItemCreate(&work_config, &work_attributes, &context->refresh_work);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    status = IddCxDeviceInitialize(device);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    return WdfDeviceCreateDeviceInterface(device, &LIBRETAB_IDD_CONTROL_INTERFACE, nullptr);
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
