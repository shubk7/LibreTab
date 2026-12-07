#include "SwapChainProcessor.h"

#include <d3d11.h>
#include <dxgi1_4.h>
#include <new>
#include <wrl/client.h>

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
        ComPtr<ID3D11DeviceContext> context;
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
                &context))) {
            if (FAILED(created.As(dxgi_device))) {
                return false;
            }
            *device = created;
            return true;
        }
    }
    return false;
}

} // namespace

SwapChainProcessor* SwapChainProcessor::Start(
    IDDCX_SWAPCHAIN swap_chain,
    LUID render_adapter,
    HANDLE next_surface_event)
{
    SwapChainProcessor* processor =
        new (std::nothrow) SwapChainProcessor(swap_chain, render_adapter, next_surface_event);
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
    HANDLE next_surface_event)
    : swap_chain_(swap_chain),
      render_adapter_(render_adapter),
      next_surface_event_(next_surface_event)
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
}

DWORD WINAPI SwapChainProcessor::ThreadEntry(LPVOID self)
{
    static_cast<SwapChainProcessor*>(self)->Run();
    return 0;
}

void SwapChainProcessor::Run()
{
    ComPtr<ID3D11Device> device;
    ComPtr<IDXGIDevice> dxgi_device;
    if (!CreateRenderDevice(render_adapter_, terminate_event_, &device, &dxgi_device)) {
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
        // surface must not be released here. Forwarding the pixels to the
        // daemon (copy into a shared texture) belongs at this point; until
        // that exists they are dropped.
        (void)frame;

        // Must be called before the next acquire, and within 10 seconds of
        // hNextSurfaceAvailable being signalled.
        if (FAILED(IddCxSwapChainFinishedProcessingFrame(swap_chain_))) {
            break;
        }
    }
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
