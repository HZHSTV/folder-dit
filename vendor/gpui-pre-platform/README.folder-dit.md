# Rust 1.91 compatibility patch

This directory vendors `gpui-pre-platform` **0.3.12** from the official crates.io
archive, retaining original license files.

- Source: https://static.crates.io/crates/gpui-pre-platform/gpui-pre-platform-0.3.12.crate
- Archive SHA-256: `d2b785bdcbd229f762096aebf4f9ae913bdaa9db49794907cabaf516eb55227b`
- Upstream snapshot: `zed-industries/zed` commit
  `d2a4fb6ded7c470be25d1541281da3882495b65b` (from package metadata).

The only source change replaces unstable `cfg_select!` in `current_platform`
with stable `#[cfg]` blocks. It retains each original target predicate, native
platform constructor, headless argument, Windows error handling, and web backend
selection. The predicates are mutually exclusive for the supported targets.
All other retained original crate files are byte-for-byte unchanged.

The application patches this exact crate through Cargo's crates.io patch table.
Remove this vendor override when the selected upstream GPUI version supports the
project's Rust baseline without this patch.

The unused upstream `Cargo.lock` is omitted. These vendored libraries resolve
through the application root `Cargo.lock`, which is audited with development
and optional dependencies included. The omitted standalone lockfile is not
used to build or test the application.
