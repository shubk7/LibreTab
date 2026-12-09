# Animate a window so the compositor keeps presenting frames.
#
# IddCx only presents when the desktop changes (like evdi, ADR-0026): a static
# desktop produces no new frames. The frame-capture check needs continuous
# damage on the LibreTab display, so it runs this script in the console session
# while it reads the driver's frame ring.
#
# The window is placed on the virtual display when one exists (so the damage
# lands on the monitor being captured) and falls back to the primary display.
# A WinForms timer moves a box at roughly the refresh rate; it bounces off the
# window edges so every tick changes pixels.
#
# Usage: animate-desktop.ps1 [-Seconds 20]

param(
    [int]$Seconds = 20
)

$ErrorActionPreference = 'Stop'

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

# Pick the 2000x1200 virtual display when it is active; otherwise animate on
# the primary screen so the test still exercises the transport.
$screens = @([System.Windows.Forms.Screen]::AllScreens)
$screen = $screens |
    Where-Object { $_.Bounds.Width -eq 2000 -and $_.Bounds.Height -eq 1200 } |
    Select-Object -First 1
if ($null -eq $screen) {
    $screen = [System.Windows.Forms.Screen]::PrimaryScreen
}

$origin = $screen.Bounds
$form = New-Object System.Windows.Forms.Form
$form.Text = 'LibreTab frame test'
$form.Width = [Math]::Min(900, [int]$origin.Width)
$form.Height = [Math]::Min(700, [int]$origin.Height)
$form.StartPosition = 'Manual'
$form.Left = [int]$origin.X + 40
$form.Top = [int]$origin.Y + 40
$form.TopMost = $true
$form.BackColor = [System.Drawing.Color]::White

$box = New-Object System.Windows.Forms.Panel
$box.Width = 280
$box.Height = 280
$box.BackColor = [System.Drawing.Color]::FromArgb(30, 144, 255)
$form.Controls.Add($box)

$script:direction = 1
$move = New-Object System.Windows.Forms.Timer
$move.Interval = 16
$move.add_Tick({
        $box.Left += $script:direction * 37
        if ($box.Left -ge ($form.ClientSize.Width - $box.Width)) {
            $script:direction = -1
        } elseif ($box.Left -le 0) {
            $script:direction = 1
        }
    })

$close = New-Object System.Windows.Forms.Timer
$close.Interval = [Math]::Max(1000, $Seconds * 1000)
$close.add_Tick({ $form.Close() })

$form.add_Shown({
        $move.Start()
        $close.Start()
    })

[System.Windows.Forms.Application]::Run($form)
