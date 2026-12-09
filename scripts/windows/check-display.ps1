# Check the LibreTab virtual display in the interactive session.
#
# Finds the display that advertises exactly the expected mode list, optionally
# replaces the live mode list through the driver's control interface first,
# then switches the display to the target mode and verifies the switch. Exits
# nonzero if the mode list or the switch is wrong, so it can be used from a VM
# suite.
#
# Display topology is per session: this must run in the console session (the VM
# autologons and the caller registers this as an interactive scheduled task).
# Run over SSH it sees session 0, which has no displays.
#
# Usage: check-display.ps1 [-ExpectedModes 'WxH@HZ,...']
#                          [-TargetMode 'WxH@HZ'] [-UpdateModes 'WxH@HZ,...']
#                          [-SwDevice <path>]

param(
    [string]$ExpectedModes = '2000x1200@60,1920x1080@60,1024x768@60',
    [string]$TargetMode = '2000x1200@60',
    [string]$UpdateModes = '',
    [string]$SwDevice = 'C:\libretab-host\target\release\examples\swdevice.exe'
)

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

function Normalize-Modes([string]$list) {
    @($list.Split(',') |
        ForEach-Object { $_.Trim().ToLowerInvariant() } |
        Where-Object { $_ })
}

$expected = @(Normalize-Modes $ExpectedModes | Select-Object -Unique)
$sortedExpected = @($expected | Sort-Object)
if ($expected.Count -eq 0) {
    Write-Host 'RESULT: ExpectedModes is empty'
    exit 1
}
$targetMode = $TargetMode.Trim().ToLowerInvariant()
if ($expected -notcontains $targetMode) {
    Write-Host "RESULT: TargetMode $targetMode is not in ExpectedModes"
    exit 1
}

if ($UpdateModes) {
    if (-not (Test-Path $SwDevice)) {
        Write-Host "RESULT: mode-update client not found at $SwDevice"
        exit 1
    }
    Write-Host "==> updating the live mode list to $UpdateModes"
    # A live update is only accepted through the administrator-only control
    # interface; this task runs elevated, like the production daemon will.
    & $SwDevice --control-only --modes $UpdateModes 2>&1 | ForEach-Object { Write-Host $_ }
    if ($LASTEXITCODE -ne 0) {
        Write-Host "RESULT: the driver rejected the mode update (exit $LASTEXITCODE)"
        exit 1
    }
    Start-Sleep -Seconds 2
}

Write-Host '==> display adapters and monitors'
Get-PnpDevice -Class Display -PresentOnly |
    Format-Table -AutoSize FriendlyName, Status, InstanceId | Out-String | Write-Host
Get-PnpDevice -Class Monitor -PresentOnly |
    Format-Table -AutoSize FriendlyName, Status, InstanceId | Out-String | Write-Host

# The OS refreshes the target-mode list asynchronously after an update, so
# retry briefly before declaring the list wrong.
$deadline = (Get-Date).AddSeconds(20)
do {
    $target = $null
    $mismatch = $null
    foreach ($dev in [LibreTabDisplayCheck]::Adapters()) {
        $list = @([LibreTabDisplayCheck]::Modes($dev) | Select-Object -Unique)
        if ($list.Count -eq 0) { continue }
        Write-Host ("{0}: current={1} modes={2}" -f $dev, ([LibreTabDisplayCheck]::Current($dev)), ($list -join ', '))
        if ((@($list | Sort-Object) -join ',') -eq ($sortedExpected -join ',')) {
            $target = $dev
        } elseif ($list -contains $targetMode) {
            # Keep a candidate so a stale extra mode is reported, not hidden.
            $diff = Compare-Object -ReferenceObject $expected -DifferenceObject $list
            $mismatch = "{0} differs from the expected list: {1}" -f $dev,
                (($diff | ForEach-Object { "$($_.SideIndicator)$($_.InputObject)" }) -join ' ')
        }
    }
    if (-not $target -and -not $mismatch) {
        $mismatch = 'no display advertises the target mode'
    }
    if ($target) { break }
    if ((Get-Date) -ge $deadline) { break }
    Start-Sleep -Seconds 2
} while ($true)

if (-not $target) {
    Write-Host "RESULT: $mismatch"
    exit 1
}
Write-Host "RESULT: $target advertises exactly the expected $($expected.Count) modes"

if ($targetMode -notmatch '^(\d+)x(\d+)@(\d+)$') {
    Write-Host "RESULT: cannot parse TargetMode $targetMode"
    exit 1
}
$width = [uint32]$Matches[1]
$height = [uint32]$Matches[2]
$hz = [uint32]$Matches[3]

$rc = [LibreTabDisplayCheck]::Set($target, $width, $height, $hz, $false)
if ($rc -ne 0) {
    Write-Host "RESULT: $targetMode is not accepted (ChangeDisplaySettingsEx test = $rc)"
    exit 1
}
$rc = [LibreTabDisplayCheck]::Set($target, $width, $height, $hz, $true)
if ($rc -ne 0) {
    Write-Host "RESULT: applying $targetMode failed (ChangeDisplaySettingsEx = $rc)"
    exit 1
}
Start-Sleep -Seconds 2
$now = [LibreTabDisplayCheck]::Current($target)
Write-Host "RESULT: $target is now $now"
if ($now -ne $targetMode) { exit 1 }
