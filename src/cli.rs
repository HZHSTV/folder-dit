//! Command-line interface to the same domain services used by the desktop controller.
use crate::formatting::{format_duration, human_size};
use folder::{AppConfig, MediaScanner, ProjectRegistry, ScanOptions};
use std::{env, path::PathBuf};
fn print_usage() {
    println!(
        "Folder DIT 基础核心\n\n用法:\n  folder init <项目目录>   注册项目并扫描素材\n  folder scan <项目目录>   重新扫描并输出素材列表\n  folder projects            显示已注册项目\n  folder help                显示帮助\n"
    );
}

pub(crate) fn run() {
    if env::args().len() == 1 {
        if let Err(error) = crate::view::run_gui() {
            eprintln!("启动 GUI 失败：{error}");
            std::process::exit(1);
        }
        return;
    }

    let mut args = env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "help".to_string());

    let result = match command.as_str() {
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
                "{:<10} {:<6} {:>10} {}",
                "媒体信息",
                "",
                metadata
                    .duration_seconds
                    .map(format_duration)
                    .unwrap_or_else(|| "未知".to_string()),
                format!(
                    "{}x{}, 视频={}, 音频={}",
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
                )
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
