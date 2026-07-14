param(
    [string]$ServerUrl = "http://192.168.1.100:9845",
    [Parameter(Mandatory = $true)]
    [string]$AuthToken
)

$ErrorActionPreference = "Stop"
$RepositoryRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path

Push-Location $RepositoryRoot
try {
    cargo build --release --package remote-sensors-client
} finally {
    Pop-Location
}

$InstallDirectory = Join-Path $env:LOCALAPPDATA "Programs\RemoteSensors"
$ConfigDirectory = Join-Path $env:APPDATA "RemoteSensors"
New-Item -ItemType Directory -Force $InstallDirectory, $ConfigDirectory | Out-Null

$Executable = Join-Path $InstallDirectory "remote-sensors-client.exe"
Copy-Item (Join-Path $RepositoryRoot "target\release\remote-sensors-client.exe") $Executable -Force

$EscapedUrl = $ServerUrl.Replace('"', '\"')
$EscapedToken = $AuthToken.Replace('"', '\"')
@"
server_url = "$EscapedUrl"
auth_token = "$EscapedToken"
poll_interval_seconds = 2
request_timeout_seconds = 3
"@ | Set-Content (Join-Path $ConfigDirectory "client.toml") -Encoding UTF8

$Startup = [Environment]::GetFolderPath("Startup")
$Shell = New-Object -ComObject WScript.Shell
$Shortcut = $Shell.CreateShortcut((Join-Path $Startup "Remote Sensors.lnk"))
$Shortcut.TargetPath = $Executable
$Shortcut.WorkingDirectory = $InstallDirectory
$Shortcut.Description = "Ubuntu Remote Sensors"
$Shortcut.Save()

Start-Process $Executable
Write-Host "Remote Sensors installed and added to startup."

