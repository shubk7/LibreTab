# Check the S4 IddCx monitor: find the display the driver added, list its modes,
# switch it to 2000x1200@60 and confirm the switch.
#
# Display topology is per session, so this must run in an interactive session
# (see README.md: autologon plus a scheduled task). Run over SSH it would see
# session 0, which has no displays.
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class DisplayCheck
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

Write-Host '==> display adapters and monitors'
Get-PnpDevice -Class Display -PresentOnly |
    Format-Table -AutoSize FriendlyName, Status, InstanceId | Out-String | Write-Host
Get-PnpDevice -Class Monitor -PresentOnly |
    Format-Table -AutoSize FriendlyName, Status, InstanceId | Out-String | Write-Host

$target = $null
$modes = $null
foreach ($n in 1..8) {
    $dev = "\\.\DISPLAY$n"
    $list = [DisplayCheck]::Modes($dev)
    if ($list.Count -eq 0) { continue }
    Write-Host ("{0}: current={1} modes={2}" -f $dev, ([DisplayCheck]::Current($dev)), ($list -join ', '))
    if ($list -contains '2000x1200@60') { $target = $dev; $modes = $list }
}

if (-not $target) {
    Write-Host 'RESULT: no display reports a 2000x1200@60 mode'
    exit 1
}
Write-Host "RESULT: $target reports the IddCx mode list"

$rc = [DisplayCheck]::Set($target, 2000, 1200, 60, $false)
if ($rc -ne 0) {
    Write-Host "RESULT: 2000x1200@60 is not accepted (ChangeDisplaySettingsEx test = $rc)"
    exit 1
}
$rc = [DisplayCheck]::Set($target, 2000, 1200, 60, $true)
if ($rc -ne 0) {
    Write-Host "RESULT: applying 2000x1200@60 failed (ChangeDisplaySettingsEx = $rc)"
    exit 1
}
Start-Sleep -Seconds 2
$now = [DisplayCheck]::Current($target)
Write-Host "RESULT: $target is now $now"
if ($now -ne '2000x1200@60') { exit 1 }
