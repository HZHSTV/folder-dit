# Rust 1.91 compatibility patch

This directory vendors `gpui-pre-macos` **0.3.12** from the official crates.io archive,
retaining original license files (LICENSE-APACHE).

- Source: https://static.crates.io/crates/gpui-pre-macos/gpui-pre-macos-0.3.12.crate
- Archive SHA-256: `2de7d3f4ad51ac387e822495db363fcc1188d349793365731d054444c4cb06ee`
- Upstream repository: https://github.com/zed-industries/zed
- Upstream source revision: `d2a4fb6ded7c470be25d1541281da3882495b65b` (from archive metadata).

The only production-source changes are in `src/window.rs`:
Replace three unstable `Option::map_or_default` calls with stable
`map_or_else(Default::default, ...)`. The same closures run for present values;
absent values still produce the same default rectangles and sizes.
All other retained original crate files are byte-for-byte unchanged.

The application patches this exact crate through Cargo's crates.io patch table.
Remove this vendor override when the selected upstream GPUI version supports the
project's Rust baseline without this patch.

The unused upstream `Cargo.lock` is omitted. These vendored libraries resolve
through the application root `Cargo.lock`, which is audited with development
and optional dependencies included. The omitted standalone lockfile is not
used to build or test the application.
