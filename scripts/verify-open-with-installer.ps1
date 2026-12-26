# Installs, updates and uninstalls the app on a GitHub-hosted machine and compares the "Open with" entries (SM7 O-27 to O-30).
# It changes the registry of the current user, so it refuses to run anywhere else. A step that cannot be checked is an error.
# The machine is taken as it is: whatever opens a PDF before the install must open it after the install, an update and an uninstall.
# Not covered, to be done by hand: our app as the default where Windows keeps its own choice (UserChoice is protected, and is not worked
# around here), a double-click in Explorer, and the restart that the installer does itself, because the machine runs no Explorer shell.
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
        [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr window, EnumProc proc, IntPtr data);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageTimeoutW(IntPtr window, uint message, IntPtr size, StringBuilder text, uint flags, uint wait, out IntPtr result);
        [DllImport("shell32.dll")] static extern void SHChangeNotify(int change, uint flags, IntPtr first, IntPtr second);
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
        // Tells Windows that this script changed an association, as the installer does, and waits until it is passed on.
        public static void AssociationsChanged() { SHChangeNotify(0x08000000, 0x1000, IntPtr.Zero, IntPtr.Zero); }
        static string TextOf(IntPtr window) {
            var text = new StringBuilder(512); IntPtr result;
            SendMessageTimeoutW(window, 0x000D, (IntPtr)text.Capacity, text, 2, 500, out result);
            return text.ToString();
        }
        // The texts of the visible windows of a process, for the log of a failed case.
        public static string[] Texts(int process) {
            var list = new List<string>();
            EnumWindows((window, data) => {
                uint owner; GetWindowThreadProcessId(window, out owner);
                if (owner != (uint)process || !IsWindowVisible(window)) return true;
                var kind = new StringBuilder(256); GetClassNameW(window, kind, kind.Capacity);
                list.Add(TextOf(window) + " (" + kind + ")");
                EnumChildWindows(window, (child, more) => { var text = TextOf(child); if (text != "" && IsWindowVisible(child)) list.Add("  " + text); return true; }, IntPtr.Zero);
                return true;
            }, IntPtr.Zero);
            return list.ToArray();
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
    # The list that Windows itself makes, and the name in it. Windows may take a moment to renew it.
    Wait-Until "Windows lists the app once as PDF Workstation: $Step" { $own = @(Get-OwnListed); $own.Count -eq 1 -and $own[0] -ieq "$app|PDF Workstation" } 15
    Write-Output "OPEN_WITH ok: $Step"
}

function Get-OwnListed { [OpenWithCheck.Native]::OpenWithList() | Where-Object { $_ -match 'pdf-workstation\.exe\|' } }

function Assert-Default {
    param([Parameter(Mandatory = $true)][string]$Default, [Parameter(Mandatory = $true)][string]$Step)
    $now = [OpenWithCheck.Native]::DefaultCommand()
    if ($now -cne $Default) { throw "The default app for PDF files changed: $Step`nbefore: $Default`nnow: $now" }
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
    # is found as the child of the first process. It ends after the entries are handled. A copy that is not seen has ended already:
    # only a copy can remove uninstall.exe, which is checked next.
    Wait-Until 'the uninstaller ends' { @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $id" -ErrorAction Stop).Count -eq 0 } 120
    if ((Test-Path -LiteralPath $uninstaller) -or (Test-Path -LiteralPath $UninstallKey)) { throw 'The uninstaller ended without removing itself and its entry.' }
    if (Test-Path -LiteralPath (Join-Path $Folder 'pdf-workstation.exe')) { throw 'The uninstaller left the program file.' }
}

function Invoke-Page {
    param([Parameter(Mandatory = $true)][string[]]$Arguments, [int]$Port = $DebugPort)
    & node (Join-Path $PSScriptRoot 'installed-app-page.mjs') $Arguments[0] $Port @($Arguments | Select-Object -Skip 1)
    if ($LASTEXITCODE -ne 0) { throw "The installed app did not do as expected: $($Arguments[0])" }
}

function Assert-Tabs {
    param([Parameter(Mandatory = $true)][string[]]$Names)
    Invoke-Page (@('tabs') + $Names)
    if (@(Get-AppProcesses).Count -ne 1) { throw 'Not exactly one app is running.' }
}

# The page of the app ends a moment after the app, and a new one needs the same port.
function Wait-PortFree { Wait-Until 'the ports for the pages are free' { @(Get-NetTCPConnection -State Listen -LocalPort $DebugPort, ($DebugPort + 1) -ErrorAction SilentlyContinue).Count -eq 0 } }

# For the next start of the app.
function Set-DebugPort {
    param([Parameter(Mandatory = $true)][int]$Port)
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$Port --remote-debugging-address=127.0.0.1 --remote-allow-origins=* --disable-features=CalculateNativeWinOcclusion,msWebOOUI,msPdfOOUI,msSmartScreenProtection --disable-backgrounding-occluded-windows --disable-renderer-backgrounding"
}

function Close-App {
    $running = @(Get-AppProcesses)
    if ($running.Count -ne 1 -or [OpenWithCheck.Native]::CloseApp($running[0].Id) -ne 1) { throw 'Not exactly one app with one window is running.' }
    Wait-Until 'the app closes' { @(Get-AppProcesses).Count -eq 0 }
    Wait-PortFree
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
# The browser of the first may wait for its frozen window, so the second has to have a browser, and here a port, of its own.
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
    Set-DebugPort ($DebugPort + 1)
    [OpenWithCheck.Native]::Open($File, $ProgId)
    Invoke-Page @('tabs', '--text', 'crash-recovery data that another window or copy of the app is using', $name) ($DebugPort + 1)
    if (@(Get-AppProcesses).Count -ne 2) { throw 'Not exactly two copies of the app are running.' }
    $now = @(& $read)
    if (@($before | Where-Object { $_ -cnotin $now }).Count) { throw 'The recovery data of the first copy changed.' }
    foreach ($process in Get-AppProcesses) { $process.Kill($true) }
    Wait-Until 'both copies end' { @(Get-AppProcesses).Count -eq 0 }
    Remove-Item -LiteralPath $Recovery -Recurse -Force
    Write-Output 'OPEN_WITH ok: two copies, no recovery offer and the data unchanged'
}

function Set-PdfValue {
    param([Parameter(Mandatory = $true)][AllowNull()][AllowEmptyString()]$Name)
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("$Classes\.pdf")
    try { if ($null -eq $Name) { $key.DeleteValue('', $false) } else { $key.SetValue('', $Name) } } finally { $key.Dispose() }
    [OpenWithCheck.Native]::AssociationsChanged()
}

# Every case starts from the state in which the machine was found, also after a case that failed half way.
function Reset-Machine {
    $names = 'pdf-workstation', 'uninstall', 'Un*', [IO.Path]::GetFileNameWithoutExtension($Installer)
    Get-Process -Name $names -ErrorAction SilentlyContinue | Where-Object { $_.Path -and ($_.Path.StartsWith($env:LOCALAPPDATA, [StringComparison]::OrdinalIgnoreCase) -or $_.Path.StartsWith([IO.Path]::GetTempPath(), [StringComparison]::OrdinalIgnoreCase) -or $_.Path -ieq $Installer) } | Stop-Process -Force
    Wait-Until 'the app ends' { @(Get-AppProcesses).Count -eq 0 }
    Wait-PortFree
    foreach ($path in @($Folders) + $Recovery + $UninstallKey + "HKCU:\$Classes\$ProgId" + "HKCU:\$Classes\$OtherProgId") {
        # A program that was just ended can hold its files for a moment.
        Wait-Until "removed: $path" { if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Recurse -Force -ErrorAction SilentlyContinue }; -not (Test-Path -LiteralPath $path) } 30
    }
    $list = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("$Classes\.pdf\OpenWithProgids", $true)
    if ($null -ne $list) { try { foreach ($name in $ProgId, $OtherProgId) { $list.DeleteValue($name, $false) } } finally { $list.Dispose() } }
    Set-PdfValue $FoundValue
    Set-DebugPort $DebugPort
    $script:Root = $Folders[0]
}

# Another program in the list and in the value of .pdf. Both have to stay. Whether Windows uses that value is up to the machine.
function Add-OtherApp {
    [Microsoft.Win32.Registry]::SetValue("HKEY_CURRENT_USER\$Classes\$OtherProgId\shell\open\command", '', '"C:\Windows\System32\notepad.exe" "%1"')
    [Microsoft.Win32.Registry]::SetValue("HKEY_CURRENT_USER\$Classes\.pdf\OpenWithProgids", $OtherProgId, '')
    Set-PdfValue $OtherProgId
}

function Assert-Uninstalled {
    param([Parameter(Mandatory = $true)][string[]]$Before, [Parameter(Mandatory = $true)][AllowEmptyString()][string]$Default, [Parameter(Mandatory = $true)][string]$Step)
    Assert-Snapshot -Before $Before -Now @(Get-Snapshot) -Installed $false -Step $Step
    if ($Default) { Assert-Default $Default $Step }
    Wait-Until 'Windows no longer lists the app' { @(Get-OwnListed).Count -eq 0 } 15
    # Another program still opens the PDF.
    [OpenWithCheck.Native]::Open($Files[0], $OtherProgId)
    $find = { @(Get-CimInstance Win32_Process -Filter "Name = 'notepad.exe'" | Where-Object { ([string]$_.CommandLine).Contains([IO.Path]::GetFileName($Files[0])) }) }
    Wait-Until 'the other program opens the PDF' { @(& $find).Count -eq 1 }
    foreach ($item in & $find) { Stop-Process -Id $item.ProcessId -Force }
    Write-Output "OPEN_WITH ok: $Step"
}

function Test-Lifecycle {
    param([Parameter(Mandatory = $true)][bool]$Ours)
    $case = if ($Ours) { 'our app set as the default' } else { 'the default of the machine' }
    $names = @($Files | ForEach-Object { [IO.Path]::GetFileName($_) })
    Add-OtherApp
    $before = @(Get-Snapshot)
    $default = [OpenWithCheck.Native]::DefaultCommand()
    Invoke-Setup $Installer "/S /D=$($Folders[0])"
    Assert-Installed $before $default "$case, install"
    Invoke-Setup $Installer '/S'
    Assert-Installed $before $default "$case, same version again"

    $class = $ProgId
    if ($Ours) {
        $line = "[HKEY_CURRENT_USER\$Classes\.pdf] '' = String:"
        Set-PdfValue $ProgId
        $before = @($before | ForEach-Object { if ($_ -ceq "$line$OtherProgId") { "$line$ProgId" } else { $_ } })
        $now = [OpenWithCheck.Native]::DefaultCommand()
        if ($now -ceq (Get-OwnCommand)) { $class = ''; $default = $now }
        elseif ($now -ceq $default) { Write-Output "::warning::Windows keeps its own default app on this machine, so only the registry value is checked with our app as the default. Check the user's own choice by hand." }
        else { throw "Windows took an app that is neither ours nor the one before: $now" }
        Assert-Installed $before $default "$case, set"
    }

    # Through the entry that was written, as Explorer does it: the second file goes to the window that is open.
    [OpenWithCheck.Native]::Open($Files[0], $class); Assert-Tabs $names[0]
    [OpenWithCheck.Native]::Open($Files[1], $class); Assert-Tabs $names
    Close-App

    # An update has to write the entries again, not only leave them. These are the arguments of the updater, without the restart.
    [Microsoft.Win32.Registry]::SetValue("HKEY_CURRENT_USER\$Classes\$ProgId\shell\open\command", '', '"C:\old\pdf-workstation.exe" "%1"')
    # The build is the same, so the program file is changed first to see that it is replaced.
    [IO.File]::AppendAllText((Join-Path $Root 'pdf-workstation.exe'), 'old')
    Invoke-Setup $Installer '/P /UPDATE'
    Assert-Installed $before $default "$case, update"

    # The start after an update gets the old arguments again. One of the files is gone by then.
    $gone = 'gone ' + [char]0x56F3 + '.pdf'
    $start = Start-Setup (Join-Path $Root 'pdf-workstation.exe') ('"{0}" "{1}" "{2}"' -f $Files[0], (Join-Path (Split-Path $Files[0]) $gone), $Files[1])
    $start.Dispose()
    Invoke-Page (@('tabs', '--text', $gone) + $names)
    Invoke-CancelledUninstall (Join-Path $Root 'uninstall.exe') $Root
    if (@(Get-AppProcesses).Count -ne 1) { throw 'The cancelled uninstall ended the app.' }
    Assert-Installed $before $default "$case, cancelled uninstall"
    Close-App

    Invoke-Uninstall $Root '/S'
    # Where our app was the default, Windows chooses again.
    Assert-Uninstalled $before $(if ($class) { $default } else { '' }) "$case, uninstall"
}

function Test-Folders {
    Add-OtherApp
    $before = @(Get-Snapshot)
    $default = [OpenWithCheck.Native]::DefaultCommand()
    Invoke-Setup $Installer "/S /D=$($Folders[0])"
    Invoke-Uninstall $Folders[0] '/S /UPDATE'
    Assert-Snapshot -Before $before -Now @(Get-Snapshot) -Installed $true -Step 'uninstall as part of an update'
    Assert-Default $default 'uninstall as part of an update'
    Write-Output 'OPEN_WITH ok: uninstall as part of an update'

    # The entries belong to the last install. Removing the older folder leaves them.
    Invoke-Setup $Installer "/S /D=$($Folders[0])"
    Invoke-Setup $Installer "/S /D=$($Folders[1])"
    $script:Root = $Folders[1]
    Assert-Installed $before $default 'installed in a second folder'
    Invoke-Uninstall $Folders[0] '/S'
    Assert-Snapshot -Before $before -Now @(Get-Snapshot) -Installed $true -Step 'the older folder uninstalled'
    Assert-Default $default 'the older folder uninstalled'
    Write-Output 'OPEN_WITH ok: the older folder uninstalled'
    Invoke-Uninstall $Folders[1] '/S'
    Assert-Uninstalled $before $default 'the second folder uninstalled'
}

# A case that fails does not hide the others. The run fails at the end.
function Invoke-Case {
    param([Parameter(Mandatory = $true)][string]$Name, [Parameter(Mandatory = $true)][scriptblock]$Case)
    Write-Output "CASE $Name"
    try { Reset-Machine; & $Case } catch {
        $script:failed += $Name
        Write-Output "FAILED $Name`n$($_.Exception.Message)`n$($_.ScriptStackTrace)"
        foreach ($process in Get-Process -Name 'pdf-workstation', 'uninstall', 'Un*', ([IO.Path]::GetFileNameWithoutExtension($Installer)) -ErrorAction SilentlyContinue) {
            Write-Output "running: $($process.ProcessName) $($process.Id), answers: $($process.Responding)"
            [OpenWithCheck.Native]::Texts($process.Id) | Select-Object -First 30
        }
        foreach ($port in $DebugPort, ($DebugPort + 1)) { & node (Join-Path $PSScriptRoot 'installed-app-page.mjs') state $port }
    }
}

$proof = [IO.Path]::GetFullPath($ProofRoot)
$receipt = Get-Content -LiteralPath (Join-Path $proof 'installer-verification.json') -Raw -Encoding UTF8 | ConvertFrom-Json
if ($receipt.mode -cne 'unsigned-local-without-ocr' -or $receipt.sourceRevision -cne $SourceRevision) { throw 'The installer was not built from this source.' }
$Installer = [IO.Path]::GetFullPath((Join-Path $proof $receipt.installer.path))
if ((Get-FileHash -LiteralPath $Installer -Algorithm SHA256).Hash -cne $receipt.installer.sha256) { throw 'The installer is not the one that was built.' }
$AppHash = [string]$receipt.application.sha256

Initialize-Native
$folder = Join-Path $env:RUNNER_TEMP ('open with ' + [char]0x56F3)
[IO.Directory]::CreateDirectory($folder) | Out-Null
$Files = @('first file.pdf', ('second ' + [char]0x010D + 'aj.pdf') | ForEach-Object { Join-Path $folder $_ })
foreach ($file in $Files) { Copy-Item -LiteralPath (Join-Path $PSScriptRoot '..\src-tauri\resources\welcome.pdf') -Destination $file }

# The state in which the machine was found. Only traces of our own app would spoil the check.
if (@($Folders | Where-Object { Test-Path -LiteralPath $_ }).Count -or (Test-Path -LiteralPath $UninstallKey) -or (Test-Path -LiteralPath "HKCU:\$Classes\$ProgId") -or @(Get-AppProcesses).Count) { throw 'The app is on this machine already.' }
Wait-PortFree
$FoundValue = [Microsoft.Win32.Registry]::GetValue("HKEY_CURRENT_USER\$Classes\.pdf", '', $null)
Write-Output "Found: default app $([OpenWithCheck.Native]::DefaultCommand())"
Get-Snapshot | Where-Object { $_ -match "UserChoice.*'ProgId'|\\\.pdf\] '' " } | ForEach-Object { "Found: $_" }

$script:failed = @()
Invoke-Case 'install, update, cancelled uninstall, uninstall' { Test-Lifecycle $false }
Invoke-Case 'the same with our app set as the default' { Test-Lifecycle $true }
Invoke-Case 'an update and two folders' { Test-Folders }
Invoke-Case 'two copies' { Add-OtherApp; Invoke-Setup $Installer "/S /D=$($Folders[0])"; Test-TwoCopies $Files[0] }
Invoke-Case 'a PDF opened during an update' {
    Add-OtherApp
    $before = @(Get-Snapshot); $default = [OpenWithCheck.Native]::DefaultCommand()
    Invoke-Setup $Installer "/S /D=$($Folders[0])"
    Test-OpenDuringUpdate $Installer $Files
    Assert-Installed $before $default 'a PDF opened during an update'
}
if ($script:failed.Count) { throw "Failed: $($script:failed -join '; ')" }
Write-Output 'OPEN_WITH all checks passed'
