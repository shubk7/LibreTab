// Consumes the frames of one IddCx swap chain.
//
// IddCx arms a watchdog when a swap chain hands it a frame and terminates the
// driver host process if the frame is not finished within 10 seconds
// (`TerminateIndirectOnStall` in docs/PLATFORMS.md). A driver that accepts the
// swap chain in EvtIddCxMonitorAssignSwapChain but never acquires a frame is
// therefore killed as soon as the desktop first draws to the monitor (B-045).
//
// This class creates a D3D device on the swap chain's render adapter, binds it
// with IddCxSwapChainSetDevice, and acquires, copies, publishes and finishes
// every frame in a loop. The copy goes through a staging texture because a
// UMDF driver cannot share D3D11 resources with the daemon; FrameSink then
// places the pixels in a named section the host can open (Control.h).
//
// All of the slow work (loading the GPU driver, creating the D3D device)
// happens on the worker thread, never inside the assign callback: IddCx puts a
// 5 second limit on that callback, which a cold D3D11CreateDevice can exceed
// under load.

#pragma once

#include "Driver.h"
#include "FrameSink.h"

#include <d3d11.h>
#include <wrl/client.h>

class SwapChainProcessor {
public:
    // Starts the worker thread. Returns nullptr when the thread could not be
    // created, in which case the caller must not treat the swap chain as
    // accepted.
    //
    // `next_surface_event` is the auto-reset event from
    // IDARG_IN_SETSWAPCHAIN.hNextSurfaceAvailable. IddCx owns it and keeps it
    // valid until EvtIddCxMonitorUnassignSwapChain, so the processor must be
    // destroyed (which joins the worker) before that callback returns.
    //
    // `device` is borrowed and outlives the monitor that owns this processor.
    static SwapChainProcessor* Start(
        IDDCX_SWAPCHAIN swap_chain,
        LUID render_adapter,
        HANDLE next_surface_event,
        DeviceContext* device);

    ~SwapChainProcessor();

    SwapChainProcessor(const SwapChainProcessor&) = delete;
    SwapChainProcessor& operator=(const SwapChainProcessor&) = delete;

private:
    SwapChainProcessor(
        IDDCX_SWAPCHAIN swap_chain,
        LUID render_adapter,
        HANDLE next_surface_event,
        DeviceContext* device);

    static DWORD WINAPI ThreadEntry(LPVOID self);
    void Run();
    bool WaitForNextSurface();
    void PublishFrame(const IDDCX_METADATA& metadata);
    void CopyFrame(const IDDCX_METADATA& metadata);
    bool EnsureStaging(const D3D11_TEXTURE2D_DESC& surface);
    void SyncFrameInfo();

    IDDCX_SWAPCHAIN swap_chain_;
    LUID render_adapter_;
    HANDLE next_surface_event_;
    DeviceContext* device_;
    HANDLE terminate_event_ = nullptr;
    HANDLE thread_ = nullptr;

    // Only touched by the worker thread.
    Microsoft::WRL::ComPtr<ID3D11Device> render_device;
    Microsoft::WRL::ComPtr<ID3D11DeviceContext> immediate_context;
    Microsoft::WRL::ComPtr<ID3D11Texture2D> staging;
    FrameSink sink_;
    UINT32 published_generation_ = 0;
    UINT description_width_ = 0;
    UINT description_height_ = 0;
    UINT last_presentation_frame_ = 0;
    bool has_presentation_frame_ = false;
};
