# Development and CI

[English](development.md) | [简体中文](development.zh-CN.md) · [User guide](../README.md) · [Architecture and rules](../AGENTS.md)

## Set up a checkout

Run commands from the repository root. Use the Rust version declared in [Cargo.toml](../Cargo.toml) for compatibility checks. The package and executable are named `folder`. Keep the [GPUI patches and licenses](../vendor/README.md) aligned with the pinned backend, components and assets.

| Dependency | Setup |
| --- | --- |
| Node.js and npm | Run `nvm install` and `nvm use` to select [.nvmrc](../.nvmrc). [package.json](../package.json) lists compatible versions and [.npmrc](../.npmrc) enforces them. Node.js is only needed to build or test the web assets. |
| Native libraries | Install CMake, a C++ compiler and OpenSSL 3 development files. For macOS follow the [Homebrew setup](../README.md#build-from-source). On Windows match MSVC, Rust and OpenSSL to x64 or ARM64. Set `OPENSSL_ROOT_DIR` to the installation and `OPENSSL_DIR` to its matching import-library directory. Release builds need the Windows SDK shader compiler `fxc.exe` (`GPUI_FXC_PATH`). See the [Windows setup script](../scripts/ci/prepare_windows_graph.ps1). |
| Media | Provide `ffmpeg`, `ffprobe` and `ffplay` with H.264/AAC support. Each executable override (`FOLDER_FFMPEG`, `FOLDER_FFPROBE`, `FOLDER_FFPLAY`) takes priority over the saved directory, `PATH` and standard Homebrew, MacPorts or WinGet locations, in that order. |
| Test scripts | Use Python 3.11 or newer. Substitute `python` on Windows. A graphical session is needed for native UI checks. |

[Cargo configuration](../.cargo/config.toml) builds the pinned LadybugDB C++ source locally. The first build can take several minutes. Keep the `lbug` dev/test overrides (`opt-level = 1`, `debug = false`) so CMake uses Release on MSVC without changing application assertions. SQLite is bundled for legacy data.

```sh
npm ci
npm run build
npm start
```

`npm run dev` builds and launches without hot reload. `npm run build:ui` typechecks and writes `desktop/dist`. Run it before Cargo whenever assets change because [build.rs](../build.rs) embeds them. Use `cargo build --locked` for a Rust rebuild or `cargo build --release --locked` for optimization.

| Run | Purpose |
| --- | --- |
| `cargo run --locked` | Default GPUI desktop on macOS/Windows, browser elsewhere |
| `cargo run --locked -- browser --no-open` | Local browser host without auto-launch |
| `cargo run --locked -- ipc` | JSON Lines backend |
| `cargo run --locked --features native-gui -- gui` | Legacy egui |
| `cargo run --locked --features video-map-prototype -- video-map-demo` | Isolated temporary map on macOS/Windows |
| `cargo run --locked --example probe_check -- "/path/to/clip.mov"` | Probe an explicit media file |

## Choose checks by change

| Change | Local verification |
| --- | --- |
| Documentation | Check commands, paths, controls, links and both languages against source. Prose alone needs no rebuild. |
| Frontend or protocol | `npm run typecheck`, `npm test` and `npm run build:ui`. Exercise both sides of wire changes. |
| Rust | `cargo fmt --all -- --check`, `python3 scripts/ci/verify_media_tools.py`, `python3 scripts/ci/run_tests.py` and `cargo clippy --locked --lib --bin folder -- -D warnings` |
| Rust dependencies or native view | Also run `cargo check --locked --features native-gui` and `cargo test --locked --all-features`. Plain `cargo test --locked` omits the egui app tests in `src/tests/`. |
| Packaging, signing or CI helpers | `python3 -m unittest discover -s scripts/ci -p 'test_*.py'`. These tests use fixtures. Live signing requires separate evidence. |
| UI | Verify visible behavior in a running app. Record manual and platform limits in the [accessibility audit](accessibility-audit.md) when relevant. |

The [focused runner](../scripts/ci/run_tests.py) selects headless library and binary tests with `--no-default-features`. Preserve media preflight, timeouts, diagnostics and both executables. Report missing media tools and skipped work. An early return cannot demonstrate playback.

### Test the compiled host

After building, run the relevant script with `python3 scripts/<name>.py`. Pass `--binary` for a nondefault executable. Use temporary projects and absolute, separate `FOLDER_PROJECT_REGISTRY`, `FOLDER_APPEARANCE_CONFIG` and `FOLDER_MEDIA_TOOLS_CONFIG` paths when testing manually. Leave `HOME` and real media untouched.

| Script | Coverage |
| --- | --- |
| [browser_smoke](../scripts/browser_smoke.py) | Embedded assets, owner authentication, request limits, onboarding persistence across restarts and shutdown |
| [dimensions_smoke](../scripts/dimensions_smoke.py) | Legacy migration, scoped shortcuts and persistence after reopening |
| [filters_smoke](../scripts/filters_smoke.py) and [source_tape_smoke](../scripts/source_tape_smoke.py) | Search, stale proposals, tape indexing, playback and source preservation |
| [host_failure_smoke](../scripts/host_failure_smoke.py) | Stops the isolated IPC child and checks error handling and shutdown |
| [collaboration_smoke](../scripts/collaboration_smoke.py) | Temporarily enables private IPv4 sharing. Tests two clients on one host, permissions, stale edits, revocation and persistence. |

The last two scripts accept `--native` on a graphical macOS/Windows desktop. Check that closing a companion browser leaves the native owner running and that backend failure closes its listener.

For [first-run setup](../README.md#set-up-ffmpeg), check both owner views with fresh settings. Verify that Skip persists, Settings reopens the guide, a late tool failure is visible and guests receive no installer controls or diagnostics. Use the [installer fixtures](../src/media_tools/installer.rs) for failures, updates and cancellation. Keep real package managers and installations untouched.

## Hosted checks

The linked workflows define path filters, versions and schedules. Keep Node jobs on `node-version-file: .nvmrc`. Keep both Node configuration files in the develop frontend filter.

| Event | Expected jobs |
| --- | --- |
| [Pull request](../.github/workflows/desktop.yml) | Desktop skips this repository’s `develop` head and ignores guide, documentation, review and dependency configuration paths listed in the workflow. Eligible PRs build web assets on all three targets and run frontend tests on macOS. Browser-only changes stop there. Compare the tested merge to its first parent. Include shared data, scripts, mixed and unknown paths in native checks. On Windows ARM64, native checks also build the debug app, verify the ARM64 machine type and run `scripts/browser_smoke.py` against it. PRs never package. |
| Push to `develop` | [Frontend](../.github/workflows/develop-node.yml) runs on matching browser and bridge changes. [Ubuntu](../.github/workflows/develop-rust.yml) runs headless regressions and production Clippy on matching Rust inputs, excluding GPUI-only files. [Windows x86_64 and ARM64](../.github/workflows/develop-windows-cache.yml) warm separate dependency caches. No signing or packaging. |
| Push to `main` | macOS ARM64, Windows x86_64 and Windows ARM64 run full build jobs, smoke-test the release executable and upload test ZIPs and checksums. macOS is signed and notarized. Windows remains unsigned. FFmpeg stays external. No public release or deployment runs. |

Native CI tests packaging safeguards before Rust, verifies [pinned archives](../scripts/ci/prepare_graph.py) on every use and fails on missing or incorrect libraries. Match the exact Cargo pin and update all platform digests together. Keep the Windows ARM64 FFmpeg download checksum-pinned. Preserve separate caches per platform and architecture, reduced debug symbols, the 20-minute compile and 10-minute test limits, longer local source-build allowance and 35-minute PR job limit.

Restore [regression executables](../scripts/ci/regression_cache.py) only on an exact platform, toolchain, input, embedded asset and dependency match. Always run both. Packaging builds compile fresh. Dependabot PRs only restore Rust caches. On a cache miss, the `develop` workflow uses the same Windows toolchain and cache keys as desktop CI to compile test and Clippy dependencies. On ARM64 it also builds the debug binary to cache GPUI dependencies for the PR smoke test. PRs targeting `develop` can restore these caches. Caches saved by a PR are limited to that PR. Only a manual `develop` benchmark can publish the Ubuntu dependency image. Use immutable digests and read-only access for samples on fresh runners. Keep the [installer](../scripts/ci/ubuntu-deps/install.sh) shared.

### Dependencies

[Dependabot](../.github/dependabot.yml) targets `develop` weekly for npm, Cargo including transitive dependencies, and Actions. Security updates target `main`. Keep major upgrades separate, update lockfiles deliberately and merge manually after review.

[Dependency audit](../.github/workflows/dependency-audit.yml) runs `npm audit --package-lock-only --include=dev --audit-level=low` on PRs, `main` pushes, manual and scheduled runs. Only the weekly schedule runs the pinned prebuilt `cargo-audit` on the entire lockfile, including optional and development dependencies. Keep read-only permissions and informational warnings. Do not suppress failures or auto-fix dependencies. Schedules use the default branch configuration.

### Packaging and signing

The [packager](../scripts/ci/package.py) includes both READMEs and the OpenSSL runtime and license. Check the PE machine type of `folder.exe` and both OpenSSL DLLs against each Windows architecture. Use `--test-windows` to run the staged `folder.exe help` with only System32 on `PATH` before creating each ZIP. Relocate macOS libraries before signing. Keep the [Python signing gate](../scripts/ci/sign_macos.py), workflow conditions, cleanup and artifact names consistent.

- Manual `main` runs package all three targets. Signing requires `sign_macos=true`. On `develop` that opt-in builds only the signed macOS test artifact with the `-develop` suffix. No other ref can sign. Use distinct manual concurrency groups.
- Credential storage and manual signed dispatches require owner authorization. Keep the private Chinese owner guide outside Git. Never include passwords, keys or certificate details in source, logs, caches or artifacts.
- Limit credentials to the signing step. Use `MACOS_SIGNING_CERTIFICATE_BASE64`, `MACOS_SIGNING_CERTIFICATE_PASSWORD`, `MACOS_SIGNING_IDENTITY`, `APPLE_TEAM_ID`, `APPLE_ID` and `APPLE_APP_SPECIFIC_PASSWORD`. Use an Apple Account app-specific password with two-factor authentication. No login password or API key is needed.
- Clean up the temporary random-password keychain on all exits. Sign nested code before the app with hardened runtime and timestamps. Require accepted notarization, stapling and verification before the final ZIP and checksum. Verify hosted results before reporting a successful build.
