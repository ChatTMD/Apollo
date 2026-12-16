[CmdletBinding()]
param(
    [switch]$CheckOnly,
    [switch]$Preview,
    [switch]$StopPreview,
    [string]$MsvcRoot = $env:BARROX_MSVC_ROOT
)
$ErrorActionPreference = 'Stop'
$target = 'x86_64-pc-windows-msvc'
$stopEvent = $null
if ($Preview -or $StopPreview) {
    # A different checkout and the installed application must never share this signal.
    $key = [Text.Encoding]::UTF8.GetBytes($PSScriptRoot.ToUpperInvariant())
    $workspaceId = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($key)).Substring(0,16)
    $eventName = "Local\Barrox.Preview.$workspaceId"
    $previewDir = Join-Path $env:LOCALAPPDATA "Barrox\Build\$workspaceId"
    if ($StopPreview) {
        if ([Threading.EventWaitHandle]::TryOpenExisting($eventName, [ref]$stopEvent)) {
            try { [void]$stopEvent.Set() } finally { $stopEvent.Dispose() }
        }
        return
    }
}
$originalPath = $env:PATH
$originalLib = $env:LIB
$originalLinker = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER

function Find-BarroxToolVersion([string]$Directory) {
    $tools = Get-ChildItem -LiteralPath $Directory -Directory |
        Where-Object Name -Match '^\d+(\.\d+)+$' |
        Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
    if (!$tools) { throw "找不到工具版本目录 $Directory" }
    return $tools.FullName
}

Push-Location -LiteralPath $PSScriptRoot
try {
    if ($Preview -and !$CheckOnly) {
        $created = $false
        $stopEvent = [Threading.EventWaitHandle]::new($false, [Threading.EventResetMode]::ManualReset, $eventName, [ref]$created)
        if (!$created) { throw '此工作区已有 Barrox 开发预览正在运行' }
    }
    $cargo = (Get-Command cargo.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source
    if (!$cargo -and $env:CARGO_HOME) { $cargo = Join-Path $env:CARGO_HOME 'bin\cargo.exe' }
    if (!$cargo -or !(Test-Path -LiteralPath $cargo)) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
    if (!(Test-Path -LiteralPath $cargo -PathType Leaf)) { throw '未找到 Cargo，请安装 Rust MSVC 工具链' }
    $env:PATH = "$(Split-Path -Parent $cargo);$env:PATH"
    # Optional SDK cache on this development machine. No project files or binaries are loaded.
    $cache = Join-Path $env:LOCALAPPDATA 'SonicKit\DevTools\MSVC'
    if (!$MsvcRoot -and !$originalLinker -and !(Get-Command link.exe -ErrorAction SilentlyContinue) -and
        (Test-Path -LiteralPath $cache -PathType Container)) { $MsvcRoot = $cache }
    if ($MsvcRoot) {
        $vc = Find-BarroxToolVersion (Join-Path $MsvcRoot 'VC\Tools\MSVC')
        $sdk = Find-BarroxToolVersion (Join-Path $MsvcRoot 'Windows Kits\10\Lib')
        $bin = Join-Path $vc 'bin\Hostx64\x64'
        $libraries = @("$vc\lib\x64", "$sdk\um\x64", "$sdk\ucrt\x64")
        foreach ($file in @("$bin\link.exe","$bin\cvtres.exe","$vc\lib\x64\libcmt.lib","$sdk\um\x64\kernel32.lib","$sdk\ucrt\x64\libucrt.lib")) {
            if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "缺少链接器或 SDK 文件 $file" }
        }
        $env:PATH = "$bin;$env:PATH"
        $env:LIB = ($libraries -join ';') + ";$env:LIB"
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = 'link.exe'
    }
    # Local copies can use the offline cache. A clean Git checkout uses Cargo.lock.
    $sourceFlags = @()
    if (Test-Path -LiteralPath 'vendor/offline.toml' -PathType Leaf) {
        $sourceFlags = @('--config','vendor/offline.toml','--offline')
    }
    $graph = & $cargo metadata @sourceFlags --locked --format-version 1 --filter-platform $target
    if ($LASTEXITCODE) { throw 'Cargo 依赖或锁文件检查失败' }
    $packages = ($graph | ConvertFrom-Json).packages
    $package = $packages | Where-Object name -eq 'barrox'
    if (!$package -or !($package.targets | Where-Object { $_.name -eq 'Barrox' -and $_.kind -contains 'bin' })) {
        throw '找不到 Barrox 程序入口'
    }
    $version = $package.version
    $name = "Barrox-v$version-win-x64"
    $icon = [IO.File]::ReadAllBytes((Join-Path $PSScriptRoot 'assets/Barrox.ico'))
    if ($icon.Length -lt 6 -or [BitConverter]::ToUInt32($icon,0) -ne 65536) { throw 'Barrox.ico 文件头无效' }
    $count = [BitConverter]::ToUInt16($icon,4)
    $sizes = for ($i=0; $i -lt $count; $i++) {
        $entry = 6 + 16 * $i
        $side = if ($icon[$entry]) { [int]$icon[$entry] } else { 256 }
        $length = [BitConverter]::ToUInt32($icon,$entry+8)
        $offset = [BitConverter]::ToUInt32($icon,$entry+12)
        if ($length -lt 24 -or $offset -lt 6+16*$count -or $offset+$length -gt $icon.Length -or
            [BitConverter]::ToString($icon,$offset,8) -ne '89-50-4E-47-0D-0A-1A-0A' -or
            $side -ne [Net.IPAddress]::NetworkToHostOrder([BitConverter]::ToInt32($icon,$offset+16)) -or
            $side -ne [Net.IPAddress]::NetworkToHostOrder([BitConverter]::ToInt32($icon,$offset+20))) {
            throw "Barrox.ico 第 $i 个图层无效"
        }
        $side
    }
    foreach ($size in 16,20,24,32,40,48,64,96,128,256) {
        if ($sizes -notcontains $size) { throw "Barrox.ico 缺少 $size 像素图标" }
    }
    if ($CheckOnly) {
        Write-Output "Barrox $version 入口、依赖与 $count 个图标尺寸检查通过，未构建或打包"
        if ($Preview) { Write-Output "F5 开发预览 $previewDir\$target\debug\Barrox.exe" }
        return
    }
    if ($Preview) {
        & $cargo build --bin Barrox @sourceFlags --locked --target $target --target-dir $previewDir
        if ($LASTEXITCODE) { throw 'Barrox 开发版构建失败' }
        if ($stopEvent.WaitOne(0)) { return }
        $exe = Join-Path $previewDir "$target\debug\Barrox.exe"
        $process = Start-Process -FilePath $exe -ArgumentList @('--preview', $eventName) -PassThru
        try {
            $process.WaitForExit()
            if ($process.ExitCode -ne 0) { throw "Barrox 开发预览退出码 $($process.ExitCode)" }
        } finally { $process.Dispose() }
        return
    }
    $flags = $sourceFlags + @('--locked','--release','--target',$target,'--target-dir',(Join-Path $PSScriptRoot 'target'))
    & $cargo test --bin Barrox @flags
    if ($LASTEXITCODE) { throw 'Barrox 单元测试失败' }
    & $cargo build --bin Barrox @flags
    if ($LASTEXITCODE) { throw 'Barrox 构建失败' }
    $exe = Join-Path $PSScriptRoot "target\$target\release\Barrox.exe"
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw '未找到 Barrox.exe' }
    $output = Join-Path $PSScriptRoot "dist\$name"
    if (Test-Path -LiteralPath $output) { $output += '-' + (Get-Date -Format 'yyyyMMdd-HHmmss-fff') }
    New-Item -ItemType Directory -Path $output | Out-Null
    $app = Join-Path $output 'Barrox.exe'
    Copy-Item -LiteralPath $exe -Destination $app
    $notices = Join-Path $output 'THIRD-PARTY-NOTICES.txt'
    foreach ($lib in @('windows-sys','windows-link')) {
        Add-Content -LiteralPath $notices -Value $lib -Encoding utf8
        $manifest = ($packages | Where-Object name -eq $lib).manifest_path
        $license = Join-Path (Split-Path -Parent $manifest) 'license-mit'
        Get-Content -LiteralPath $license -Raw | Add-Content -LiteralPath $notices -Encoding utf8
    }
    $zip = Join-Path $output "$name.zip"
    Compress-Archive -LiteralPath @($app,$notices) -DestinationPath $zip -CompressionLevel Optimal
    $archive = [System.IO.Compression.ZipFile]::OpenRead($zip)
    try {
        if ($archive.Entries.Count -ne 2 -or !$archive.GetEntry('Barrox.exe') -or !$archive.GetEntry('THIRD-PARTY-NOTICES.txt')) {
            throw 'ZIP 文件清单不符'
        }
        $stream = $archive.GetEntry('Barrox.exe').Open()
        try {
            if ((Get-FileHash -InputStream $stream).Hash -ne (Get-FileHash -LiteralPath $exe).Hash) {
                throw 'ZIP 中的 EXE 与构建产物不一致'
            }
        } finally { $stream.Dispose() }
    } finally { $archive.Dispose() }
    Get-FileHash -LiteralPath @($app,$zip) -Algorithm SHA256 | ForEach-Object {
        '{0}  {1}' -f $_.Hash.ToLowerInvariant(),[IO.Path]::GetFileName($_.Path)
    } | Set-Content -LiteralPath (Join-Path $output 'SHA256SUMS.txt') -Encoding ascii
    Write-Output "Barrox 发布目录 $output"
} finally {
    if ($stopEvent) { $stopEvent.Dispose() }
    $env:PATH = $originalPath
    $env:LIB = $originalLib
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $originalLinker
    Pop-Location
}
