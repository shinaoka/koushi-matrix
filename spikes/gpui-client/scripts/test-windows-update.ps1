#!/usr/bin/env pwsh
# End-to-end check of the native Windows in-app updater (#2842). Run on a
# disposable windows-2025 runner only: it installs and removes Koushi, seeds a
# synthetic profile under %LOCALAPPDATA%, and serves a throwaway-key updater
# feed from loopback. Never uses production keys or repository secrets.

[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)][string]$OldInstaller,
  [Parameter(Mandatory = $true)][string]$NewInstaller,
  [Parameter(Mandatory = $true)][string]$OldVersion,
  [Parameter(Mandatory = $true)][string]$NewVersion,
  [Parameter(Mandatory = $true)][string]$ValidSignature,
  [Parameter(Mandatory = $true)][string]$WrongSignature,
  [Parameter(Mandatory = $true)][string]$OldClientHash,
  [Parameter(Mandatory = $true)][string]$NewClientHash
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false

function Resolve-FullPath([string]$path) {
  if (-not [System.IO.Path]::IsPathRooted($path)) {
    $path = Join-Path (Get-Location).Path $path
  }
  return [System.IO.Path]::GetFullPath($path)
}

$oldInstallerPath = Resolve-FullPath $OldInstaller
$newInstallerPath = Resolve-FullPath $NewInstaller
$validSignaturePath = Resolve-FullPath $ValidSignature
$wrongSignaturePath = Resolve-FullPath $WrongSignature
foreach ($file in @($oldInstallerPath, $newInstallerPath, $validSignaturePath, $wrongSignaturePath)) {
  if (-not (Test-Path -LiteralPath $file)) { throw "missing file: $file" }
}

$uninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\Koushi'
$installDir = Join-Path $env:LOCALAPPDATA 'Koushi'
$dataDir = Join-Path $env:LOCALAPPDATA 'koushi-desktop'
$installedClient = Join-Path $installDir 'koushi-desktop.exe'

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

function File-Sha256([string]$Path) {
  return (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLower()
}

function Assert-InstalledVersion([string]$Version, [string]$ClientHash, [string]$Label) {
  Assert (Test-Path -LiteralPath $installedClient) "${Label}: installed client missing"
  Assert (Test-HkcuKey $uninstallKey) "${Label}: uninstall key missing"
  $actualVersion = Get-HkcuValue $uninstallKey 'DisplayVersion'
  Assert ($actualVersion -eq $Version) "${Label}: installed version is $actualVersion, expected $Version"
  $actualHash = File-Sha256 $installedClient
  Assert ($actualHash -eq $ClientHash.ToLower()) "${Label}: installed client hash is $actualHash, expected $ClientHash"
}

function New-ProfileMarkers {
  $settings = [ordered]@{
    schema_version = 6
    locale = [ordered]@{ language_tag = $null; text_direction = 'auto' }
    appearance = [ordered]@{ theme = 'dark'; density = 'comfortable' }
    typography = [ordered]@{ font = 'inter'; emoji = 'system' }
    keyboard = [ordered]@{ composer_send_shortcut = 'enter' }
    updates = [ordered]@{ auto_check = $true; include_prereleases = $true }
  } | ConvertTo-Json -Depth 8
  $files = @{
    'settings\settings.json' = "$settings`n"
    'profile\synthetic-profile-marker.txt' = 'koushi-windows-update-profile'
  }
  $hashes = @{}
  foreach ($relative in $files.Keys) {
    $path = Join-Path $dataDir $relative
    New-Item -ItemType Directory -Path (Split-Path -Parent $path) -Force | Out-Null
    [System.IO.File]::WriteAllText($path, $files[$relative], [System.Text.UTF8Encoding]::new($false))
    $hashes[$relative] = File-Sha256 $path
  }
  return $hashes
}

function Assert-ProfileMarkers([hashtable]$Hashes, [string]$Label) {
  foreach ($relative in $Hashes.Keys) {
    $path = Join-Path $dataDir $relative
    Assert (Test-Path -LiteralPath $path) "${Label}: profile file missing: $relative"
    Assert ((File-Sha256 $path) -eq $Hashes[$relative]) "${Label}: profile file changed: $relative"
  }
  $settingsPath = Join-Path $dataDir 'settings\settings.json'
  $settings = Get-Content -LiteralPath $settingsPath -Raw | ConvertFrom-Json
  Assert ($settings.appearance.theme -eq 'dark') "${Label}: appearance setting lost"
  Assert ($settings.updates.auto_check -eq $true) "${Label}: auto_check setting lost"
  Assert ($settings.updates.include_prereleases -eq $true) "${Label}: include_prereleases setting lost"
}

function Write-FeedManifest([string]$SignaturePath, [string]$Url) {
  $signature = (Get-Content -LiteralPath $SignaturePath -Raw).Trim()
  Assert ($signature.Length -gt 0) 'empty updater signature'
  $manifest = [ordered]@{
    version = $NewVersion
    pub_date = '2026-12-30T00:00:00Z'
    platforms = [ordered]@{
      'windows-x86_64' = [ordered]@{
        signature = $signature
        url = $Url
      }
    }
  } | ConvertTo-Json -Depth 6
  [System.IO.File]::WriteAllText(
    (Join-Path $feedDir 'latest-beta.json'),
    "$manifest`n",
    [System.Text.UTF8Encoding]::new($false)
  )
}

function Start-QaClient([string]$Mode, [string]$LogPath, [int]$TimeoutSeconds) {
  Remove-Item -LiteralPath $LogPath -Force -ErrorAction SilentlyContinue
  $env:KOUSHI_UPDATER_QA_MODE = $Mode
  $env:KOUSHI_UPDATER_QA_ENDPOINT = $endpoint
  $env:KOUSHI_UPDATER_QA_LOG = $LogPath
  $process = Start-ProcessEx -FilePath $installedClient -TimeoutSeconds $TimeoutSeconds
  return $process
}

function Assert-LogContains([string[]]$Lines, [string]$Needle, [string]$Label) {
  Assert (@($Lines | Where-Object { $_.Contains($Needle) }).Count -ge 1) "${Label}: missing log entry: $Needle`n$($Lines -join "`n")"
}

$serverScript = Join-Path $PSScriptRoot 'updater-qa-feed.mjs'
$work = Join-Path $env:RUNNER_TEMP 'koushi-windows-update'
if (Test-Path -LiteralPath $work) {
  Remove-Item -LiteralPath $work -Recurse -Force
}
New-Item -ItemType Directory -Path $work | Out-Null
$feedDir = Join-Path $work 'feed'
New-Item -ItemType Directory -Path $feedDir | Out-Null
Copy-Item -LiteralPath $newInstallerPath -Destination (Join-Path $feedDir 'Koushi-windows-x64-unsigned.exe') -Force
$readyFile = Join-Path $work 'feed.ready'
$server = $null

try {
  Assert ($env:GITHUB_ACTIONS -eq 'true') 'run only on a disposable CI runner'
  Assert (-not (Test-Path -LiteralPath $installDir)) "refusing: $installDir exists"
  Assert (-not (Test-Path -LiteralPath $dataDir)) "refusing: $dataDir exists"
  Assert (-not (Test-HkcuKey $uninstallKey)) "refusing: $uninstallKey exists"
  Assert (@(Get-Process -Name 'koushi-desktop' -ErrorAction SilentlyContinue).Count -eq 0) 'refusing: koushi-desktop is already running'

  Write-Host 'phase=install-previous-beta'
  Invoke-Installer -Path $oldInstallerPath -Arguments @('/S') -TimeoutSeconds 300
  Wait-Until {
    (Test-Path -LiteralPath $installedClient) -and
      (Test-HkcuKey $uninstallKey) -and
      ((Get-HkcuValue $uninstallKey 'DisplayVersion') -eq $OldVersion)
  } 60 "previous beta $OldVersion install" | Out-Null
  Assert-InstalledVersion $OldVersion $OldClientHash 'previous beta install'
  Write-Host "windows_update_previous_beta_installed=$OldVersion"

  $profileHashes = New-ProfileMarkers

  $node = (Get-Command node).Source
  $server = Start-ProcessEx -FilePath $node -Arguments @($serverScript, '--root', $feedDir, '--ready', $readyFile)
  Wait-Until { Test-Path -LiteralPath $readyFile } 30 'local updater feed' | Out-Null
  $port = (Get-Content -LiteralPath $readyFile -Raw).Trim()
  Assert ($port -match '^\d+$') "invalid feed port: $port"
  $endpoint = "http://127.0.0.1:$port/latest-beta.json"
  $assetUrl = "http://127.0.0.1:$port/Koushi-windows-x64-unsigned.exe"

  Write-Host 'phase=wrong-signature-refused'
  Write-FeedManifest $wrongSignaturePath $assetUrl
  $wrongLog = Join-Path $work 'wrong-signature.log'
  $wrongProcess = Start-QaClient 'wrong-signature' $wrongLog 120
  Assert ($wrongProcess.ExitCode -eq 0) "wrong-signature client exited $($wrongProcess.ExitCode)"
  Wait-Until { Test-Path -LiteralPath $wrongLog } 10 'wrong-signature log' | Out-Null
  $wrongLines = @(Get-Content -LiteralPath $wrongLog)
  Assert-LogContains $wrongLines "start version=$OldVersion" 'wrong-signature refusal'
  Assert-LogContains $wrongLines 'result=wrong_signature_refused' 'wrong-signature refusal'
  Assert (@($wrongLines | Where-Object { $_.Contains('action=install') }).Count -eq 0) 'wrong-signature feed reached install'
  Assert-InstalledVersion $OldVersion $OldClientHash 'wrong-signature refusal'
  Assert-ProfileMarkers $profileHashes 'wrong-signature refusal'
  Write-Host 'windows_update_wrong_signature_refused=ok'
  Write-Host 'windows_update_wrong_signature_kept_old=ok'

  Write-Host 'phase=update-in-client'
  Write-FeedManifest $validSignaturePath $assetUrl
  $updateLog = Join-Path $work 'update.log'
  $oldProcess = Start-QaClient 'update' $updateLog 120
  Assert ($oldProcess.ExitCode -eq 0) "updating client exited $($oldProcess.ExitCode)"
  Wait-Until {
    (Test-Path -LiteralPath $updateLog) -and
      (@(Get-Content -LiteralPath $updateLog | Where-Object { $_.Contains("result=up_to_date version=$NewVersion") }).Count -ge 1)
  } 180 'relaunched client to report the new version' | Out-Null
  Wait-Until { @(Get-Process -Name 'koushi-desktop' -ErrorAction SilentlyContinue).Count -eq 0 } 60 'relaunched client to exit' | Out-Null
  $updateLines = @(Get-Content -LiteralPath $updateLog)
  Assert-LogContains $updateLines "start version=$OldVersion" 'update'
  Assert-LogContains $updateLines 'action=download' 'update'
  Assert-LogContains $updateLines "action=install version=$NewVersion" 'update'
  Assert-LogContains $updateLines "start version=$NewVersion" 'update'
  Assert-LogContains $updateLines "result=up_to_date version=$NewVersion" 'update'
  Assert (@($updateLines | Where-Object { $_.Contains('result=failed') }).Count -eq 0) 'update failed'
  Assert-InstalledVersion $NewVersion $NewClientHash 'update'
  Assert ($OldClientHash.ToLower() -ne $NewClientHash.ToLower()) 'old and new clients are identical'
  Assert-ProfileMarkers $profileHashes 'update'
  Write-Host 'windows_update_valid_applied=ok'
  Write-Host 'windows_update_relaunched_new_version=ok'
  Write-Host 'windows_update_profile_settings_kept=ok'
  Write-Host 'windows_update_all=ok'
} catch {
  Write-Host "windows_update_failed=$($_.Exception.Message)"
  foreach ($log in @(
      (Join-Path $work 'wrong-signature.log'),
      (Join-Path $work 'update.log')
    )) {
    if (Test-Path -LiteralPath $log) {
      Write-Host "--- $log ---"
      Get-Content -LiteralPath $log | ForEach-Object { Write-Host $_ }
    }
  }
  throw
} finally {
  Remove-Item Env:KOUSHI_UPDATER_QA_MODE, Env:KOUSHI_UPDATER_QA_ENDPOINT, Env:KOUSHI_UPDATER_QA_LOG -ErrorAction SilentlyContinue
  if ($null -ne $server) {
    try {
      if (-not $server.HasExited) {
        Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue
        $server.WaitForExit(5000) | Out-Null
      }
    } catch {
    }
  }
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
