# Enable console autologon in the S4 dev VM so display checks have a session.
#
# SSH lands in session 0, which has no displays: EnumDisplayDevices sees nothing
# and QueryDisplayConfig returns no paths. The checks therefore need an
# interactive session, which this autologon provides.
#
# The password is the harness guest password from
# $LIBRETAB_VM_DIR/ssh/guest-password; copy it into the guest first. This is a
# throwaway VM and the setting never leaves it.
param(
    [string]$User = 'libretab',
    [string]$PasswordFile = 'C:\idd\guest-password.txt'
)

$ErrorActionPreference = 'Stop'
if (-not (Test-Path $PasswordFile)) { throw "missing $PasswordFile" }
$password = (Get-Content $PasswordFile -Raw).Trim()

$key = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'
Set-ItemProperty -Path $key -Name AutoAdminLogon -Value '1'
Set-ItemProperty -Path $key -Name DefaultUserName -Value $User
Set-ItemProperty -Path $key -Name DefaultPassword -Value $password
Set-ItemProperty -Path $key -Name DefaultDomainName -Value $env:COMPUTERNAME
Write-Host "autologon enabled for $env:COMPUTERNAME\$User; reboot to apply"
