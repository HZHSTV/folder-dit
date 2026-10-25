# Installs external tools only. Does not change system PATH or any media project.
[CmdletBinding()]
param(
    [switch]$DirectDownload,
    [string]$InstallRoot = (Join-Path $env:LOCALAPPDATA 'FolderDIT\ffmpeg'),
    [string]$ConfigPath = $(
        if ($env:FOLDER_MEDIA_TOOLS_CONFIG) { $env:FOLDER_MEDIA_TOOLS_CONFIG }
        elseif ($env:HOME) { Join-Path $env:HOME '.folder\media-tools.json' }
        else { Join-Path $env:USERPROFILE '.folder\media-tools.json' }
    )
)
$ErrorActionPreference = 'Stop'
$ConfigPath = [IO.Path]::GetFullPath($ConfigPath)
$InstallRoot = [IO.Path]::GetFullPath($InstallRoot)

function Read-Config {
    if (Test-Path -LiteralPath $ConfigPath) {
        $saved = Get-Content -LiteralPath $ConfigPath -Raw -Encoding UTF8 | ConvertFrom-Json
        $keys = @($saved.PSObject.Properties.Name)
        if (-not ($saved.version -is [int] -or $saved.version -is [long]) -or
            $saved.version -ne 1 -or -not ($saved.directory -is [string]) -or
            $saved.directory -notmatch '^(?:[A-Za-z]:[\\/]|\\\\[^\\]+\\[^\\]+(?:\\|$))' -or
            $keys.Count -ne 2 -or $keys -notcontains 'version' -or $keys -notcontains 'directory') {
            throw "Invalid existing config; preserved: $ConfigPath"
        }
        return $saved
    }
}
function Test-Tools([string]$Directory) {
    foreach ($tool in @('ffmpeg', 'ffprobe', 'ffplay')) {
        $exe = Join-Path $Directory "$tool.exe"
        if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { return $false }
        try {
            $version = & $exe -version 2>&1
            if ($LASTEXITCODE -ne 0 -or ($version -join "`n") -notmatch "^$tool version") { return $false }
        } catch { return $false }
    }
    return $true
}
function Find-Tools {
    $found = Get-Command ffmpeg.exe -ErrorAction SilentlyContinue
    if ($found -and (Test-Tools (Split-Path -Parent $found.Source))) { return (Split-Path -Parent $found.Source) }
    $links = Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Links'
    if (Test-Tools $links) { return $links }
    $packages = Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Packages'
    if (Test-Path -LiteralPath $packages) {
        foreach ($package in Get-ChildItem -LiteralPath $packages -Directory -Filter 'Gyan.FFmpeg_*') {
            foreach ($exe in Get-ChildItem -LiteralPath $package.FullName -Filter ffmpeg.exe -File -Recurse) {
                if (Test-Tools $exe.DirectoryName) { return $exe.DirectoryName }
            }
        }
    }
    return $null
}
function Download([string]$Url, [string]$Destination) {
    if (Get-Command curl.exe -ErrorAction SilentlyContinue) {
        & curl.exe --fail --location --proto '=https' --proto-redir '=https' --retry 2 --max-time 600 --output $Destination $Url
        if ($LASTEXITCODE -ne 0) { throw "Download failed: $Url" }
    } else {
        Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $Destination
    }
}

function Write-Ready([string]$Directory) {
    Write-Host "FFmpeg is ready: $Directory"
    Write-Host 'In Folder DIT, click FFmpeg tools > Recheck. Environment overrides (FOLDER_FFMPEG/FFPROBE/FFPLAY) still take precedence.'
}

$saved = Read-Config
if ($saved -and (Test-Tools $saved.directory)) {
    Write-Ready $saved.directory
    return
}
$directory = Find-Tools
if (-not $directory -and -not $DirectDownload) {
    foreach ($manager in @('winget.exe', 'scoop', 'choco.exe')) {
        if (-not (Get-Command $manager -ErrorAction SilentlyContinue)) { continue }
        Write-Host "Trying installed package manager: $manager"
        try {
            switch ($manager) {
                'winget.exe' { & winget.exe install --id Gyan.FFmpeg --exact --source winget --accept-source-agreements --accept-package-agreements --disable-interactivity }
                'scoop' { & scoop install ffmpeg }
                'choco.exe' { & choco.exe install ffmpeg --yes --no-progress }
            }
            $directory = Find-Tools
            if ($directory) { break }
        } catch { Write-Warning "${manager}: $_" }
        Write-Warning "$manager did not provide all three tools; trying the next available option."
    }
}
if (-not $directory) {
    if ($env:PROCESSOR_ARCHITECTURE -notin @('AMD64', 'ARM64') -and $env:PROCESSOR_ARCHITEW6432 -ne 'AMD64') {
        throw 'The portable build requires 64-bit Windows. Install a compatible FFmpeg build and select it in Folder DIT.'
    }
    New-Item -ItemType Directory -Path $InstallRoot -Force | Out-Null
    $staging = Join-Path $InstallRoot ('download-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $staging | Out-Null
    try {
        $zip = Join-Path $staging 'ffmpeg.zip'
        $checksum = Join-Path $staging 'ffmpeg.sha256'
        $url = 'https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip'
        Download $url $zip
        Download "$url.sha256" $checksum
        $match = [regex]::Match((Get-Content -LiteralPath $checksum -Raw), '(?i)\b[0-9a-f]{64}\b')
        if (-not $match.Success -or (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $match.Value) {
            throw 'FFmpeg checksum verification failed. No downloaded executable was run.'
        }
        $expanded = Join-Path $staging 'expanded'
        Expand-Archive -LiteralPath $zip -DestinationPath $expanded
        $executables = @(Get-ChildItem -LiteralPath $expanded -Filter ffmpeg.exe -File -Recurse)
        if ($executables.Count -ne 1) { throw 'Unexpected FFmpeg archive layout.' }
        $bundle = $executables[0].Directory.Parent.FullName
        $resolvedBundle = [IO.Path]::GetFullPath($bundle)
        if (-not $resolvedBundle.StartsWith([IO.Path]::GetFullPath($expanded) + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
            throw 'Archive directory is outside the download folder.'
        }
        if (-not (Test-Tools $executables[0].DirectoryName)) { throw 'The downloaded FFmpeg tools failed their version checks.' }
        $installed = Join-Path $InstallRoot ('ffmpeg-' + [Guid]::NewGuid().ToString('N'))
        Move-Item -LiteralPath $resolvedBundle -Destination $installed
        $directory = Join-Path $installed 'bin'
    } finally {
        $resolvedStaging = [IO.Path]::GetFullPath($staging)
        if ($resolvedStaging.StartsWith($InstallRoot.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) {
            Remove-Item -LiteralPath $resolvedStaging -Recurse -Force
        }
    }
}
if (-not (Test-Tools $directory)) { throw 'FFmpeg, ffprobe and ffplay must all be available.' }
[void](Read-Config)
$parent = Split-Path -Parent $ConfigPath
New-Item -ItemType Directory -Path $parent -Force | Out-Null
$temporary = Join-Path $parent ([Guid]::NewGuid().ToString('N') + '.tmp')
try {
    $json = @{ version = 1; directory = $directory } | ConvertTo-Json
    [IO.File]::WriteAllText($temporary, $json + "`n", (New-Object Text.UTF8Encoding $false))
    [void](Read-Config)
    if (Test-Path -LiteralPath $ConfigPath) {
        [IO.File]::Replace($temporary, $ConfigPath, "$ConfigPath.$([Guid]::NewGuid().ToString('N')).bak")
    } else {
        [IO.File]::Move($temporary, $ConfigPath)
    }
} finally {
    if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary -Force }
}
Write-Ready $directory
