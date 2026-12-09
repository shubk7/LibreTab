#include "SwapChainProcessor.h"

#include <dxgi1_4.h>
#include <new>

using Microsoft::WRL::ComPtr;

namespace {

// A cold D3D11CreateDevice can fail while the GPU driver is still coming up
// after boot. Three attempts a second apart cover that without turning a
// permanent failure into a busy loop.
constexpr int kDeviceCreateAttempts = 3;
constexpr DWORD kDeviceCreateRetryMs = 1000;

// IddCx hands the driver an A8R8G8B8 surface and keeps it alive until the next
// acquire, so the device needs BGRA support (also a WHQL requirement).
bool CreateRenderDevice(
    LUID render_adapter,
    HANDLE terminate_event,
    ComPtr<ID3D11Device>* device,
    ComPtr<ID3D11DeviceContext>* context,
    ComPtr<IDXGIDevice>* dxgi_device)
{
    for (int attempt = 0; attempt < kDeviceCreateAttempts; ++attempt) {
        if (WaitForSingleObject(terminate_event, attempt == 0 ? 0 : kDeviceCreateRetryMs) ==
            WAIT_OBJECT_0) {
            return false;
        }

        ComPtr<IDXGIFactory4> factory;
        if (FAILED(CreateDXGIFactory2(0, IID_PPV_ARGS(&factory)))) {
            return false;
        }

        // The swap chain was composed on this adapter; a device on any other
        // one cannot be bound to it.
        ComPtr<IDXGIAdapter1> adapter;
        if (FAILED(factory->EnumAdapterByLuid(render_adapter, IID_PPV_ARGS(&adapter)))) {
            continue;
        }

        ComPtr<ID3D11Device> created;
        ComPtr<ID3D11DeviceContext> created_context;
        if (SUCCEEDED(D3D11CreateDevice(
                adapter.Get(),
                D3D_DRIVER_TYPE_UNKNOWN,
                nullptr,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                nullptr,
                0,
                D3D11_SDK_VERSION,
                &created,
                nullptr,
                &created_context))) {
            if (FAILED(created.As(dxgi_device))) {
                return false;
            }
            *device = created;
            *context = created_context;
            return true;
        }
    }
    return false;
}

} // namespace

SwapChainProcessor* SwapChainProcessor::Start(
    IDDCX_SWAPCHAIN swap_chain,
    LUID render_adapter,
    HANDLE next_surface_event,
    DeviceContext* device)
{
    SwapChainProcessor* processor = new (std::nothrow)
        SwapChainProcessor(swap_chain, render_adapter, next_surface_event, device);
    if (processor == nullptr) {
        return nullptr;
    }
    if (processor->thread_ == nullptr) {
        delete processor;
        return nullptr;
    }
    return processor;
}

SwapChainProcessor::SwapChainProcessor(
    IDDCX_SWAPCHAIN swap_chain,
    LUID render_adapter,
    HANDLE next_surface_event,
    DeviceContext* device)
    : swap_chain_(swap_chain),
      render_adapter_(render_adapter),
      next_surface_event_(next_surface_event),
      device_(device)
{
    terminate_event_ = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    if (terminate_event_ != nullptr) {
        thread_ = CreateThread(nullptr, 0, &ThreadEntry, this, 0, nullptr);
    }
}

SwapChainProcessor::~SwapChainProcessor()
{
    if (terminate_event_ != nullptr) {
        SetEvent(terminate_event_);
    }
    if (thread_ != nullptr) {
        // The worker waits on the stop event (or is between waits), so this
        // join returns as soon as it notices.
        WaitForSingleObject(thread_, INFINITE);
        CloseHandle(thread_);
    }
    if (terminate_event_ != nullptr) {
        CloseHandle(terminate_event_);
    }

    // The ring is gone with this processor; tell a late control client so it
    // stops using a mapping that no longer receives frames.
    sink_.Reset();
    SyncFrameInfo();
}

DWORD WINAPI SwapChainProcessor::ThreadEntry(LPVOID self)
{
    static_cast<SwapChainProcessor*>(self)->Run();
    return 0;
}

void SwapChainProcessor::Run()
{
    ComPtr<IDXGIDevice> dxgi_device;
    if (!CreateRenderDevice(
            render_adapter_, terminate_event_, &render_device, &immediate_context, &dxgi_device)) {
        // Nothing to do without a device; the monitor stays black and IddCx
        // will abandon the swap chain if it ever presents a frame.
        return;
    }

    IDARG_IN_SWAPCHAINSETDEVICE set_device = {};
    set_device.pDevice = dxgi_device.Get();
    if (FAILED(IddCxSwapChainSetDevice(swap_chain_, &set_device))) {
        return;
    }

    for (;;) {
        IDARG_OUT_RELEASEANDACQUIREBUFFER frame = {};
        HRESULT hr = IddCxSwapChainReleaseAndAcquireBuffer(swap_chain_, &frame);

        if (hr == E_PENDING) {
            if (!WaitForNextSurface()) {
                break;
            }
            continue;
        }
        if (FAILED(hr)) {
            // The swap chain was abandoned (ACCESS_LOST and friends). IddCx
            // owns it now and will assign a new one when the monitor is
            // re-activated.
            break;
        }

        // The frame is ours until the next ReleaseAndAcquireBuffer, so the
        // surface must not be released here. The OS also presents the same
        // frame again (with an unchanged PresentationFrameNumber) a few times
        // when the desktop is idle; publishing those would deliver identical
        // pictures, so skip them and let the host's idle duplication
        // (ADR-0028) keep the stream cadence.
        PublishFrame(frame.MetaData);

        // Must be called before the next acquire, and within 10 seconds of
        // hNextSurfaceAvailable being signalled.
        if (FAILED(IddCxSwapChainFinishedProcessingFrame(swap_chain_))) {
            break;
        }
    }
}

void SwapChainProcessor::PublishFrame(const IDDCX_METADATA& metadata)
{
    CopyFrame(metadata);
    // The sink may have been re-created or closed while copying (size change,
    // allocation failure). Always republish the generation so a control client
    // never waits on a ring that no longer receives frames.
    SyncFrameInfo();
}

void SwapChainProcessor::CopyFrame(const IDDCX_METADATA& metadata)
{
    // Idle desktops are re-presented with the same frame number and no dirty
    // regions. Those pixels are identical to the last frame, so the copy and
    // the wake-up would be wasted; the host repeats the last frame itself.
    if (has_presentation_frame_ &&
        metadata.PresentationFrameNumber == last_presentation_frame_ &&
        metadata.DirtyRectCount == 0 && metadata.MoveRegionCount == 0) {
        return;
    }
    // Protected content must not be copied with a normal device; the monitor
    // shows it through the OS, but the tablet gets nothing (documented
    // limitation, like evdi on Linux).
    if (metadata.HwProtectedSurface || metadata.pSurface == nullptr) {
        return;
    }

    ComPtr<ID3D11Texture2D> surface;
    if (FAILED(metadata.pSurface->QueryInterface(IID_PPV_ARGS(&surface)))) {
        return;
    }
    D3D11_TEXTURE2D_DESC description = {};
    surface->GetDesc(&description);
    // IddCx documents the surface as A8R8G8B8; refuse anything else rather
    // than hand the host pixels in an unknown byte order.
    if (description.Format != DXGI_FORMAT_B8G8R8A8_UNORM ||
        description.Width == 0 || description.Height == 0) {
        return;
    }
    if (!EnsureStaging(description)) {
        return;
    }

    immediate_context->CopyResource(staging.Get(), surface.Get());
    D3D11_MAPPED_SUBRESOURCE mapped = {};
    if (FAILED(immediate_context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &mapped))) {
        return;
    }
    UINT32 refresh_mhz = 60'000;
    {
        SharedLock lock(&device_->lock);
        refresh_mhz = device_->refresh_mhz;
    }
    last_presentation_frame_ = metadata.PresentationFrameNumber;
    has_presentation_frame_ = true;
    sink_.Publish(
        static_cast<const BYTE*>(mapped.pData),
        mapped.RowPitch,
        description.Width,
        description.Height,
        refresh_mhz,
        metadata.PresentDisplayQPCTime);
    immediate_context->Unmap(staging.Get(), 0);
}

bool SwapChainProcessor::EnsureStaging(const D3D11_TEXTURE2D_DESC& surface)
{
    if (staging && description_width_ == surface.Width && description_height_ == surface.Height) {
        return true;
    }

    D3D11_TEXTURE2D_DESC description = surface;
    description.Usage = D3D11_USAGE_STAGING;
    description.BindFlags = 0;
    description.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    description.MiscFlags = 0;
    description.ArraySize = 1;
    description.MipLevels = 1;

    staging.Reset();
    if (FAILED(render_device->CreateTexture2D(&description, nullptr, staging.GetAddressOf()))) {
        description_width_ = 0;
        description_height_ = 0;
        return false;
    }
    description_width_ = surface.Width;
    description_height_ = surface.Height;
    return true;
}

void SwapChainProcessor::SyncFrameInfo()
{
    const LibreTabFrameInfo info = sink_.Info();
    if (info.generation == published_generation_) {
        return;
    }
    published_generation_ = info.generation;
    ExclusiveLock lock(&device_->lock);
    device_->frame_info = info;
}

bool SwapChainProcessor::WaitForNextSurface()
{
    // IddCx signals the event for every new frame and IddCx keeps it valid
    // until unassign, so an explicit stop request is the only other thing this
    // thread needs to wake for.
    HANDLE handles[] = {next_surface_event_, terminate_event_};
    DWORD result = WaitForMultipleObjects(ARRAYSIZE(handles), handles, FALSE, INFINITE);
    return result == WAIT_OBJECT_0;
}
