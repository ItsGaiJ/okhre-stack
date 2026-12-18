# SPDX-License-Identifier: GPL-3.0-or-later
#
# The five programs must start on a PC without the Visual C++ Redistributable:
# none may import the C runtime. Fails when one does, or when no import is read.
param(
    [Parameter(Mandatory)]
    [string] $Dir
)

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$dumpbin = & $vswhere -latest -products * -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' | Select-Object -First 1
if (-not $dumpbin) { Write-Host '::error::dumpbin.exe not found'; exit 1 }
$failed = $false
foreach ($exe in 'okhre-agent', 'okhre', 'okhre-gui', 'okhre-helper', 'okhre-shim') {
    $dlls = & $dumpbin /nologo /dependents (Join-Path $Dir "$exe.exe") |
        Where-Object { $_ -match '^\s+\S+\.dll\s*$' } | ForEach-Object { $_.Trim() }
    $runtime = $dlls | Where-Object { $_ -match '^(vcruntime|msvcp|ucrtbase|api-ms-win-crt-)' }
    if (-not $dlls) { Write-Host "::error::no imports read from $exe.exe"; $failed = $true }
    elseif ($runtime) { Write-Host "::error::$exe.exe imports $($runtime -join ', ')"; $failed = $true }
    else { Write-Host "$exe.exe: $($dlls -join ', ')" }
}
if ($failed) { exit 1 }
