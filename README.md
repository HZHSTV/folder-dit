# Folder DIT

[English](README.md) | [简体中文](README.zh-CN.md)

Folder DIT is a desktop application for browsing, tagging, and assigning display names to local photo and video collections. On macOS and Windows it opens a native Rust/GPUI window, preserving the web workspace’s five-panel arrangement, menus, colors, and compact controls. The React, TypeScript, and Ant Design browser interface remains available for guests and as an owner fallback. A Rust host serves the owner interface on the local loopback address and connects to the existing Rust controller and media services through a child process. Optional local-network sharing lets colleagues join the same workspace in their browsers. The original egui interface and a small command-line interface remain available. The GPUI and browser interfaces support Simplified Chinese and English. The original egui interface and command-line diagnostics remain primarily in Simplified Chinese.

The Cargo package and executable are named `folder`.

On Windows, double-clicking `folder.exe` opens the app without a terminal window. Media tools also run without console windows. Launching from an existing terminal still supports command-line output and redirected streams.

## Build and run on macOS

Prerequisites:

- Rust 1.91 or newer with Cargo. The project uses Rust edition 2024 and declares `rust-version = "1.91"`; Rust 1.91.0 is the locally verified baseline.
- Node.js 22.23.5+ (22.x), 24.22.3+ (24.x), or 26.13.1+ (26.x), with npm, to build the browser interface. These minimums include the [November 2026 security fixes](https://nodejs.org/en/blog/vulnerability/november-2026-security-releases). Node.js is not required to run the built application.
- Xcode Command Line Tools, including C++ support, CMake and OpenSSL 3 for LadybugDB.
- FFmpeg tools for video features: `ffprobe` reads metadata, `ffmpeg` generates previews and proxy chunks, and `ffplay` plays audio.
- A graphical desktop session with GPU support and native folder/file dialogs; a browser for the optional browser view and LAN guests.

If needed, install Apple's build tools with `xcode-select --install`. With Homebrew installed, `brew install ffmpeg` installs the media tools; confirm that `ffmpeg`, `ffprobe`, and `ffplay` are on your `PATH`.

CI uses Node.js 22.23.5 from `.nvmrc`. If you use nvm, run `nvm install` and `nvm use` in the repository first. The repository's `.npmrc` enforces the supported Node.js versions during dependency installation.

From the repository root, install the frontend dependencies and launch the native interface:

```sh
brew install cmake openssl@3
export OPENSSL_ROOT_DIR="$(brew --prefix openssl@3)"
export CMAKE_PREFIX_PATH="$OPENSSL_ROOT_DIR"
npm install
npm run dev
```

`npm run dev` builds the TypeScript/React interface and Rust executable, then opens the native GPUI interface on macOS/Windows (the browser interface on other platforms). The Rust host serves compiled local files; this command does not provide hot reload, so rerun it after source changes. The initial screen waits for a project folder and does not automatically scan a directory. The first build downloads dependencies and compiles LadybugDB and the legacy SQLite migration reader. Use **文件 → 关闭应用** (File → Close app) to stop the local host and its media workers. For terminal launches, keep the command running while using the application; Ctrl+C in that terminal also stops the app.

To build without launching, then open the built native interface:

```sh
npm run build
npm start
```

The frontend assets are embedded in the Rust executable at build time, so the built executable does not need the source checkout or Node.js. GPUI renders native controls through the GPU; the desktop window does not embed a browser, WebView, Electron, Chromium, or runtime Node.js. The browser fallback uses your installed browser. The local host and media processing stay on this computer; no cloud backend is used.

The default `gpui-desktop` feature enables GPUI pre 0.3.12 / GPUI Kit 0.9.1 on macOS/Windows; its component versions are pinned, with the Rust 1.91 compatibility patches documented in [vendor/README.md](vendor/README.md). macOS builds embed Metal shader source and compile it with the system Metal runtime, so a separate Xcode Metal toolchain download is not required. Linux and `--no-default-features` builds keep the browser host.

Open the same owner session in a browser using **File → Open browser view**, or launch browser-only mode explicitly:

```sh
npm start -- browser
cargo run --locked -- browser --no-open
cargo run --locked -- desktop --project "/path/to/media"
```

The native window owns the session lifetime: minimizing it, closing a companion browser tab, or disconnecting guests does not stop the host. Closing the native window stops the host, revokes invitations, and cleans up media workers. Sharing is still off by default; enable **LAN collaboration** and send friends the invitation URL. They need only a browser on the trusted LAN.

The original egui interface remains available through the optional `native-gui` feature:

```sh
cargo run --locked --features native-gui -- gui
```

To build an optimized executable, build the frontend first:

```sh
npm run build:ui
cargo build --release --locked
./target/release/folder
```

SQLite is linked through `libsqlite3-sys` with its `bundled` feature, so a separate SQLite server or command-line installation is unnecessary. The source also contains Windows and Linux integration, but macOS commands above are not setup instructions for those platforms.

### Automated test builds

[Desktop CI](.github/workflows/desktop.yml) runs on pushes to `main`, manual dispatches, and eligible pull requests. PRs from this repository’s `develop` branch and PRs limited to the project guides, `docs/`, Copilot instructions, Dependabot configuration, or the dependency audit skip the desktop jobs. On other PRs, both platforms install locked npm dependencies and build the browser assets with TypeScript checking. macOS runs the frontend unit suite once. PRs limited to the browser client, renderer, tests, HTML entry point, TypeScript configuration, or npm files finish after the frontend checks. Changes to shared data, build scripts, Rust, or other native inputs also run the packaging safeguards and native checks. On native macOS 15 ARM64 and Windows Server 2025 x86_64 runners, Rust 1.91.0 runs focused headless regressions and checks the production native app with `cargo clippy --locked --lib --bin folder -- -D warnings`. Rust dependencies and their build outputs are cached separately for each platform. Desktop PRs can reuse the two compiled regression executables when the runner, toolchain, repository files, browser assets and target-specific dependencies match. Every eligible PR runs the selected tests. Dependabot PRs only restore Rust caches. Packaging jobs compile fresh executables. Pull requests do not build release executables. Each native regression job installs and checks `ffmpeg`, `ffprobe`, and `ffplay`; missing media tools fail the job. Cross-platform validation depends on the actual workflow results. Pushes to `main` and manual runs from `main` also build release executables with the current browser assets, run the embedded-host smoke test, and package downloadable builds. Manual runs cannot be canceled by later pushes. Node.js is build tooling and is not shipped.

Pushes to `develop` that change Rust sources outside `src/desktop.rs` and `src/desktop/**`, Cargo or toolchain files, vendored crates, shared desktop data, or inputs to the Rust workflow trigger [Develop Rust checks](.github/workflows/develop-rust.yml). One Ubuntu 24.04 job runs the same essential headless regressions and production-target default-feature Clippy with a separate Rust cache and verified FFmpeg tools. It does not install Node.js, build browser assets or release executables, package apps, or upload binaries. When Node.js configuration, frontend, package, browser-host, or IPC/model bridge files change, [Develop frontend checks](.github/workflows/develop-node.yml) also runs `npm ci`, `npm run build:ui`, and `npm test` on one Ubuntu runner with npm caching. It builds no Rust executable or downloadable artifact. Pull requests from this repository’s `develop` branch skip the Desktop build job to avoid duplicate cross-platform work.

The [Windows Rust cache workflow](.github/workflows/develop-windows-cache.yml) prepares the desktop dependency cache on `develop` when Cargo, vendored dependencies or cache setup inputs change. PRs targeting `develop` can restore it. To compare Ubuntu dependency setup times, run `gh workflow run develop-rust.yml --ref develop -f benchmark_ubuntu_image=true`. It publishes a dependency-only image to GHCR and measures a digest-pinned pull and the native package install on three fresh runners. Each sample verifies the build tools and FFmpeg codecs. Only `develop` can publish the image. To benchmark a feature branch, pass `-f ubuntu_image_digest=sha256:…` with the previously published digest. The sampling jobs have read-only registry access.

After a successful **Desktop builds** run on a push to `main`, download `folder-dit-macos-arm64-signed-notarized` for the signed and notarized macOS build or `folder-dit-windows-x86_64` from its artifacts. Manual runs from `main` with `sign_macos=true` provide the same signed macOS artifact; otherwise they provide the unsigned `folder-dit-macos-arm64` artifact. The ZIP contains a macOS `.app` or Windows `.exe` and runtime instructions; the artifact also includes a separate SHA-256 checksum. FFmpeg remains an external prerequisite. Manual runs from `main` with the default `sign_macos=false` produce unsigned test packages; those macOS apps are not notarized. Pull-request runs produce no packages.

Pushes to `main` automatically sign, notarize, and package the macOS app using the six repository secrets listed in the signing step of [desktop.yml](.github/workflows/desktop.yml). An owner can also enable signing when manually running **Desktop builds** from `main` or `develop` with `sign_macos=true`. A signed `develop` dispatch runs only macOS ARM64, builds the selected commit, and provides the `folder-dit-macos-arm64-signed-notarized-develop` artifact for testers; it does not change `main`. For example: `gh workflow run desktop.yml --ref develop -f sign_macos=true`. Notarization uses `APPLE_ID`, `APPLE_TEAM_ID`, and `APPLE_APP_SPECIFIC_PASSWORD`; generate the app-specific password at [Apple Account → Sign-In and Security → App-Specific Passwords](https://support.apple.com/en-us/102654) with two-factor authentication enabled. Use an app-specific password, never the normal Apple Account password. No `.p8`, API key ID, or Issuer ID is required; repository Secrets and Actions permissions are still needed. Signing permits a `push` on exactly `refs/heads/main`, or an opted-in `workflow_dispatch` on exactly `refs/heads/main` or `refs/heads/develop`; other events and refs do not sign. Ordinary `develop` pushes do not package or sign. A successful signed run provides the `folder-dit-macos-arm64-signed-notarized` artifact containing `folder-dit-macos-arm64-signed-notarized.zip` and its checksum. Windows stays unsigned. No path publishes a GitHub release or deploys the app. Verify the actual signed workflow results and the downloaded app before treating a build as successfully signed and notarized.

### Dependency maintenance

[Dependabot](.github/dependabot.yml) checks npm, Cargo (including transitive dependencies), and GitHub Actions on `develop` every Monday at 09:00 America/New_York and opens version update pull requests against that branch. Minor and patch updates are grouped per ecosystem. Major updates get separate pull requests. GitHub reads this configuration from the default branch (`main`), which also receives Dependabot security updates. Updates are merged manually after review and passing CI.

[Dependency audit](.github/workflows/dependency-audit.yml) runs `npm audit` on every pull request, pushes to `main`, manual runs, and a Friday 00:00 UTC schedule. The RustSec job runs only on that weekly schedule, installing a pinned prebuilt `cargo-audit` 0.22.2 binary to audit the complete Cargo lockfile. Both audits include development dependencies; the Cargo lockfile also includes optional Rust dependencies. Known vulnerabilities fail the corresponding job, while RustSec informational warnings remain visible. The workflow uses read-only repository permissions and checks dependency metadata without running application code. Cargo dependency PRs run native tests and Clippy on macOS and Windows. npm-only PRs build the browser assets on both platforms and run the frontend suite on macOS.

## Dimensions and Video Map

Project metadata is stored locally in embedded LadybugDB (`.dit-folder/project.lbug`). No database server is required. Opening an existing project migrates its SQLite or legacy TSV metadata through a checked backup and a staged graph, preserving tag IDs, hierarchy, assignments, display labels, original names, manual dates, media IDs/fingerprints, and operation history. The original database and recovery backup remain intact. An invalid existing graph is reported, never replaced with old metadata.

### Recover an earlier project database

Close the previous app before opening a project with this version. LadybugDB 0.23.1 can upgrade a database even if you make no edits. Folder DIT verifies a SHA-256 copy and checks the metadata in a separate upgraded copy before replacing the original. It keeps the old database under `.dit-folder/backups/project-before-upgrade-v49-*.lbug` for projects from 0.22.3. Leave room for both copies.

If the app reports pending recovery, keep the database and its companion files together. Open and close the project in the previous app first. If the backup fails, check free space and write access before retrying.

To return to the previous app, restore the backup for that project and upgrade.

1. Quit every instance. Move the current `project.lbug` and all `project.lbug.*` files together to a safe folder outside the project.
2. **Copy** the pre-upgrade backup to `.dit-folder/project.lbug`. Keep the backup itself.
3. Reopen the project in the previous app and check the labels and dates. This restores metadata as of the backup. Later edits are absent and file moves stay in effect.

### Work with dimensions

In the **Tag Settings** tab, add or rename dimensions such as Day, Sport, Athlete, or Location, then add their labels and shortcuts. Category and Shot are the initial dimensions for compatibility. In the Classification panel, use the dimension buttons to show or hide individual panes. Click a pane heading to direct shortcuts to it. Browser owners and guests can turn off tag shortcuts that use letters or digits without Ctrl, Alt, or Command in Settings → Preferences for their own browser tab. Shortcuts appear in parentheses, such as **Wide shot (W)**. If a name is too wide, its button shortens the display and keeps the shortcut visible. Hover for the full label path. Tag Settings accepts names up to 512 UTF-8 bytes and keeps longer drafts available for correction. Click a label or press its shortcut to select it, and repeat to clear it. A shortcut shared by several visible dimensions toggles their matching labels together. After a successful assignment, focus moves to the next visible dimension that has labels and still needs one. When those dimensions are complete, press Up or Down to choose the previous or next media item. Each video has an optional selected label in each dimension; choosing a child also records its ancestors. Dimensions can be skipped independently.

The bottom workspace tabs are **Tag Settings → Preview → Video Map**. Tag Settings gives dimension and label editing a full page; Preview retains the five-panel workspace; Video Map shows the video tree. Tag Settings is host-only, so guest browsers show Preview and Video Map. The **Workspace** menu also switches pages. Preview and Video Map share the same real project videos and selection. Use any or all project dimensions for grouping, reverse their order, collapse branches, and assign labels in the inspector. There is no separate grouping-depth limit. Day → Sport and Sport → Day are different projections of the same assignments. Use **Hide unlabeled videos** to remove clips with no labels in any project dimension and fit the remaining graph. A clip with even one label stays on the map, including when that dimension is outside the current grouping. Enter a Boolean query in **Search Video Map** and press Enter or **Search**. For example, `duration:>=10s AND (tag:"Interview" OR tag:"Wide") AND NOT draft` shows matching videos at least ten seconds long. As you type, suggestions offer qualifiers, values, project tags and Boolean operators. Use ↑/↓ and Enter or click to complete the token at the cursor. Escape dismisses suggestions. Enter with the list closed applies the search. The query uses the Library syntax and combines with **Hide unlabeled videos**. **Clear search** removes only the query. Each window keeps its own map filters, including guest windows. An invalid query leaves the last successful search in place. Drag a video onto a branch to apply the labels along that branch. An **Unassigned** level clears its dimension. To change just one dimension, drop on an inspector label or **Clear dimension**. Guests can drag the selected video. Drag the canvas or a branch, use the arrow keys, or click the floating direction buttons to pan. The wheel/trackpad also pans; in narrow or enlarged stacked layouts, ordinary scrolling moves the page and Shift+scroll pans horizontally. A normal click still selects a video or collapses a branch. The floating controls inside the map provide zoom, **Fit** to frame the visible graph, and **Reset view** to restore the default zoom/position and expand all branches. Group order, zoom, and pan are local to the window. The current projection is bounded to 2,048 nodes; reduce grouping if that limit is reached. Switching tabs preserves tag-editing drafts, preview layout and drafts, and the map’s grouping, collapsed branches, zoom, and pan. Entering Video Map pauses the shared preview at its current position. A video selected in the map stays paused while its proxy buffers on the host. Return to Preview and press Play to resume. **Settings → Tag Settings** opens the existing editor. **Settings → Preferences** also provides shortcuts to Tag Settings, video processing, proxy location, and FFmpeg tools. Preview shortcuts are inactive while another tab is shown.

LadybugDB is pinned to `lbug` 0.23.1 and compiled from bundled C++ source, with CMake and OpenSSL **3.x**. The first build can take several minutes. On macOS, run `brew install cmake openssl@3`, then export `OPENSSL_ROOT_DIR="$(brew --prefix openssl@3)"` and `CMAKE_PREFIX_PATH="$OPENSSL_ROOT_DIR"` before Cargo/npm builds. Windows requires MSVC C++, CMake, and OpenSSL 3 development libraries; CI sets `OPENSSL_ROOT_DIR` and `OPENSSL_DIR` to the installation and import-library directories. Packaged apps include the OpenSSL runtime and license.

The optional `video-map-prototype` feature still provides `cargo run --locked --features video-map-prototype -- video-map-demo`: an isolated temporary sports-meeting demo, separate from real project storage. Its data is removed after the worker closes.

## Use the desktop app

1. Click **选择项目文件夹** (Choose project folder). The app registers the folder and recursively lists recognized images and videos. If the project has no saved proxy location, choose whether to store proxies inside the project or in another folder. Use **设置 → 代理位置** (Settings → Proxy location) to change this choice later.
2. Select a file to view its preview and available metadata. Videos play automatically by default. Turn off **设置 → 偏好设置 → 自动播放视频** (Settings → Preferences → Autoplay videos) to show a still preview on selection; the setting is saved for this project across launches. Click the preview or **播放** (Play) to start playback, and use the time slider to seek. Metadata and previews load in background workers.
3. Open **Tag Settings** to create user-defined dimensions and their label hierarchies. Focus a shortcut field and record multiple letters or digits in one focus session, optionally with Ctrl / Alt / Shift / Cmd (`A+B` and `Cmd+A+B` are valid); hold the recorded ordinary keys together when using the shortcut. Esc clears it; leaving the field automatically saves a valid tag. Matching shortcuts are outlined red. Each shortcut must be unique within its dimension. Different dimensions may share a key, which toggles their matching labels in visible panes.
4. Apply tags to the selected file using its tag buttons or assigned shortcuts. Search by source filename/path or display name, applied tag, or an inclusive `YYYYMMDD` date range.
5. Use **生成名称 (Ctrl/Command+R)** (Generate name) for the selected categorized file, or **批量生成名称** (Generate names in bulk) for all categorized files in the project. Bulk generation skips uncategorized files and is not limited to the current search results. These actions save display names in the project graph without changing files on disk.

The native and browser workspaces place a compact preview at upper left and media management at upper right, with a full-width media strip beneath them. Classification controls sit below the preview; additional metadata is collapsed by default on the right. Source paths and display labels remain separate. The top **文件** (File), **项目** (Project), **工作区** (Workspace), and **设置** (Settings) menus hold project operations, layout controls, and infrequently changed settings.

On macOS, the native app places these menus in the system menu bar. Windows and the browser view keep them inside the window. Click a menu to open it, then move the pointer across the other headings to switch menus without another click.

Drag the dividers to resize the upper and lower panels, or adjust row heights around the media strip. Use **工作区** (Workspace) to choose **均衡布局** (Balanced), **预览优先** (Preview focused), or **分类优先** (Classification focused), show or hide individual panels, and restore the default layout. Layout choices stay local to this window and reset when it closes. **Workspace → Panel sizes** provides controls for resizing without dragging. In the browser, a focused divider also supports arrow keys, larger steps with Shift, and Home/End. Narrow or enlarged windows stack the visible panels. Native **Settings → Preferences → UI scale** offers 100%, 125%, 150%, and 200% for text, controls, thumbnails, and the media strip; this scale is local to the window. Browser users can use their browser’s zoom controls.

The light and dark palettes, keyboard controls, focus handling, and enlarged layouts are checked against WCAG 2.2 AA requirements. See the [accessibility audit](docs/accessibility-audit.md) for verified fixes, scope, and remaining platform/media checks; this is not a claim of complete conformance.

Use **设置 → 偏好设置 → 语言 / Language** (Settings → Preferences → Language) to choose **跟随浏览器** (Follow browser), **简体中文**, or **English**. In the native window, Auto uses the system locale. In the browser, Follow browser is the default: it uses the first supported Chinese/English language in the browser preferences and falls back to English. The host saves its choice globally across projects and launches; collaborators can choose a language for their own browser session independently. Native dialog titles follow the resolved host-browser language; operating-system controls and external diagnostics retain their own language.

Use **设置 → 偏好设置 → 外观** (Settings → Preferences → Appearance) to choose **跟随系统** (Auto), **浅色** (Light), or **深色** (Dark). Auto is the default and follows changes to the browser/system color scheme while the app is open. The choice is a personal preference shared across projects and remembered after restarting the app.

The player keeps transport and speed controls on one compact row. Click the current timecode for precise time entry; range marks and export stay under the collapsible range controls. The fullscreen button at the top right expands the entire workspace. The native window uses OS fullscreen directly; the browser view requests browser fullscreen. Enable **Settings → Preferences → Use fullscreen by default** to remember this preference across launches. The native app applies the saved default when its window opens. If the browser requires a user gesture, the saved default is applied on the first click or key press, without a notification bar. Press Esc or click **Exit fullscreen** to leave; leaving fullscreen does not change the saved preference. Older settings default to fullscreen off.

Category and shot tags must have unique names within the same parent and tree, ignoring surrounding whitespace and ASCII letter case. Repeated names under different parents or in different trees are allowed. Existing duplicates remain readable: use **Review and merge**, then confirm **Merge duplicate tags**. The earliest tag keeps its ID, shortcut and settings; children and media assignments move to it, including recursively merging duplicate children. Source files and display labels remain unchanged.

The optional native GUI exposes the same **查看并合并** (Review and merge) action in **标签规则** (Tag rules), with a confirmation dialog before saving. Cancel keeps existing tags and unsaved edits intact.

**Tag Settings → Import tag preset / Export tag preset** uses portable JSON files containing user-defined dimensions and label hierarchies, shortcuts, order and tag options. Import recreates these tags in another project without entering them again. It restores matching tag shortcuts/order, adds missing tags by hierarchy, and keeps other tags, local tag IDs and all media assignments. Importing the same preset again does not create duplicate tags. Shortcut conflicts within one dimension or invalid presets are rejected before changes; merge existing duplicate tags before exporting. Presets contain no system, appearance, playback or proxy preferences, media files, display labels, paths or workspace layout. Import changes only tag preferences and leaves playback and media assignments intact. Exports refuse to overwrite an existing file. Preset actions are host-only and use native file dialogs.

Plain I/O/R/D bindings are preserved in presets. Reserved Ctrl/Command+I/O/R/D bindings are omitted from exported presets while retaining their tags and other options; the original project is unchanged.

The media panel defaults to **目录树** (Directory tree), with expandable folders built from the imported media paths. Switch to **列表** (List) for a flat view; the choice is remembered for the project. Searches show only branches containing matching files. In tree view, next/previous keyboard navigation follows the tree's file order and opens the selected file's parent folders.

Use **按分类整理媒体文件** (Organize by category) to preview source and destination paths before moving files. Categorized media move into nested category and shot-type folders; uncategorized media stay where they are. Name collisions receive `_1`, `_2`, and so on, without overwriting files. The operation updates moved media records and display labels in the project database, then rescans the project. Review the plan again if files change before execution. This action changes source file locations on disk. Execution runs in a background worker; **取消整理** (Cancel organization) stops pending work and an active copy while preserving completed moves and their database records. Project changes and editing stay disabled until cleanup finishes.

On Windows, when a move needs to copy file data (for example, across volumes), the app automatically uses an existing [FastCopy](https://fastcopy.jp/) installation. It checks registered installation paths, standard Program Files and Local AppData locations, and absolute directories in `PATH`; set `FOLDER_FASTCOPY` to the absolute path of `FastCopy.exe` for a custom or portable location. FastCopy is optional and is never installed automatically. If it is missing or cannot start, the built-in copy is used. FastCopy copies into a temporary directory on the destination volume; the app publishes the completed file without overwriting anything, then removes the source. A failed or timed-out copy keeps the source and reports an error. The organization preview's **复制后校验文件内容（哈希）** option defaults to on and is saved per project. It enables full-file verification for both engines; disabling it retains file-size, flush, and no-overwrite checks. Same-volume hard-link moves do not copy file data.

Video thumbnails, including tree leaves, show a duration badge in the bottom-right corner: `MM:SS`, or `H:MM:SS` for clips lasting at least an hour. `…` means metadata is loading; `--:--` means the duration is unavailable. Image thumbnails have no duration badge.

### Compact media search

Enter filename/display-name text and filter conditions in the media panel’s search box, then press Enter or click Search. Expand the small syntax-help disclosure for examples. Combine any conditions with uppercase `AND`, `OR`, `NOT`, and parentheses; lowercase words remain filename text. `NOT` binds first, then `AND`, then `OR`; adjacent conditions imply `AND`. Repeating a qualifier is valid, including multiple tags. Bare filename words stay one case-insensitive substring until an operator or qualifier separates them. Quote literal operator words, parentheses, or colons, such as `"camera: interview"` or `"AND"`.

```text
type:video AND (tag:"interview" OR tag:"b-roll")
(codec:h264 OR codec:hevc) duration:10..60 audio:yes
tag:"interview" AND tag:"outdoors" AND NOT classified:no
"camera A" (resolution:1080p OR resolution:4k) fps:>=24
```

The native and browser fields accept the same query syntax and suggest filter names (`type:`, `duration:`, `fps:`, `resolution:`, `codec:`, `audio:`, `classified:`, `tag:`, and `date:`), then common values as you type. Choosing a filter name continues into its value suggestions. `tag:` suggests label names from every project dimension. Suggestions replace the token at the cursor, with quoting when needed; they never apply the search. Use Up/Down and Enter, or click a suggestion. Escape dismisses the list; Enter after completion applies the query.

Compact chips inside the browser search field show the current draft’s conditions, operators, and parentheses on one line. Long queries scroll horizontally within the field. Editing uses a standard text input in that same field; click a chip to select its exact original syntax for editing. Clicking a chip does not delete a condition. Typing and chip selection leave changes pending until Search or Enter submits the query. The native view currently uses the text editor directly.

Supported qualifiers include `type:video|image`, `duration:>10` / `duration:>=10` / `duration:10..60`, `fps:>=24` / `fps:24..60`, `resolution:sd|720p|1080p|4k`, `codec:h264`, `audio:yes|no`, `classified:yes|no`, `tag:"interview"`, and `date:YYYY-MM-DD..YYYY-MM-DD` (or `date:>=YYYY-MM-DD` / `date:<=YYYY-MM-DD`). Duration values use seconds by default, with optional `s`, `m`, or `h` units. Frame rates use fps without units. Numeric comparisons preserve strict `>`/`<` versus inclusive `>=`/`<=`; plain ranges include both endpoints. Mixed ranges such as `duration:>10..<60` exclude either marked endpoint. Unknown qualifiers, invalid values, and incomplete expressions report an error without applying the draft.

Resolution uses the shorter image edge, so landscape and portrait videos use the same tiers: `sd` below 720 pixels, `720p` from 720 to below 1080, `1080p` from 1080 to below 2160, and `4k` from 2160 upward. Codec names match exactly, ignoring case. A tag condition matches an applied category or shot-type name; Classified requires a category tag. Duration, frame rate, codec, and audio conditions match only videos with the required known metadata. Unknown audio presence does not match `audio:no`. `NOT` inverts a condition, so negated metadata conditions can include sources with missing metadata; add other conditions when you need to narrow them. Results may change as metadata finishes loading.

Clear resets and applies all criteria. Filters affect the library, media strip, next/previous navigation, and Source Tape together. They are shared with collaborators for the current app session and are not saved as project preferences; switching to another project clears them. If shared filters change while editing, reload the current filters before applying the draft. A stale draft is rejected instead of overwriting another person’s changes.

### Local-network collaboration

The host runs the installed Folder DIT application and opens a project. Click **局域网协作** (Local-network collaboration), choose this computer's private IPv4 address, then **开启局域网共享** (Enable local-network sharing). Copy the invitation link to colleagues on the same trusted network; they open it in a browser. The host must keep the Folder DIT native window open (or the owner tab in browser-only mode). Internet access, cloud accounts, guest installations, shared-folder mounts, and guest FFmpeg installations are unnecessary. If a connection fails, check the selected network address and the host firewall's permission for Folder DIT.

Everyone shares one selection, playback position, filters, and tag/display-name state. Guests can browse, control preview playback, set range markers, and edit the selected media's classification and display labels. The host retains project opening, settings, tag-rule editing, database import/export, range export, file organization, Trash, and application shutdown. Conflicting stale edits are rejected so a delayed command cannot silently apply to another selected source. This is a shared workspace, not independent per-user playheads or multiple app instances writing directly to a NAS database.

The host centrally generates, caches, and decodes proxies; guest browsers receive the resulting preview images and thumbnails. Guests do not generate proxies or download the original media. Audio plays on the host through `ffplay`; guest browsers currently receive no audio stream. Project files and the graph stay on the host, with all durable edits routed through its Rust controller.

Guest responses contain the project name and relative media paths. Host filesystem locations, organization plans/reports, and detailed process/database diagnostics remain on the host; guests are directed there for error details.

Sharing is off at startup and uses a separate invitation token over HTTP on the selected private interface. Use it only on a trusted local network: the connection is not encrypted and anyone with the link has guest editing access. **关闭共享并撤销邀请** (Stop sharing and revoke invitation) disables the current invitation; enabling sharing again creates a new one. Changing projects or shutting down the host also revokes it. The owner API remains on loopback, and this feature does not publish a site or expose a cloud backend.

### Clip and Source Tape timelines

The two icons in the preview heading switch between **单素材模式** (Clip mode) and **源磁带模式** (Source Tape mode). Clip mode is the default. The host saves the mode per project and shares it with collaborators; switching modes preserves the selected source and its playback position.

Source Tape places the currently filtered videos in the media view’s tree or list order on one continuous timeline. Segment boundaries and names identify each source. Drag the playhead or use the previous/next segment buttons to move between sources. Only videos with a known, supported positive duration appear; the excluded count includes images and sources whose durations are still loading or unavailable. Filtering, changing view order, or newly available metadata can change the tape. A seek based on an outdated tape is rejected instead of targeting a different source. In the native window, the preview follows the playhead while dragging, with throttled decoding and a final update on release.

Playback advances to the next tape segment when the current video finishes and stops at the final segment. Seeking across segments preserves playing or paused state. Paused Left/Right frame steps can cross segment boundaries. The blue buffer indicator and I/O marks describe only the current source, offset to its position in the tape. Range export remains limited to that source; Source Tape does not join files or export a multi-source edit. Preparing an uncached next source may introduce a pause between clips.

The legacy `gui` view keeps single-clip playback and frame stepping because it has only a source-local timeline. It preserves the saved browser timeline mode, including when another preference is changed.

### Preview audio

Previews start muted. Use the speaker button beside the preview playback controls to turn sound on or off. Drag the adjacent volume slider from 0% to 100%, or focus it and use the arrow keys for 1% adjustments. It starts at 50% and remains adjustable while muted.

Folder DIT remembers both settings across clips, Source Tape segments, projects, and app restarts. Changing them during playback keeps the video at its current position. These controls affect only the host preview. Exports retain their source audio, and LAN guests cannot change the host volume.

### Playback speed

The centered playback row has separate **Slower playback** and **Faster playback** icon buttons. They step through **0.25×, 0.5×, 0.75×, 1×, 1.25×, 1.5×, 2×, or 4×**. Click the displayed speed below the row to reset to 1×. The host saves this choice per project; missing settings default to 1×. Changing speed preserves the source position, pause state, and I/O marks, and adjusts host audio tempo with playback. Seeking, displayed timestamps, frame stepping, and exported ranges continue to use source time. Speed changes do not alter originals, exported playback speed, or the proxy cache's encoding parameters. Finish or cancel an export before changing speed.

### Video preview proxies

Playback uses reusable H.264 `.ts` proxy chunks of up to two seconds at 24 fps. With hardware encoding selected, preview encoding first tries available H.264 hardware encoders (VideoToolbox on macOS; NVENC, QSV, or AMF on Windows), then falls back to software if hardware is busy, fails, or stops making progress. Encoding has time limits and remains cancellable. Hardware encoding targets 500 kbps; the software fallback uses CRF 32. Both use a 500 kbps VBV maximum rate and a 1 Mb buffer to reduce proxy size. Short clips and container overhead can make the measured average bitrate higher. Selecting a video immediately starts preparing its current chunk in the background, even with autoplay off. Pressing Play reuses that preparation instead of restarting it. After the current chunk is ready, the app keeps buffering the rest of the selected video from the playhead onward, including while paused. It does not wait until playback approaches the next chunk. An uncached position can still require FFmpeg processing, but preparation begins before you press Play and later visits reuse the completed chunk.

Seeking restarts background preparation at the new position; switching files or changing preview resolution cancels obsolete work. Current playback and preview requests take priority over the selected video's background preparation. Proxies contain video only; audio is played from the original file with `ffplay`. Proxy resolution follows the preview size. Changes to the source path, file size, modification time, or proxy resolution prevent reuse of an incompatible cached chunk.

**闲时准备代理** (Prepare proxies while idle) is enabled by default and saved per project as `proxy.idle_render`. While the app remains open, the default 15 seconds without keyboard or pointer input anywhere in the current desktop session allows it to prepare the other project videos, one at a time, after the selected video has finished buffering. Input or foreground preview/playback work cancels the current background chunk promptly; completed chunks remain reusable, and preparation resumes during a later idle period. Idle preparation of other videos pauses when the 512 MiB cache budget is full instead of evicting and regenerating the library. The host can change the delay under **设置 → 偏好设置** (Settings → Preferences), from 5 to 3600 whole seconds, saved per project as `proxy.idle_seconds`. Finish editing with Enter or by leaving the field; typing does not save intermediate digits. The delay remains editable while idle preparation is off. The optional native GUI exposes the same setting as **后台准备延迟** (Background preparation delay). This delay and toggle control idle preparation of other videos; the selected video always buffers ahead immediately. Idle detection measures input inactivity, not CPU load or power state.

**视频处理** (Video processing) offers independent **视频解码** (Decode) and **视频编码** (Encode) selectors: **软件** (Software) or **硬件优先** (Prefer hardware), saved per project as `video.decode` and `video.encode`. Windows uses D3D11VA decoding and tries NVENC, QSV, then AMF encoding; macOS uses VideoToolbox. Unavailable/busy hardware and unsupported sources fall back to software. Decoding applies to video thumbnails, proxy creation, still previews, playback, and range export; encoding applies to proxies and range export. Cached playback and still previews allow five seconds per hardware frame before retrying in software; software frame reads and decoder exit waits are also bounded. Pausing does not consume a frame's timeout. Windows defaults to software decoding; macOS defaults to hardware decoding. Both default to hardware-first encoding. Changing modes cancels old preview/buffering work and prepares the same position, preserving pause state; each mode combination has its own cache identity. Finish or cancel an export before changing modes. Legacy `proxy.hardware_decode` remains readable; explicit `video` settings take precedence.

The blue line below the timeline shows completed proxy ranges, and **已代理** (Proxied) reports their total duration and percentage. Only complete chunks at the current preview resolution count; unfinished work, gaps, and evicted chunks are excluded.

Proxy generation and playback are local; the app does not upload proxies to a cloud service. Each chosen cache root has a best-effort 512 MiB limit. Cleanup removes older unused completed chunks, protecting active and recently generated chunks, so disk usage can temporarily exceed that limit.

### Export a video range

Select a video with a known duration, seek to its start point, and press **Ctrl/Command+I** or **标记入点 (Ctrl/Command+I)** (Mark in). Seek to its end point and press **Ctrl/Command+O** or **标记出点 (Ctrl/Command+O)** (Mark out). The timeline fills the available preview-panel width and resizes with it; compact current-time and duration readouts appear on a separate row. Compact white opposing brackets mark In and Out around a neutral range band, with a distinct red playhead showing the current position. Both points must be marked within the video duration. Reversed points swap automatically, whether you mark Out before an existing In or In after an existing Out; equal points remain invalid for export. Use **清除入点** (Clear in) or **清除出点** (Clear out) to remove one marker, or **清除范围** (Clear range) to remove both. Marking and clearing only change the range selection; they do not alter the media file.

While paused, use **Left/Right** to refine the playhead by one 24 fps preview frame (`1/24` second) before marking a boundary. This advances preview time rather than indexing native source frames. Holding an arrow repeats the step, including with timeline focus; Clip mode clamps steps at the video start and end; Source Tape steps can cross into the previous or next eligible video. Arrows do not seek during playback, text editing, or open dialogs.

Click **导出选中范围…** (Export selected range) or **分割视频** (Split video) and choose a new MP4 destination in the Save As dialog. FFmpeg exports the range from the original source using H.264 with AAC audio when present. Software encoding uses CRF 18; hardware export uses encoder-specific quality targets (NVENC CQ 18, QSV global quality 18, AMF QP 18, VideoToolbox quality 70). Hardware quality and file size are not identical to CRF 18. The original video stays unchanged, and existing destination files are never overwritten. Export runs in the background and can be canceled from the status bar.

### Display names

Generated display names use this recipe:

```text
YYYYMMDD_category-path_original-stem.ext
YYYYMMDD_category-path_shot-path_original-stem.ext
```

Tag hierarchy components are joined with hyphens. A category is required; shot tags are optional. New display names derive their original stem from the unchanged source filename; files renamed by older versions reuse their saved original stem when available. Repeated generation therefore does not keep adding prefixes. Duplicate display names are allowed: each belongs to a separate media record identified by its actual project-relative source path.

The tree and list show the display name when one is set, with the source filename/path shown separately. The details panel shows **磁盘文件** (Disk file) and **显示名称** (Display name), or **未设置** (Not set). Use **清除显示名称** (Clear display name) to return to showing the source name. Search matches both source paths and display names.

Generating or clearing a display name only updates the project graph mapping. It does not rename or move the original file. Folder hierarchy, playback, proxies, and tag assignments continue to use the actual source paths. Bulk generation saves the label changes in one database transaction.

Dates use the video's parsed capture time when available, otherwise the file modification time, and finally a saved manual date. Capture times are displayed in the laptop's current system timezone, including the UTC offset and daylight-saving rules for that timestamp. A timestamp without a valid source timezone stays visible as its marked original value instead of receiving an assumed timezone. Generated names and date filters use the same local date. The manual date field appears only when no automatic date is available. In the native window, **Reload** discards a manual-date draft and restores the current saved value after a conflicting edit.

### Keyboard controls

| Key | Action |
| --- | --- |
| Down or Enter | Select the next matching file in the current view's order |
| Up or Shift+Enter | Select the previous matching file in the current view's order |
| Space | Toggle play/pause for the selected video, including when the timeline has focus |
| Left / Right | While paused, step backward / forward by one 24 fps preview frame (`1/24` second); hold to repeat |
| Ctrl/Command+R | Generate a display name for the selected categorized file |
| Ctrl/Command+D | Move the selected file to the system Trash |
| Ctrl/Command+I / O | Mark the selected video's in / out point at the current playhead |
| Configured tag shortcut | Toggle matching labels in the visible dimensions of the selected file |

Space toggles once per press and ignores repeats, modifiers, text inputs, and dialogs. App letter commands use Ctrl on Windows/Linux and Command on macOS. Plain R, D, I, and O are available as labels in the active dimension. Ctrl/Command+D and the Trash button act immediately; macOS may request Finder Automation permission.

## Command-line interface

The following commands scan and register projects without opening the browser interface:

```sh
cargo run --locked -- help
cargo run --locked -- scan "/path/to/media"
cargo run --locked -- init "/path/to/media"
cargo run --locked -- projects
```

| Command | Behavior |
| --- | --- |
| `help` | Print command usage |
| `scan <directory>` | Recursively scan an existing directory and print results; does not register it |
| `init <directory>` | Register an existing directory, then scan it; does not create a new media directory |
| `projects` | List registered project IDs, names, and paths |
| `desktop [--project <directory>]` | Open GPUI on macOS/Windows; the default with no arguments. Browser fallback on other platforms |
| `browser` | Start the local host and open the browser interface |
| `browser --no-open` | Start the local host without automatically opening a browser |
| `browser [--no-open] --project <directory>` | Open a known media project at startup; the optional `--no-open` suppresses browser launch |
| `gui` | Open the original native egui interface when compiled with `--features native-gui` |
| `ipc` | Run the local JSON Lines backend used by the browser host; reads commands from stdin and writes protocol events to stdout |

For example, `cargo run --locked -- browser --project "/path/to/media"` opens that project directly. With no project argument, the interface waits for you to choose a project.

`cargo run --locked -- ipc` starts the backend directly for protocol diagnostics; it does not open a window or listen on a network port. The browser host normally manages this process automatically.

CLI scans include unknown file types and probe videos with `ffprobe`. GUI scans omit unknown types and probe videos after the initial listing.

For a single-file metadata diagnostic, supply a path explicitly:

```sh
cargo run --locked --example probe_check -- "/path/to/video.mp4"
```

## Local data and media tools

Each media project keeps its active database, settings, default proxies, and migration backups together:

```text
<project>/.dit-folder/
  config.json
  project.lbug
  proxies/
  backups/
```

LadybugDB may also create write-ahead-log sidecars; keep these with an active graph. The recent-project index is stored at `~/.folder/projects.tsv` (`HOME`, falling back to `USERPROFILE`); it records project names and paths, not active tag metadata. Project IDs in that index are derived from the project path.

Global appearance, host language, and preview audio preferences are stored together at `~/.folder/appearance.json`, for example `{"version":1,"mode":"auto","language":"auto","fullscreen":false}`. The supported appearance modes are `"auto"`, `"light"`, and `"dark"`; `language` accepts `"auto"`, `"zh-CN"`, and `"en"`. Older version-1 files without `language` follow the browser. Missing settings default to Auto for both fields; invalid existing data is preserved and reported as an error. Changing appearance preserves language, and changing language preserves appearance. Appearance does not change project configuration or the database schema; active media metadata remains inside each project.

For isolated development or smoke-test sessions, set `FOLDER_PROJECT_REGISTRY` and `FOLDER_APPEARANCE_CONFIG` to separate absolute temporary file paths. The first changes only the recent-project index, and the second changes only the appearance preference file. Leave both unset for normal use.

Opening an older project first checks its local SQLite database, then legacy home-directory SQLite/TSV. A checked snapshot includes committed WAL data and is retained under `.dit-folder/backups`. The staged graph is validated and atomically published without overwriting. The original SQLite source stays untouched; future opens use the graph. Invalid local metadata is preserved and reported.

An old root-level `dit-config.json` is validated, backed up, and moved into `.dit-folder/config.json` without overwriting an existing local config. Its saved relative or custom proxy location is preserved. The old config is removed only after the migrated replacement has been checked. Read-only scans can read legacy settings without migrating them.

Playback, media view, and proxy settings use `.dit-folder/config.json`. For example:

```json
{
  "version": 1,
  "autoplay": true,
  "playback_speed": 1.0,
  "playback_mode": "clip",
  "file_view": "tree",
  "copy_verify_hash": true,
  "video": { "decode": "software", "encode": "hardware" },
  "proxy": {
    "directory": ".dit-folder/proxies",
    "idle_render": true,
    "idle_seconds": 15,
    "hardware_decode": false
  }
}
```

`autoplay` defaults to enabled. Optional `playback_speed` defaults to `1.0` and accepts only the presets listed above; invalid values are reported instead of silently replaced. Optional `playback_mode` accepts `"clip"` (default) or `"source_tape"`. `video.decode` and `video.encode` accept `"software"` or `"hardware"`; defaults are described above. The optional `file_view` accepts `"tree"` or `"list"` and defaults to `"tree"` when omitted. Relative proxy paths are resolved from the project root, not from `.dit-folder`; an absolute path can place proxies elsewhere. The location chooser uses `<project>/.dit-folder/proxies` for the in-project option or `<chosen-folder>/.folder-dit-proxies` for a custom folder. Changing autoplay, playback speed, timeline mode, media view, idle preparation, video processing modes, or proxy location saves it to this JSON file. The location prompt appears only when the project has no saved proxy location.

The scanner skips `.dit-folder`, legacy `dit-config.json`, `.folder-dit-proxies` directories, temporary `.folder-dit-export-*.tmp.mp4`, `.folder-encoder-*`, and `.folder-preset-*.tmp` files, and the configured cache location, so generated metadata, proxy chunks, and temporary media files do not appear as source media. Proxy data is disposable; the database, config, and backups are not. A config is created when project settings are saved or migrated, rather than during compilation.

**Export project database** writes a checked `.lbug` snapshot without overwriting. **Import project database** accepts LadybugDB and legacy SQLite, replacing project metadata while leaving source media untouched. Tag presets carry dimension definitions and label rules without media metadata.

### Database relationships

`src/tagging_graph.rs` owns the versioned project graph. `Media → Assigned → Tag → InDimension → Dimension` stores classification; `Tag → Parent → Tag` preserves label hierarchies. Media nodes retain stable IDs, relative paths, fingerprints, display names, original stems, and manual dates. History nodes preserve operation snapshots and media references. Writes are transactional, and stale saves are rejected. Tree grouping is a view projection, independent of the stored relationships. `src/tagging_schema.sql` remains the canonical legacy SQLite schema for migration.

### Media executables

Startup checks `ffmpeg`, `ffprobe`, and `ffplay`. If unavailable, **FFmpeg 工具** (FFmpeg tools) prompts you to choose the `ffmpeg` executable (with the other two tools alongside it), or download an installer script. A validated location is saved globally in `~/.folder/media-tools.json` as `{"version":1,"directory":"absolute path"}`, outside media projects. Resolution order is the environment overrides below, the saved directory, then `PATH`. Invalid existing settings are reported and preserved.

Both installers validate the saved configuration first and reuse its directory when all three tools work, including offline reruns and Windows `-DirectDownload`. Invalid existing settings are preserved and reported before installation. If Python 3 is unavailable on macOS, an existing configuration is left untouched and the script asks you to select the tools manually.

On Windows, run `powershell -ExecutionPolicy Bypass -File scripts/install-ffmpeg.ps1`. It reuses existing tools, then tries installed winget, Scoop, and Chocolatey in that order, then downloads the Gyan build linked by FFmpeg.org using curl (or PowerShell if curl is absent) and verifies SHA-256. Portable installs go under `%LOCALAPPDATA%/FolderDIT/ffmpeg` without changing system PATH. `-DirectDownload` skips package managers; `-InstallRoot` and `-ConfigPath` support isolated tests.

On macOS, run `bash scripts/install-ffmpeg.sh`. It reuses existing tools, prefers installed Homebrew, then tries MacPorts (which may request an administrator password). Intel Macs can fall back to the Evermeet build linked by FFmpeg.org using curl and Python 3. That publisher has no native ARM bundle of all three tools; Apple Silicon needs a package manager or an existing installation selected manually. Click **重新检测** (Recheck) afterward. Installation occurs only when you run the script; the app does not run installers automatically. Script downloads in the browser come from locally embedded assets.

For isolated tests, set `FOLDER_MEDIA_TOOLS_CONFIG` to an absolute temporary config filename. Individual executable overrides still take precedence:

| Environment variable | Default executable | Purpose |
| --- | --- | --- |
| `FOLDER_FFPROBE` | `ffprobe` | Video metadata |
| `FOLDER_FFMPEG` | `ffmpeg` | Video thumbnails, still previews, proxies, playback frames, and range export |
| `FOLDER_FFPLAY` | `ffplay` | Playback audio |

Image previews use the Rust `image` crate. Recognized file extensions do not guarantee decoder support; for example, HEIC files are listed but may not preview. The browser interface uses system fonts. The optional egui interface tries installed Chinese fonts, including PingFang on macOS. Missing Chinese fonts can cause square placeholders in either interface.

## Development

See [AGENTS.md](AGENTS.md) for the source map and development guidance.

The desktop application keeps the Rust model and controller behind two view implementations. The browser view uses a typed local bridge:

```mermaid
flowchart LR
    Native[Native owner: Rust + GPUI] <-->|Guarded commands and decoded images| Host[Rust local host]
    React[Optional owner browser: React + TypeScript + Ant Design] <-->|Authenticated loopback HTTP| Host
    Guests[Guest browsers] <-->|Opt-in restricted private-network HTTP| Host
    Host <-->|JSON Lines over stdin/stdout| Rust[Rust controller + model]
    Rust --> Services[LadybugDB + media services + FFmpeg]
```

The Rust host serves static assets on loopback and manages native file dialogs and the backend child process. The GPUI adapter sends the same validated commands on a bounded worker queue and uploads decoded images into view-owned GPU resources. The browser adapter exposes a typed `window.folder` API and authenticates same-origin requests with a per-launch token from the URL fragment. The browser has no direct Node.js, filesystem, or shell access. Optional collaboration adds a restricted listener on a chosen private IPv4 interface. Both owner views and guests share the controller, project/selection guards, and stale-edit checks. No cloud service is required.

The source responsibilities are:

| Layer | Source | Responsibility |
| --- | --- | --- |
| Model | `src/model.rs` | Application state and domain selectors, with no egui dependency |
| Controller | `src/controller/` | Application actions, worker lifecycle, playback coordination, persistence, and explicit file mutations |
| Native view | `src/desktop.rs`, `src/desktop/`, `src/browser/native.rs` | GPUI workspace, input adaptation, bounded command/image delivery, native owner lifetime |
| Browser view | `desktop/renderer/` | React components, Ant Design controls, preview rendering, and input adaptation |
| Browser host | `src/browser.rs`, `src/browser/`, `build.rs` | Embedded assets, authenticated owner/guest APIs, revocable LAN sharing, native dialogs, browser launch, and backend lifecycle |
| Typed bridge | `desktop/shared/protocol.ts` | Commands, state snapshots, image events, and the browser API contract |
| Rust IPC adapter | `src/ipc.rs`, `src/ipc/` | Validated command dispatch, controller ticks, state/image events, and transport cleanup |
| Original view | `src/view/` | egui panels, dialogs, textures, timeline rendering, and input adaptation |
| Media services | `src/services/` | GUI-independent RGBA decoding and playback subprocesses |

All views invoke controller actions when the user changes application state or saved data. The browser bridge passes commands to the Rust controller; it does not reimplement persistence, proxy encoding, playback, or export rules in JavaScript. The controller owns cancellation and shutdown cleanup, and its `navigation.rs` handles selection, navigation, and shortcut actions. The original view renders panels in `toolbar.rs`, `sidebar.rs`, and `preview.rs`; `textures.rs` transfers decoded images into GPU textures. `src/presentation.rs` supplies a GUI-independent repaint callback; `src/main.rs` wires startup, while `src/cli.rs` handles CLI dispatch. Existing domain and storage modules retain their public library APIs.

Useful checks:

```sh
npm run typecheck
npm test
python3 scripts/ci/run_tests.py
cargo fmt --all -- --check
```

CI downloads and caches the official LadybugDB 0.23.1 static library, verifies its pinned SHA-256 before use, and fails if verification fails; it does not compile the C++ engine on each runner. Local builds retain bundled source compilation. Compilation and test execution appear as separate CI steps. Rust CI runs only essential storage/migration, identity, file-preservation, host/IPC, software-media and Video Map regressions, using `--no-default-features --lib --bin folder` to avoid compiling GUI frameworks for tests. Clippy checks the production library and binary with default features. Only the LadybugDB dependency uses an optimized, debug-symbol-free dev/test build so its native library stays below Windows linker limits; application test assertions remain enabled. The full GUI/hardware suite remains available with `cargo test --locked --all-features`; legacy egui application tests require `native-gui`. On Windows, use `python` for the CI runner. CI omits development/test debug symbols and retains failure diagnostics, watchdogs, media-tool preflight, and the fast frontend and packaging/signing safeguards.

After `npm run build`, run `python3 scripts/browser_smoke.py` to exercise the compiled browser host with a temporary recent-project registry and no media project. Use `--binary target/release/folder` to check a release executable; on Windows use `python` and the `.exe` path. This checks HTTP/IPC integration and embedded assets without opening native dialogs. `python3 scripts/filters_smoke.py` requires working FFmpeg tools and generates temporary media to test combined filters, mixed boolean expressions, source-tape mapping, invalid/stale filter rejection, and unchanged sources; it does not enable LAN sharing. Run `python3 scripts/collaboration_smoke.py` to check owner/guest permissions, concurrent-edit guards, invitation revocation, and persistence using temporary media and settings. It needs a private IPv4 interface and briefly opens sharing on it, then cleans up. Both HTTP clients run on this computer; this does not establish second-device firewall or browser compatibility. Run `python3 scripts/collaboration_smoke.py --native` in a graphical macOS/Windows session to run these contracts with the GPUI host and check its window-owned lifetime.

Legacy egui application regression tests live under `src/tests/`; library tests use inline modules and dedicated files such as `src/tagging_schema_tests.rs`. Media tests generate temporary videos with FFmpeg to exercise proxy generation, playback, and range export. Tests that return early when FFmpeg cannot start do not verify those media features in that environment. Use the running interface affected by a change to check selection, duration badges, seeking, playback controls, range export, display names, and saved settings. Frontend type checks and IPC tests do not replace visible browser verification or checks of the actual packaged application. Keep the English and Simplified Chinese README and repository guide synchronized when behavior changes.

Current incomplete feature: short-media warning settings are stored but not currently used to display warnings.
