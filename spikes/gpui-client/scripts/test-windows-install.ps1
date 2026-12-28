#!/usr/bin/env pwsh
# Headless checks for the native Windows installer and the Windows hand-over
# protocol (#2660). Run on a disposable windows-2025 runner only: it installs
# and removes Koushi, creates synthetic data under %LOCALAPPDATA%, and writes
# synthetic Windows Credential Manager entries. Never uses production secrets.

[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)][string]$Installer,
  [Parameter(Mandatory = $true)][string]$TauriInstaller,
  [Parameter(Mandatory = $true)][string]$Version,
  [string]$ClientExe = 'target/release/koushi-gpui-client.exe',
  [string]$McpExe = 'target/release/koushi-mcp.exe',
  [string]$CliExe = 'target/release/koushi.exe'
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path

function Resolve-FullPath([string]$path) {
  if (-not [System.IO.Path]::IsPathRooted($path)) {
    $path = Join-Path (Get-Location).Path $path
  }
  return [System.IO.Path]::GetFullPath($path)
}

$installerPath = Resolve-FullPath $Installer
$tauriInstallerPath = Resolve-FullPath $TauriInstaller
$clientExePath = Resolve-FullPath $ClientExe
$mcpExePath = Resolve-FullPath $McpExe
$cliExePath = Resolve-FullPath $CliExe
foreach ($file in @($installerPath, $tauriInstallerPath, $clientExePath, $mcpExePath, $cliExePath)) {
  if (-not (Test-Path -LiteralPath $file)) { throw "missing file: $file" }
}

$uninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\Koushi'
$legacyKey = 'Software\Koushi\Koushi'
$installDir = Join-Path $env:LOCALAPPDATA 'Koushi'
$dataDir = Join-Path $env:LOCALAPPDATA 'koushi-desktop'
$desktopShortcut = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Koushi.lnk'
$startMenu = [Environment]::GetFolderPath('Programs')
$startMenuShortcut = Join-Path $startMenu 'Koushi.lnk'
$startMenuUninstall = Join-Path $startMenu 'Uninstall Koushi.lnk'
$schemes = @('com.github.shinaoka.koushi-matrix', 'koushi-desktop')
$credTargets = @(
  'koushi-desktop:credential-vault-key:v1.koushi-desktop',
  'koushi-desktop:saved-sessions:v1.koushi-desktop',
  'synthetic-account.koushi-desktop'
)
$credBlobs = @{
  'koushi-desktop:credential-vault-key:v1.koushi-desktop' = 'synthetic-vault-key-bytes'
  'koushi-desktop:saved-sessions:v1.koushi-desktop' = 'synthetic-saved-sessions'
  'synthetic-account.koushi-desktop' = 'synthetic-account-token'
}

function Assert([bool]$Condition, [string]$Message) {
  if (-not $Condition) { throw $Message }
}

function Wait-Until {
  param(
    [Parameter(Mandatory = $true)][scriptblock]$Condition,
    [int]$TimeoutSeconds = 30,
    [string]$What = 'condition'
  )
  $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
  while ((Get-Date) -lt $deadline) {
    $value = & $Condition
    if ($value) { return $value }
    Start-Sleep -Milliseconds 100
  }
  throw "timed out waiting for $What"
}

function Test-HkcuKey([string]$SubKey) {
  $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($SubKey, $false)
  if ($null -eq $key) { return $false }
  $key.Close()
  return $true
}

function Get-HkcuValue([string]$SubKey, [string]$Name) {
  $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($SubKey, $false)
  if ($null -eq $key) { return $null }
  try {
    return $key.GetValue($Name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
  } finally {
    $key.Close()
  }
}

function Start-ProcessEx {
  param(
    [Parameter(Mandatory = $true)][string]$FilePath,
    [string[]]$Arguments = @(),
    [int]$TimeoutSeconds = 0
  )
  $psi = [System.Diagnostics.ProcessStartInfo]::new()
  $psi.FileName = $FilePath
  $psi.UseShellExecute = $false
  $psi.WorkingDirectory = (Get-Location).Path
  foreach ($arg in $Arguments) { $psi.ArgumentList.Add([string]$arg) }
  $process = [System.Diagnostics.Process]::Start($psi)
  if ($TimeoutSeconds -gt 0) {
    if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
      try { $process.Kill() } catch {}
      throw "timed out after $TimeoutSeconds s: $FilePath"
    }
    $process.WaitForExit()
  }
  return $process
}

function Invoke-Installer {
  param(
    [Parameter(Mandatory = $true)][string]$Path,
    [string[]]$Arguments = @(),
    [int]$TimeoutSeconds = 300
  )
  $process = Start-ProcessEx -FilePath $Path -Arguments $Arguments -TimeoutSeconds $TimeoutSeconds
  if ($process.ExitCode -ne 0) {
    throw "$([System.IO.Path]::GetFileName($Path)) exited $($process.ExitCode)"
  }
}

# The helper is compiled with the .NET Framework compiler present on Windows.
$helperSource = @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

class KoushiTestHelper
{
    const uint WM_CLOSE = 0x0010;
    const uint WM_DESTROY = 0x0002;
    const uint WM_COPYDATA = 0x004A;
    const uint WS_POPUP = 0x80000000;
    const uint WS_EX_LAYERED = 0x00080000;
    const uint WS_EX_TRANSPARENT = 0x00000020;
    const uint WS_EX_TOOLWINDOW = 0x00000080;
    const uint WS_EX_NOACTIVATE = 0x08000000;
    const uint CRED_TYPE_GENERIC = 1;
    const uint CRED_PERSIST_ENTERPRISE = 3;
    const int ERROR_CLASS_ALREADY_EXISTS = 1410;
    const int ERROR_NOT_FOUND = 1168;
    const int ProcessCommandLineInformation = 60;
    const uint PROCESS_QUERY_LIMITED_INFORMATION = 0x1000;

    delegate IntPtr WndProc(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
    static WndProc wndProcDelegate;
    static string logPath;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct WNDCLASSEX
    {
        public uint cbSize;
        public uint style;
        public WndProc lpfnWndProc;
        public int cbClsExtra;
        public int cbWndExtra;
        public IntPtr hInstance;
        public IntPtr hIcon;
        public IntPtr hCursor;
        public IntPtr hbrBackground;
        public string lpszMenuName;
        public string lpszClassName;
        public IntPtr hIconSm;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct MSG
    {
        public IntPtr hwnd;
        public uint message;
        public IntPtr wParam;
        public IntPtr lParam;
        public uint time;
        public int ptX;
        public int ptY;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct COPYDATASTRUCT
    {
        public IntPtr dwData;
        public uint cbData;
        public IntPtr lpData;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct FILETIME
    {
        public uint Low;
        public uint High;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct CREDENTIAL
    {
        public uint Flags;
        public uint Type;
        public string TargetName;
        public string Comment;
        public FILETIME LastWritten;
        public uint CredentialBlobSize;
        public IntPtr CredentialBlob;
        public uint Persist;
        public uint AttributeCount;
        public IntPtr Attributes;
        public string TargetAlias;
        public string UserName;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct UNICODE_STRING
    {
        public ushort Length;
        public ushort MaximumLength;
        public IntPtr Buffer;
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, EntryPoint = "GetModuleHandleW")]
    static extern IntPtr GetModuleHandleW(string name);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, EntryPoint = "CreateMutexW", SetLastError = true)]
    static extern IntPtr CreateMutexW(IntPtr attrs, bool initialOwner, string name);

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool CloseHandle(IntPtr handle);

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern IntPtr OpenProcess(uint access, bool inherit, int pid);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "RegisterClassExW", SetLastError = true)]
    static extern ushort RegisterClassExW(ref WNDCLASSEX wc);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "CreateWindowExW", SetLastError = true)]
    static extern IntPtr CreateWindowExW(uint exStyle, string className, string windowName, uint style,
        int x, int y, int width, int height, IntPtr parent, IntPtr menu, IntPtr instance, IntPtr param);

    [DllImport("user32.dll", EntryPoint = "DefWindowProcW")]
    static extern IntPtr DefWindowProcW(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll", EntryPoint = "GetMessageW")]
    static extern int GetMessageW(out MSG msg, IntPtr hWnd, uint min, uint max);

    [DllImport("user32.dll")]
    static extern bool TranslateMessage(ref MSG msg);

    [DllImport("user32.dll", EntryPoint = "DispatchMessageW")]
    static extern IntPtr DispatchMessageW(ref MSG msg);

    [DllImport("user32.dll")]
    static extern void PostQuitMessage(int code);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "FindWindowW")]
    static extern IntPtr FindWindowW(string className, string windowName);

    [DllImport("user32.dll", EntryPoint = "PostMessageW")]
    static extern bool PostMessageW(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);

    [DllImport("ntdll.dll")]
    static extern int NtQueryInformationProcess(IntPtr process, int infoClass, IntPtr buffer, int length, out int returnLength);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, EntryPoint = "CredWriteW", SetLastError = true)]
    static extern bool CredWriteW(ref CREDENTIAL cred, uint flags);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, EntryPoint = "CredReadW", SetLastError = true)]
    static extern bool CredReadW(string target, uint type, uint flags, out IntPtr cred);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, EntryPoint = "CredDeleteW", SetLastError = true)]
    static extern bool CredDeleteW(string target, uint type, uint flags);

    [DllImport("advapi32.dll")]
    static extern void CredFree(IntPtr buffer);

    static void Log(string line)
    {
        File.AppendAllText(logPath, line + "\n", new UTF8Encoding(false));
    }

    static Dictionary<string, string> Options(string[] args)
    {
        Dictionary<string, string> options = new Dictionary<string, string>();
        for (int i = 1; i + 1 < args.Length; i++)
        {
            if (args[i].StartsWith("--"))
            {
                options[args[i]] = args[i + 1];
                i++;
            }
        }
        return options;
    }

    static IntPtr WindowProc(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam)
    {
        if (msg == WM_COPYDATA)
        {
            COPYDATASTRUCT data = (COPYDATASTRUCT)Marshal.PtrToStructure(lParam, typeof(COPYDATASTRUCT));
            int length = (int)data.cbData;
            byte[] bytes = new byte[length];
            if (length > 0 && data.lpData != IntPtr.Zero)
            {
                Marshal.Copy(data.lpData, bytes, 0, length);
            }
            string text = Encoding.UTF8.GetString(bytes);
            bool hasReturn = text.IndexOf("com.github.shinaoka.koushi-matrix:", StringComparison.Ordinal) >= 0
                || text.IndexOf("callback", StringComparison.Ordinal) >= 0;
            byte[] expected = Encoding.ASCII.GetBytes("|koushi\0");
            bool isShow = length == expected.Length;
            if (isShow)
            {
                for (int i = 0; i < length; i++)
                {
                    if (bytes[i] != expected[i]) { isShow = false; break; }
                }
            }
            Log("copydata dwData=" + data.dwData.ToInt64() + " length=" + length
                + " show=" + (isShow ? "1" : "0") + " return=" + (hasReturn ? "1" : "0"));
            return new IntPtr(1);
        }
        if (msg == WM_CLOSE)
        {
            Log("close");
            PostQuitMessage(0);
            return IntPtr.Zero;
        }
        if (msg == WM_DESTROY)
        {
            PostQuitMessage(0);
            return IntPtr.Zero;
        }
        return DefWindowProcW(hWnd, msg, wParam, lParam);
    }

    static int Peer(Dictionary<string, string> options)
    {
        string mode = options.ContainsKey("--mode") ? options["--mode"] : "native";
        logPath = options["--log"];
        string identifier = "chat.koushi.desktop";
        IntPtr mutex = CreateMutexW(IntPtr.Zero, false, identifier + "-sim");
        if (mutex == IntPtr.Zero)
        {
            Log("error mutex=" + Marshal.GetLastWin32Error());
            return 3;
        }
        wndProcDelegate = new WndProc(WindowProc);
        WNDCLASSEX wc = new WNDCLASSEX();
        wc.cbSize = (uint)Marshal.SizeOf(typeof(WNDCLASSEX));
        wc.lpfnWndProc = wndProcDelegate;
        wc.hInstance = GetModuleHandleW(null);
        wc.lpszClassName = identifier + "-sic";
        ushort atom = RegisterClassExW(ref wc);
        if (atom == 0)
        {
            int error = Marshal.GetLastWin32Error();
            if (error != ERROR_CLASS_ALREADY_EXISTS)
            {
                Log("error class=" + error);
                return 4;
            }
        }
        uint exStyle = mode == "tauri"
            ? (WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)
            : (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE);
        IntPtr window = CreateWindowExW(exStyle, identifier + "-sic", identifier + "-siw", WS_POPUP,
            0, 0, 0, 0, IntPtr.Zero, IntPtr.Zero, GetModuleHandleW(null), IntPtr.Zero);
        if (window == IntPtr.Zero)
        {
            Log("error window=" + Marshal.GetLastWin32Error());
            return 5;
        }
        Log("ready mode=" + mode);
        MSG msg;
        while (GetMessageW(out msg, IntPtr.Zero, 0, 0) > 0)
        {
            TranslateMessage(ref msg);
            DispatchMessageW(ref msg);
        }
        return 0;
    }

    static int Dismiss(Dictionary<string, string> options)
    {
        string title = options.ContainsKey("--title") ? options["--title"] : "Koushi";
        string stop = options["--stop"];
        logPath = options["--log"];
        DateTime deadline = DateTime.UtcNow.AddSeconds(120);
        while (!File.Exists(stop) && DateTime.UtcNow < deadline)
        {
            IntPtr window = FindWindowW("#32770", title);
            if (window != IntPtr.Zero)
            {
                PostMessageW(window, WM_CLOSE, IntPtr.Zero, IntPtr.Zero);
                Log("dismissed");
                Thread.Sleep(50);
            }
            else
            {
                Thread.Sleep(20);
            }
        }
        return 0;
    }

    static byte[] ReadExact(NetworkStream stream, int count)
    {
        byte[] buffer = new byte[count];
        int got = 0;
        while (got < count)
        {
            int n = stream.Read(buffer, got, count - got);
            if (n <= 0) { return null; }
            got += n;
        }
        return buffer;
    }

    static string GetCommandLine(int pid)
    {
        IntPtr handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
        if (handle == IntPtr.Zero) { return null; }
        try
        {
            int capacity = 8192;
            IntPtr buffer = Marshal.AllocHGlobal(capacity);
            try
            {
                int returned = 0;
                int status = NtQueryInformationProcess(handle, ProcessCommandLineInformation, buffer, capacity, out returned);
                if (status != 0) { return null; }
                UNICODE_STRING text = (UNICODE_STRING)Marshal.PtrToStructure(buffer, typeof(UNICODE_STRING));
                if (text.Buffer == IntPtr.Zero || text.Length == 0) { return null; }
                return Marshal.PtrToStringUni(text.Buffer, text.Length / 2);
            }
            finally
            {
                Marshal.FreeHGlobal(buffer);
            }
        }
        finally
        {
            CloseHandle(handle);
        }
    }

    static List<string> CommandLines(string processName)
    {
        List<string> result = new List<string>();
        Process[] processes = Process.GetProcessesByName(processName);
        foreach (Process process in processes)
        {
            try
            {
                string commandLine = GetCommandLine(process.Id);
                if (!string.IsNullOrEmpty(commandLine)) { result.Add(commandLine); }
            }
            catch
            {
            }
            process.Dispose();
        }
        return result;
    }

    static int QuitServer(Dictionary<string, string> options)
    {
        logPath = options["--log"];
        string dataDir = options["--data-dir"];
        string readyPath = options["--ready"];
        Directory.CreateDirectory(dataDir);
        TcpListener listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        int port = ((IPEndPoint)listener.LocalEndpoint).Port;
        string word = new string('k', 32);
        File.WriteAllText(Path.Combine(dataDir, "window.port"), port.ToString() + " " + word, new ASCIIEncoding());
        File.WriteAllText(readyPath, "ready", new ASCIIEncoding());
        Log("ready port=" + port);
        try
        {
            TcpClient client = null;
            DateTime deadline = DateTime.UtcNow.AddSeconds(120);
            while (DateTime.UtcNow < deadline)
            {
                if (listener.Pending())
                {
                    client = listener.AcceptTcpClient();
                    break;
                }
                Thread.Sleep(10);
            }
            if (client == null)
            {
                Log("timeout accept");
                return 2;
            }
            try
            {
                NetworkStream stream = client.GetStream();
                stream.ReadTimeout = 5000;
                stream.WriteTimeout = 5000;
                byte[] said = ReadExact(stream, 32);
                if (said == null || Encoding.ASCII.GetString(said) != word)
                {
                    Log("word=bad");
                    return 3;
                }
                Log("word=ok");
                List<string> found = new List<string>();
                for (int attempt = 0; attempt < 20; attempt++)
                {
                    found = CommandLines("koushi-desktop");
                    bool hasQuit = false;
                    foreach (string line in found)
                    {
                        if (line.IndexOf("--quit", StringComparison.Ordinal) >= 0) { hasQuit = true; }
                    }
                    if (hasQuit) { break; }
                    Thread.Sleep(10);
                }
                foreach (string line in found) { Log("cmdline=" + line); }
                stream.WriteByte((byte)'1');
                stream.Flush();
                byte[] countBytes = ReadExact(stream, 4);
                if (countBytes == null)
                {
                    Log("request=missing");
                    return 4;
                }
                uint count = ((uint)countBytes[0] << 24) | ((uint)countBytes[1] << 16)
                    | ((uint)countBytes[2] << 8) | (uint)countBytes[3];
                Log("request=" + (count == uint.MaxValue ? "quit" : count.ToString()));
                stream.WriteByte((byte)'1');
                stream.Flush();
            }
            finally
            {
                client.Close();
            }
            bool gone = false;
            for (int i = 0; i < 50; i++)
            {
                Process[] processes = Process.GetProcessesByName("koushi-desktop");
                if (processes.Length == 0) { gone = true; break; }
                foreach (Process process in processes) { process.Dispose(); }
                Thread.Sleep(100);
            }
            Log("client_exited=" + (gone ? "1" : "0"));
            return gone ? 0 : 5;
        }
        finally
        {
            listener.Stop();
        }
    }

    static int CredWriteCommand(Dictionary<string, string> options)
    {
        string target = options["--target"];
        byte[] blob = Convert.FromBase64String(options["--blob"]);
        IntPtr blobPointer = Marshal.AllocHGlobal(blob.Length);
        try
        {
            Marshal.Copy(blob, 0, blobPointer, blob.Length);
            CREDENTIAL credential = new CREDENTIAL();
            credential.Type = CRED_TYPE_GENERIC;
            credential.TargetName = target;
            credential.Comment = "koushi-windows-ci";
            credential.CredentialBlobSize = (uint)blob.Length;
            credential.CredentialBlob = blobPointer;
            credential.Persist = CRED_PERSIST_ENTERPRISE;
            credential.UserName = "synthetic";
            if (!CredWriteW(ref credential, 0)) { return 2; }
            return 0;
        }
        finally
        {
            Marshal.FreeHGlobal(blobPointer);
        }
    }

    static int CredReadCommand(Dictionary<string, string> options)
    {
        string target = options["--target"];
        string outPath = options["--out"];
        IntPtr pointer;
        if (!CredReadW(target, CRED_TYPE_GENERIC, 0, out pointer))
        {
            int error = Marshal.GetLastWin32Error();
            return error == ERROR_NOT_FOUND ? 1 : 2;
        }
        try
        {
            CREDENTIAL credential = (CREDENTIAL)Marshal.PtrToStructure(pointer, typeof(CREDENTIAL));
            byte[] blob = new byte[credential.CredentialBlobSize];
            if (blob.Length > 0)
            {
                Marshal.Copy(credential.CredentialBlob, blob, 0, blob.Length);
            }
            File.WriteAllBytes(outPath, blob);
            return 0;
        }
        finally
        {
            CredFree(pointer);
        }
    }

    static int CredDeleteCommand(Dictionary<string, string> options)
    {
        string target = options["--target"];
        if (!CredDeleteW(target, CRED_TYPE_GENERIC, 0))
        {
            int error = Marshal.GetLastWin32Error();
            if (error != ERROR_NOT_FOUND) { return 2; }
        }
        return 0;
    }

    static int Main(string[] args)
    {
        if (args.Length == 0) { return 2; }
        Dictionary<string, string> options = Options(args);
        switch (args[0])
        {
            case "peer": return Peer(options);
            case "dismiss": return Dismiss(options);
            case "quit-server": return QuitServer(options);
            case "cred-write": return CredWriteCommand(options);
            case "cred-read": return CredReadCommand(options);
            case "cred-delete": return CredDeleteCommand(options);
            default: return 2;
        }
    }
}
'@

$work = Join-Path $env:RUNNER_TEMP 'koushi-windows-install'
if (Test-Path -LiteralPath $work) {
  Remove-Item -LiteralPath $work -Recurse -Force
}
New-Item -ItemType Directory -Path $work | Out-Null

$cscCandidates = @(
  (Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'),
  (Join-Path $env:WINDIR 'Microsoft.NET\Framework\v4.0.30319\csc.exe')
)
$csc = $cscCandidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $csc) { throw 'no .NET Framework csc.exe found' }
$helperSourcePath = Join-Path $work 'KoushiTestHelper.cs'
$helperExe = Join-Path $work 'KoushiTestHelper.exe'
[System.IO.File]::WriteAllText($helperSourcePath, $helperSource, [System.Text.UTF8Encoding]::new($false))
& $csc /nologo /target:winexe "/out:$helperExe" $helperSourcePath
if ($LASTEXITCODE -ne 0) { throw "csc failed with $LASTEXITCODE" }

$script:startedPids = @()
$script:createdCredTargets = @()

function Stop-StartedProcess([int]$ProcessId) {
  try {
    $process = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
    if ($null -ne $process) {
      Stop-Process -Id $ProcessId -Force -ErrorAction SilentlyContinue
      $process.WaitForExit(5000) | Out-Null
    }
  } catch {
  }
  $script:startedPids = @($script:startedPids | Where-Object { $_ -ne $ProcessId })
}

function Start-Peer([string]$Mode, [string]$Label) {
  $dir = Join-Path $work ("peer-" + $Label)
  New-Item -ItemType Directory -Path $dir -Force | Out-Null
  $exe = Join-Path $dir 'koushi-desktop.exe'
  Copy-Item -LiteralPath $helperExe -Destination $exe -Force
  $log = Join-Path $dir 'peer.log'
  $process = Start-ProcessEx -FilePath $exe -Arguments @('peer', '--mode', $Mode, '--log', $log)
  $script:startedPids += $process.Id
  Wait-Until {
    (Test-Path -LiteralPath $log) -and
      ((Get-Content -LiteralPath $log -Raw) -match '(?m)^ready')
  } 30 "peer $Label ready" | Out-Null
  return @{ Process = $process; Log = $log; Exe = $exe }
}

function Stop-Peer($Peer) {
  if ($null -eq $Peer) { return }
  if ($null -ne $Peer.Process) {
    Stop-StartedProcess $Peer.Process.Id
  }
}

function Assert-PeerOnlyShow([string]$LogPath, [string]$Label) {
  $lines = @(Get-Content -LiteralPath $LogPath | Where-Object { $_ -like 'copydata *' })
  Assert ($lines.Count -eq 1) "${Label}: expected one WM_COPYDATA, got $($lines.Count): $($lines -join '; ')"
  Assert ($lines[0] -eq 'copydata dwData=1542 length=8 show=1 return=0') "${Label}: unexpected WM_COPYDATA: $($lines[0])"
}

function Start-Official([string[]]$Arguments, [int]$TimeoutSeconds = 60) {
  $process = Start-ProcessEx -FilePath (Join-Path $installDir 'koushi-desktop.exe') -Arguments $Arguments -TimeoutSeconds $TimeoutSeconds
  return $process.ExitCode
}

function Assert-Installed([string]$Label, [switch]$ExactFiles) {
  Assert (Test-Path -LiteralPath $installDir) "${Label}: install dir missing"
  foreach ($name in @('koushi-desktop.exe', 'koushi-mcp.exe', 'koushi.exe', 'uninstall.exe')) {
    Assert (Test-Path -LiteralPath (Join-Path $installDir $name)) "${Label}: missing $name"
  }
  Assert ((Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $installDir 'koushi-desktop.exe')).Hash.ToLower() -eq (Get-FileHash -Algorithm SHA256 -LiteralPath $clientExePath).Hash.ToLower()) "${Label}: installed client differs from build"
  Assert ((Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $installDir 'koushi-mcp.exe')).Hash.ToLower() -eq (Get-FileHash -Algorithm SHA256 -LiteralPath $mcpExePath).Hash.ToLower()) "${Label}: installed koushi-mcp.exe differs from build"
  Assert ((Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $installDir 'koushi.exe')).Hash.ToLower() -eq (Get-FileHash -Algorithm SHA256 -LiteralPath $cliExePath).Hash.ToLower()) "${Label}: installed koushi.exe differs from build"

  $names = @(Get-ChildItem -LiteralPath $installDir -Force | ForEach-Object { $_.Name } | Sort-Object)
  if ($ExactFiles) {
    $expected = @('koushi-desktop.exe', 'koushi-mcp.exe', 'koushi.exe', 'uninstall.exe') | Sort-Object
    Assert (($names -join ',') -eq ($expected -join ',')) "${Label}: unexpected files in install dir: $($names -join ',')"
  }
  $webviewFiles = @($names | Where-Object { $_ -match 'WebView2' })
  Assert ($webviewFiles.Count -eq 0) "${Label}: WebView2 files in install dir: $($webviewFiles -join ',')"

  Assert (Test-HkcuKey $uninstallKey) "${Label}: uninstall key missing"
  Assert ((Get-HkcuValue $uninstallKey 'DisplayName') -eq 'Koushi') "${Label}: DisplayName wrong"
  Assert ((Get-HkcuValue $uninstallKey 'DisplayVersion') -eq $Version) "${Label}: DisplayVersion wrong: $(Get-HkcuValue $uninstallKey 'DisplayVersion')"
  Assert ((Get-HkcuValue $uninstallKey 'Publisher') -eq 'Koushi contributors') "${Label}: Publisher wrong"
  Assert ((Get-HkcuValue $uninstallKey 'InstallLocation') -eq $installDir) "${Label}: InstallLocation wrong: $(Get-HkcuValue $uninstallKey 'InstallLocation')"
  Assert ((Get-HkcuValue $uninstallKey 'DisplayIcon') -eq ((Join-Path $installDir 'koushi-desktop.exe') + ',0')) "${Label}: DisplayIcon wrong"
  Assert ((Get-HkcuValue $uninstallKey 'UninstallString') -eq ('"' + (Join-Path $installDir 'uninstall.exe') + '"')) "${Label}: UninstallString wrong"
  Assert ((Get-HkcuValue $uninstallKey 'QuietUninstallString') -eq ('"' + (Join-Path $installDir 'uninstall.exe') + '" /S')) "${Label}: QuietUninstallString wrong"
  Assert ((Get-HkcuValue $uninstallKey 'NoModify') -eq 1) "${Label}: NoModify wrong"
  Assert ((Get-HkcuValue $uninstallKey 'NoRepair') -eq 1) "${Label}: NoRepair wrong"
  Assert ((Get-HkcuValue $legacyKey 'InstallDir') -eq $installDir) "${Label}: legacy InstallDir wrong"

  foreach ($scheme in $schemes) {
    $base = "Software\Classes\$scheme"
    Assert (Test-HkcuKey $base) "${Label}: scheme key missing: $scheme"
    Assert ((Get-HkcuValue $base '') -eq 'URL:chat.koushi.desktop protocol') "${Label}: scheme default value wrong: $scheme"
    Assert ((Get-HkcuValue $base 'URL Protocol') -eq '') "${Label}: URL Protocol missing: $scheme"
    Assert ((Get-HkcuValue "$base\DefaultIcon" '') -eq ((Join-Path $installDir 'koushi-desktop.exe') + ',0')) "${Label}: DefaultIcon wrong: $scheme"
    Assert ((Get-HkcuValue "$base\shell\open\command" '') -eq ('"' + (Join-Path $installDir 'koushi-desktop.exe') + '" "%1"')) "${Label}: scheme command wrong: $scheme"
  }

  Assert (Test-Path -LiteralPath $desktopShortcut) "${Label}: desktop shortcut missing"
  Assert (Test-Path -LiteralPath $startMenuShortcut) "${Label}: Start Menu shortcut missing"
  Assert (Test-Path -LiteralPath $startMenuUninstall) "${Label}: uninstall shortcut missing"
  $shell = New-Object -ComObject WScript.Shell
  Assert ($shell.CreateShortcut($desktopShortcut).TargetPath -eq (Join-Path $installDir 'koushi-desktop.exe')) "${Label}: desktop shortcut target wrong"
  Assert ($shell.CreateShortcut($startMenuShortcut).TargetPath -eq (Join-Path $installDir 'koushi-desktop.exe')) "${Label}: Start Menu shortcut target wrong"
  Assert ($shell.CreateShortcut($startMenuUninstall).TargetPath -eq (Join-Path $installDir 'uninstall.exe')) "${Label}: uninstall shortcut target wrong"
}

function Assert-NoWebView2([string]$Label) {
  $bytes = [System.IO.File]::ReadAllBytes((Join-Path $installDir 'koushi-desktop.exe'))
  $ascii = [System.Text.Encoding]::ASCII.GetString($bytes)
  Assert ($ascii.IndexOf('WebView2', [System.StringComparison]::OrdinalIgnoreCase) -lt 0) "${Label}: client binary mentions WebView2"
  $utf16 = [System.Text.Encoding]::Unicode.GetString($bytes)
  Assert ($utf16.IndexOf('WebView2', [System.StringComparison]::OrdinalIgnoreCase) -lt 0) "${Label}: client binary mentions WebView2 in UTF-16"
  if ($bytes.Length -gt 1) {
    $utf16Odd = [System.Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1)
    Assert ($utf16Odd.IndexOf('WebView2', [System.StringComparison]::OrdinalIgnoreCase) -lt 0) "${Label}: client binary mentions WebView2 in UTF-16 at an odd offset"
  }
}

function Assert-Removed([string]$Label) {
  Wait-Until {
    (-not (Test-HkcuKey $uninstallKey)) -and
      (-not (Test-HkcuKey $legacyKey)) -and
      (-not (Test-Path -LiteralPath $installDir)) -and
      (-not (Test-HkcuKey 'Software\Classes\com.github.shinaoka.koushi-matrix')) -and
      (-not (Test-HkcuKey 'Software\Classes\koushi-desktop')) -and
      (-not (Test-Path -LiteralPath $desktopShortcut)) -and
      (-not (Test-Path -LiteralPath $startMenuShortcut)) -and
      (-not (Test-Path -LiteralPath $startMenuUninstall))
  } 30 "${Label}: uninstall did not remove everything" | Out-Null
}

function New-DataMarkers {
  $files = @{
    'settings\settings.json' = '{"appearance":{"theme":"dark"},"synthetic":"windows-ci"}'
    'accounts\v2\synthetic\account.json' = '{"synthetic":true}'
    'credentials\credentials.v1.enc' = 'synthetic-credential-vault'
  }
  $hashes = @{}
  foreach ($relative in $files.Keys) {
    $path = Join-Path $dataDir $relative
    New-Item -ItemType Directory -Path (Split-Path -Parent $path) -Force | Out-Null
    [System.IO.File]::WriteAllText($path, $files[$relative], [System.Text.UTF8Encoding]::new($false))
    $hashes[$relative] = (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLower()
  }
  return $hashes
}

function Assert-DataMarkers([hashtable]$Hashes, [string]$Label) {
  foreach ($relative in $Hashes.Keys) {
    $path = Join-Path $dataDir $relative
    Assert (Test-Path -LiteralPath $path) "${Label}: data file missing: $relative"
    Assert ((Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLower() -eq $Hashes[$relative]) "${Label}: data file changed: $relative"
  }
}

function New-TestCredentials {
  foreach ($target in $credTargets) {
    $probe = Join-Path $work ("cred-probe-" + [guid]::NewGuid().ToString() + '.bin')
    $probeProcess = Start-ProcessEx -FilePath $helperExe -Arguments @('cred-read', '--target', $target, '--out', $probe) -TimeoutSeconds 30
    Assert ($probeProcess.ExitCode -eq 1) "refusing: credential already exists: $target"
    $blob = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($credBlobs[$target]))
    $writeProcess = Start-ProcessEx -FilePath $helperExe -Arguments @('cred-write', '--target', $target, '--blob', $blob) -TimeoutSeconds 30
    Assert ($writeProcess.ExitCode -eq 0) "credential write failed: $target (exit $($writeProcess.ExitCode))"
    $script:createdCredTargets += $target
  }
}

function Assert-TestCredentials([string]$Label) {
  foreach ($target in $credTargets) {
    $out = Join-Path $work ("cred-read-" + [guid]::NewGuid().ToString() + '.bin')
    $process = Start-ProcessEx -FilePath $helperExe -Arguments @('cred-read', '--target', $target, '--out', $out) -TimeoutSeconds 30
    Assert ($process.ExitCode -eq 0) "${Label}: credential missing: $target (exit $($process.ExitCode))"
    $actual = [Convert]::ToBase64String([System.IO.File]::ReadAllBytes($out))
    $expected = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($credBlobs[$target]))
    Assert ($actual -eq $expected) "${Label}: credential changed: $target"
  }
}

function Remove-TestCredentials {
  if (-not (Test-Path -LiteralPath $helperExe)) { return }
  foreach ($target in @($script:createdCredTargets)) {
    try {
      Start-ProcessEx -FilePath $helperExe -Arguments @('cred-delete', '--target', $target) -TimeoutSeconds 30 | Out-Null
    } catch {
    }
  }
  $script:createdCredTargets = @()
}

try {
  Assert ($env:GITHUB_ACTIONS -eq 'true') 'run only on a disposable CI runner'
  Assert (-not (Test-Path -LiteralPath $installDir)) "refusing: $installDir exists"
  Assert (-not (Test-Path -LiteralPath $dataDir)) "refusing: $dataDir exists"
  Assert (-not (Test-HkcuKey $uninstallKey)) "refusing: $uninstallKey exists"
  Assert (@(Get-Process -Name 'koushi-desktop' -ErrorAction SilentlyContinue).Count -eq 0) 'refusing: koushi-desktop is already running'

  Write-Host 'phase=silent-install'
  Invoke-Installer -Path $installerPath -Arguments @('/S') -TimeoutSeconds 300
  Assert-Installed 'silent install' -ExactFiles
  Assert-NoWebView2 'silent install'
  Write-Host 'windows_install_silent=ok'
  Write-Host 'windows_registry_schemes=ok'
  Write-Host 'windows_shortcuts=ok'
  Write-Host 'windows_no_webview2=ok'

  # Exclusion and the browser-return hand-over, against the installed official
  # binary. A synthetic peer holds the Tauri mark (mutex and window); it has the
  # plugin's window style, or the native client's style for the native case.
  Write-Host 'phase=exclusion-and-return'
  $callback = 'com.github.shinaoka.koushi-matrix:/auth/callback?code=synthetic&state=synthetic'
  $dismissLog = Join-Path $work 'dismiss.log'
  $dismissStop = Join-Path $work 'dismiss.stop'
  $dismisser = Start-ProcessEx -FilePath $helperExe -Arguments @('dismiss', '--title', 'Koushi', '--log', $dismissLog, '--stop', $dismissStop)
  $script:startedPids += $dismisser.Id
  try {
    $peer = Start-Peer 'tauri' 'tauri-first'
    try {
      $code = Start-Official -Arguments @($callback)
      Assert ($code -eq 0) "tauri-first with address exited $code, expected 0"
      Assert-PeerOnlyShow $peer.Log 'tauri-first with address'
    } finally {
      Stop-Peer $peer
    }
    Write-Host 'windows_exclusion_tauri_first=ok'
    Write-Host 'windows_browser_return_wm_copydata_show_only=ok'

    $peer = Start-Peer 'native' 'native-first-address'
    try {
      $code = Start-Official -Arguments @($callback)
      Assert ($code -eq 2) "native peer in another folder with address exited $code, expected 2"
      Assert-PeerOnlyShow $peer.Log 'native peer with address'
    } finally {
      Stop-Peer $peer
    }
    Write-Host 'windows_browser_return_peer_check=ok'

    $peer = Start-Peer 'native' 'native-first'
    try {
      $code = Start-Official -Arguments @()
      Assert ($code -eq 0) "native-first second start exited $code, expected 0"
      Assert-PeerOnlyShow $peer.Log 'native-first second start'
    } finally {
      Stop-Peer $peer
    }
    Write-Host 'windows_exclusion_native_peer_show_only=ok'
  } finally {
    Set-Content -LiteralPath $dismissStop -Value 'stop' -Encoding ASCII
    if ($null -ne $dismisser -and -not $dismisser.HasExited) {
      try { $dismisser.WaitForExit(5000) | Out-Null } catch {}
    }
    Stop-StartedProcess $dismisser.Id
  }

  # The exclusion runs may have created the default data folder with its lock.
  if (Test-Path -LiteralPath $dataDir) {
    Remove-Item -LiteralPath $dataDir -Recurse -Force
  }

  Write-Host 'phase=silent-uninstall'
  Invoke-Installer -Path (Join-Path $installDir 'uninstall.exe') -Arguments @('/S') -TimeoutSeconds 120
  Assert-Removed 'silent uninstall'
  Write-Host 'windows_silent_uninstall=ok'

  Write-Host 'phase=tauri-0.42.6-over-install'
  Invoke-Installer -Path $tauriInstallerPath -Arguments @('/S') -TimeoutSeconds 600
  Wait-Until {
    (Test-Path -LiteralPath (Join-Path $installDir 'koushi-desktop.exe')) -and
      (Test-HkcuKey $uninstallKey) -and
      ((Get-HkcuValue $uninstallKey 'DisplayVersion') -eq '0.42.6')
  } 60 'released Tauri 0.42.6 install' | Out-Null
  $tauriVersion = Get-HkcuValue $uninstallKey 'DisplayVersion'
  Assert ($tauriVersion -eq '0.42.6') "Tauri installer version is $tauriVersion, expected 0.42.6"
  $tauriClientHash = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $installDir 'koushi-desktop.exe')).Hash.ToLower()
  Write-Host 'windows_tauri_install=ok'

  $dataHashes = New-DataMarkers
  New-TestCredentials

  # A peer of the Tauri mark stands in for the running older client. The
  # installer asks the real Tauri binary to quit (it hands over to the peer and
  # exits), then ends the peer with the ordinary close request.
  $oldPeer = Start-Peer 'tauri' 'old-client'
  $quitDir = Join-Path $work 'quit-data'
  New-Item -ItemType Directory -Path $quitDir -Force | Out-Null
  $quitLog = Join-Path $work 'quit.log'
  $quitReady = Join-Path $work 'quit.ready'
  $quitServer = Start-ProcessEx -FilePath $helperExe -Arguments @('quit-server', '--data-dir', $quitDir, '--log', $quitLog, '--ready', $quitReady)
  $script:startedPids += $quitServer.Id
  try {
    Wait-Until { Test-Path -LiteralPath $quitReady } 30 'quit server ready' | Out-Null
    Invoke-Installer -Path $installerPath -Arguments @('/P', '/UPDATE', '/R', '/ARGS', '--data-dir', $quitDir, '--quit') -TimeoutSeconds 300

    Wait-Until { $oldPeer.Process.HasExited } 30 'old client to end during install' | Out-Null
    $oldPeerLines = @(Get-Content -LiteralPath $oldPeer.Log)
    Assert ($oldPeerLines -contains 'close') "old client ended without the close request: $($oldPeerLines -join '; ')"
    Write-Host 'windows_tauri_old_client_ended=ok'

    Wait-Until { $quitServer.HasExited } 30 'relaunched client to finish --quit' | Out-Null
    Assert ($quitServer.ExitCode -eq 0) "quit server exited $($quitServer.ExitCode)"
    $quitLines = @(Get-Content -LiteralPath $quitLog)
    Assert ($quitLines -contains 'word=ok') "relaunch handshake missing: $($quitLines -join '; ')"
    Assert ($quitLines -contains 'request=quit') "relaunched client did not ask to quit: $($quitLines -join '; ')"
    Assert ($quitLines -contains 'client_exited=1') "relaunched client did not exit: $($quitLines -join '; ')"
    $commandLines = @($quitLines | Where-Object { $_ -like 'cmdline=*' })
    Assert ($commandLines.Count -ge 1) 'relaunched client command line was not captured'
    $joined = $commandLines -join "`n"
    Assert ($joined.IndexOf($quitDir, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) "relaunch args missing data dir: $joined"
    Assert ($joined -match '--quit') "relaunch args missing --quit: $joined"
    Assert ($joined.IndexOf((Join-Path $installDir 'koushi-desktop.exe'), [System.StringComparison]::OrdinalIgnoreCase) -ge 0) "relaunch ran the wrong program: $joined"
    Write-Host 'windows_updater_args_relaunch=ok'
  } finally {
    Stop-Peer $oldPeer
    Stop-StartedProcess $quitServer.Id
  }

  Assert-Installed 'update over Tauri 0.42.6'
  Assert-NoWebView2 'update over Tauri 0.42.6'
  Assert-DataMarkers $dataHashes 'update over Tauri 0.42.6'
  Assert-TestCredentials 'update over Tauri 0.42.6'
  Write-Host 'windows_tauri_over_install=ok'
  Write-Host 'windows_tauri_data_and_credentials_intact=ok'

  # Going back (#2660): the Tauri 0.42.6 installer refuses to downgrade a newer
  # version silently, passively or as an update. Run it over the native beta and
  # check that it refuses and leaves the beta and its data untouched.
  Write-Host 'phase=tauri-0.42.6-over-native-beta'
  $betaClientHash = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $installDir 'koushi-desktop.exe')).Hash.ToLower()
  $downgradeProcess = Start-ProcessEx -FilePath $tauriInstallerPath -Arguments @('/S') -TimeoutSeconds 600
  $downgradeCode = $downgradeProcess.ExitCode
  Write-Host "windows_tauri_downgrade_exit=$downgradeCode"
  Assert ($downgradeCode -ne 0) "Tauri 0.42.6 installer over the native beta exited $downgradeCode, expected refusal"
  Assert-Installed 'Tauri 0.42.6 refused over native beta'
  Assert ((Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $installDir 'koushi-desktop.exe')).Hash.ToLower() -eq $betaClientHash) 'Tauri 0.42.6 refusal replaced the native client'
  Assert-DataMarkers $dataHashes 'Tauri 0.42.6 refused over native beta'
  Assert-TestCredentials 'Tauri 0.42.6 refused over native beta'
  Write-Host 'windows_tauri_downgrade_refused=ok'

  Write-Host 'phase=uninstall-after-tauri-update'
  Invoke-Installer -Path (Join-Path $installDir 'uninstall.exe') -Arguments @('/S') -TimeoutSeconds 120
  Assert-Removed 'uninstall after Tauri update'
  Assert-DataMarkers $dataHashes 'uninstall after Tauri update'
  Assert-TestCredentials 'uninstall after Tauri update'
  Write-Host 'windows_tauri_uninstall_keeps_data=ok'

  # The documented way back on Windows: uninstall the native beta first (its
  # uninstaller keeps the data folder and credential entries), then install
  # the stable Tauri release. The Tauri client then opens the same data.
  Write-Host 'phase=way-back-to-tauri-0.42.6'
  Invoke-Installer -Path $tauriInstallerPath -Arguments @('/S') -TimeoutSeconds 600
  Wait-Until {
    (Test-Path -LiteralPath (Join-Path $installDir 'koushi-desktop.exe')) -and
      (Test-HkcuKey $uninstallKey) -and
      ((Get-HkcuValue $uninstallKey 'DisplayVersion') -eq '0.42.6')
  } 60 'Tauri 0.42.6 reinstall on the way back' | Out-Null
  Assert ((Get-HkcuValue $uninstallKey 'DisplayVersion') -eq '0.42.6') 'way back did not install Tauri 0.42.6'
  Assert ((Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $installDir 'koushi-desktop.exe')).Hash.ToLower() -eq $tauriClientHash) 'way back did not restore the Tauri 0.42.6 client'
  Assert-DataMarkers $dataHashes 'way back to Tauri 0.42.6'
  Assert-TestCredentials 'way back to Tauri 0.42.6'
  Write-Host 'windows_way_back_to_tauri=ok'
  Write-Host 'windows_way_back_keeps_data=ok'

  Write-Host 'windows_install_all=ok'
} catch {
  Write-Host "windows_install_failed=$($_.Exception.Message)"
  foreach ($log in @(
      (Join-Path $work 'peer-tauri-first\peer.log'),
      (Join-Path $work 'peer-native-first-address\peer.log'),
      (Join-Path $work 'peer-native-first\peer.log'),
      (Join-Path $work 'peer-old-client\peer.log'),
      (Join-Path $work 'quit.log'),
      (Join-Path $work 'dismiss.log')
    )) {
    if (Test-Path -LiteralPath $log) {
      Write-Host "--- $log ---"
      Get-Content -LiteralPath $log | ForEach-Object { Write-Host $_ }
    }
  }
  throw
} finally {
  foreach ($processId in @($script:startedPids)) {
    Stop-StartedProcess $processId
  }
  if ($script:createdCredTargets.Count -gt 0) { Remove-TestCredentials }
  if (Test-Path -LiteralPath (Join-Path $installDir 'uninstall.exe')) {
    try {
      Invoke-Installer -Path (Join-Path $installDir 'uninstall.exe') -Arguments @('/S') -TimeoutSeconds 120
    } catch {
    }
  }
  if (Test-Path -LiteralPath $dataDir) {
    try { Remove-Item -LiteralPath $dataDir -Recurse -Force } catch {}
  }
}
