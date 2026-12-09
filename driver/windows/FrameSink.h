// Publishes swap-chain frames to an administrator-only shared section.
//
// IddCx hands the driver an IDXGIResource that lives only until the next
// acquire, and a UMDF driver cannot pass a D3D11 texture to another process,
// so the swap-chain worker copies each frame into a named section and signals
// a named event (see the frame transport block in Control.h for the layout).
//
// Every method runs on the swap-chain worker thread. Info() returns a copy of
// the last validated geometry; the worker publishes it to DeviceContext under
// the device lock so the control IOCTL handler never touches this object.

#pragma once

#include <windows.h>

#include "Control.h"

class FrameSink {
public:
    FrameSink();
    ~FrameSink();

    FrameSink(const FrameSink&) = delete;
    FrameSink& operator=(const FrameSink&) = delete;

    // Publish one frame of `width` x `height` BGRA pixels. Recreates the ring
    // when the size changes and drops the frame when no consumer is alive.
    // Never throws; a failure only costs this frame.
    void Publish(
        const BYTE* pixels,
        UINT source_stride,
        UINT width,
        UINT height,
        UINT32 refresh_mhz,
        UINT64 qpc_present);

    // Geometry of the live ring, zeroed when there is none.
    LibreTabFrameInfo Info() const { return info_; }

    // Close the ring and zero Info(). Called when the swap chain is gone.
    void Reset();

private:
    bool EnsureRing(UINT width, UINT height, UINT32 refresh_mhz);
    bool ConsumerActive(UINT64 now);
    size_t SlotOffset(UINT index) const;
    void Close();

    HANDLE section_ = nullptr;
    HANDLE ready_event_ = nullptr;
    void* view_ = nullptr;
    LibreTabFrameHeader* header_ = nullptr;
    LibreTabFrameInfo info_{};
    UINT write_slot_ = 0;
    // Always even when published; the odd value marks a slot in progress.
    UINT64 sequence_ = 0;
    UINT64 qpc_frequency_ = 1;
    LONG64 last_heartbeat_ = 0;
    UINT64 last_heartbeat_qpc_ = 0;
    bool published_any_ = false;
};
