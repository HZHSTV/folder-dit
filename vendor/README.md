# GPUI compatibility with Rust 1.91

The native view uses GPUI Kit 0.9.1 and the matching GPUI pre 0.3.12 backend.
These upstream releases use standard-library APIs that are not stable in the
application's declared Rust 1.91 toolchain. Cargo's `[patch.crates-io]` entries
apply the following local compatibility changes without raising that baseline:

| Package | Compatibility change |
| --- | --- |
| `gpui-pre-util` 0.3.12 | Convert the same eight-byte prefix with stable `TryInto` |
| `gpui-pre` 0.3.12 | Omit four optimization-only `cold_path` hints |
| `gpui-pre-platform` 0.3.12 | Select the same platform with `#[cfg]` blocks |
| `gpui-pre-macos` 0.3.12 | Use equivalent lazy `map_or_else` defaults |
| `gpui-base` 0.9.1 | Use the stable `fetch_update` name for the atomic operation |

Each package retains the published source and license. Unused upstream standalone
`Cargo.lock` files are omitted; the audited application root `Cargo.lock` controls
all application dependency resolution. Its
`README.folder-dit.md` records the archive URL, verified SHA-256, and exact
source edits. Keep the package versions aligned when updating GPUI, verify
both macOS and Windows CI on Rust 1.91, and remove overrides when upstream
supports the declared baseline. Do not edit Cargo's shared registry cache.
