//! Command-line interface to the same domain services used by the desktop controller.
use crate::formatting::{format_duration, human_size};
use folder::{AppConfig, MediaScanner, ProjectRegistry, ScanOptions};
use std::{env, path::PathBuf};

const BROWSER_USAGE: &str = "用法：folder browser [--no-open] [--project <项目目录>]";

fn print_usage() {
    println!(
        "Folder DIT\n\n用法:\n  folder                     打开 GPUI 原生桌面界面（macOS/Windows）\n  folder desktop [--project <项目目录>]\n                             启动原生桌面界面，可直接打开项目\n  folder browser [--no-open] [--project <项目目录>]\n                             启动本地浏览器界面，可直接打开项目\n  folder gui                 打开旧版原生界面（需 native-gui 功能）\n  folder init <项目目录>   注册项目并扫描素材\n  folder scan <项目目录>   重新扫描并输出素材列表\n  folder projects            显示已注册项目\n  folder ipc                 启动本地 JSONL IPC 服务\n  folder help                显示帮助\n"
    );
    #[cfg(feature = "video-map-prototype")]
    println!(
        "  folder video-map-demo       Open the temporary Video Map prototype (macOS/Windows)"
    );
}

pub(crate) fn run() {
    if env::args().len() == 1 {
        if let Err(error) = run_desktop(None) {
            eprintln!("启动界面失败：{error}");
            std::process::exit(1);
        }
        return;
    }

    let mut args = env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "help".to_string());

    let result = match command.as_str() {
        "desktop" => parse_browser_options(args).and_then(|options| {
            if !options.auto_open {
                return Err("desktop 不支持 --no-open；请使用 browser --no-open".into());
            }
            run_desktop(
                options
                    .project
                    .as_deref()
                    .map(canonical_project_path)
                    .transpose()?,
            )
        }),
        "browser" => parse_browser_options(args).and_then(|options| {
            let project = options
                .project
                .as_deref()
                .map(canonical_project_path)
                .transpose()?;
            crate::browser::run(options.auto_open, project)
        }),
        "gui" => run_legacy_gui(),
        "video-map-demo" => {
            if args.next().is_some() {
                Err("video-map-demo takes no arguments; it always uses temporary fixtures.".into())
            } else {
                run_video_map_demo()
            }
        }
        "init" => args
            .next()
            .map(PathBuf::from)
            .ok_or_else(|| "缺少项目目录".to_string())
            .and_then(init_project),
        "scan" => args
            .next()
            .map(PathBuf::from)
            .ok_or_else(|| "缺少项目目录".to_string())
            .and_then(scan_project),
        "projects" => list_projects(),
        "ipc" => {
            if let Err(error) = crate::ipc::run() {
                eprintln!("IPC 错误：{error}");
                std::process::exit(1);
            }
            return;
        }
        "help" | "--help" | "-h" => {
            print_usage();
            Ok(())
        }
        unknown => Err(format!("未知命令：{unknown}")),
    };

    if let Err(error) = result {
        eprintln!("错误：{error}");
        eprintln!();
        print_usage();
        std::process::exit(1);
    }
}

fn run_desktop(project: Option<PathBuf>) -> Result<(), String> {
    #[cfg(all(
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    ))]
    {
        crate::desktop::run(project)
    }
    #[cfg(not(all(
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    )))]
    {
        crate::browser::run(true, project)
    }
}

fn run_video_map_demo() -> Result<(), String> {
    #[cfg(all(
        feature = "video-map-prototype",
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    ))]
    {
        crate::desktop::video_map::run()
    }
    #[cfg(not(all(
        feature = "video-map-prototype",
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    )))]
    {
        Err("The Video Map demo requires macOS/Windows and the gpui-desktop + video-map-prototype features.".into())
    }
}

#[derive(Debug, PartialEq)]
struct BrowserOptions {
    auto_open: bool,
    project: Option<PathBuf>,
}

fn parse_browser_options(args: impl IntoIterator<Item = String>) -> Result<BrowserOptions, String> {
    let mut args = args.into_iter();
    let mut options = BrowserOptions {
        auto_open: true,
        project: None,
    };
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--no-open" if options.auto_open => options.auto_open = false,
            "--no-open" => return Err(format!("重复参数 --no-open。{BROWSER_USAGE}")),
            "--project" if options.project.is_none() => {
                let path = args
                    .next()
                    .filter(|value| !value.is_empty() && !value.starts_with("--"))
                    .ok_or_else(|| format!("--project 缺少项目目录。{BROWSER_USAGE}"))?;
                options.project = Some(PathBuf::from(path));
            }
            "--project" => return Err(format!("重复参数 --project。{BROWSER_USAGE}")),
            _ => return Err(format!("未知参数：{argument}。{BROWSER_USAGE}")),
        }
    }
    Ok(options)
}

#[cfg(feature = "native-gui")]
fn run_legacy_gui() -> Result<(), String> {
    crate::view::run_gui()
}

#[cfg(not(feature = "native-gui"))]
fn run_legacy_gui() -> Result<(), String> {
    Err("旧版原生界面需要：cargo run --locked --features native-gui -- gui".into())
}

fn init_project(path: PathBuf) -> Result<(), String> {
    let root = canonical_project_path(&path)?;
    let config_path = AppConfig::default_path()?;
    let mut registry = ProjectRegistry::load(config_path)?;
    let project = registry.register(&root)?;
    registry.save()?;

    println!("已注册项目：{}", project.name);
    println!("项目目录：{}", project.root.display());
    print_scan(&root)
}
fn scan_project(path: PathBuf) -> Result<(), String> {
    let root = canonical_project_path(&path)?;
    print_scan(&root)
}
fn print_scan(root: &std::path::Path) -> Result<(), String> {
    let scanner = MediaScanner::new(ScanOptions::default());
    let report = scanner.scan(root)?;

    println!("发现素材：{} 个", report.items.len());
    println!("扫描警告：{} 个", report.warnings.len());
    println!();
    println!("状态       类型   大小       相对路径");
    println!("---------- ------ ---------- ----------------------------------------");

    for item in &report.items {
        println!(
            "{:<10} {:<6} {:>10} {}",
            item.status.label(),
            item.media_type.label(),
            human_size(item.size),
            item.relative_path.display()
        );
        if let Some(metadata) = &item.metadata {
            println!(
                "{:<10} {:<6} {:>10} {}x{}, 视频={}, 音频={}",
                "媒体信息",
                "",
                metadata
                    .duration_seconds
                    .map(format_duration)
                    .unwrap_or_else(|| "未知".to_string()),
                metadata
                    .width
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "?".to_string()),
                metadata
                    .height
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "?".to_string()),
                metadata.video_codec.as_deref().unwrap_or("未知"),
                if metadata.has_audio {
                    metadata.audio_codec.as_deref().unwrap_or("有音频")
                } else {
                    "无音频"
                }
            );
        }
        if let Some(error) = &item.probe_error {
            println!("{:<10} {:<6} {:>10} {}", "媒体分析", "", "", error);
        }
    }

    for warning in report.warnings {
        eprintln!("扫描警告：{warning}");
    }

    Ok(())
}
fn list_projects() -> Result<(), String> {
    let path = AppConfig::default_path()?;
    let registry = ProjectRegistry::load(path)?;

    if registry.projects().is_empty() {
        println!("尚未注册项目。请运行：folder init <项目目录>");
        return Ok(());
    }

    for project in registry.projects() {
        println!(
            "{}\t{}\t{}",
            project.id,
            project.name,
            project.root.display()
        );
    }
    Ok(())
}
fn canonical_project_path(path: &std::path::Path) -> Result<PathBuf, String> {
    if !path.exists() {
        return Err(format!("项目目录不存在：{}", path.display()));
    }
    if !path.is_dir() {
        return Err(format!("项目路径不是目录：{}", path.display()));
    }
    path.canonicalize()
        .map_err(|error| format!("无法读取项目目录：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<BrowserOptions, String> {
        parse_browser_options(args.iter().map(|argument| (*argument).to_owned()))
    }

    #[test]
    fn browser_defaults_and_no_open_keep_project_optional() {
        assert_eq!(
            parse(&[]).unwrap(),
            BrowserOptions {
                auto_open: true,
                project: None,
            }
        );
        assert_eq!(
            parse(&["--no-open"]).unwrap(),
            BrowserOptions {
                auto_open: false,
                project: None,
            }
        );
    }

    #[test]
    fn browser_project_accepts_spaces_and_either_option_order() {
        assert_eq!(
            parse(&["--project", "./素材 Project"]).unwrap(),
            BrowserOptions {
                auto_open: true,
                project: Some(PathBuf::from("./素材 Project")),
            }
        );
        let expected = BrowserOptions {
            auto_open: false,
            project: Some(PathBuf::from("./素材 Project")),
        };
        assert_eq!(
            parse(&["--no-open", "--project", "./素材 Project"]).unwrap(),
            expected
        );
        assert_eq!(
            parse(&["--project", "./素材 Project", "--no-open"]).unwrap(),
            expected
        );
    }

    #[test]
    fn browser_rejects_duplicate_missing_and_unknown_arguments() {
        for args in [
            vec!["--no-open", "--no-open"],
            vec!["--project", "first", "--project", "second"],
            vec!["--project"],
            vec!["--project", ""],
            vec!["--project", "--no-open"],
            vec!["--unknown"],
            vec!["directory-without-option"],
            vec!["--project", "first", "extra"],
        ] {
            assert!(parse(&args).is_err(), "accepted {args:?}");
        }
    }
}
