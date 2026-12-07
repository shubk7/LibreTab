// Consumes the frames of one IddCx swap chain.
//
// IddCx arms a watchdog when a swap chain hands it a frame and terminates the
// driver host process if the frame is not finished within 10 seconds
// (`TerminateIndirectOnStall` in docs/PLATFORMS.md). A driver that accepts the
// swap chain in EvtIddCxMonitorAssignSwapChain but never acquires a frame is
// therefore killed as soon as the desktop first draws to the monitor (B-045).
//
// This class does the minimum needed to keep the monitor alive: it creates a
// D3D device on the swap chain's render adapter, binds it with
// IddCxSwapChainSetDevice, then acquires, "processes" and finishes every frame
// in a loop. The pixels are dropped for now; copying them into a shared
// texture for the daemon is the next step.
//
// All of the slow work (loading the GPU driver, creating the D3D device)
// happens on the worker thread, never inside the assign callback: IddCx puts a
// 5 second limit on that callback, which a cold D3D11CreateDevice can exceed
// under load.

#pragma once

#include "Driver.h"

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
    static SwapChainProcessor* Start(
        IDDCX_SWAPCHAIN swap_chain,
        LUID render_adapter,
        HANDLE next_surface_event);

    ~SwapChainProcessor();

    SwapChainProcessor(const SwapChainProcessor&) = delete;
    SwapChainProcessor& operator=(const SwapChainProcessor&) = delete;

private:
    SwapChainProcessor(
        IDDCX_SWAPCHAIN swap_chain,
        LUID render_adapter,
        HANDLE next_surface_event);

    static DWORD WINAPI ThreadEntry(LPVOID self);
    void Run();
    bool WaitForNextSurface();

    IDDCX_SWAPCHAIN swap_chain_;
    LUID render_adapter_;
    HANDLE next_surface_event_;
    HANDLE terminate_event_ = nullptr;
    HANDLE thread_ = nullptr;
};
