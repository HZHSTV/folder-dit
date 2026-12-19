# 开发与持续集成

[English](development.md) | [简体中文](development.zh-CN.md) · [使用指南](../README.zh-CN.md) · [架构与约定](../AGENTS.zh-CN.md)

## 准备环境

请在仓库根目录运行命令。兼容性检查使用 [Cargo.toml](../Cargo.toml) 声明的 Rust 版本。包和可执行文件都叫 `folder`。[GPUI 补丁及许可证](../vendor/README.md) 应与锁定的后端、组件和资源版本保持一致。

| 依赖 | 准备方式 |
| --- | --- |
| Node.js 和 npm | 用 `nvm install` 和 `nvm use` 选取 [.nvmrc](../.nvmrc) 指定的版本。[package.json](../package.json) 列出兼容版本，[.npmrc](../.npmrc) 在安装时校验。仅构建或测试网页资源时需要 Node.js。 |
| 原生库 | 安装 CMake、C++ 编译器和 OpenSSL 3 开发文件。macOS 参见 [Homebrew 配置](../README.zh-CN.md#从源码构建)。Windows 使用与 x64 或 ARM64 目标匹配的 MSVC、Rust 和 OpenSSL。将 `OPENSSL_ROOT_DIR` 指向安装目录，`OPENSSL_DIR` 指向相应的导入库目录。发布版构建需使用 Windows SDK 着色器编译器 `fxc.exe`（`GPUI_FXC_PATH`）。参见 [Windows 配置脚本](../scripts/ci/prepare_windows_graph.ps1)。 |
| 媒体工具 | 准备支持 H.264/AAC 的 `ffmpeg`、`ffprobe` 和 `ffplay`。分别优先使用 `FOLDER_FFMPEG`、`FOLDER_FFPROBE`、`FOLDER_FFPLAY` 指定的路径，再依次查找已保存的目录、`PATH` 和 Homebrew、MacPorts 或 WinGet 的常用安装位置。 |
| 测试脚本 | 使用 Python 3.11 或更高版本。Windows 上用 `python`。原生界面检查需要图形桌面。 |

[Cargo 配置](../.cargo/config.toml) 在本地编译锁定版本的 LadybugDB C++ 源码。首次构建可能需要几分钟。保留 `lbug` 的 dev/test 覆盖配置（`opt-level = 1`、`debug = false`），让 MSVC 下的 CMake 使用 Release，应用断言保持不变。兼容旧数据所需的 SQLite 已内置。

```sh
npm ci
npm run build
npm start
```

`npm run dev` 会构建并启动应用，不提供热更新。`npm run build:ui` 检查类型并写入 `desktop/dist`。由于 [build.rs](../build.rs) 会内嵌网页资源，资源变更后须先执行该命令再运行 Cargo。重新构建 Rust 使用 `cargo build --locked`，优化构建使用 `cargo build --release --locked`。

| 命令 | 用途 |
| --- | --- |
| `cargo run --locked` | macOS 和 Windows 默认打开 GPUI 桌面，其他平台使用浏览器 |
| `cargo run --locked -- browser --no-open` | 启动本地网页宿主，不自动打开浏览器 |
| `cargo run --locked -- ipc` | 启动 JSON Lines 后端 |
| `cargo run --locked --features native-gui -- gui` | 启动旧版 egui |
| `cargo run --locked --features video-map-prototype -- video-map-demo` | 在 macOS 或 Windows 打开隔离的临时地图 |
| `cargo run --locked --example probe_check -- "/path/to/clip.mov"` | 探测明确指定的媒体文件 |

## 按变更选择检查

| 变更范围 | 本地验证 |
| --- | --- |
| 文档 | 对照源码核对命令、路径、界面控件、链接和双语内容。只改文字无需重新构建。 |
| 前端或协议 | `npm run typecheck`、`npm test` 和 `npm run build:ui`。协议变更需验证两端。 |
| Rust | `cargo fmt --all -- --check`、`python3 scripts/ci/verify_media_tools.py`、`python3 scripts/ci/run_tests.py` 和 `cargo clippy --locked --lib --bin folder -- -D warnings` |
| Rust 依赖或原生视图 | 还需执行 `cargo check --locked --features native-gui` 和 `cargo test --locked --all-features`。普通 `cargo test --locked` 不含 `src/tests/` 中的 egui 应用测试。 |
| 打包、签名或 CI 辅助脚本 | `python3 -m unittest discover -s scripts/ci -p 'test_*.py'`。这些测试使用模拟数据，实际签名需独立验证。 |
| 界面 | 在运行中的应用验证可见行为。必要时在[无障碍审计](accessibility-audit.md)中记录手工检查与平台限制。 |

[核心回归测试脚本](../scripts/ci/run_tests.py) 使用 `--no-default-features` 选择无需图形界面的库和二进制测试。保留媒体工具预检、超时、诊断和两个测试程序。报告缺少的媒体工具和跳过的内容。提前返回不能证明播放正常。

### 验证编译后的宿主

构建后通过 `python3 scripts/<name>.py` 运行对应脚本。可用 `--binary` 指定其他可执行文件。手工测试时使用临时项目，将 `FOLDER_PROJECT_REGISTRY`、`FOLDER_APPEARANCE_CONFIG` 和 `FOLDER_MEDIA_TOOLS_CONFIG` 分别指向独立的临时绝对路径。保留 `HOME` 和真实素材不变。

| 脚本 | 覆盖范围 |
| --- | --- |
| [browser_smoke](../scripts/browser_smoke.py) | 内嵌资源、主机身份验证、请求限制、重启后保留指南状态和关闭 |
| [dimensions_smoke](../scripts/dimensions_smoke.py) | 旧版迁移、维度内快捷键和重开后的持久化 |
| [filters_smoke](../scripts/filters_smoke.py) 和 [source_tape_smoke](../scripts/source_tape_smoke.py) | 搜索、过期请求、磁带索引、播放和原片保护 |
| [host_failure_smoke](../scripts/host_failure_smoke.py) | 终止隔离的 IPC 子进程，检查错误处理和关闭 |
| [collaboration_smoke](../scripts/collaboration_smoke.py) | 短暂开启私有 IPv4 共享，在同一主机上用两个客户端验证权限、过期编辑、撤销和持久化 |

最后两个脚本在 macOS 和 Windows 图形桌面支持 `--native`。确认关闭附属浏览器不会停止原生宿主，后端失败会关闭监听端口。

验证[首次启动设置](../README.zh-CN.md#设置-ffmpeg)时，使用全新的临时配置检查两种主机界面。确认跳过指南的选择会保留、可从设置重新打开指南、稍后返回的检测失败仍会提示，且访客收不到安装控件或诊断信息。使用[模拟安装器](../src/media_tools/installer.rs)验证失败、更新和取消，保留真实包管理器及安装环境不变。

## 远程检查

具体路径、版本和时间表以链接中的工作流为准。Node 任务统一使用 `node-version-file: .nvmrc`。保留两个 Node 配置文件在 develop 前端工作流的触发范围内。

| 事件 | 预期任务 |
| --- | --- |
| [拉取请求](../.github/workflows/desktop.yml) | Desktop 跳过本仓库 `develop` 发起的 PR，忽略工作流中列出的指南、文档、审查和依赖配置路径。符合条件的 PR 在三个目标上构建网页资源，在 macOS 运行前端测试。仅浏览器变更到此结束。将测试的合并提交与第一父提交比较，共享数据、脚本、混合和未知路径均走原生检查。Windows ARM64 的原生检查还会编译调试版应用、验证 PE 机器类型为 ARM64 并对其运行 `scripts/browser_smoke.py`。PR 不打包。 |
| 推送至 `develop` | [前端](../.github/workflows/develop-node.yml)检查匹配的浏览器和桥接变更。[Ubuntu](../.github/workflows/develop-rust.yml) 对匹配的 Rust 输入运行无界面回归和生产目标 Clippy，排除仅 GPUI 的文件。[Windows x86_64 和 ARM64](../.github/workflows/develop-windows-cache.yml) 分别预热依赖缓存。不签名或打包。 |
| 推送至 `main` | macOS ARM64、Windows x86_64 和 Windows ARM64 执行完整构建，冒烟测试发布版可执行文件，上传测试 ZIP 和校验和。macOS 签名并公证，Windows 不签名。FFmpeg 需单独提供。不会公开发布或部署。 |

原生 CI 在 Rust 编译前检查打包保护逻辑，每次使用前校验[锁定的原生库](../scripts/ci/prepare_graph.py)。文件缺失或校验失败即停止。版本须与 Cargo 精确匹配，同时更新各平台摘要。Windows ARM64 的 FFmpeg 下载须校验锁定的摘要。保留按平台和架构分开的缓存、精简调试符号、20 分钟编译和 10 分钟测试限制、本地源码构建的更长时限及 PR 任务 35 分钟总时限。

仅当平台、工具链、输入文件、内嵌资源和依赖完全匹配时才复用[回归测试程序](../scripts/ci/regression_cache.py)。两份程序始终都要运行。打包任务重新编译。Dependabot PR 只恢复 Rust 缓存。缓存未命中时，`develop` 工作流使用与桌面 CI 相同的 Windows 工具链和缓存键，编译测试及 Clippy 依赖。ARM64 还会构建调试版程序，为 PR 冒烟测试缓存 GPUI 依赖。以 `develop` 为目标分支的 PR 可复用这些缓存。PR 自身保存的缓存仅供该 PR 使用。只有 `develop` 上手动启动的基准测试可以发布 Ubuntu 依赖镜像。采样使用全新运行器、不可变摘要及只读权限。保留共用的[安装脚本](../scripts/ci/ubuntu-deps/install.sh)。

### 依赖更新

[Dependabot](../.github/dependabot.yml) 每周向 `develop` 提交 npm、Cargo（含传递依赖）和 Actions 更新。安全更新面向 `main`。主版本升级单独处理，按需更新锁文件，审查后手工合并。

[依赖审计](../.github/workflows/dependency-audit.yml) 在 PR、`main` 推送、手动及定时运行时执行 `npm audit --package-lock-only --include=dev --audit-level=low`。仅每周定时任务使用锁定版本的预编译 `cargo-audit` 审计整个锁文件，包括可选依赖和开发依赖。保留只读权限和提示性警告。禁止忽略失败或自动修复。定时任务使用默认分支配置。

### 打包和签名

[打包脚本](../scripts/ci/package.py) 包含两份 README、OpenSSL 运行库及许可证。检查 `folder.exe` 和两个 OpenSSL DLL 的 PE 机器类型是否与对应的 Windows 架构一致。生成每个 Windows ZIP 前用 `--test-windows` 在 `PATH` 仅含 System32 的环境中运行待打包的 `folder.exe help`。签名前重定位 macOS 库。保持 [Python 签名检查](../scripts/ci/sign_macos.py)、工作流条件、清理和产物命名一致。

- 手动运行 `main` 时打包三个目标，需设置 `sign_macos=true` 才会签名。在 `develop` 显式启用该选项只构建带 `-develop` 后缀的已签名 macOS 测试包。其他引用不可签名。手动运行使用独立并发组。
- 保存凭据或手动触发签名构建需要所有者授权。中文所有者私有指南保留在 Git 之外。源码、日志、缓存和产物均不得包含密码、密钥或证书详情。
- 凭据只在签名步骤中提供。使用 `MACOS_SIGNING_CERTIFICATE_BASE64`、`MACOS_SIGNING_CERTIFICATE_PASSWORD`、`MACOS_SIGNING_IDENTITY`、`APPLE_TEAM_ID`、`APPLE_ID` 和 `APPLE_APP_SPECIFIC_PASSWORD`。Apple 账户需启用双重认证并使用 App 专用密码。无需登录密码或 API 密钥。
- 无论成功或失败均须清理随机密码保护的临时钥匙串。先签嵌套代码再签应用，启用强化运行时和时间戳。公证获批、装订票据并验证后，再生成最终 ZIP 和校验和。报告成功前核实远程结果。
