// Local control ABI between the Rust host and the IddCx driver.
//
// This is not the LibreTab tablet wire protocol. It is a versioned IOCTL
// interface between two processes on the same Windows machine. Keep the
// constants in sync with crates/libretab-display/src/swdevice.rs and
// crates/libretab-display/src/windows_frames.rs.
//
// The request has a fixed size on purpose: no variable-length parsing is
// needed in the driver, and both sides can static-assert their layouts.

#pragma once

#include <guiddef.h>
#include <winioctl.h>

// {56577CB7-AB12-4691-AE87-E9F1CB58A2F9}
constexpr GUID LIBRETAB_IDD_CONTROL_INTERFACE = {
    0x56577cb7,
    0xab12,
    0x4691,
    {0xae, 0x87, 0xe9, 0xf1, 0xcb, 0x58, 0xa2, 0xf9}
};

constexpr UINT32 LIBRETAB_IDD_CONTROL_VERSION = 1;
// Matches libretab_proto::messages::MAX_DISPLAY_MODES.
constexpr UINT32 LIBRETAB_IDD_MAX_MODES = 64;

struct LibreTabMode {
    UINT32 width;
    UINT32 height;
    UINT32 refresh_mhz;
};

struct LibreTabSetModesRequest {
    UINT32 version;
    UINT32 count;
    LibreTabMode modes[LIBRETAB_IDD_MAX_MODES];
};

static_assert(sizeof(LibreTabMode) == 12, "LibreTabMode must match the Rust repr(C) layout");
static_assert(
    sizeof(LibreTabSetModesRequest) == 776,
    "LibreTabSetModesRequest must match the Rust repr(C) layout");

// FILE_DEVICE_UNKNOWN, function 0x800, METHOD_BUFFERED, FILE_WRITE_DATA.
constexpr ULONG LIBRETAB_IDD_IOCTL_SET_MODES =
    CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800, METHOD_BUFFERED, FILE_WRITE_DATA);
static_assert(LIBRETAB_IDD_IOCTL_SET_MODES == 0x0022a000, "unexpected IOCTL encoding");

// ---------------------------------------------------------------------------
// Frame transport
//
// The driver cannot hand a D3D11 texture to another process in UMDF, so it
// copies each acquired frame into a named shared section and signals a named
// event. Names are derived from a generation number so a consumer can never
// attach to a ring that was made for a different size:
//
//   section: Global\LibreTabFrames.<generation>
//   event:   Global\LibreTabFramesReady.<generation>
//
// Both objects are created by the driver host (LocalService) with an explicit
// security descriptor that allows SYSTEM and Administrators only. The desktop
// image is not readable by ordinary users.
//
// The section starts with one LibreTabFrameHeader, padded to
// LIBRETAB_IDD_FRAME_HEADER_SIZE, followed by LIBRETAB_IDD_FRAME_SLOT_COUNT
// slots of slot_size bytes. Each slot begins with a LibreTabFrameSlot and its
// pixels start at LIBRETAB_IDD_FRAME_PIXELS_OFFSET.
//
// The driver writes into the next slot and publishes it with a seqlock: the
// slot's sequence is odd while it is being written and even once the pixels
// are complete. A consumer copies the newest even slot into its own buffer and
// re-reads the sequence; a changed value means the driver overwrote the slot
// during the copy and the frame must be discarded.
//
// A consumer proves it is alive by incrementing LibreTabFrameHeader's
// consumer_heartbeat. Without a fresh heartbeat the driver stops copying, so a
// stopped daemon does not cost a full-frame readback per refresh.

constexpr UINT32 LIBRETAB_IDD_FRAME_ABI_VERSION = 1;
constexpr UINT32 LIBRETAB_IDD_FRAME_FORMAT_BGRA8 = 1;
// Three slots is enough for the consumer to encode one frame while the driver
// fills the next; more would only add latency and memory.
constexpr UINT32 LIBRETAB_IDD_FRAME_SLOT_COUNT = 3;
constexpr UINT32 LIBRETAB_IDD_FRAME_HEADER_SIZE = 4096;
// sizeof(LibreTabFrameSlot); pixels follow it.
constexpr UINT32 LIBRETAB_IDD_FRAME_PIXELS_OFFSET = 64;

struct LibreTabFrameInfo {
    UINT32 version;
    // 0 means no frame sink exists (no monitor, or the swap chain was
    // unassigned). The consumer re-reads this after a mode change.
    UINT32 generation;
    UINT32 width;
    UINT32 height;
    UINT32 stride;
    UINT32 format;
    UINT32 refresh_mhz;
    UINT32 slot_count;
    UINT64 slot_size;
};

static_assert(sizeof(LibreTabFrameInfo) == 40, "LibreTabFrameInfo must match the Rust layout");

// Input: a UINT32 ABI version. Output: LibreTabFrameInfo.
constexpr ULONG LIBRETAB_IDD_IOCTL_GET_FRAME_INFO =
    CTL_CODE(FILE_DEVICE_UNKNOWN, 0x801, METHOD_BUFFERED, FILE_READ_DATA);
static_assert(LIBRETAB_IDD_IOCTL_GET_FRAME_INFO == 0x00226004, "unexpected IOCTL encoding");

struct LibreTabFrameHeader {
    UINT32 version;
    UINT32 generation;
    UINT32 width;
    UINT32 height;
    UINT32 stride;
    UINT32 format;
    UINT32 refresh_mhz;
    UINT32 slot_count;
    UINT64 slot_size;
    UINT64 qpc_frequency;
    // Written by the consumer; the driver reads it to detect a live consumer.
    volatile LONG64 consumer_heartbeat;
    // Written by the driver, for diagnostics only.
    volatile LONG64 publish_count;
    volatile LONG64 drop_count;
    // The consumer heartbeat the driver read on its last check. Comparing it
    // with consumer_heartbeat shows whether the two sides share the mapping.
    volatile LONG64 heartbeat_seen;
    UINT64 qpc_last_publish;
};

static_assert(sizeof(LibreTabFrameHeader) == 88, "LibreTabFrameHeader must match the Rust layout");

struct LibreTabFrameSlot {
    // Odd while the frame is being written, even when it is complete.
    volatile LONG64 sequence;
    // QPC value the OS named for this frame's presentation time.
    UINT64 qpc_present;
    // QPC value after the copy into this slot finished.
    UINT64 qpc_ready;
    UINT32 reserved[10];
};

static_assert(
    sizeof(LibreTabFrameSlot) == LIBRETAB_IDD_FRAME_PIXELS_OFFSET,
    "pixels must follow the slot header");
static_assert(
    LIBRETAB_IDD_FRAME_HEADER_SIZE >= sizeof(LibreTabFrameHeader),
    "the header must fit in its reserved area");
