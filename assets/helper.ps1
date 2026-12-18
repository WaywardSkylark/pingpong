# SPDX-License-Identifier: GPL-2.0-or-later
# pingpong's screen helper. It runs in the signed-in desktop session (started by the "PingpongHelper"
# scheduled task), so it can see the screen. It reads request.txt beside it, one action a line:
#   shot | open PATH [ARGS] | click X Y | type TEXT | key KEYS | wait MS
# and writes result.txt (and screen.jpg for a shot). pingpong itself only asks for shots.
$dir = Split-Path -Parent $MyInvocation.MyCommand.Path
$out = @()
try {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    Add-Type -Namespace W -Name U -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern void mouse_event(int f, int x, int y, int d, int e);
'@
    [W.U]::SetProcessDPIAware() | Out-Null
    foreach ($line in Get-Content (Join-Path $dir "request.txt")) {
        $verb, $rest = $line -split " ", 2
        switch ($verb) {
            "shot" {
                $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
                $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
                $g = [System.Drawing.Graphics]::FromImage($bmp)
                $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
                $bmp.Save((Join-Path $dir "screen.jpg"), [System.Drawing.Imaging.ImageFormat]::Jpeg)
                $g.Dispose(); $bmp.Dispose()
                $out += "shot $($b.Width)x$($b.Height) at $($b.Left),$($b.Top)"
            }
            "open" {
                $p = $rest -split " ", 2
                if ($p.Count -gt 1) { Start-Process -FilePath $p[0] -ArgumentList $p[1] } else { Start-Process -FilePath $p[0] }
                $out += "opened $($p[0])"
            }
            "click" {
                $x, $y = $rest -split " "
                [W.U]::SetCursorPos([int]$x, [int]$y) | Out-Null
                Start-Sleep -Milliseconds 50
                [W.U]::mouse_event(2, 0, 0, 0, 0); [W.U]::mouse_event(4, 0, 0, 0, 0)
                $out += "clicked $x $y"
            }
            "type" { [System.Windows.Forms.SendKeys]::SendWait(($rest -replace '([+^%~(){}\[\]])', '{$1}')); $out += "typed" }
            "key" { [System.Windows.Forms.SendKeys]::SendWait($rest); $out += "keys $rest" }
            "wait" { Start-Sleep -Milliseconds ([int]$rest); $out += "waited" }
            default { $out += "unknown: $line" }
        }
    }
} catch { $out += "error: $($_.Exception.Message)" }
Set-Content -Path (Join-Path $dir "result.txt") -Value ($out -join "`r`n")
