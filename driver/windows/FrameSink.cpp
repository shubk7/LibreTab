#include "FrameSink.h"

#include <sddl.h>
#include <strsafe.h>

#include <cstring>

namespace {

// SYSTEM and Administrators only. This section carries the desktop image, so
// it uses the same boundary as the device interface (LibreTabIdd.inf). The
// driver host runs as LocalService (UMDF) and keeps the handles it created.
constexpr wchar_t kSecurityDescriptor[] = L"D:P(A;;GA;;;SY)(A;;GA;;;BA)";

// A stale object can only outlive a crashed host while a consumer still holds
// it. Picking a new generation avoids attaching to the old, differently sized
// ring.
constexpr int kCreateAttempts = 4;

// Treat a consumer as dead after this long without a heartbeat change. A live
// consumer bumps it at least every event wait (it caps those at 100 ms), so a
// stalled daemon is detected within a couple of seconds.
constexpr UINT64 kHeartbeatTimeoutSeconds = 2;

UINT64 AlignUp(UINT64 value, UINT64 alignment)
{
    return (value + alignment - 1) / alignment * alignment;
}

UINT64 QpcNow()
{
    LARGE_INTEGER counter = {};
    QueryPerformanceCounter(&counter);
    return static_cast<UINT64>(counter.QuadPart);
}

// Advance the ring generation. Seeding from the tick count makes it unlikely
// that a restarted host reuses a name a consumer still holds.
UINT64 NextGeneration()
{
    static volatile LONG64 counter = 0;
    if (counter == 0) {
        InterlockedCompareExchange64(&counter, static_cast<LONG64>(GetTickCount64()), 0);
    }
    return static_cast<UINT64>(InterlockedIncrement64(&counter));
}

} // namespace

FrameSink::FrameSink()
{
    LARGE_INTEGER frequency = {};
    if (QueryPerformanceFrequency(&frequency) && frequency.QuadPart > 0) {
        qpc_frequency_ = static_cast<UINT64>(frequency.QuadPart);
    }
}

FrameSink::~FrameSink()
{
    Close();
}

void FrameSink::Reset()
{
    Close();
}

bool FrameSink::EnsureRing(UINT width, UINT height, UINT32 refresh_mhz)
{
    if (view_ != nullptr) {
        if (info_.width == width && info_.height == height) {
            // Only the refresh rate changed; the pixels and slot offsets stay.
            header_->refresh_mhz = refresh_mhz;
            info_.refresh_mhz = refresh_mhz;
            return true;
        }
        Close();
    }

    if (width == 0 || height == 0) {
        return false;
    }

    const UINT64 stride = static_cast<UINT64>(width) * 4;
    const UINT64 slot_bytes =
        AlignUp(LIBRETAB_IDD_FRAME_PIXELS_OFFSET + stride * height, 4096);
    const UINT64 section_bytes =
        LIBRETAB_IDD_FRAME_HEADER_SIZE + slot_bytes * LIBRETAB_IDD_FRAME_SLOT_COUNT;

    PSECURITY_DESCRIPTOR descriptor = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
            kSecurityDescriptor, SDDL_REVISION_1, &descriptor, nullptr)) {
        return false;
    }
    SECURITY_ATTRIBUTES attributes = {};
    attributes.nLength = sizeof(attributes);
    attributes.lpSecurityDescriptor = descriptor;
    attributes.bInheritHandle = FALSE;

    HANDLE section = nullptr;
    HANDLE ready_event = nullptr;
    void* view = nullptr;
    UINT64 generation = 0;
    for (int attempt = 0; attempt < kCreateAttempts && view == nullptr; ++attempt) {
        generation = NextGeneration();
        wchar_t section_name[64] = {};
        wchar_t event_name[64] = {};
        StringCchPrintfW(
            section_name,
            ARRAYSIZE(section_name),
            L"Global\\LibreTabFrames.%llu",
            static_cast<unsigned long long>(generation));
        StringCchPrintfW(
            event_name,
            ARRAYSIZE(event_name),
            L"Global\\LibreTabFramesReady.%llu",
            static_cast<unsigned long long>(generation));

        SetLastError(0);
        section = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            &attributes,
            PAGE_READWRITE,
            static_cast<DWORD>(section_bytes >> 32),
            static_cast<DWORD>(section_bytes & 0xffffffff),
            section_name);
        if (section == nullptr) {
            break;
        }
        if (GetLastError() == ERROR_ALREADY_EXISTS) {
            // Older host or another instance still owns this name.
            CloseHandle(section);
            section = nullptr;
            continue;
        }

        // Auto-reset: every published frame wakes exactly one wait, and
        // several quick frames collapse into one wake instead of a backlog.
        SetLastError(0);
        ready_event = CreateEventW(&attributes, FALSE, FALSE, event_name);
        if (ready_event == nullptr || GetLastError() == ERROR_ALREADY_EXISTS) {
            if (ready_event != nullptr) {
                CloseHandle(ready_event);
            }
            CloseHandle(section);
            section = nullptr;
            ready_event = nullptr;
            continue;
        }

        view = MapViewOfFile(section, FILE_MAP_ALL_ACCESS, 0, 0, 0);
        if (view == nullptr) {
            CloseHandle(ready_event);
            CloseHandle(section);
            section = nullptr;
            ready_event = nullptr;
        }
    }
    LocalFree(descriptor);

    if (view == nullptr) {
        return false;
    }

    section_ = section;
    ready_event_ = ready_event;
    view_ = view;
    header_ = static_cast<LibreTabFrameHeader*>(view);
    std::memset(view, 0, LIBRETAB_IDD_FRAME_HEADER_SIZE);
    header_->version = LIBRETAB_IDD_FRAME_ABI_VERSION;
    header_->generation = static_cast<UINT32>(generation);
    header_->width = width;
    header_->height = height;
    header_->stride = static_cast<UINT32>(stride);
    header_->format = LIBRETAB_IDD_FRAME_FORMAT_BGRA8;
    header_->refresh_mhz = refresh_mhz;
    header_->slot_count = LIBRETAB_IDD_FRAME_SLOT_COUNT;
    header_->slot_size = slot_bytes;
    header_->qpc_frequency = qpc_frequency_;

    info_ = {};
    info_.version = LIBRETAB_IDD_FRAME_ABI_VERSION;
    info_.generation = static_cast<UINT32>(generation);
    info_.width = width;
    info_.height = height;
    info_.stride = static_cast<UINT32>(stride);
    info_.format = LIBRETAB_IDD_FRAME_FORMAT_BGRA8;
    info_.refresh_mhz = refresh_mhz;
    info_.slot_count = LIBRETAB_IDD_FRAME_SLOT_COUNT;
    info_.slot_size = slot_bytes;

    write_slot_ = 0;
    sequence_ = 0;
    published_any_ = false;
    last_heartbeat_ = 0;
    last_heartbeat_qpc_ = 0;
    return true;
}

void FrameSink::Publish(
    const BYTE* pixels,
    UINT source_stride,
    UINT width,
    UINT height,
    UINT32 refresh_mhz,
    UINT64 qpc_present)
{
    if (pixels == nullptr || !EnsureRing(width, height, refresh_mhz)) {
        return;
    }

    const UINT64 now = QpcNow();
    // The first frame is always published: a consumer that attaches while the
    // desktop is idle has to be able to read the current picture before its
    // heartbeat can convince the driver to keep copying.
    if (published_any_ && !ConsumerActive(now)) {
        InterlockedIncrement64(&header_->drop_count);
        return;
    }

    write_slot_ = (write_slot_ + 1) % header_->slot_count;
    auto* slot = reinterpret_cast<LibreTabFrameSlot*>(
        static_cast<BYTE*>(view_) + SlotOffset(write_slot_));

    // Seqlock: an odd sequence tells the consumer this slot is in flux.
    const UINT64 odd = sequence_ + 1;
    InterlockedExchange64(&slot->sequence, static_cast<LONG64>(odd));
    BYTE* destination =
        static_cast<BYTE*>(view_) + SlotOffset(write_slot_) + LIBRETAB_IDD_FRAME_PIXELS_OFFSET;
    const UINT destination_stride = header_->stride;
    if (source_stride == destination_stride) {
        std::memcpy(destination, pixels, static_cast<size_t>(destination_stride) * height);
    } else {
        for (UINT row = 0; row < height; ++row) {
            std::memcpy(
                destination + static_cast<size_t>(row) * destination_stride,
                pixels + static_cast<size_t>(row) * source_stride,
                destination_stride);
        }
    }
    slot->qpc_present = qpc_present;
    slot->qpc_ready = QpcNow();
    sequence_ = odd + 1;
    InterlockedExchange64(&slot->sequence, static_cast<LONG64>(sequence_));

    published_any_ = true;
    InterlockedIncrement64(&header_->publish_count);
    header_->qpc_last_publish = slot->qpc_ready;
    SetEvent(ready_event_);
}

bool FrameSink::ConsumerActive(UINT64 now)
{
    // Reading the heartbeat is a single volatile read of a shared cache line,
    // so it costs nothing next to the frame copy and needs no rate limiting.
    const LONG64 heartbeat = InterlockedCompareExchange64(&header_->consumer_heartbeat, 0, 0);
    header_->heartbeat_seen = heartbeat;
    if (heartbeat != last_heartbeat_) {
        last_heartbeat_ = heartbeat;
        last_heartbeat_qpc_ = now;
    }
    return last_heartbeat_qpc_ != 0 &&
        now - last_heartbeat_qpc_ < qpc_frequency_ * kHeartbeatTimeoutSeconds;
}

size_t FrameSink::SlotOffset(UINT index) const
{
    return LIBRETAB_IDD_FRAME_HEADER_SIZE + static_cast<size_t>(header_->slot_size) * index;
}

void FrameSink::Close()
{
    if (view_ != nullptr) {
        UnmapViewOfFile(view_);
        view_ = nullptr;
        header_ = nullptr;
    }
    if (ready_event_ != nullptr) {
        CloseHandle(ready_event_);
        ready_event_ = nullptr;
    }
    if (section_ != nullptr) {
        CloseHandle(section_);
        section_ = nullptr;
    }
    info_ = {};
    sequence_ = 0;
    write_slot_ = 0;
    published_any_ = false;
}
