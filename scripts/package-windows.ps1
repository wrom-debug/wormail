<#
.SYNOPSIS
    在 Windows 本机构建 wormail 的安装包（Inno Setup 6）。

.DESCRIPTION
    CI 走 .github/workflows/windows-installer.yml；本脚本是同一套流程的本地版本，
    给「手头就有 Windows 电脑」的场景用。

    前置条件：
      1. Rust（MSVC 工具链）：https://rustup.rs
      2. Inno Setup 6：https://jrsoftware.org/isdl.php

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1
    powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1 -SkipBuild
#>
param(
    [switch]$SkipBuild,
    [switch]$NoStaticCrt
)

$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

# 优先读根目录 VERSION（支持四位热修版本如 1.2.7.1），没有则回退 Cargo.toml
if ((Test-Path 'VERSION') -and (Get-Content 'VERSION' -Raw).Trim()) {
    $ver = (Get-Content 'VERSION' -Raw).Trim()
} else {
    $verLine = Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"(.+)"' | Select-Object -First 1
    if (-not $verLine) { throw '无法读取版本号（VERSION / Cargo.toml）' }
    $ver = $verLine.Matches[0].Groups[1].Value
}
Write-Host "版本：$ver"

if (-not $SkipBuild) {
    if (-not $NoStaticCrt) {
        # 把 VC++ 运行时静态编进 exe：目标机不用装 VC++ 运行库
        $env:RUSTFLAGS = '-C target-feature=+crt-static'
    }
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'cargo build 失败' }
}

$stage = Join-Path $PWD 'dist\stage'
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item 'target\release\wormail.exe' $stage
Copy-Item 'README.1.2.0.md' (Join-Path $stage 'README.md')
Copy-Item 'packaging\common\config.example.json' $stage
Copy-Item 'packaging\common\如何运行.txt' $stage

$isccCandidates = @(
    'C:\Program Files (x86)\Inno Setup 6\ISCC.exe',
    'C:\Program Files\Inno Setup 6\ISCC.exe',
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe')
)
$iscc = $isccCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) {
    throw '未找到 Inno Setup 6 的 ISCC.exe，请先安装： https://jrsoftware.org/isdl.php'
}

$dist = Join-Path $PWD 'dist'
& $iscc "/DAppVersion=$ver" "/DStageDir=$stage" "/DOutputDir=$dist" 'packaging\windows\wormail.iss'
if ($LASTEXITCODE -ne 0) { throw "ISCC 编译失败（退出码 $LASTEXITCODE）" }

Compress-Archive -Path (Join-Path $stage '*') -DestinationPath (Join-Path $dist "wormail-$ver-windows-x64-portable.zip") -Force

Write-Host ''
Write-Host '产物：'
Get-ChildItem $dist -Filter 'wormail-*' | Format-Table Name, @{n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } }
