# Rust 1.91 compatibility patch

This directory vendors `gpui-pre-util` **0.3.12** from the official crates.io
archive, retaining its original Apache-2.0 license in `LICENSE-APACHE`.

- Source: https://static.crates.io/crates/gpui-pre-util/gpui-pre-util-0.3.12.crate
- Archive SHA-256: `52ead57ff96b5a34e71d64758080347066d667e0c4bd4ff71e85f3a50643fa3e`
- Upstream snapshot: `zed-industries/zed` commit
  `d2a4fb6ded7c470be25d1541281da3882495b65b` (from package metadata).

The only production-source change replaces the unstable slice `as_array()`
conversion in `TypeIdHasher::write` with stable `TryInto<[u8; 8]>`. It preserves
native-endian hashing of the first eight bytes, ignores trailing bytes, and
leaves the short-input handling unchanged. A focused regression test checks
both exactly eight bytes and a longer input against the native-endian value;
the original tests are retained. Other retained shipped files are unchanged.

The application patches this exact crate through Cargo's crates.io patch table.
Remove this vendor override when the selected upstream GPUI dependency supports
the project's Rust baseline without this patch.

The unused upstream `Cargo.lock` is omitted. These vendored libraries resolve
through the application root `Cargo.lock`, which is audited with development
and optional dependencies included. The omitted standalone lockfile is not
used to build or test the application.
