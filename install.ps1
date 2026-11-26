# Install alphaterm for the current Windows user: copies alphaterm.exe and adds a Start Menu entry.
# Run from the folder that contains alphaterm.exe:  powershell -ExecutionPolicy Bypass -File install.ps1

$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot 'alphaterm.exe'
if (-not (Test-Path $source)) {
    $source = Join-Path $PSScriptRoot 'target\release\alphaterm.exe'
}
if (-not (Test-Path $source)) {
    throw "alphaterm.exe not found next to this script (build it with: cargo build --release)"
}

$dir = Join-Path $env:LOCALAPPDATA 'Programs\alphaterm'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
Copy-Item -Force $source (Join-Path $dir 'alphaterm.exe')

$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'alphaterm.lnk'
$shell = New-Object -ComObject WScript.Shell
$link = $shell.CreateShortcut($shortcut)
$link.TargetPath = Join-Path $dir 'alphaterm.exe'
$link.WorkingDirectory = $env:USERPROFILE
$link.Description = 'alphaterm terminal'
$link.Save()

Write-Host "Installed alphaterm to $dir and added it to the Start Menu."
