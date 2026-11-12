# Rust 1.91 compatibility patch

This directory vendors `gpui-base` **0.9.1** from the official crates.io archive,
retaining original license files (LICENSE-APACHE).

- Source: https://static.crates.io/crates/gpui-base/gpui-base-0.9.1.crate
- Archive SHA-256: `f3e9ae5237737cfd110d0ff513fcd9c20f97d98ebabd0a73164068177f0aca4f`
- Upstream repository: https://github.com/longbridge/gpui-kit
- Upstream source revision: `39ab849a93b5f15507b969164d49891db8d5b470` (from archive metadata).

The only production-source changes are in `src/text_selection.rs`:
Replace `AtomicU64::try_update` with its Rust 1.91-compatible name
`fetch_update`. Both relaxed orderings, the checked-increment closure, return
value, and exhaustion error handling remain unchanged.
All other retained original crate files are byte-for-byte unchanged.

The application patches this exact crate through Cargo's crates.io patch table.
Remove this vendor override when the selected upstream GPUI version supports the
project's Rust baseline without this patch.

The unused upstream `Cargo.lock` is omitted. These vendored libraries resolve
through the application root `Cargo.lock`, which is audited with development
and optional dependencies included. The omitted standalone lockfile is not
used to build or test the application.
