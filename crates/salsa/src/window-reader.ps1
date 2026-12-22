# Salsa's window reader for a Windows desktop: `salsa window-reader` prints this script.
#
# A policy can hold an agent's act on a desktop by the title of the window it is in
# (context.window). Neither RDP nor an SSH session sees a desktop's windows (an SSH session on
# Windows runs in session 0), so this reader runs in the account's own desktop session and serves
# the titles on a named pipe that only the account may open. Salsa reaches it over an ssh target
# on this machine, as the same account: [x_displays] DESKTOP = "SSH_TARGET:windows".
#
# Install, as an administrator (an elevated PowerShell, or an administrator's ssh session),
# naming the account whose desktop agents drive over RDP:
#
#   powershell -ExecutionPolicy Bypass -File salsa-window-reader.ps1 -Install -User ACCOUNT
#
# It copies itself to C:\ProgramData\Salsa\window-reader.ps1 and registers the scheduled task
# SalsaWindowReader, which starts it at each of ACCOUNT's logons, in that session, hidden. A
# session that is already open gets it with: Start-ScheduledTask SalsaWindowReader
#
# Check, as ACCOUNT, over ssh (it prints the foreground window's title):
#
#   powershell -ExecutionPolicy Bypass -File C:\ProgramData\Salsa\window-reader.ps1 -Check
#
# Remove: powershell -ExecutionPolicy Bypass -File salsa-window-reader.ps1 -Uninstall
#
# The pipe is \\.\pipe\salsa-window-SID, SID the account's. An ask is a line, `ID X Y` (the
# top-level window at that point of the screen, in pixels) or `ID -` (the foreground window); the
# answer is `ID ok TITLE`, the title with no control characters and at most 1024 characters, or
# `ID no WHY`. One reader runs per account: the account's RDP sessions should be one (Windows
# Server's default, "Restrict each user to a single session").
param([switch]$Install, [switch]$Uninstall, [switch]$Check, [string]$User)
$ErrorActionPreference = 'Stop'
$task = 'SalsaWindowReader'

if ($Install) {
  if (-not $User) { throw '-Install needs -User ACCOUNT: the account whose desktop agents drive over RDP' }
  $dir = Join-Path $env:ProgramData 'Salsa'
  $path = Join-Path $dir 'window-reader.ps1'
  New-Item -ItemType Directory -Path $dir -Force | Out-Null
  Copy-Item -LiteralPath $PSCommandPath -Destination $path -Force
  $action = New-ScheduledTaskAction -Execute 'powershell.exe' `
    -Argument "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$path`""
  $trigger = New-ScheduledTaskTrigger -AtLogOn -User $User
  $principal = New-ScheduledTaskPrincipal -UserId $User -LogonType Interactive -RunLevel Limited
  # No time limit (the default ends a task after 72 hours), one at a time, and started again if
  # it fails.
  $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew `
    -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
  Register-ScheduledTask -TaskName $task -Action $action -Trigger $trigger -Principal $principal `
    -Settings $settings -Force | Out-Null
  "Installed ${path}: the task $task starts it at each of $User's logons."
  "A session of $User's that is open now gets it with: Start-ScheduledTask $task"
  exit
}

if ($Uninstall) {
  if (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue) {
    Stop-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue
    Unregister-ScheduledTask -TaskName $task -Confirm:$false
  }
  Remove-Item -LiteralPath (Join-Path $env:ProgramData 'Salsa\window-reader.ps1') -Force -ErrorAction SilentlyContinue
  "Removed the task $task and its script; a reader that runs now ends at its session's logoff."
  exit
}

$pipe = 'salsa-window-' + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value

if ($Check) {
  $p = New-Object IO.Pipes.NamedPipeClientStream('.', $pipe, [IO.Pipes.PipeDirection]::InOut)
  try { $p.Connect(1500) } catch {
    throw "No window reader runs in a session of $env:USERNAME's ($($_.Exception.Message)): is $task installed for $env:USERNAME, and has it started (Start-ScheduledTask $task)?"
  }
  $b = [Text.Encoding]::UTF8.GetBytes("1 -`n")
  $p.Write($b, 0, $b.Length)
  $p.Flush()
  $answer = (New-Object IO.StreamReader($p, (New-Object Text.UTF8Encoding($false)))).ReadLine()
  $p.Dispose()
  if ($answer -notmatch '^1 ok ?(.*)$') { throw "The reader said: $answer" }
  "The foreground window: '$($Matches[1])'"
  exit
}

Add-Type -ReferencedAssemblies System.Core -Language CSharp -TypeDefinition @'
using System;
using System.IO;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using System.Threading;

public static class SalsaWindowReader {
    [StructLayout(LayoutKind.Sequential)]
    public struct Point { public int X; public int Y; }

    [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point p);
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr w, uint flags);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int GetWindowTextW(IntPtr w, StringBuilder text, int max);

    const uint GA_ROOT = 2;
    const int MaxTitle = 1024;

    // `ID X Y` or `ID -`: `ID ok TITLE` or `ID no WHY`.
    public static string Answer(string ask) {
        string[] f = ask.Split(' ');
        string id = f[0];
        IntPtr w;
        if (f.Length == 2 && f[1] == "-") {
            w = GetForegroundWindow();
        } else {
            int x, y;
            if (f.Length != 3 || !int.TryParse(f[1], out x) || !int.TryParse(f[2], out y)) {
                return id + " no not an ask";
            }
            Point p;
            p.X = x;
            p.Y = y;
            w = WindowFromPoint(p);
            if (w != IntPtr.Zero) w = GetAncestor(w, GA_ROOT);
        }
        if (w == IntPtr.Zero) return id + " ok ";
        // Another process's window's caption, as Windows keeps it: no message is sent to it, so
        // a hung application can't hold the answer.
        StringBuilder text = new StringBuilder(MaxTitle + 1);
        GetWindowTextW(w, text, text.Capacity);
        StringBuilder title = new StringBuilder(text.Length);
        foreach (char c in text.ToString()) title.Append(char.IsControl(c) ? ' ' : c);
        return id + " ok " + title;
    }

    static void Serve(object o) {
        NamedPipeServerStream pipe = (NamedPipeServerStream)o;
        try {
            StreamReader asks = new StreamReader(pipe, new UTF8Encoding(false));
            string ask;
            while ((ask = asks.ReadLine()) != null) {
                byte[] b = Encoding.UTF8.GetBytes(Answer(ask) + "\n");
                pipe.Write(b, 0, b.Length);
                pipe.Flush();
            }
        } catch (IOException) {
        } finally {
            pipe.Dispose();
        }
    }

    public static void Run(string name) {
        // Points are the screen's pixels, as the agent's are, whatever the display's scale.
        SetProcessDPIAware();
        SecurityIdentifier me = WindowsIdentity.GetCurrent().User;
        // One reader per account: one that runs already keeps the pipe.
        bool first;
        Mutex one = new Mutex(true, "Global\\salsa-window-reader-" + me.Value, out first);
        if (!first) return;
        try {
            Listen(name, me);
        } finally {
            one.Dispose();
        }
    }

    static void Listen(string name, SecurityIdentifier me) {
        // The account alone: no one else's process opens it, whatever its session.
        PipeSecurity security = new PipeSecurity();
        security.AddAccessRule(new PipeAccessRule(me, PipeAccessRights.FullControl, AccessControlType.Allow));
        while (true) {
            NamedPipeServerStream pipe;
            try {
                pipe = new NamedPipeServerStream(name, PipeDirection.InOut,
                    NamedPipeServerStream.MaxAllowedServerInstances, PipeTransmissionMode.Byte,
                    PipeOptions.None, 4096, 4096, security);
            } catch (IOException) {
                Thread.Sleep(1000);
                continue;
            }
            pipe.WaitForConnection();
            Thread serve = new Thread(Serve);
            serve.IsBackground = true;
            serve.Start(pipe);
        }
    }
}
'@
[SalsaWindowReader]::Run($pipe)
