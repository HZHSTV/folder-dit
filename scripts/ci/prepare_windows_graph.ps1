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
  foreach ($relative in @('lib\VC\x64\MD', 'lib')) {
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
if (-not $opensslRoot) { throw 'Install OpenSSL 3 x64 development files or set OPENSSL_ROOT_DIR to their installation directory' }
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
