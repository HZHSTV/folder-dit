# Local macOS setup / 本地 macOS 环境

This checkout uses branch `codex/local-setup` in a dedicated Git worktree.
Build output stays in this worktree's `target/` directory. Cargo's downloaded
package cache and the installed system tools are shared; no development server,
database service, or application credentials are required.

本工作树使用独立分支 `codex/local-setup`，编译产物保存在本工作树的 `target/`
目录。Cargo 下载缓存和系统工具共用，无需开发服务器、数据库服务或应用密钥。

## Installed tools / 已安装工具

- Apple Silicon macOS (`aarch64-apple-darwin`).
- Rust/Cargo 1.96.1; the package already selects Rust edition 2024 in `Cargo.toml`.
- Xcode provides the C compiler required by bundled SQLite.
- FFmpeg, ffprobe, and ffplay 8.1 are available in `/opt/homebrew/bin`.

## Language / 语言

The application and CLI already use Simplified Chinese. There is currently no
language selector. The existing font loader can use the installed
`/System/Library/Fonts/Hiragino Sans GB.ttc` Chinese font. Source files follow the
repository's existing UTF-8 `.editorconfig`. No macOS language change is needed.

应用界面和命令行已使用简体中文，目前没有语言切换选项。现有字体加载逻辑可使用
系统已安装的冬青黑体。源文件沿用仓库的 UTF-8 配置，无需修改 macOS 系统语言。

## Run and verify / 运行与验证

From this worktree / 在本工作树目录执行：

```sh
./run-local.command
./run-local.command help
cargo build --locked
cargo test --locked
cargo fmt --all -- --check
```

`run-local.command` can also be opened from Finder. It adds the Homebrew tools
to this process's PATH and resolves the three media executables explicitly.
It does not modify shell startup files or global language settings.

也可以在 Finder 中打开 `run-local.command`。启动器仅为当前进程配置 Homebrew
路径、媒体工具路径及本地编译目录，不修改全局 shell 或语言设置。

Choose a media folder inside the application when ready. Opening a media project
creates its `.dit-folder` metadata there; use a disposable folder for experiments.

启动后在应用中选择素材目录。应用会在素材项目中创建 `.dit-folder` 元数据；
试用时可选择临时素材目录。
