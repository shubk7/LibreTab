// Local control ABI between the Rust host and the IddCx driver.
//
// This is not the LibreTab tablet wire protocol. It is a versioned IOCTL
// interface between two processes on the same Windows machine. Keep the
// constants in sync with crates/libretab-display/src/swdevice.rs.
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
