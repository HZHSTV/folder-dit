# Repository guide

[English](AGENTS.md) | [简体中文](AGENTS.zh-CN.md) · [User guide](README.md) · [Development and CI](docs/development.md) · [Code review](docs/ai-code-review.md)

## Before changing code

- Check the branch, base and worktree. Preserve unrelated edits and formatting. Follow [.editorconfig](.editorconfig) for UTF-8, LF and final newlines.
- Read the sections below for the affected behavior. Follow [Development and CI](docs/development.md) for setup, required checks by change, dependency updates, packaging and signing. Verify visible UI changes in a running app. Report skipped checks and pre-existing failures separately.
- Use disposable media and isolated settings for tests, including imports, display names, bulk actions, moves and Trash. Never use this checkout as a sample media project.
- Keep English and Simplified Chinese UI and documentation equivalent. Update linked language pairs together. Put end-user workflows and offline recovery in the READMEs, implementation constraints here and commands in the development guide. Link to manifests and workflows for changing version pins and schedules.
- Keep the private Chinese signing guide and certificate details outside Git. Credential storage and manual signed builds require owner authorization. Never expose secrets or private keys.

## Where changes belong

The `folder` Rust package follows MVC. Views own rendering, textures, widget state and input. Route persistent changes, filesystem operations and application transitions through the Rust controller. Keep the model and media services independent of GUI frameworks.

| Area | Entry points and responsibility |
| --- | --- |
| Startup | [main](src/main.rs) and [CLI](src/cli.rs) dispatch native, browser, IPC and command-line modes. [Library](src/lib.rs) handles registration, scanning and probes. |
| Native | The default `gpui-desktop` feature connects [GPUI](src/desktop.rs) and [panels](src/desktop/) to the [native adapter](src/browser/native.rs) on macOS/Windows. [Legacy egui](src/view/) is gated by `native-gui`. |
| Browser | [React, TypeScript and Ant Design](desktop/renderer/) render the UI. [Rust browser host](src/browser/) serves embedded assets, owns dialogs and manages the child. No bundled browser, runtime Node.js, external UI assets, unrestricted file access or shell bridge. |
| Protocol | Keep [wire types](desktop/shared/protocol.ts), [host](src/browser/host.rs) and [IPC](src/ipc/) synchronized. Validate requests, drive workers and emit state and image events. Retain strict TypeScript checks. |
| State | [Model](src/model.rs) and [selectors](src/model/) own state, filters and tape coordinates. [Controller](src/controller/) coordinates transitions, workers, cancellation, persistence and shutdown. |
| Media | [Services](src/services/) deliver decoded RGBA images and playback frames through the model. [Presentation](src/presentation.rs) provides a GUI-independent repaint callback. |

## Sessions and commands

- The native window owns session lifetime. A companion browser, legacy map link or guest cannot stop or prolong it. Preserve browser-only owner shutdown and cleanup on stdin EOF, transport failure and backend exit. Reserve stdout for JSON Lines and stderr for diagnostics. Preserve IDs and propagate errors.
- Bind the owner to loopback. [Sharing](src/browser/sharing.rs) is off by default and uses a separate listener on a selected private IPv4 address with its own random invitation. No wildcard, public bind, port forwarding or cloud fallback. Keep per-launch authentication, exact Host/origin checks and bounded requests and workers. Revoke invitations on project change or stop.
- Enforce the guest allowlist at the host and again in IPC. Guests can browse, control shared playback, mark ranges and edit selected-media metadata. Keep dialogs, host preferences, rules, bulk actions, files, Trash and shutdown host-only. Block generic guest shortcuts that could invoke them.
- Route state, poll and command results through [guest projection](src/browser/guest.rs). Retain project name and relative paths. Exclude host paths, organization plans/reports and free-form diagnostics. Preserve owner responses. Guests use host-decoded images without an audio stream or local FFmpeg.
- Pair cached state and `stateRevision` atomically, including autonomous playback and probes. Tag session-only responses. Reject older state and session data independently of `commandRevision`. Only polls advance the image cursor. Keep eligible images even when discarding stale state.
- Validate project, selection and command revisions atomically. Preserve raw predecessor responses for dependent commands. Native actions return the resulting state/session before resolving. Keep guards captured by previously invoked commands.
- Prepare and complete GPUI file actions on the background executor. Only the owner-bound OS picker runs on the UI thread. Release GPUI update borrows first. Hold the dialog guard through acknowledgement and snapshot publication, including cancellation and failure. Obtain destinations through owner-native dialogs.

## Storage and file preservation

### Project metadata

- [Project storage](src/project_storage.rs) opens `.dit-folder/project.lbug`. Existing local data is authoritative. Report invalid or future versions and preserve the files. Read-only scans never migrate settings.
- Migrate legacy SQLite with its online backup API, including committed WAL. Validate SQLite integrity and foreign keys. Back up and validate TSV, SQLite and legacy `dit-config.json` before migration. Keep old home databases intact. Publish new databases atomically without overwriting, then reload at the final path.
- [Graph upgrades](src/tagging_graph/upgrade.rs) must lock the original, stop for pending recovery, verify a byte-exact backup and upgrade a separate copy. Compare the reopened metadata, IDs, revisions, counters and history. Retain the backup before [exchanging files](src/tagging_graph/exchange.rs). Check the actual displaced file against the locked original before cleanup. Block opening or recreating a project with unresolved `.upgrade` data. Keep read-only sources untouched. Exercise the prior-format fixture and [recovery instructions](README.md#recover-an-earlier-project-database) when updating the engine.
- [TagStore](src/tagging.rs) validates dimensions, acyclic trees and one optional endpoint per media/dimension. Derive ancestors. [Graph persistence](src/tagging_graph.rs) checks [file identity](src/tagging_graph/file_id.rs) before reusing handles and rejects stale revisions in transactions. Preserve `Media → Assigned → Tag → InDimension → Dimension` and `Tag → Parent → Tag`. Keep [legacy normalization](src/tagging_sqlite.rs) and [schema tests](src/tagging_schema_tests.rs).
- Preserve stable IDs, optional fields and historical paths. Deleting media nulls history references without removing snapshots. Database import reads its source read-only and replaces tag data and display labels. Export includes those mappings. Neither changes originals.
- [Presets](src/preset.rs) use bounded version-2 JSON and accept v1. Include dimensions, hierarchy, shortcuts, order and options only. Match dimension names and complete label paths. Preserve local IDs and assignments. Validate before a single transaction. Never overwrite exports. Omit reserved Ctrl/Command+R/D/I/O bindings but retain tags and plain letters.

### Identity and file operations

- Use actual relative paths for selection, playback, tags, tree leaves and proxy inputs. [Fingerprints](src/media_identity.rs) combine full size with SHA-256 of the first `min(size, 1 MiB)` source bytes. Only reconcile unambiguous missing/new pairs. Allow duplicates and retain prior identity on read failures.
- [Display names](README.md#display-names-and-file-moves) affect presentation and search only. Derive stems from source names or preserved `original_names`. Allow duplicate labels for different paths. Generate bulk labels in one transaction and skip uncategorized media. Clearing a label removes only its mapping.
- Use the system time zone and the timestamp’s daylight-saving offset for capture times, generated dates and filters. Show invalid or zone-less input as original text. Fall back to modification time, then manual date. Keep a stale manual-date draft until explicit reload.
- Exclude `.dit-folder`, `dit-config.json`, `.folder-dit-proxies`, configured caches, `.folder-fastcopy-*`, `.folder-dit-export-*.tmp.mp4` and `.folder-encoder-*` from scans. The GUI omits unknown extensions. CLI scans include them.
- [Organization](src/controller/organization.rs) requires preview and explicit execution. Disable edits and project switches during the cancellable worker. Update every path-keyed record on moves. Preserve collision handling, rollback and error reporting. Cancellation retains completed work. Publish authoritative tags and join cleanup before shutdown saves.
- [File operations](src/file_ops.rs) retain hard-link moves and no-overwrite publication. For copies, stage on the destination volume, flush and verify before publication. Only Rust removes the source, after success. Preserve the source and clean owned output on failure.
- [Windows FastCopy](src/file_ops/fastcopy.rs) is optional. Search registered/common locations, absolute `PATH` entries and an absolute `FOLDER_FASTCOPY` override. Fall back to built-in copying when absent or unlaunchable. Never auto-install or use move, sync or delete modes. Preserve job deadlines and cleanup. Tests need no installed copy.
- `copy_verify_hash` defaults on for both engines, fallback and rollback. Verify full SHA-256 content, with built-in source hashing during copy and [destination readback](src/file_ops/verification.rs) unbuffered on Windows. Disabling hashes retains size, flush, cleanup and collision checks.

## Workspace and search

- Keep GPUI and browser menus, controls and layout aligned. Native macOS uses the system menu bar. Windows and browsers use in-window menus. Share native action definitions, update translated labels and handle hover switching without stale close events.
- Keep **Tag Settings → Preview → Video Map** mounted in order. Guests omit Tag Settings. Reuse the main session, selection, media IDs and subscription. Preserve drafts, filters and layout across tab switches. Cancel hidden gestures and disable hidden shortcuts. Join isolated demo workers before quit.

### Video Map

- [Video Map](src/video_map/) projects bounded trees. The [controller](src/controller/video_map.rs) serves [GPUI](src/desktop/video_map.rs) and [React](desktop/renderer/components/VideoMap.tsx). Advance `AppModel.map_revision` on inventory, probe or tag changes. Send `mapRevision` without comparing or serializing all media on playback ticks.
- Entering the map pauses playback. Map selections suppress autoplay and continue buffering. Guard drops by project and revision, save branch assignments atomically and retain unrelated dimensions. Guests can drop only the selected video. Apply local Boolean search and unlabeled filtering across all dimensions before grouping and counting. Refit on filter changes. Discard stale read-only results without changing shared filters or selection.

### Labels and shortcuts

- Keep classification panes and shortcut focus local. Names are limited to 512 trimmed UTF-8 bytes. Keep oversized drafts editable. `TagStore::upsert` enforces unique sibling names after trimming and ASCII folding. Load legacy duplicates. Confirm `merge_duplicate_rules` against `rulesRevision`, keep earliest IDs/settings and recursively remap children and assignments atomically. Cancel preserves drafts.
- Bind shortcuts per dimension. Capture and sort multiple letters/digits with optional modifiers, save on blur and clear with Escape. Delay a single key that could form a chord. Toggle exact endpoints in visible dimensions in one save, advance on acknowledgement to the next unfilled pane with labels and support immediate repeat to clear. Keep media selected. Browser users can disable character shortcuts per tab.

### Library filters

- [Tree leaves](src/media_tree.rs) retain original indices. Filter branches, navigate in rendered order and expand selected ancestors. Only videos show duration badges. Distinguish loading (`…`), unknown (`--:--`), `MM:SS` and `H:MM:SS`.
- Keep one compact [query input](desktop/renderer/mediaSearch.ts) with syntax help. Align [browser](desktop/renderer/searchSuggestions.ts) and [native](src/search_query/suggestions.rs) completion for every qualifier and all dimensions. Replace only the caret token, quote safely, preserve focus and IME, reject stale contexts and respect Escape. Enter completes an open suggestion before submission. [Chips](desktop/renderer/searchChips.ts) select exact draft ranges inline. Only Search/Enter applies a draft.
- [Rust filters](src/model/filters.rs) and [expressions](src/model/filter_expression.rs) implement [search semantics](README.md#search-the-library) across library, strip, navigation and tape. Preserve literal phrases, repeated qualifiers, parentheses, precedence and strict/inclusive ranges on round trips. Bound strings, depth to 8 and nodes to 64 on both sides. Keep leaves flat. Reject malformed proposals atomically.
- Require finite ordered nonnegative bounds. Video-only predicates need known metadata. Resolution also accepts images. Prefer a positive finite average frame rate, then nominal, otherwise null. Preserve negation of missing data. Include normalized expressions in `filterRevision`. Capture it on edit as `expectedRevision`, use displayed revision on Clear and reject stale submissions. Reset shared session filters on project change.

## Playback, caching and export

- Keep scan, probe, cache, decode and encode work off the UI thread. Check worker identity and selection before accepting results. Pass paths as process arguments. Cancel obsolete work on selection changes and stop all subprocesses on shutdown.
- Preserve [keyboard controls](README.md#keyboard-controls), including timeline focus. Ignore text entry, dialogs and divider focus. Unmodified Space ignores repeats. Paused Left/Right repeats at 1/24-second steps, clamped in Clip mode. Speed changes preserve position, pause and marks. Scale pacing and host audio together, leaving source timestamps, steps, proxies and exports unchanged.
- [Source Tape](src/model/source_tape.rs) uses `visibleIndices` order, stable source indices, seekable positive finite durations, skipped counts and exact cumulative offsets. Hash ordered indices, source path/size/mtime and segment start/duration. Validate `source_tape_seek` against revision and generation even for the owner. Preserve play state, advance only on natural completion and stop without wrap. Offset only the selected source’s markers and buffer. Legacy egui stays clip-only without changing stored mode.

### Proxies and worker limits

- [Proxies](src/proxy.rs) use two-second H.264 TS chunks at 24 fps, 500 kbps maximum and 1 Mb buffer. Respect hardware preference and software CRF 32 fallback. Key caches by source, resolution and processing parameters. Retain a one-chunk decoder lookahead. Play original audio with `ffplay`.
- [Scheduling](src/idle_proxy.rs) immediately prepares the selected chunk and reuses it on Play. Buffer to EOF even while paused or active. Natural playback keeps the cursor. Explicit seeks and selection, resolution or cache changes cancel obsolete work. Foreground decoding takes priority.
- Prepare other videos sequentially after selected buffering and [input idle](src/system_idle.rs). Invalid readings suspend idle work. Cancel on input, foreground work, project/cache changes, disablement or shutdown. Resume from completed chunks and stop at budget. Only evict inactive completed chunks inside the chosen cache root. Never delete a parent or metadata directory.
- [Process supervision](src/proxy_process.rs) caps children at eight including deferred cleanup. Allow three seconds for admission. Serialize hardware access and fall back on contention. [Encoder](src/proxy_encoder.rs) stall/total limits are 5/30 seconds for hardware and 60/180 for software. Only advancing frame/time resets stalls. Validate before releasing ownership or publishing. Cancellation and contention never quarantine hardware. Cancellation never starts fallback.
- [Decoders](src/video_decode.rs) use bounded temporary raw files and the same process permits. Hardware/software frame and exit limits are 5/30 seconds excluding pause. Preserve delivered-frame count on fallback. Use unique unpublished files and logs. The single reaper retains files and permits until deferred children exit.

### Range export

- [Range export](src/video_export.rs) requires distinct finite points within the known duration. Reorder after either mark. Keep range controls source-local. Export the original to a new H.264/AAC MP4, using software CRF 18 or hardware-specific quality. Cancel and remove partial output on failure. Reject speed and processing changes during export.

## Preferences and accessibility

- [Project settings](src/preferences.rs) own `.dit-folder/config.json`. Preserve the defaults `autoplay=true`, `file_view=tree`, `playback_mode=clip` and `playback_speed=1.0`. Reject invalid values without replacing the existing file. Accept speeds 0.25, 0.5, 0.75, 1, 1.25, 1.5, 2 and 4. Prompt only for a missing proxy path and resolve relative paths from the project root. Default `proxy.idle_render` to true. Keep `proxy.idle_seconds` an integer from 5 to 3600 (default 15). Submit once on Enter/blur via `idle_delay` or `set_idle_proxy_delay`, even when idle rendering is off.
- Persist `video.decode` and `video.encode` independently. Default to software decoding on Windows and hardware on macOS, with hardware encoding preferred. Retain D3D11VA, NVENC/QSV/AMF and VideoToolbox paths. Read legacy `proxy.hardware_decode` only when `video` is absent. Cancel obsolete work while retaining position and pause.
- [Global preferences](src/appearance.rs) in `~/.folder/appearance.json` preserve mode, language, fullscreen, `preview_audio` and `onboarding_complete` together. Save through Rust across sessions and preserve unrelated fields. Auto follows live system appearance and supported locale, with English fallback. Explicit choices are `light`/`dark` and `zh-CN`/`en`. Keep host language changes owner-only, validate dialog locale and keep guest locale local. Never translate filenames, paths, tags or unknown diagnostics by substitution.
- Host audio starts muted at 50. Accept integer 0–100 even while muted. Apply changes across clips without resetting playback or invalidating edits. Apply native fullscreen once. Browser fullscreen targets the document root. Retry denied startup activation silently once on a user gesture and respect explicit exits.
- Share the first-run guide across [GPUI](src/desktop/setup.rs) and the [owner browser](desktop/renderer/components/SetupDialog.tsx). Default missing `onboarding_complete` to false. Persist dismissal through `finish_onboarding`. Keep the guide accessible from Settings and surface failed checks even after Skip. Exclude onboarding, installation details and logs from guest responses.
- Run [media checks](src/media_tools.rs), [manager discovery](src/media_tools/discovery.rs), installation and picker validation on [controller workers](src/controller/media_tools.rs). Preserve invalid settings and prompt for repair. Recheck all three tools after installation. Offer [OS-specific guidance](README.md#set-up-ffmpeg), including an upgrade first on Windows builds older than 17763 without WinGet.
- Require an explicit owner action for each `install_media_tools` request. Use only [fixed Homebrew or WinGet commands](src/media_tools/installer.rs) with cancellation, time and output limits. Keep MacPorts elevation in Terminal. Offer a manager update or source refresh on failure, then a local, editable error log for manual sharing. Never upload it. Optional bundled scripts run manually, reuse validated tools and prefer package managers before publisher downloads. Preserve invalid settings and manual selection when Python is unavailable.
- Target WCAG 2.2 AA and applicable WCAG2ICT guidance. Share [palette tokens](desktop/shared/colors.json) and contrast tests. Preserve accessible names, visible focus, tab order, modal isolation and focus restoration. Keep full labels and visible shortcuts, button alternatives to dragging and keyboard dividers. Keep layout local and stack at narrow widths. Preserve preview, library, filmstrip, classification and initially collapsed metadata. Dividers support arrows, Shift and Home/End. Scale native geometry, virtualization and text together. Preserve browser zoom, page scrolling and Shift+scroll map panning. Record limits in the [audit](docs/accessibility-audit.md).
