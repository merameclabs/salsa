# Gate 43's check on a real Windows host: opens the first wallpaper photo in Paint, in the salsa
# account's session, through a scheduled task (as the lab's host setup starts the workload). An
# agent's session draws no wallpaper (Salsa asks for none), and Windows Server sends a photo in
# Progressive passes (a first pass at reduced quality, then upgrades) where it sends the
# workload's text and gradient whole. Run it on the host as its administrator (the lab's tool:
# `lab run CELL - < lab-photo.ps1`) while the agent's session is open; Paint starts behind the
# workload's window.
$img = Get-ChildItem C:\Windows\Web\Wallpaper\Windows\*.jpg | Select-Object -First 1
$action = New-ScheduledTaskAction -Execute 'mspaint.exe' -Argument ('"' + $img.FullName + '"')
$principal = New-ScheduledTaskPrincipal -UserId 'salsa' -LogonType Interactive
Register-ScheduledTask -TaskName 'SalsaPhoto' -Action $action -Principal $principal -Force | Out-Null
Start-ScheduledTask SalsaPhoto
Start-Sleep 3
$p = Get-Process mspaint -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $p) { "Paint didn't start"; exit 1 }
"Paint shows $($img.Name) (pid $($p.Id), session $($p.SessionId))"
