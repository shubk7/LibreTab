// Mode validation and IddCx signal-info conversion.
//
// The device starts with the small default list below so the driver can be
// tested on its own. The host replaces it through LIBRETAB_IDD_IOCTL_SET_MODES
// with the tablet's real list. The first entry is always the preferred mode.

#pragma once

#include "Control.h"

using ModeSpec = LibreTabMode;

// MSVC in this project builds as C++14 without digit separators enabled for
// the driver headers, so these are plain decimal literals.
constexpr ModeSpec kDefaultModes[] = {
    {2000, 1200, 60000},
    {1920, 1080, 60000},
    {1024, 768, 60000},
};

constexpr UINT kDefaultModeCount = sizeof(kDefaultModes) / sizeof(kDefaultModes[0]);
constexpr UINT32 kRefreshDenominator = 1000; // DisplayMode refresh_mhz is millihertz.
constexpr UINT32 kMaxDisplayDimension = 16384;
constexpr UINT32 kMinRefreshMhz = 1000;
constexpr UINT32 kMaxRefreshMhz = 1000000;

constexpr UINT64 GreatestCommonDivisor(UINT64 a, UINT64 b)
{
    while (b != 0) {
        UINT64 remainder = a % b;
        a = b;
        b = remainder;
    }
    return a;
}

// Convert refresh_mhz * multiplier / 1000 into the 32-bit rational IddCx
// expects. Reducing first matters for hSync: width/height and millihertz can
// otherwise overflow even when the final value is representable.
constexpr bool RefreshRational(
    const ModeSpec& mode,
    UINT32 multiplier,
    UINT32& numerator,
    UINT32& denominator)
{
    UINT64 n = static_cast<UINT64>(mode.refresh_mhz) * multiplier;
    UINT64 d = kRefreshDenominator;
    const UINT64 divisor = GreatestCommonDivisor(n, d);
    n /= divisor;
    d /= divisor;
    if (n > 0xffffffffULL) {
        return false;
    }
    numerator = static_cast<UINT32>(n);
    denominator = static_cast<UINT32>(d);
    return true;
}

constexpr bool CanRepresentMode(const ModeSpec& mode)
{
    UINT32 numerator = 0;
    UINT32 denominator = 0;
    return mode.width > 0 && mode.width <= kMaxDisplayDimension && mode.height > 0 &&
           mode.height <= kMaxDisplayDimension && mode.refresh_mhz >= kMinRefreshMhz &&
           mode.refresh_mhz <= kMaxRefreshMhz &&
           RefreshRational(mode, 1, numerator, denominator) &&
           RefreshRational(mode, mode.height, numerator, denominator);
}

static_assert(CanRepresentMode(kDefaultModes[0]), "invalid default mode");
static_assert(CanRepresentMode(kDefaultModes[1]), "invalid default mode");
static_assert(CanRepresentMode(kDefaultModes[2]), "invalid default mode");

// Fill the parts of a signal description IddCx requires.
//
// totalSize equals activeSize because the driver does not model blanking
// intervals: there is no physical link, and the OS only needs a consistent
// pixel rate for the mode. `monitor_mode` selects the form IddCx expects for
// each structure: monitor modes require a zero vSyncFreqDivider, target modes
// require a non-zero one (1 keeps the desktop update rate equal to vSync).
inline void FillSignalInfo(
    DISPLAYCONFIG_VIDEO_SIGNAL_INFO& info,
    const ModeSpec& mode,
    bool monitor_mode)
{
    info = {};
    info.totalSize.cx = info.activeSize.cx = mode.width;
    info.totalSize.cy = info.activeSize.cy = mode.height;
    info.AdditionalSignalInfo.vSyncFreqDivider = monitor_mode ? 0 : 1;
    // 255 means "not one of the named standards"; the value is stylistic, the
    // OS does not switch on it for a virtual output.
    info.AdditionalSignalInfo.videoStandard = 255;

    UINT32 numerator = 0;
    UINT32 denominator = 0;
    // Every mode is checked by CanRepresentMode before it enters the store.
    // Keep the failure branch rather than truncating if that rule ever breaks.
    if (!RefreshRational(mode, 1, numerator, denominator) ||
        !RefreshRational(mode, mode.height, info.hSyncFreq.Numerator, info.hSyncFreq.Denominator)) {
        info = {};
        return;
    }
    info.vSyncFreq.Numerator = numerator;
    info.vSyncFreq.Denominator = denominator;
    info.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE;
    info.pixelRate =
        static_cast<UINT64>(mode.refresh_mhz) * mode.width * mode.height / kRefreshDenominator;
}
