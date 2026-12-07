# Remove the S4 IddCx driver package and its software device.
#
# Run in the Windows dev VM. The phantom device node stays in the registry until
# the app recreates it; install.ps1 handles that.
$ErrorActionPreference = 'Stop'

Write-Host '==> stopping the sample device'
Stop-ScheduledTask -TaskName 'LibreTabIddSampleApp' -ErrorAction SilentlyContinue
Unregister-ScheduledTask -TaskName 'LibreTabIddSampleApp' -Confirm:$false -ErrorAction SilentlyContinue
Get-Process IddSampleApp -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Seconds 3

Write-Host '==> driver packages before'
pnputil.exe /enum-drivers | Select-String -Pattern 'oem\d+\.inf|IddSampleDriver' -Context 0,2 | Out-String | Write-Host

$packages = (pnputil.exe /enum-drivers) -join "`n"
$found = [regex]::Matches($packages, '(?i)Published Name:\s+(oem\d+\.inf)[\s\S]*?Original Name:\s+iddsampledriver\.inf')
foreach ($m in $found) {
    $oem = $m.Groups[1].Value
    Write-Host "==> deleting $oem"
    pnputil.exe /delete-driver $oem /uninstall /force
}

Start-Sleep -Seconds 2
Write-Host '==> device present?'
Get-PnpDevice -InstanceId 'SWD\IDDSAMPLEDRIVER\IDDSAMPLEDRIVER' -ErrorAction SilentlyContinue |
    Format-List FriendlyName, Status, Problem | Out-String | Write-Host

Write-Host '==> monitor children'
Get-PnpDevice -Class Monitor -PresentOnly |
    Format-Table -AutoSize FriendlyName, Status, InstanceId | Out-String | Write-Host

Write-Host 'uninstall ok'
