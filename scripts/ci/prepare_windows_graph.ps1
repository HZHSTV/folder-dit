param(
  [ValidateSet('x86_64', 'arm64')]
  [string]$Arch = 'x86_64'
)

$abi = if ($Arch -eq 'arm64') { 'arm64' } else { 'x64' }
$rustArch = if ($abi -eq 'arm64') { 'aarch64' } else { 'x86_64' }
if ((rustc -vV) -notcontains "host: $rustArch-pc-windows-msvc") {
  throw "Expected a native $abi MSVC toolchain"
}
$candidates = @($env:OPENSSL_ROOT_DIR,
  (Join-Path $env:ProgramFiles 'OpenSSL'),
  (Join-Path $env:ProgramFiles 'OpenSSL-Win64'))
$candidates += @(Get-Command openssl.exe -All -ErrorAction SilentlyContinue |
  ForEach-Object { Split-Path (Split-Path $_.Source -Parent) -Parent })
$opensslRoot = $null
$opensslLib = $null
foreach ($candidate in ($candidates | Where-Object { $_ } | Select-Object -Unique)) {
  $program = Join-Path $candidate 'bin\openssl.exe'
  if (-not (Test-Path $program)) { continue }
  $version = & $program version
  if ($LASTEXITCODE -ne 0 -or $version -notmatch '^OpenSSL 3\.') { continue }
  if (-not (Test-Path (Join-Path $candidate "bin\libssl-3-$abi.dll")) -or
      -not (Test-Path (Join-Path $candidate "bin\libcrypto-3-$abi.dll"))) { continue }
  foreach ($relative in @("lib\VC\$abi\MD", 'lib')) {
    $libraries = Join-Path $candidate $relative
    if ((Test-Path (Join-Path $candidate 'include\openssl\ssl.h')) -and
        (Test-Path (Join-Path $libraries 'libssl.lib')) -and
        (Test-Path (Join-Path $libraries 'libcrypto.lib'))) {
      $opensslRoot = $candidate
      $opensslLib = $libraries
      break
    }
  }
  if ($opensslRoot) { break }
}
if (-not $opensslRoot) { throw "Install OpenSSL 3 $abi development files or set OPENSSL_ROOT_DIR to their installation directory" }
Write-Host "Using OpenSSL at $opensslRoot"
cmake --version
if ($LASTEXITCODE -ne 0) { throw 'CMake is required to build LadybugDB' }
# lbug selects Ninja when available; fail early instead of silently
# falling back to a different native build layout.
ninja --version
if ($LASTEXITCODE -ne 0) { throw 'Ninja is required to build LadybugDB in Windows CI' }
"OPENSSL_ROOT_DIR=$opensslRoot" >> $env:GITHUB_ENV
"OPENSSL_DIR=$opensslLib" >> $env:GITHUB_ENV
"CMAKE_PREFIX_PATH=$opensslRoot" >> $env:GITHUB_ENV
(Join-Path $opensslRoot 'bin') >> $env:GITHUB_PATH
