// The modes LibreTab reports to Windows.
//
// The tablet panel is 2000x1200 at 60 Hz (5:3). Additional modes come from the
// same panel list so the user can pick a smaller mode in Windows settings; the
// first entry is the preferred mode.
//
// This list is compiled in for the first driver cut. The daemon will pass the
// tablet's actual list through the control channel; until then, it mirrors the
// S4 spike so the monitor can be verified independently of the host software.

#pragma once

#include <iddcx.h>

struct ModeSpec {
    UINT32 width;
    UINT32 height;
    UINT32 refresh_hz;
};

constexpr ModeSpec kModes[] = {
    {2000, 1200, 60},
    {1920, 1080, 60},
    {1024, 768, 60},
};

constexpr UINT kModeCount = sizeof(kModes) / sizeof(kModes[0]);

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
    info.vSyncFreq.Numerator = mode.refresh_hz;
    info.vSyncFreq.Denominator = 1;
    info.hSyncFreq.Numerator = mode.refresh_hz * mode.height;
    info.hSyncFreq.Denominator = 1;
    info.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE;
    info.pixelRate = static_cast<UINT64>(mode.refresh_hz) * mode.width * mode.height;
}
