# Installs, updates and uninstalls the app on a GitHub-hosted machine and compares the "Open with" entries (SM7 O-27 to O-30).
# It changes the registry of the current user, so it refuses to run anywhere else. A step that cannot be checked is an error.
# Not covered, to be done by hand: UserChoice, which Windows protects (the default is set in Software\Classes here), a double-click
# in Explorer, and the restart that the installer does itself, because the hosted machine runs no Explorer shell.
param(
    [Parameter(Mandatory = $true)][string]$ProofRoot,
    [Parameter(Mandatory = $true)][string]$SourceRevision
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:RUNNER_OS -cne 'Windows' -or [string]::IsNullOrEmpty($env:RUNNER_TEMP)) {
    throw 'This check installs the app and runs only on a GitHub-hosted Windows machine.'
}

$ProgId = 'local.pdfworkstation.desktop.pdf'
$OtherProgId = 'open-with-check.other-app'
$Classes = 'Software\Classes'
$UninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\PDF Workstation'
$Recovery = Join-Path $env:APPDATA 'local.pdfworkstation.desktop\recovery'
$DebugPort = 9347
$Folders = @('PDF Workstation ', 'PDF Workstation second ' | ForEach-Object { Join-Path $env:LOCALAPPDATA ($_ + [char]0x56F3) })
$Root = $Folders[0]

function Initialize-Native {
    if ('OpenWithCheck.Native' -as [type]) { return }
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
namespace OpenWithCheck {
    [ComImport, Guid("F04061AC-1659-4A3F-A954-775AA57FC083"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAssocHandler {
        [PreserveSig] int GetName([MarshalAs(UnmanagedType.LPWStr)] out string name);
        [PreserveSig] int GetUIName([MarshalAs(UnmanagedType.LPWStr)] out string name);
    }
    [ComImport, Guid("973810AE-9599-4B88-9E4D-6EE98C9552DA"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IEnumAssocHandlers {
        [PreserveSig] int Next(uint count, [MarshalAs(UnmanagedType.Interface)] out IAssocHandler handler, out uint fetched);
    }
    public static class Native {
        delegate bool EnumProc(IntPtr window, IntPtr data);
        [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr data);
        [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr window, StringBuilder text, int size);
        [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
        [DllImport("user32.dll")] static extern IntPtr GetDlgItem(IntPtr window, int id);
        [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr window, uint message, IntPtr first, IntPtr second);
        [DllImport("kernel32.dll")] static extern IntPtr OpenThread(uint access, bool inherit, uint thread);
        [DllImport("kernel32.dll")] static extern uint SuspendThread(IntPtr thread);
        [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
        [DllImport("shlwapi.dll", CharSet = CharSet.Unicode)] static extern int AssocQueryStringW(int flags, int kind, string association, string verb, StringBuilder text, ref uint size);
        [DllImport("shell32.dll", CharSet = CharSet.Unicode, PreserveSig = false)] static extern IEnumAssocHandlers SHAssocEnumHandlers(string extension, int filter);
        [DllImport("shell32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool ShellExecuteExW(ref ExecuteInfo info);
        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct ExecuteInfo {
            public int size; public uint mask; public IntPtr window; public string verb; public string file; public string parameters; public string directory; public int show;
            public IntPtr instance; public IntPtr list; public string className; public IntPtr classKey; public uint hotKey; public IntPtr icon; public IntPtr process;
        }
        static List<IntPtr> Windows(int process, string className) {
            var found = new List<IntPtr>();
            EnumWindows((window, data) => {
                uint owner; GetWindowThreadProcessId(window, out owner);
                var name = new StringBuilder(256); GetClassNameW(window, name, name.Capacity);
                if (owner == (uint)process && name.ToString() == className) found.Add(window);
                return true;
            }, IntPtr.Zero);
            return found;
        }
        // The dialog of this process that has the one button and not the other.
        static IntPtr Dialog(int process, int with, int without) {
            foreach (var window in Windows(process, "#32770"))
                if (IsWindowVisible(window) && GetDlgItem(window, with) != IntPtr.Zero && GetDlgItem(window, without) == IntPtr.Zero) return window;
            return IntPtr.Zero;
        }
        public static bool HasDialog(int process, int with, int without) { return Dialog(process, with, without) != IntPtr.Zero; }
        public static bool Press(int process, int with, int without, int button) {
            var window = Dialog(process, with, without);
            return window != IntPtr.Zero && PostMessageW(window, 0x0111, (IntPtr)button, GetDlgItem(window, button));
        }
        public static int CloseApp(int process) {
            var windows = Windows(process, "Tauri Window");
            foreach (var window in windows) PostMessageW(window, 0x0010, IntPtr.Zero, IntPtr.Zero);
            return windows.Count;
        }
        public static bool FreezeWindow(int process) {
            var windows = Windows(process, "Tauri Window");
            if (windows.Count != 1) return false;
            uint owner; var thread = OpenThread(2, false, GetWindowThreadProcessId(windows[0], out owner));
            if (thread == IntPtr.Zero) return false;
            try { return SuspendThread(thread) == 0; } finally { CloseHandle(thread); }
        }
        // The command that Windows would run for a PDF.
        public static string DefaultCommand() {
            uint size = 4096; var text = new StringBuilder((int)size);
            int result = AssocQueryStringW(0, 1, ".pdf", "open", text, ref size);
            if (result != 0) throw new Win32Exception(result, "Windows named no default app for PDF files.");
            return text.ToString();
        }
        // The "Open with" list as Windows makes it: program and shown name.
        public static string[] OpenWithList() {
            var list = new List<string>(); var handlers = SHAssocEnumHandlers(".pdf", 0);
            IAssocHandler handler; uint fetched;
            while (handlers.Next(1, out handler, out fetched) == 0 && fetched == 1) {
                string name, shown;
                if (handler.GetName(out name) == 0 && handler.GetUIName(out shown) == 0) list.Add(name + "|" + shown);
            }
            return list.ToArray();
        }
        // As Explorer does. With a class it opens with that app, without one with the default app.
        public static void Open(string file, string className) {
            var info = new ExecuteInfo { mask = 0x100 | 0x400 | (String.IsNullOrEmpty(className) ? 0u : 1u), verb = "open", file = file, className = className, show = 1 };
            info.size = Marshal.SizeOf(info);
            if (!ShellExecuteExW(ref info)) throw new Win32Exception(Marshal.GetLastWin32Error());
        }
    }
}
'@
}

function Wait-Until {
    param([Parameter(Mandatory = $true)][string]$What, [Parameter(Mandatory = $true)][scriptblock]$Condition, [int]$Seconds = 60)
    $end = [DateTime]::UtcNow.AddSeconds($Seconds)
    while (-not (& $Condition)) {
        if ([DateTime]::UtcNow -gt $end) { throw "Timed out: $What" }
        Start-Sleep -Milliseconds 100
    }
}

function Get-KeyLines {
    param([Parameter(Mandatory = $true)][Microsoft.Win32.RegistryKey]$Hive, [Parameter(Mandatory = $true)][string]$Path)
    $key = $Hive.OpenSubKey($Path)
    if ($null -eq $key) { return }
    try {
        "[$($Hive.Name)\$Path]"
        foreach ($name in $key.GetValueNames()) {
            $data = $key.GetValue($name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
            "[$($Hive.Name)\$Path] '$name' = $($key.GetValueKind($name)):$(@($data) -join ',')"
        }
        foreach ($child in $key.GetSubKeyNames()) { Get-KeyLines $Hive "$Path\$child" }
    } finally { $key.Dispose() }
}

# Everything that decides which app opens a PDF, and every key that carries the name of the app. Windows keeps its own list of
# recent apps beside UserChoice; only the choice itself is compared.
function Get-Snapshot {
    $user = [Microsoft.Win32.Registry]::CurrentUser
    $choice = 'Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.pdf'
    Get-KeyLines $user "$Classes\.pdf"
    Get-KeyLines $user "$choice\UserChoice"
    Get-KeyLines $user "$choice\UserChoiceLatest"
    Get-KeyLines ([Microsoft.Win32.Registry]::LocalMachine) "$Classes\.pdf"
    foreach ($parent in $Classes, "$Classes\Applications") {
        $key = $user.OpenSubKey($parent)
        if ($null -eq $key) { continue }
        try { foreach ($name in $key.GetSubKeyNames()) { if ($name -match 'pdf.?workstation') { Get-KeyLines $user "$parent\$name" } } } finally { $key.Dispose() }
    }
}

function Get-OwnCommand { '"{0}\pdf-workstation.exe" "%1"' -f $script:Root }

function Get-OwnValues {
    $key = "HKEY_CURRENT_USER\$Classes\$ProgId"
    "[$key] '' = String:PDF document"
    "[$key\DefaultIcon] '' = String:""$($script:Root)\pdf-workstation.exe"",0"
    "[$key\shell\open\command] '' = String:$(Get-OwnCommand)"
    "[HKEY_CURRENT_USER\$Classes\.pdf\OpenWithProgids] '$ProgId' = String:"
}

# Compares with the state before the install. Empty parent keys may stay behind; no value may be lost, changed or added but ours.
function Assert-Snapshot {
    param([Parameter(Mandatory = $true)][AllowEmptyCollection()][string[]]$Before, [Parameter(Mandatory = $true)][AllowEmptyCollection()][string[]]$Now, [Parameter(Mandatory = $true)][bool]$Installed, [Parameter(Mandatory = $true)][string]$Step)
    $key = "HKEY_CURRENT_USER\$Classes\$ProgId"
    $list = "HKEY_CURRENT_USER\$Classes\.pdf"
    $values = @(if ($Installed) { Get-OwnValues })
    $keys = @("[$list]", "[$list\OpenWithProgids]") + @(if ($Installed) { "[$key]", "[$key\DefaultIcon]", "[$key\shell]", "[$key\shell\open]", "[$key\shell\open\command]" })
    $lost = @($Before | Where-Object { $_ -cnotin $Now })
    $missing = @($values | Where-Object { $_ -cnotin $Now })
    $extra = @($Now | Where-Object { $_ -cnotin $Before -and $_ -cnotin $values -and $_ -cnotin $keys })
    if ($lost.Count -or $missing.Count -or $extra.Count) {
        throw ((@("The registry is not as expected: $Step") + @($lost | ForEach-Object { "lost: $_" }) + @($missing | ForEach-Object { "missing: $_" }) + @($extra | ForEach-Object { "extra: $_" })) -join "`n")
    }
}

function Assert-Installed {
    param([Parameter(Mandatory = $true)][AllowEmptyCollection()][string[]]$Before, [Parameter(Mandatory = $true)][string]$Default, [Parameter(Mandatory = $true)][string]$Step)
    $app = Join-Path $script:Root 'pdf-workstation.exe'
    if (-not (Test-Path -LiteralPath $UninstallKey) -or (Get-FileHash -LiteralPath $app -Algorithm SHA256).Hash -cne $script:AppHash) { throw "The installed app is not the one that was built: $Step" }
    Assert-Snapshot -Before $Before -Now @(Get-Snapshot) -Installed $true -Step $Step
    Assert-Default $Default $Step
    # The list that Windows itself makes, and the name in it.
    $own = @([OpenWithCheck.Native]::OpenWithList() | Where-Object { $_ -match 'pdf-workstation\.exe\|' })
    if ($own.Count -ne 1 -or $own[0] -ine "$app|PDF Workstation") { throw "Windows does not list the app once as PDF Workstation: $Step`n$($own -join "`n")" }
    Write-Output "OPEN_WITH ok: $Step"
}

function Assert-Default {
    param([Parameter(Mandatory = $true)][string]$Default, [Parameter(Mandatory = $true)][string]$Step)
    $now = [OpenWithCheck.Native]::DefaultCommand()
    if ($now -cne $Default) { throw "The default app for PDF files is not as expected: $Step`n$now" }
}

function Get-AppProcesses { @(Get-Process -Name 'pdf-workstation' -ErrorAction SilentlyContinue) }

function Start-Setup {
    param([Parameter(Mandatory = $true)][string]$Path, [Parameter(Mandatory = $true)][string]$Arguments)
    $info = [Diagnostics.ProcessStartInfo]::new($Path, $Arguments)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $env:RUNNER_TEMP
    return [Diagnostics.Process]::Start($info)
}

function Complete-Setup {
    param([Parameter(Mandatory = $true)][Diagnostics.Process]$Process, [Parameter(Mandatory = $true)][string]$What)
    try {
        if (-not $Process.WaitForExit(240000)) { $Process.Kill($true); throw "Did not end: $What" }
        if ($Process.ExitCode -ne 0) { throw "Ended with code $($Process.ExitCode): $What" }
    } finally { $Process.Dispose() }
}

function Invoke-Setup {
    param([Parameter(Mandatory = $true)][string]$Path, [Parameter(Mandatory = $true)][string]$Arguments)
    Complete-Setup (Start-Setup $Path $Arguments) $Arguments
}

function Invoke-Uninstall {
    param([Parameter(Mandatory = $true)][string]$Folder, [Parameter(Mandatory = $true)][string]$Arguments)
    $uninstaller = Join-Path $Folder 'uninstall.exe'
    $process = Start-Setup $uninstaller $Arguments
    $id = $process.Id
    Complete-Setup $process $Arguments
    # The uninstaller goes on in a copy of itself, started before it ends. The name of the copy differs between NSIS versions, so it
    # is found as the child of the first process. It ends after the entries are handled.
    $find = { @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $id" -ErrorAction Stop).Count }
    if ((& $find) -eq 0) { throw 'The copy of the uninstaller was not seen, so its end cannot be checked.' }
    Wait-Until 'the uninstaller ends' { (& $find) -eq 0 } 120
    if ((Test-Path -LiteralPath $uninstaller) -or (Test-Path -LiteralPath $UninstallKey)) { throw 'The uninstaller ended without removing itself and its entry.' }
    if (Test-Path -LiteralPath (Join-Path $Folder 'pdf-workstation.exe')) { throw 'The uninstaller left the program file.' }
}

function Invoke-Page {
    param([Parameter(Mandatory = $true)][string[]]$Arguments)
    & node (Join-Path $PSScriptRoot 'installed-app-page.mjs') $Arguments[0] $DebugPort @($Arguments | Select-Object -Skip 1)
    if ($LASTEXITCODE -ne 0) { throw "The installed app did not do as expected: $($Arguments[0])" }
}

function Assert-Tabs {
    param([Parameter(Mandatory = $true)][string[]]$Names)
    Invoke-Page (@('tabs') + $Names)
    if (@(Get-AppProcesses).Count -ne 1) { throw 'Not exactly one app is running.' }
}

function Close-App {
    $running = @(Get-AppProcesses)
    if ($running.Count -ne 1 -or [OpenWithCheck.Native]::CloseApp($running[0].Id) -ne 1) { throw 'Not exactly one app with one window is running.' }
    Wait-Until 'the app closes' { @(Get-AppProcesses).Count -eq 0 }
}

# The app is running, so the uninstaller asks. Cancel must leave the app and its entries.
function Invoke-CancelledUninstall {
    param([Parameter(Mandatory = $true)][string]$Path, [Parameter(Mandatory = $true)][string]$Folder)
    $process = Start-Setup $Path "_?=$Folder"
    try {
        # The pages of the uninstaller have a Back button (3), a question with OK (1) and Cancel (2) has not.
        Wait-Until 'the first page of the uninstaller' { [OpenWithCheck.Native]::HasDialog($process.Id, 3, 4) }
        if (-not [OpenWithCheck.Native]::Press($process.Id, 3, 4, 1)) { throw 'Could not press Uninstall.' }
        Wait-Until 'the question about the running app' { [OpenWithCheck.Native]::HasDialog($process.Id, 2, 3) }
        if (-not [OpenWithCheck.Native]::Press($process.Id, 2, 3, 2)) { throw 'Could not press Cancel.' }
        Wait-Until 'the question closes' { -not [OpenWithCheck.Native]::HasDialog($process.Id, 2, 3) }
        # Its own button works once the page has taken note of the cancel, so it is pressed until the uninstaller ends.
        Wait-Until 'the cancelled uninstaller ends' { [void][OpenWithCheck.Native]::Press($process.Id, 3, 4, 2); $process.WaitForExit(1000) }
        if ($process.ExitCode -eq 0) { throw 'The cancelled uninstall reported success.' }
    } finally { if (-not $process.HasExited) { $process.Kill($true) }; $process.Dispose() }
}

# A double-click while an update installs: the update ends well, if need be after a message, and the PDF opens or is named.
function Test-OpenDuringUpdate {
    param([Parameter(Mandatory = $true)][string]$Installer, [Parameter(Mandatory = $true)][string[]]$Files)
    [OpenWithCheck.Native]::Open($Files[0], $ProgId); Assert-Tabs ([IO.Path]::GetFileName($Files[0]))
    $process = Start-Setup $Installer '/P /UPDATE'
    Wait-Until 'the installer ends the running app' { @(Get-AppProcesses).Count -eq 0 } 120
    $named = $null
    try { [OpenWithCheck.Native]::Open($Files[1], $ProgId) } catch { $named = $_.Exception.GetBaseException().Message }
    if ($process.HasExited) { throw 'The installer had ended before the PDF was opened, so this case was not checked.' }
    if ($named) { Write-Output "Windows reported: $named" }
    # Abort (3), Retry (4), Ignore (5): a file of the app is in use.
    $script:asked = $false
    Wait-Until 'the installer ends or asks' { $script:asked = [OpenWithCheck.Native]::HasDialog($process.Id, 4, 2); $script:asked -or $process.HasExited } 240
    if (-not $named) { Assert-Tabs ([IO.Path]::GetFileName($Files[1])); Close-App }
    if ($script:asked) {
        Write-Output 'The installer asked, because a file was in use.'
        Wait-Until 'the installer goes on' { [void][OpenWithCheck.Native]::Press($process.Id, 4, 2, 4); $process.WaitForExit(1000) } 240
    }
    Complete-Setup $process 'update with a PDF opened meanwhile'
}

# Two real copies: the window of the first is frozen, so the second opens the file itself. The first one's recovery data stays as it is.
function Test-TwoCopies {
    param([Parameter(Mandatory = $true)][string]$File)
    $name = [IO.Path]::GetFileName($File)
    if (Test-Path -LiteralPath $Recovery) { Remove-Item -LiteralPath $Recovery -Recurse -Force }
    [OpenWithCheck.Native]::Open($File, $ProgId); Assert-Tabs $name
    foreach ($label in 'Organize pages', 'Rotate selected pages clockwise') { Invoke-Page 'press', $label }
    $read = { @(Get-ChildItem -LiteralPath $Recovery -Recurse -File -ErrorAction SilentlyContinue | Where-Object Length -gt 0 | ForEach-Object { "$($_.FullName) $((Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256 -ErrorAction SilentlyContinue)?.Hash)" }) }
    Wait-Until 'the edit is kept for recovery' { @(& $read).Count -gt 0 }
    $first = @(Get-AppProcesses)[0]
    Start-Sleep -Seconds 3
    $before = @(& $read)
    if (@($before | Where-Object { $_ -cmatch ' [A-F0-9]{64}$' }).Count -eq 0) { throw 'The recovery data cannot be read, so this case cannot be checked.' }
    if (-not [OpenWithCheck.Native]::FreezeWindow($first.Id)) { throw 'Could not freeze the first window.' }
    [OpenWithCheck.Native]::Open($File, $ProgId)
    Invoke-Page 'tabs', '--text', 'crash-recovery data that another window or copy of the app is using', $name
    if (@(Get-AppProcesses).Count -ne 2) { throw 'Not exactly two copies of the app are running.' }
    $now = @(& $read)
    if (@($before | Where-Object { $_ -cnotin $now }).Count) { throw 'The recovery data of the first copy changed.' }
    foreach ($process in Get-AppProcesses) { $process.Kill($true) }
    Wait-Until 'both copies end' { @(Get-AppProcesses).Count -eq 0 }
    Remove-Item -LiteralPath $Recovery -Recurse -Force
    Write-Output 'OPEN_WITH ok: two copies, no recovery offer and the data unchanged'
}

function Test-Scenario {
    param([Parameter(Mandatory = $true)][ValidateSet('another app is the default', 'our app is the default')][string]$Scenario, [Parameter(Mandatory = $true)][string]$Installer, [Parameter(Mandatory = $true)][string[]]$Files)
    $ours = $Scenario -ceq 'our app is the default'
    $names = @($Files | ForEach-Object { [IO.Path]::GetFileName($_) })
    $pdf = "HKEY_CURRENT_USER\$Classes\.pdf"
    $script:Root = $Folders[0]
    if (@($Folders | Where-Object { Test-Path -LiteralPath (Join-Path $_ 'pdf-workstation.exe') }).Count -or (Test-Path -LiteralPath $UninstallKey) -or @(Get-AppProcesses).Count -or (Test-Path -LiteralPath "HKCU:\$Classes\$ProgId")) { throw 'The machine is not fresh.' }

    [Microsoft.Win32.Registry]::SetValue("HKEY_CURRENT_USER\$Classes\$OtherProgId\shell\open\command", '', '"C:\Windows\System32\notepad.exe" "%1"')
    [Microsoft.Win32.Registry]::SetValue("$pdf\OpenWithProgids", $OtherProgId, '')
    [Microsoft.Win32.Registry]::SetValue($pdf, '', $OtherProgId)
    $before = @(Get-Snapshot)
    $default = '"C:\Windows\System32\notepad.exe" "%1"'
    Assert-Default $default 'before the install, so this case cannot be checked'
    Invoke-Setup $Installer "/S /D=$($Folders[0])"
    Assert-Installed $before $default "$Scenario, install"
    Invoke-Setup $Installer '/S'
    Assert-Installed $before $default "$Scenario, same version again"

    if ($ours) {
        [Microsoft.Win32.Registry]::SetValue($pdf, '', $ProgId)
        $before = @($before | ForEach-Object { if ($_ -ceq "[$pdf] '' = String:$OtherProgId") { "[$pdf] '' = String:$ProgId" } else { $_ } })
        $default = Get-OwnCommand
        Assert-Installed $before $default "$Scenario, chosen"
    }

    # Through the entry that was written, as Explorer does it: the second file goes to the window that is open.
    $class = if ($ours) { '' } else { $ProgId }
    [OpenWithCheck.Native]::Open($Files[0], $class); Assert-Tabs $names[0]
    [OpenWithCheck.Native]::Open($Files[1], $class); Assert-Tabs $names
    Close-App

    # An update has to write the entries again, not only leave them. These are the arguments of the updater, without the restart.
    [Microsoft.Win32.Registry]::SetValue("HKEY_CURRENT_USER\$Classes\$ProgId\shell\open\command", '', '"C:\old\pdf-workstation.exe" "%1"')
    # The build is the same, so the program file is changed first to see that it is replaced.
    [IO.File]::AppendAllText((Join-Path $Root 'pdf-workstation.exe'), 'old')
    Invoke-Setup $Installer '/P /UPDATE'
    Assert-Installed $before $default "$Scenario, update"

    # The start after an update gets the old arguments again. One of the files is gone by then.
    $gone = 'gone ' + [char]0x56F3 + '.pdf'
    $start = Start-Setup (Join-Path $Root 'pdf-workstation.exe') ('"{0}" "{1}" "{2}"' -f $Files[0], (Join-Path (Split-Path $Files[0]) $gone), $Files[1])
    $start.Dispose()
    Invoke-Page (@('tabs', '--text', $gone) + $names)
    Invoke-CancelledUninstall (Join-Path $Root 'uninstall.exe') $Root
    if (@(Get-AppProcesses).Count -ne 1) { throw 'The cancelled uninstall ended the app.' }
    Assert-Installed $before $default "$Scenario, cancelled uninstall"
    Close-App

    if (-not $ours) {
        Test-TwoCopies $Files[0]
        Test-OpenDuringUpdate $Installer $Files
        Assert-Installed $before $default 'a PDF opened during an update'

        Invoke-Uninstall $Root '/S /UPDATE'
        Assert-Snapshot -Before $before -Now @(Get-Snapshot) -Installed $true -Step 'uninstall as part of an update'
        Write-Output 'OPEN_WITH ok: uninstall as part of an update'

        # The entries belong to the last install. Removing the older folder leaves them.
        Invoke-Setup $Installer "/S /D=$($Folders[0])"
        Invoke-Setup $Installer "/S /D=$($Folders[1])"
        $script:Root = $Folders[1]
        Assert-Installed $before $default 'installed in a second folder'
        Invoke-Uninstall $Folders[0] '/S'
        Assert-Snapshot -Before $before -Now @(Get-Snapshot) -Installed $true -Step 'the older folder uninstalled'
        Write-Output 'OPEN_WITH ok: the older folder uninstalled'
    }

    Invoke-Uninstall $Root '/S'
    Assert-Snapshot -Before $before -Now @(Get-Snapshot) -Installed $false -Step "$Scenario, uninstall"
    if (-not $ours) { Assert-Default $default "$Scenario, uninstall" }
    # Another program still opens the PDF.
    if (@([OpenWithCheck.Native]::OpenWithList() | Where-Object { $_ -match 'pdf-workstation\.exe\|' }).Count) { throw 'Windows still lists the app after the uninstall.' }
    [OpenWithCheck.Native]::Open($Files[0], $OtherProgId)
    $find = { @(Get-CimInstance Win32_Process -Filter "Name = 'notepad.exe'" | Where-Object { ([string]$_.CommandLine).Contains($Files[0]) }) }
    Wait-Until 'the other program opens the PDF' { @(& $find).Count -eq 1 }
    foreach ($item in & $find) { Stop-Process -Id $item.ProcessId -Force }
    Write-Output "OPEN_WITH ok: $Scenario, uninstall"

    Remove-Item -LiteralPath "HKCU:\$Classes\$OtherProgId" -Recurse
    Remove-ItemProperty -LiteralPath "HKCU:\$Classes\.pdf\OpenWithProgids" -Name $OtherProgId
    Remove-ItemProperty -LiteralPath "HKCU:\$Classes\.pdf" -Name '(default)'
}

$proof = [IO.Path]::GetFullPath($ProofRoot)
$receipt = Get-Content -LiteralPath (Join-Path $proof 'installer-verification.json') -Raw -Encoding UTF8 | ConvertFrom-Json
if ($receipt.mode -cne 'unsigned-local-without-ocr' -or $receipt.sourceRevision -cne $SourceRevision) { throw 'The installer was not built from this source.' }
$installer = Join-Path $proof $receipt.installer.path
if ((Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash -cne $receipt.installer.sha256) { throw 'The installer is not the one that was built.' }
$AppHash = [string]$receipt.application.sha256

Initialize-Native
$folder = Join-Path $env:RUNNER_TEMP ('open with ' + [char]0x56F3)
[IO.Directory]::CreateDirectory($folder) | Out-Null
$files = @('first file.pdf', ('second ' + [char]0x010D + 'aj.pdf') | ForEach-Object { Join-Path $folder $_ })
foreach ($file in $files) { Copy-Item -LiteralPath (Join-Path $PSScriptRoot '..\src-tauri\resources\welcome.pdf') -Destination $file }
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$DebugPort --remote-debugging-address=127.0.0.1"

Test-Scenario 'another app is the default' $installer $files
Test-Scenario 'our app is the default' $installer $files
Write-Output 'OPEN_WITH all checks passed'
