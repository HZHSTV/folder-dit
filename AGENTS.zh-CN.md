# 仓库指南

[English](AGENTS.md) | [简体中文](AGENTS.zh-CN.md)

## 项目结构

- Rust 核心是名为 `folder` 的单一 Cargo 包，采用 Rust 2024 edition，并声明 `rust-version = "1.91"`。浏览器视图位于 `desktop/`，使用 React、TypeScript 和 Ant Design，由本地 Rust 回环宿主提供。它打开已安装的默认浏览器，不捆绑 Electron/Chromium，也不依赖运行时 Node.js。原有 egui 视图通过可选的 `native-gui` Cargo 功能启用，默认关闭。
- 桌面应用采用 MVC 设计。`src/main.rs` 负责 Rust 启动组装，`src/cli.rs` 分发命令行命令，包括本地 `ipc` 后端模式。
- `desktop/renderer/` 负责 React 渲染、Ant Design 控件、预览图像显示、控件状态及键盘输入。`desktop/shared/protocol.ts` 定义浏览器适配层使用的命令、状态快照及图像事件类型。
- `src/browser.rs` 和 `src/browser/` 负责静态资源、经过认证的回环 API 访问、原生对话框及 Rust 子进程生命周期。`build.rs` 将 `desktop/dist` 中的资源嵌入可执行文件。通过子进程 stdin/stdout 交换 JSON Lines。领域操作仍由 Rust 负责；浏览器不能直接使用 Node.js、文件系统或 shell。
- `src/ipc.rs` 和 `src/ipc/` 将经过验证的 JSON Lines 请求适配为控制器操作，推进工作线程并发送状态快照、预览/缩略图事件。保留关闭、stdin EOF 及传输失败时的正常清理。
- `src/model.rs` 负责应用状态及领域查询，不依赖 egui。
- `src/controller/` 协调状态转换、工作线程消息通道、持久化，以及回收站等明确修改文件的操作。`mod.rs` 负责运行时状态和生命周期；`project.rs`、`tagging.rs`、`preview.rs`、`proxy.rs`、`navigation.rs` 和 `actions.rs` 分组实现对应操作。控制器负责取消任务及退出清理。
- `src/view/` 负责原有 eframe/egui 界面、纹理、控件状态、对话框和键盘输入。`mod.rs` 协调每帧更新；`toolbar.rs`、`sidebar.rs` 和 `preview.rs` 渲染面板；`media.rs`、`dialogs.rs`、`keyboard.rs`、`timeline.rs` 和 `formatting.rs` 提供相应渲染及输入辅助逻辑。`textures.rs` 将解码后的图像传入由视图持有的 GPU 纹理。视图通过调用控制器操作完成应用状态转换和持久化修改。
- `src/services/media.rs` 将缩略图和预览解码为 RGBA 数据，`src/services/playback.rs` 负责播放子进程和帧传递。这些服务不依赖 egui；解码后的图像数据通过模型传递，`src/presentation.rs` 提供独立于 GUI 的重绘回调。
- `src/lib.rs` 负责项目注册、扫描和媒体元数据分析。
- `src/system_idle.rs` 读取 macOS/Windows 桌面会话的输入空闲时间；不支持或无效的读数应暂停后台工作。
- `src/idle_proxy.rs` 逐段调度后台编码：立即准备所选视频，其他项目视频需等待输入空闲 60 秒。
- `src/proxy_encoder.rs` 通过可取消的能力检查选择硬件 H.264 编码器，并在失败时回退到软件编码。
- `src/proxy_process.rs` 监管数量受限的编码及探测子进程，串行使用硬件，并处理超时和延迟清理。
- `src/proxy.rs` 负责按需代理编码、缓存身份识别、完整分段发布和缓存清理。
- `src/preferences.rs` 负责通过 `ProjectConfig` 加载、保存各素材项目的 `.dit-folder/config.json`，并迁移旧配置；自动播放默认开启，`file_view` 默认为 `"tree"`。
- `src/project_storage.rs` 打开 `.dit-folder/project.sqlite3`，通过经过校验的快照和备份迁移旧版 SQLite/TSV，不替换已有的本地元数据。
- `src/media_identity.rs` 计算原始素材指纹，识别无歧义的移动并保留稳定素材 ID。
- `src/video_export.rs` 将选中的源视频范围导出为新 MP4，支持取消并拒绝覆盖已有文件。
- `src/media_tree.rs` 根据已导入的素材路径构建带索引的纯目录树模型，不进行文件系统 I/O。
- `src/tagging.rs` 负责标签模型、应用中的路径映射和旧版 TSV 读取。`src/tagging_sqlite.rs` 实现内置 SQLite 持久化；`src/tagging_schema.sql` 是版本 2 的权威结构定义。显示名称使用 `media_labels(media_id, display_label)`，关联到 `media(id, relative_path)`。
- `src/file_ops.rs` 负责日期转换、不覆盖目标的文件移动，以及各操作系统的回收站实现。
- `src/file_ops/fastcopy.rs` 可在 Windows 文件数据复制时使用已安装的 FastCopy，包括目录整理中的跨卷移动。保留硬链接快速路径，以及未安装或无法启动 FastCopy 时的内置复制回退。通过注册的安装路径、常见安装位置、`PATH` 中的绝对目录及可选的 `FOLDER_FASTCOPY` 可执行文件绝对路径覆盖值查找工具。先复制到目标卷上独立拥有的临时目录，再以原子、不覆盖方式发布，最后由 Rust 删除源文件。整理预览中的 **复制后校验文件内容（哈希）** 保存为 `copy_verify_hash`，默认 true；对两种引擎、回退和回滚均生效。开启时校验完整文件；内置引擎在复制时计算源数据哈希，再通过 SHA-256 回读目标（`src/file_ops/verification.rs`，Windows 使用无缓冲读取）。关闭哈希后仍保留大小、写入刷新、不覆盖和失败清理检查。保留超时与作业清理，失败时保留源文件；禁止使用 FastCopy 的移动、同步、删除模式，也不得自动安装。使用临时测试素材，无需实际安装 FastCopy。
- 测试使用 `#[cfg(test)]` 模块。应用测试位于 `src/tests/`，涵盖显示名称操作、源文件及播放状态保持不变、项目状态转换和播放行为；库测试保留在对应模块旁，`src/tagging_schema_tests.rs` 测试迁移、规范化和约束。`examples/probe_check.rs` 是诊断示例，运行时应明确传入媒体路径。

## 命令与验证

- 前端构建需要 Node.js 22.12 或更新版本及 npm，运行 `npm install` 安装依赖。已构建的应用运行时不需要 Node.js。
- 构建并打开浏览器界面：`npm run dev`。启动前编译静态资源和 Rust，不提供热更新。
- 构建浏览器界面和 Rust 后端：`npm run build`；使用 `npm start` 启动已构建的应用。仅构建前端使用 `npm run build:ui`。
- 检查 TypeScript 和 IPC 桥接层：`npm run typecheck` 及 `npm test`。
- 构建后运行 `python3 scripts/browser_smoke.py`，隔离验证已编译的宿主；`--binary` 可选择其他可执行文件。Windows 上使用 `python`。测试使用临时项目索引，不打开素材项目或原生对话框，检查内嵌资源、认证、请求限制及退出清理。
- 构建 Rust：`cargo build --locked`。Rust 1.91.0 是已在本地验证的基准版本；更新依赖时应保持与声明的 `rust-version = "1.91"` 兼容。前端资源变化后应先构建前端，使可执行文件嵌入当前界面。
- 启动浏览器界面：`cargo run --locked`，不传入应用参数。使用 `cargo run --locked -- browser --no-open` 可启动宿主而不打开浏览器。
- 启动时打开指定项目：`cargo run --locked -- browser --project "/path/to/media"`；`--no-open` 可以与 `--project` 组合使用。
- 启动原有 egui 界面：`cargo run --locked --features native-gui -- gui`。
- 直接运行本地 JSON Lines 后端：`cargo run --locked -- ipc`；正常使用时由浏览器宿主自动管理。
- 查看命令行用法：`cargo run --locked -- help`。
- 修改 Rust 行为后运行测试：`cargo test --locked`。更新 Rust 依赖或原生视图代码后，使用 `cargo check --locked --features native-gui` 编译检查可选的原生 GUI。
- 修改 Rust 后检查格式：`cargo fmt --all -- --check`。避免格式化无关代码；已有的格式问题应单独报告。
- `ffmpeg`、`ffprobe` 和 `ffplay` 是运行时工具，不是 Cargo 依赖。可通过 `FOLDER_FFMPEG`、`FOLDER_FFPROBE` 和 `FOLDER_FFPLAY` 覆盖可执行文件路径。
- 如果媒体测试因 FFmpeg 无法启动而跳过工作，不能据此证明该环境中的播放功能正常。解释测试结果时应说明这一限制。修改桌面流程后，应在运行中的应用里验证可见行为。
- 仅修改文档时，应对照源码核实命令和行为；不必仅为文字修改重新构建整个项目。
- `.github/dependabot.yml` 每周一按 America/New_York 时区的 09:00 为 npm、Cargo（含传递依赖）及 GitHub Actions 提出更新 PR。保持次版本/补丁更新分组与主版本更新分离，并保留人工审核；未配置自动合并。`.github/workflows/dependency-audit.yml` 在每个 PR、`main` 推送、每周五 UTC 00:00 定时及手动运行时执行 `npm audit --package-lock-only --include=dev --audit-level=low`。RustSec 任务仅在每周五 UTC 00:00 定时运行，先安装固定版本的预编译 `cargo-audit` 0.22.2，再审计完整的 Cargo 锁文件。令牌应仅有读取权限，锁文件审计应包含开发依赖及可选 Rust 依赖，不得静默忽略漏洞或启用自动修复。RustSec 提示性警告会显示，但不会使任务失败。配置进入默认分支后，定时任务才会生效。
- `.github/workflows/desktop.yml` 先运行打包和签名保护逻辑的单元测试，再安装 Node.js 22，并在 Rust 编译前执行 `npm ci`、`npm run build:ui` 和 `npm test`。Node.js 仅为构建工具。推送到 `main` 及来源不是本仓库 `develop` 分支的拉取请求时，macOS 15 ARM64 与 Windows Server 2025 x86_64 使用 Rust 1.91.0 运行锁定依赖的测试及 `cargo clippy --locked --all-targets --all-features -- -D warnings`，不构建 release 可执行文件或安装包。按平台分别缓存 Rust 依赖及其编译产物。推送到 `develop` 时，`.github/workflows/develop-rust.yml` 在 Ubuntu 24.04 上运行锁定依赖的 Rust 测试及默认特性的 Clippy，使用独立 Rust 缓存和媒体工具前置检查，不构建前端资源或 release 安装包。独立的 `.github/workflows/develop-node.yml` 仅在 `develop` 的前端、包文件、浏览器宿主或 IPC/模型桥接文件变化时运行 `npm ci`、`npm run build:ui` 和 `npm test`，使用 npm 缓存且不构建 Rust。来源为本仓库 `develop` 分支的拉取请求跳过 Desktop 构建任务。必须保留 FFmpeg/ffprobe/ffplay 安装及前置检查，避免托管环境中的媒体测试因缺少工具而静默跳过。在准确为 `refs/heads/main` 的引用上执行 `workflow_dispatch` 时，还会使用当前浏览器资源构建 release 可执行文件、运行 `scripts/browser_smoke.py` 并打包两个平台。仅当此手动触发设置 `sign_macos=true`（默认 false）时才执行 macOS Developer ID 签名和公证。手动运行使用独立的并发组，避免后续推送取消打包或公证。签名、清理、打包及产物命名必须使用一致的事件、引用和输入检查。Windows 仍不签名，FFmpeg 仍需单独安装，所有路径均不发布 release 或部署应用。没有实际运行结果时，不得宣称托管任务或真实公证通过。
- 签名凭据必须使用仅注入所需步骤的六个仓库 Secrets：`MACOS_SIGNING_CERTIFICATE_BASE64`、`MACOS_SIGNING_CERTIFICATE_PASSWORD`、`MACOS_SIGNING_IDENTITY`、`APPLE_TEAM_ID`、`APPLE_ID`、`APPLE_APP_SPECIFIC_PASSWORD`。公证使用 Apple 账户的 App 专用密码，需启用双重认证后在 account.apple.com 的 Sign-In and Security → App-Specific Passwords 中生成；不得使用日常登录密码。不需要 `.p8`、API Key ID 或 Issuer ID。保留仓库凭据/访问控制、临时随机密码钥匙串及清理、嵌套代码和应用的 Hardened Runtime/时间戳签名、公证接受状态、票据装订和验证，然后才生成最终签名 ZIP 及校验文件。密码和私钥材料不得出现在聊天、日志、源码、缓存或产物中。保存凭据和手动触发签名须所有者授权；当前会话已授权时无需重复询问。仅添加或本地测试脚本不构成这些操作的授权。中文所有者指南在 Git 之外单独提供，必须仅保留于本地，不得发布其中已确认的证书详情。

## 工作约定

- 保持修改范围集中，保留工作区中无关的现有修改。遵守 `.editorconfig`：使用 UTF-8、LF 换行，并保留文件末尾换行。
- 保持 MVC 边界：模型及媒体服务不依赖 GUI 框架；持久化、文件修改、工作线程协调和应用状态转换放在 Rust 控制器中；渲染、纹理/图像、控件状态及输入适配放在视图中。持久化修改应通过控制器操作完成，不要在 React 组件、浏览器宿主处理器或 egui 渲染闭包中写数据库或设置。
- 浏览器宿主仅绑定回环地址。保留每次启动的令牌认证、同源检查、有上限的请求体及受限命令 API，Rust IPC 适配层再次验证命令。文件系统目标通过原生对话框取得。不得向浏览器暴露任意 shell 命令或不受限的文件访问，也不得向外部服务发送媒体或元数据。前端资源本地打包，不从 CDN 加载界面代码或字体。
- JSON Lines 协议输出与诊断分开：stdout 仅输出完整后端协议消息，stderr 输出诊断。保留请求 ID、过期项目/选中素材检查、错误传递及正常子进程退出流程。停止浏览器宿主时必须让 Rust 控制器取消并清理播放、代理及导出子进程。
- 前端命令和事件类型应与 Rust 通信协议同步。修改 JavaScript 依赖时有意更新 `package-lock.json`，保留严格 TypeScript 检查。媒体及 SQLite 工作仍在本机 Rust 中进行，不添加云端回退或可从外部访问的后端。
- 保持浏览器简体中文和英文翻译同步。`auto` 从浏览器语言偏好解析，文件名、标签名、路径及未知外部诊断保持字面原值；不得通过全局字符串替换翻译用户数据。README 中的使用说明和行为描述应与实际控件一致。
- 保持 `README.md` 与 `README.zh-CN.md`、`AGENTS.md` 与 `AGENTS.zh-CN.md` 内容等价，并提供双向语言链接。文档描述的行为或约定发生变化时，同步更新两种语言。
- 扫描、元数据分析和解码必须在 GUI 更新路径之外进行。修改异步选择或预览行为时，保留现有工作线程结果有效性检查。
- 停止播放、切换素材或销毁应用时，保留子进程清理逻辑。媒体路径应作为进程参数传入，不得拼接到 shell 命令中。
- 代理进程监管不得阻塞 GUI 线程。保留八个子进程的上限（包含等待清理的进程）、三秒准入等待限制、硬件串行使用，以及硬件繁忙时的软件回退。硬件编码在帧数/时间进度五秒无增长或总耗时达到 30 秒时超时；软件对应为 60/180 秒。重复输出相同进度不得重置停滞计时。
- 每次编码尝试独占唯一、尚未发布的输出及日志文件。取消或硬件繁忙不得将编码器标为故障；取消也不得启动回退尝试。释放硬件使用权或发布分段前，须保留故障隔离及结果校验。未及时退出的子进程继续占有其文件和进程名额，直到唯一的延迟清理线程确认退出。
- 空格切换所选视频的播放/暂停，时间线获得焦点时也应有效。每次仅响应不带修饰键的首次按下，忽略自动重复、文本输入及打开的对话框。修改键盘焦点或播放控件时保留此行为。
- 暂停时，左/右方向键每次步进一帧 24 fps 预览（`1/24` 秒），时间线获得焦点时也有效，长按连续步进。位置限制在视频起止范围内；播放中、输入文本或打开对话框时忽略步进。这是按预览时间步进，并非按源视频原生帧索引定位。
- 代理视频采用最长两秒、24 fps 的 H.264 TS 分段，遵守编码选择（硬件优先并可回退，或仅 CRF 32 软件编码），VBV 最大码率设为 500 kbps，缓冲为 1 Mb。缓存标识必须与编码参数保持一致。选中视频进入预览时立即准备当前分段，关闭自动播放时也应如此；点击播放必须复用匹配且正在进行的准备工作。当前分段就绪后，从播放头持续缓冲所选视频到结尾，暂停或系统有输入时也应继续。正常播放推进时不得重新设置后台游标。显式跳转、切换素材/缓存/分辨率以及退出时须取消过期任务；当前解码请求优先。播放解码器自身仍最多提前准备一段。保留完整分段复用和源文件变化后的缓存失效。音频通过 `ffplay` 从原文件播放。
- 可选的 `proxy.idle_render` 默认开启，由 **闲时准备代理** 控制。应用打开、所选视频完成缓冲且桌面会话连续 60 秒无输入时，顺序为项目中的其他视频准备代理。用户输入、所选视频准备、前台预览/播放、切换项目/缓存/分辨率、关闭此设置或退出应用时，应及时取消后台编码。保留完整分段并在下次空闲时继续；达到缓存预算后暂停，避免循环清理和重新编码。空闲检测失败时必须暂停项目闲时任务；所选视频缓冲独立于此开关和空闲时钟。缓存扫描、探测和编码不得阻塞 GUI。
- 缓冲指示只显示所选源文件与当前分辨率下经验证已完成的分段。后台查询范围，拒绝过期结果，并在发布或清理缓存后更新。蓝色缓冲线须与中性色 I/O 范围及红色播放头区分。
- 缓存清理仅限配置中的代理目录，默认使用 `<project>/.dit-folder/proxies` 或 `<custom-folder>/.folder-dit-proxies`，每个选定缓存根目录以 512 MiB 为清理目标。保留已有的缓存位置设置。代理在本机生成和使用，不上传云端。不得把 `.dit-folder` 本身或上级文件夹视为可删除数据，不得发布未完成分段，不得清理正在使用的分段。
- 视频范围导出要求两个有限的 I/O 点，均位于已知源时长内。每次标记任一端后都应自动排序：出点早于入点时交换两端，包括将入点移到已有出点之后的情况；两端相等时仍无效。从原文件导出 H.264/AAC MP4，软件使用 CRF 18，硬件使用各编码器的画质参数（不得声称等同于 CRF）；保留源文件，原子地拒绝覆盖目标，并在取消或失败时清理未完成输出。导出不得阻塞 UI 线程，必须清理子进程。I/O 快捷键遵守文本焦点；选中视频时优先处理范围操作，保留旧版标签绑定，编辑器拒绝新增 I/O 绑定。
- 时长标记仅用于视频缩略图。区分加载中（`…`）和无法获取（`--:--`）状态；拒绝无效元数据，使用 `MM:SS` 或 `H:MM:SS` 显示有效时长。
- 目录树叶节点应保留原始素材索引及缩略图时长标记。筛选后仅保留含匹配素材的分支；上一项、下一项导航应与树的渲染顺序一致，并展开所选文件的上级文件夹。**目录树**/**列表** 切换应与保存的 `file_view` 设置保持一致。
- **生成名称 (R)** 和 **批量生成名称** 仅生成显示名称。保留日期/分类/可选镜头类别/原始文件名主体的生成规则，确保重复生成稳定，并允许不同实际路径拥有相同显示名称。映射保存到 SQLite，这些操作绝不能重命名或移动源文件。批量生成跳过未分类素材，并在同一个事务中保存所有显示名称变更。
- 媒体目录树、选中状态、播放、缩略图、代理和应用中的标签映射使用实际源路径，持久化元数据通过稳定素材 ID 关联。显示名称只影响展示和搜索。单独显示源路径，同时搜索路径和显示名称；**清除显示名称** 只移除名称映射。
- 对另行授权的实际文件移动或目录整理修改，应保留不覆盖目标、冲突处理、数据库/文件回滚以及准确错误报告。此类移动必须同步更新所有以路径为键的记录，包括显示名称。
- 显示名称持久化测试和文件修改测试应使用临时数据。不要把用户真实素材上的名称生成、批量修改、回收站或数据库导入作为常规冒烟测试。
- 正在使用的项目元数据保存在 `.dit-folder/project.sqlite3` 和 `.dit-folder/config.json`；最近项目索引仍位于 `~/.folder/projects.tsv`，全局外观偏好使用 `~/.folder/appearance.json`。项目配置格式为 `{"version":1,"autoplay":true,"file_view":"tree","copy_verify_hash":true,"video":{"decode":"software","encode":"hardware"},"proxy":{"directory":".dit-folder/proxies","idle_render":true,"hardware_decode":false}}`。可选的 `file_view` 接受 `"tree"` 或 `"list"`，默认采用目录树。`video.decode` / `video.encode` 分别接受 `software` 或 `hardware`；Windows 默认软件解码，macOS 默认硬件解码，编码默认硬件优先。仅当 `video` 缺失时读取旧版 `proxy.hardware_decode`。Windows 使用 D3D11VA 解码与 NVENC/QSV/AMF 编码；macOS 使用 VideoToolbox。切换方式时取消过时的预览与代理任务，保留播放位置和暂停状态；导出期间拒绝切换。缓存标识须包含两种方式。代理相对路径从项目根目录解析，不得从 `.dit-folder` 或工作目录解析；绝对自定义路径仍然有效。测试必须使用临时路径，不得占用真实设置或项目注册表。隔离测试会话应将 `FOLDER_PROJECT_REGISTRY` 和 `FOLDER_APPEARANCE_CONFIG` 分别设为两个临时文件的绝对路径，各自只覆盖对应的文件。不得覆盖 `HOME` 或修改正常使用的个人偏好。
- 浏览器外观和语言属于全局个人偏好，格式为 `{"version":1,"mode":"auto","language":"auto"}`；外观有效模式为 `"auto"`、`"light"` 和 `"dark"`，语言接受 `"auto"`、`"zh-CN"` 或 `"en"`。旧版 version-1 文件缺少语言时默认为 `auto`；按浏览器支持的语言偏好解析，无匹配时回退英语。保存外观与语言时须读取并保留另一项。`language` IPC 命令由控制器保存；原生对话框操作携带最终的 `zh-CN`/`en` locale，验证后再选择标题。缺少设置时默认跟随系统；已有文件无效时应保留并显示错误，不得静默替换。自动模式实时响应 `prefers-color-scheme` 变化，明确选择的浅色或深色保持固定。选择通过 Rust 持久化，在项目间及重启后保留，不使用浏览器 `localStorage`，因为回环端口会变化。外观独立于项目配置和 SQLite 结构。
- 保持本地元数据的权威性：已有本地数据库或配置无效时应报错，不得用旧数据替换。使用 SQLite 在线备份 API 迁移旧数据库（包含已提交 WAL），在原子、不覆盖发布前完成校验和备份，并从最终路径重新加载，使素材 ID 保持正确的数据库来源。主目录中的旧数据库保持不变，仅供恢复，本地发布后不再使用。删除根目录中的旧 `dit-config.json` 前必须备份并验证，保留已有代理路径含义。只读扫描不得迁移设置。
- 媒体扫描应排除 `.dit-folder`、旧版 `dit-config.json`、`.folder-dit-proxies`、`.folder-fastcopy-*` 临时复制目录、`.folder-dit-export-*.tmp.mp4` 和 `.folder-encoder-*` 临时文件以及配置中的缓存目录。不要在开发时向代码仓库添加示例项目元数据；它们应属于作为素材项目打开的文件夹。
- 标签和显示名称关联到实际源文件的项目相对路径。生成新显示名称不得改变这些键。新名称的文件名主体取自未改变的源文件名；存在旧版 `original_names` 记录时复用它，生成显示名称时不得修改这些记录。
- 拍摄时间按笔记本当前的系统时区显示，包含 UTC 偏移，并采用该时间点适用的夏令时规则。无法解析或缺少时区的时间戳应保留原始值并明确标注，不得虚构来源时区。生成显示名称的日期和日期筛选必须使用相同的本地日期转换，文件修改时间回退也应一致。不得硬编码时区，也不得将今天的 UTC 偏移套用到所有历史时间。
- 保持第三范式：`media` 保存唯一相对路径及可选文件大小、首段 SHA-256；哈希字节数由 `min(大小, 1 MiB)` 推导。`tag_tree_roots` 只为根节点指定树代码，子节点通过 `tag_rules.parent_id` 继承。`media_tag_assignments` 仅保存所选终点（可以包含子节点）；树及祖先路径通过推导获得，不重复保存树、位置或路径数组。没有关联即未标记，不设 `media_marks` 表。
- 启用 SQLite 外键，并保留标签无环、根节点归属有效、每个素材在每棵树中至多选择一个终点的语义校验。保存和结构迁移使用事务，拒绝不支持的未来版本。可选显示名称、原始名称及日期通过素材 ID 关联。操作历史中的旧/新路径是历史快照，不是路径外键；删除素材时将历史引用置空，保留快照。
- 导入以只读方式读取来源，替换目标标签数据和显示名称；导出包含名称映射。保留旧数据库/TSV 兼容性及已有路径的稳定素材 ID。导入、导出不得修改源媒体，也不得为升级表示方式而修改只读来源。
- 素材指纹使用原始文件前 `min(大小, 1 MiB)` 字节的 SHA-256 加完整文件大小，不得使用代理内容。仅在消失路径与新路径无歧义匹配时保留元数据；重复指纹有效，索引必须保持非唯一。哈希读取失败时保留已有身份。不得将前缀指纹描述为完整内容身份保证。
- 谨慎修改依赖，并同步更新 `Cargo.lock`。不要宣称尚未确认的最低支持 Rust 版本或跨平台验证结果。


- `src/video_decode.rs` 统一 Windows D3D11VA/macOS VideoToolbox 输入选项、有超时限制的缩略图解码及缓存帧读取。帧读取使用有大小限制的临时原始帧文件及共享进程池/硬件许可；不得恢复阻塞式管道读取或无限期等待解码器退出。单帧和退出等待期限为硬件五秒、软件 30 秒，暂停时间不计入。超时后回退到软件时保留已交付帧数；取消不得启动回退。延迟清理的子进程继续占有文件和许可。`src/media_tools.rs` 依次解析可执行文件覆盖、全局保存目录和 PATH；启动检查和原生选择结果的验证在控制器工作线程中运行。保留无效的工具配置；测试使用 `FOLDER_MEDIA_TOOLS_CONFIG` 隔离 `~/.folder/media-tools.json`。安装脚本必须在安装前验证并复用可用的已保存工具目录，保留无效配置以及缺少 Python 时的手动选择路径。新安装优先现有包管理器，再回退到发布者下载；脚本内嵌为本地资源，只有用户主动运行时才安装。

## 当前实现边界

- `npm run dev` 构建并打开浏览器/React 界面；Rust 可执行文件不传入参数时也默认采用浏览器模式，并等待选择项目。`browser [--no-open] [--project <directory>]` 中，`--project` 通过 CLI 指定启动时打开的项目，`--no-open` 禁止自动打开浏览器。这不会通过 HTTP API 开放文件系统路径访问。使用 `--features native-gui` 编译后，`gui` 打开原有 egui 视图；其他命令行命令包括 `init`、`scan`、`projects`、`help` 和 `ipc`。两套视图使用相同的 Rust 控制器和项目元数据。
- 选择视频后默认自动播放；**自动播放视频** 按项目将选择保存到 `.dit-folder/config.json`。只有缺少代理位置时才提示选择；**代理位置** 会重新打开选择器，并保存到同一配置文件。
- 浏览器的 **外观** 选择器提供 **跟随系统**（默认）、**浅色** 和 **深色**。已保存的选择适用于所有项目和下次启动；跟随系统时会响应浏览器或系统配色变化。
- GUI 省略未知扩展名，命令行扫描器默认包含它们。能识别扩展名不代表支持预览。
- 生成显示名称只操作 SQLite。详情面板区分 **磁盘文件** 和 **显示名称**，源文件名保持不变。
- **标记入点 (I)** / **标记出点 (O)** 设置范围，以小巧的白色相向括号标记两端，中间使用中性色带，并保持红色播放头清晰独立。时间线应随预览面板调整并铺满可用宽度，当前时间和总时长以紧凑样式单独成行显示。**清除入点** / **清除出点** 单独移除对应标记，**清除范围** 移除两端。标记和清除只能改变范围选择，不得修改媒体内容。**导出选中范围…** 和 **分割视频** 通过另存为导出，不修改源文件。状态栏提供取消操作。
- **按分类整理媒体文件** 先预览整理计划，再由用户明确执行。执行、复制/哈希和元数据更新应在可取消的控制器工作线程中完成；工作期间禁用项目切换和编辑，完成时应用权威标签，关闭保存前等待清理结束。**取消整理** 保留已完成的移动及其元数据，并取消待处理项和正在进行的复制。已保存的短素材警告设置目前不会触发可见警告，不得将其描述为已完成的用户流程。
