# Repository guide

[English](AGENTS.md) | [简体中文](AGENTS.zh-CN.md)

## Project shape

- This is a single Cargo package named `folder`, using Rust edition 2024. There is no web frontend or application server.
- `src/main.rs` owns the eframe/egui desktop UI, CLI dispatch, worker channels, FFmpeg playback, display-name actions, and coordination of explicit file mutations such as Trash.
- `src/lib.rs` owns project registration, scanning, and media metadata probing.
- `src/proxy.rs` owns on-demand proxy encoding, cache identity, completed-chunk publication, and cache cleanup.
- `src/preferences.rs` owns `ProjectConfig` loading, saving, and legacy migration to each media project's `.dit-folder/config.json`; autoplay defaults to enabled and `file_view` defaults to `"tree"`.
- `src/project_storage.rs` opens `.dit-folder/project.sqlite3` and migrates legacy SQLite/TSV through checked snapshots and backups without replacing existing local metadata.
- `src/media_identity.rs` fingerprints original sources and reconciles unambiguous moves while preserving stable media IDs.
- `src/video_export.rs` exports selected source ranges as new MP4 files with cancellation and no-overwrite publication.
- `src/media_tree.rs` owns the pure indexed directory-tree model built from imported media paths, without filesystem I/O.
- `src/tagging.rs` owns the tag model, path-based application maps, and legacy TSV loading. `src/tagging_sqlite.rs` implements bundled SQLite persistence; `src/tagging_schema.sql` is the canonical version-2 schema. Display labels use `media_labels(media_id, display_label)`, linked to `media(id, relative_path)`.
- `src/file_ops.rs` owns date conversion, no-overwrite moves, and OS-specific Trash implementations.
- Tests use `#[cfg(test)]` modules, mostly inline; `src/label_tests.rs` tests display-name actions and source/playback preservation, and `src/tagging_schema_tests.rs` tests migration, normalization, and constraints. `examples/probe_check.rs` is a diagnostic example that should receive an explicit media path.

## Commands and verification

- Build: `cargo build --locked`.
- Launch the native GUI: `cargo run --locked` with no application arguments.
- Inspect CLI usage: `cargo run --locked -- help`.
- Test Rust behavior changes: `cargo test --locked`.
- Check formatting when changing Rust: `cargo fmt --all -- --check`. Avoid reformatting unrelated code; report pre-existing failures separately.
- `ffmpeg`, `ffprobe`, and `ffplay` are runtime tools, not Cargo dependencies. Overrides are `FOLDER_FFMPEG`, `FOLDER_FFPROBE`, and `FOLDER_FFPLAY`.
- Media tests that skip their work if FFmpeg cannot start do not verify playback in that environment. Report that limitation when interpreting test results. Verify visible UI behavior in the running application when a change affects the desktop flow.
- For documentation-only edits, verify the documented commands and behavior against the source; a full rebuild is not necessary solely for prose changes.
- `.github/workflows/desktop.yml` runs Rust 1.91.0 locked tests and release builds on macOS 15 ARM64 and Windows Server 2025 x86_64, plus formatting on macOS. Keep FFmpeg/ffprobe/ffplay installation and preflight checks mandatory, so hosted media tests do not silently skip missing tools. Artifacts are unsigned test packages with external FFmpeg requirements; there is no release publication or deployment. Do not claim hosted jobs passed without their run results.

## Working conventions

- Keep changes focused and preserve unrelated working-tree edits. Follow `.editorconfig` for UTF-8, LF endings, and final newlines.
- Preserve the current Chinese UI text unless the task calls for localization changes. Keep README usage and behavior descriptions consistent with implemented controls.
- Keep `README.md` and `README.zh-CN.md`, and `AGENTS.md` and `AGENTS.zh-CN.md`, equivalent and linked in both directions. Update both languages when their documented behavior or instructions change.
- Keep scanning, metadata probing, and decoding off the GUI update path. Preserve the existing worker-result checks when changing asynchronous selection or preview behavior.
- Preserve subprocess cleanup when stopping playback, changing selections, or dropping the app. Pass media paths as process arguments, not interpolated shell commands.
- Space toggles the selected video's play/pause, including with timeline focus. Handle one unmodified press only; ignore auto-repeat, text inputs, and open dialogs. Preserve this behavior when changing keyboard focus or playback controls.
- While paused, Left/Right step by one 24 fps preview frame (`1/24` second), including with timeline focus; held arrows repeat. Clamp to the video start/end and ignore stepping during playback, text input, or open dialogs. This is preview-time stepping, not native source-frame indexing.
- Generate proxy video in bounded two-second H.264 TS chunks at 24 fps. Start current-chunk preparation immediately when a video is selected for preview, including with autoplay off; Play must reuse matching in-progress preparation. Paused previews prepare only the current chunk; playback may prepare at most one chunk ahead. Preserve pause deferral of lookahead, cancellation on stop/seek/selection/resolution changes, completed-chunk reuse, and source invalidation. Audio plays from the original through `ffplay`.
- Keep cache cleanup inside the configured proxy directory, defaulting to `<project>/.dit-folder/proxies` or `<custom-folder>/.folder-dit-proxies`, with a best-effort 512 MiB limit per chosen cache root. Preserve existing saved cache locations. Proxy generation and use are local, with no cloud upload. Never treat `.dit-folder` itself or a containing folder as disposable, publish incomplete chunks, or evict chunks in active use.
- Video range export requires two finite I/O points within the known source duration. Auto-order them after either marking action by swapping whenever Out < In, including when In is moved past an existing Out; equal endpoints remain invalid. Export from the original file as H.264 CRF 18/AAC MP4; preserve the source, atomically refuse destination overwrites, and remove partial output on cancellation/failure. Keep export off the UI thread and clean up its subprocess. I/O shortcuts respect text focus; selected-video controls take precedence over preserved legacy tag bindings, and the editor must reject new I/O bindings.
- Duration badges belong on video thumbnails only. Keep loading (`…`) and unavailable (`--:--`) states distinct; reject invalid metadata and format valid lengths as `MM:SS` or `H:MM:SS`.
- Preserve original media indices in tree leaves, including thumbnail duration badges. Filtering should retain only matching branches; next/previous navigation must follow tree render order and expand the selected file's ancestor folders. Keep the **目录树**/**列表** switch synchronized with the saved `file_view` preference.
- **生成名称 (R)** and **批量生成名称** generate display labels only. Preserve the date/category/optional-shot/original-stem recipe, stable repeated generation, and duplicate labels for distinct actual paths. Save mappings in SQLite; never rename or move source files as part of these actions. Bulk generation skips uncategorized files and saves all label changes in one transaction.
- Use actual source paths for the media tree, selection, playback, thumbnails, proxies, and application tag maps, with stable media IDs connecting persisted metadata. Display labels affect presentation and search only. Show the source path separately, search both path and label, and let **清除显示名称** remove only the label mapping.
- For separately authorized physical moves or directory-organization changes, preserve no-overwrite behavior, collision handling, database/file rollback, and accurate error reporting. Keep all path-keyed records, including display labels, consistent with such moves.
- Use temporary fixtures for display-label persistence and file-mutation tests. Do not exercise label generation, bulk changes, Trash, or database import on the user's real media as a routine smoke test.
- Active project metadata belongs in `.dit-folder/project.sqlite3` and `.dit-folder/config.json`; only the recent-project registry remains at `~/.folder/projects.tsv`. Config schema is `{"version":1,"autoplay":true,"file_view":"tree","proxy":{"directory":".dit-folder/proxies"}}`. Optional `file_view` accepts `"tree"` or `"list"`, defaulting to tree. Resolve relative proxy paths from the project root, never `.dit-folder` or the working directory; absolute custom paths remain valid. Tests must use temporary paths without repurposing real settings or registry data.
- Preserve authoritative local metadata: an invalid existing local database/config must error rather than be replaced by legacy data. Migrate old SQLite using its online backup API (including committed WAL), validate and back up before atomic no-overwrite publication, and reload at the final path so media IDs retain the correct database origin. Keep old home databases untouched as recovery sources, unused after local publication. Back up and validate old root `dit-config.json` before removing it; preserve existing proxy path semantics. Read-only scans must not migrate settings.
- Exclude `.dit-folder`, legacy `dit-config.json`, `.folder-dit-proxies`, and the configured cache directory from media scans. Do not create sample project metadata in this code repository during development; it belongs to folders opened as media projects.
- Tags and display labels are associated with actual project-relative source paths. Generating a new display name must not change these keys. Derive new stems from unchanged source filenames; reuse legacy `original_names` entries when present without modifying those records during display-name generation.
- Display shooting times in the laptop's current system timezone, including the UTC offset and applying the daylight-saving rules appropriate to the timestamp. Keep unparseable or timezone-less timestamps visible as marked original values without inventing a source timezone. Generated display-name dates and date filters must use the same local-date conversion, including the file-modification-time fallback. Do not introduce a hardcoded timezone or use today's UTC offset for every historical timestamp.
- Preserve third normal form: `media` owns unique relative paths and optional size/first-chunk SHA-256; derive hashed byte count as `min(size, 1 MiB)`. `tag_tree_roots` assigns tree codes only to roots, and descendants inherit through `tag_rules.parent_id`. `media_tag_assignments` stores only each selected endpoint (which may have children); derive tree and ancestor paths instead of persisting duplicate tree/position/path arrays. No assignments means unmarked; there is no `media_marks` table.
- Enable SQLite foreign keys and preserve semantic validation for acyclic tags, valid root membership, and at most one selected endpoint per media/tree. Saves and schema migrations are transactional; reject unsupported future versions. Keep optional labels, origins, and dates linked by media ID. Operation-history old/new paths are historical snapshots, not path foreign keys; deleting media nulls the history reference without removing snapshots.
- Import reads its source database in read-only mode and replaces destination tag data and display labels; export includes the mappings. Preserve legacy database/TSV compatibility and stable media IDs for existing paths. Do not change source media during import/export or mutate a read-only source while upgrading its representation.
- Media fingerprints use SHA-256 of the first `min(size, 1 MiB)` bytes of the original source plus its full size, never proxy bytes. Preserve metadata only for an unambiguous missing-path/new-path match; duplicate fingerprints are valid, so the index must remain nonunique. Hash-read failures preserve prior identity. Do not describe the prefix fingerprint as a full-content identity guarantee.
- Keep dependency changes deliberate and update `Cargo.lock` with them. Do not claim an MSRV or cross-platform validation that has not been established.

## Current implementation boundaries

- No arguments opens the GUI; `init`, `scan`, `projects`, and `help` are CLI commands.
- Selecting a video autoplays by default; **自动播放视频** persists the choice per project in `.dit-folder/config.json`. Prompt for proxy location only when it is missing; **代理位置** reopens the chooser and saves to the same config.
- The GUI omits unknown extensions; the CLI scanner includes them by default. Extension recognition alone does not prove preview support.
- Display-name generation is a SQLite-only action. The details panel distinguishes **磁盘文件** from **显示名称**, and source filenames remain unchanged.
- **标记入点 (I)** / **标记出点 (O)** set a range, shown by compact white opposing brackets around a neutral range band; keep the red playhead visually distinct. Keep the timeline responsive across the full available preview-panel width, with compact current-time/duration readouts on a separate row. **清除入点** / **清除出点** remove individual markers; **清除范围** removes both. Marking and clearing must only change range selection, never media content. **导出选中范围…** and **分割视频** export through Save As without changing the source. Cancellation is available in the status bar.
- Directory-organization code has no main-interface opener. The stored short-media warning setting has no active warning display. Do not document these as completed user flows.
