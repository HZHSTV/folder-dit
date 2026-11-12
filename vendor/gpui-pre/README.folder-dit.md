# Rust 1.91 compatibility patch

This directory vendors `gpui-pre` **0.3.12** from the official crates.io archive,
retaining its Apache-2.0 license in `LICENSE-APACHE`.

- Source: https://static.crates.io/crates/gpui-pre/gpui-pre-0.3.12.crate
- Archive SHA-256: `29db89613527079737f53752eab27fb65c9a7dd94979256c65a0e590c9fd34d8`
- Upstream snapshot: `zed-industries/zed` commit
  `d2a4fb6ded7c470be25d1541281da3882495b65b` (from package metadata).

The production-source changes remove four calls to unstable `std::hint::cold_path()`
from `src/profiler.rs`: two in task-statistics updates and two in optional
profiling paths. These are compiler optimization hints; removing them preserves
control flow, profiling data, and runtime behavior while permitting compilation
on the project's Rust 1.91 baseline. The optional profiler paths receive the same
patch so enabling that feature does not restore the unstable API requirement.
Two pre-existing trailing-whitespace lines in the documentation-only
`src/_accessibility.rs` are normalized. All other retained original crate files are
byte-for-byte unchanged.

The application patches this exact crate through Cargo's crates.io patch table.
Remove this vendor override when the selected upstream GPUI version supports the
project's Rust baseline without this patch.

The unused upstream `Cargo.lock` is omitted. These vendored libraries resolve
through the application root `Cargo.lock`, which is audited with development
and optional dependencies included. The omitted standalone lockfile is not
used to build or test the application.
