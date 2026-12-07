# Check the LibreTab virtual display in the interactive session.
#
# Finds the display that reports the 2000x1200@60 mode, switches it to that
# mode and verifies the switch. Exits nonzero if the mode list or the switch is
# wrong, so it can be used from a VM suite.
#
# Display topology is per session: this must run in the console session (the VM
# autologons and the caller registers this as an interactive scheduled task).
# Run over SSH it sees session 0, which has no displays.

$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class LibreTabDisplayCheck
{
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct DEVMODE
    {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName;
        public ushort dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra;
        public uint dmFields;
        public short dmOrientation, dmPaperSize, dmPaperLength, dmPaperWidth,
                     dmScale, dmCopies, dmDefaultSource, dmPrintQuality;
        public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName;
        public ushort dmLogPixels;
        public uint dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency;
        public uint dmICMMethod, dmICMIntent, dmMediaType, dmDitherType,
                    dmReserved1, dmReserved2, dmPanningWidth, dmPanningHeight;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern bool EnumDisplaySettings(string device, int modeNum, ref DEVMODE dm);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int ChangeDisplaySettingsEx(string device, ref DEVMODE dm, IntPtr hwnd,
                                              uint flags, IntPtr param);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct DISPLAY_DEVICE
    {
        public int cb;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string DeviceName;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceString;
        public uint StateFlags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceID;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceKey;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern bool EnumDisplayDevices(string device, uint deviceNum,
                                          ref DISPLAY_DEVICE displayDevice, uint flags);

    // Adapter names are not sequential: Windows keeps the number a display had
    // when it last enumerated, and a newly installed driver can get DISPLAY9 or
    // higher while DISPLAY2..8 stay unused (B-046). Always enumerate.
    public static string[] Adapters()
    {
        var adapters = new List<string>();
        for (uint i = 0; ; i++)
        {
            var dd = new DISPLAY_DEVICE();
            dd.cb = Marshal.SizeOf(dd);
            if (!EnumDisplayDevices(null, i, ref dd, 0)) break;
            adapters.Add(dd.DeviceName);
        }
        return adapters.ToArray();
    }

    const uint DM_PELSWIDTH = 0x00080000;
    const uint DM_PELSHEIGHT = 0x00100000;
    const uint DM_DISPLAYFREQUENCY = 0x00400000;
    const uint CDS_TEST = 0x00000002;
    const uint CDS_UPDATEREGISTRY = 0x00000001;
    const int ENUM_CURRENT_SETTINGS = -1;

    public static string[] Modes(string device)
    {
        var modes = new List<string>();
        for (int m = 0; ; m++)
        {
            var dm = new DEVMODE();
            dm.dmSize = (ushort)Marshal.SizeOf(dm);
            if (!EnumDisplaySettings(device, m, ref dm)) break;
            modes.Add(string.Format("{0}x{1}@{2}", dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency));
        }
        return modes.ToArray();
    }

    public static string Current(string device)
    {
        var dm = new DEVMODE();
        dm.dmSize = (ushort)Marshal.SizeOf(dm);
        if (!EnumDisplaySettings(device, ENUM_CURRENT_SETTINGS, ref dm)) return null;
        return string.Format("{0}x{1}@{2}", dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency);
    }

    public static int Set(string device, uint width, uint height, uint hz, bool apply)
    {
        var dm = new DEVMODE();
        dm.dmSize = (ushort)Marshal.SizeOf(dm);
        dm.dmPelsWidth = width;
        dm.dmPelsHeight = height;
        dm.dmDisplayFrequency = hz;
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
        return ChangeDisplaySettingsEx(device, ref dm, IntPtr.Zero,
                                       apply ? CDS_UPDATEREGISTRY : CDS_TEST, IntPtr.Zero);
    }
}
'@

$targetMode = '2000x1200@60'

Write-Host '==> display adapters and monitors'
Get-PnpDevice -Class Display -PresentOnly |
    Format-Table -AutoSize FriendlyName, Status, InstanceId | Out-String | Write-Host
Get-PnpDevice -Class Monitor -PresentOnly |
    Format-Table -AutoSize FriendlyName, Status, InstanceId | Out-String | Write-Host

$target = $null
foreach ($dev in [LibreTabDisplayCheck]::Adapters()) {
    $list = [LibreTabDisplayCheck]::Modes($dev)
    if ($list.Count -eq 0) { continue }
    Write-Host ("{0}: current={1} modes={2}" -f $dev, ([LibreTabDisplayCheck]::Current($dev)), ($list -join ', '))
    if ($list -contains $targetMode) { $target = $dev }
}

if (-not $target) {
    Write-Host "RESULT: no display reports a $targetMode mode"
    exit 1
}
Write-Host "RESULT: $target reports the IddCx mode list"

$rc = [LibreTabDisplayCheck]::Set($target, 2000, 1200, 60, $false)
if ($rc -ne 0) {
    Write-Host "RESULT: $targetMode is not accepted (ChangeDisplaySettingsEx test = $rc)"
    exit 1
}
$rc = [LibreTabDisplayCheck]::Set($target, 2000, 1200, 60, $true)
if ($rc -ne 0) {
    Write-Host "RESULT: applying $targetMode failed (ChangeDisplaySettingsEx = $rc)"
    exit 1
}
Start-Sleep -Seconds 2
$now = [LibreTabDisplayCheck]::Current($target)
Write-Host "RESULT: $target is now $now"
if ($now -ne $targetMode) { exit 1 }
