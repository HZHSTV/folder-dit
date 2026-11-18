//! Reviewed file organization runs off the view/IPC thread, including validation.
use super::*;
use std::path::Path;

const BUSY: &str = "正在整理素材，请先完成或取消整理";

pub(super) struct OrganizationJob {
    cancel: Arc<AtomicBool>,
    root: PathBuf,
    database: PathBuf,
    generation: u64,
    worker: thread::JoinHandle<OrganizationOutcome>,
}

struct OrganizationInput {
    root: PathBuf,
    database: PathBuf,
    items: Vec<folder::MediaItem>,
    tags: TagStore,
    preferences: ProjectConfig,
    reviewed_plan: Vec<OrganizeMove>,
}

struct OrganizationOutcome {
    tags: Result<TagStore, String>,
    report: String,
    changed_plan: Option<Vec<OrganizeMove>>,
}

impl Controller {
    pub(crate) fn organization_running(&self) -> bool {
        self.organization_job.is_some()
    }

    pub(crate) fn cancel_organization(&mut self) {
        if let Some(job) = &self.organization_job {
            job.cancel.store(true, Ordering::Release);
            self.model.message = "正在取消整理；已完成的移动会保留，当前文件将完成安全清理…".into();
        }
    }

    pub(super) fn organization_guard(&mut self) -> Result<(), String> {
        if self.organization_running() {
            self.model.message = BUSY.into();
            Err(BUSY.into())
        } else {
            Ok(())
        }
    }

    pub(crate) fn prepare_organization(&mut self) {
        if self.organization_guard().is_err() {
            return;
        }
        let Some(root) = &self.model.project_root else {
            self.model.message = "请先打开项目，再整理素材目录".into();
            return;
        };
        if self.model.tag_path.is_none() || self.model.scanning {
            self.model.message = "项目数据库不可用或正在扫描，请稍后重试".into();
            return;
        }
        match build_plan(
            root,
            &self.model.items,
            &self.model.tags,
            &self.model.preferences,
            &AtomicBool::new(false),
        ) {
            Ok(plan) => {
                self.model.organize_plan = plan;
                self.model.show_organize_plan = true;
            }
            Err(error) => self.model.message = error,
        }
    }

    pub(crate) fn execute_organization(&mut self, context: &Repaint) -> Result<(), String> {
        self.start_organization(context, |input, cancelled| {
            organize(
                input,
                cancelled,
                folder::file_ops::move_file_without_overwrite_cancellable,
            )
        })
    }

    fn start_organization(
        &mut self,
        context: &Repaint,
        execute: impl FnOnce(OrganizationInput, &AtomicBool) -> OrganizationOutcome + Send + 'static,
    ) -> Result<(), String> {
        self.organization_guard()?;
        let (Some(root), Some(database)) =
            (self.model.project_root.clone(), self.model.tag_path.clone())
        else {
            return Err("请先打开项目，再整理素材目录".into());
        };
        if !self.model.show_organize_plan || self.model.scanning {
            return Err("请先预览目录整理计划，并等待扫描完成".into());
        }
        if self.export_job.is_some() || self.tools_job.is_some() {
            return Err("请先完成或取消视频导出及工具检查".into());
        }
        let input = OrganizationInput {
            root: root.clone(),
            database: database.clone(),
            items: self.model.items.clone(),
            tags: self.model.tags.clone(),
            preferences: self.model.preferences.clone(),
            reviewed_plan: self.model.organize_plan.clone(),
        };
        self.stop_idle_proxy();
        self.clear_buffered_ranges();
        self.stop_playback();
        // Preserve acknowledged thumbnail demand if validation returns a new
        // plan without a rescan. Dispatch is suspended until this job completes.
        self.restart_thumbnails();
        self.model.preview_path = None;
        self.preview_request = None;
        self.model.preview_image = None;
        self.model.playback_image = None;
        self.model.autoplay_pending = false;
        self.model.organization_report = None;
        self.model.show_organize_plan = false;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let sender = self.worker_sender.clone();
        let repaint = context.clone();
        let worker = thread::spawn(move || {
            let outcome = execute(input, &worker_cancel);
            let _ = sender.send(WorkerResult::OrganizationReady);
            repaint.request_repaint();
            outcome
        });
        self.organization_job = Some(OrganizationJob {
            cancel,
            root,
            database,
            generation: self.model.scan_generation,
            worker,
        });
        self.model.message = "正在检查并整理素材，可随时取消…".into();
        context.request_repaint();
        Ok(())
    }

    pub(super) fn poll_organization(&mut self, context: &Repaint) {
        if let Some(job) = &self.organization_job {
            if job.worker.is_finished() {
                self.complete_organization(Some(context));
            } else {
                // The completion notification may arrive just before thread exit.
                context.request_repaint_after(Duration::from_millis(25));
            }
        }
    }

    pub(super) fn finish_organization_on_drop(&mut self) {
        self.cancel_organization();
        if self.organization_job.is_some() {
            // Shutdown waits for the current file's rollback/metadata commit;
            // it must never persist the controller's pre-operation tag snapshot.
            self.complete_organization(None);
        }
    }

    fn complete_organization(&mut self, context: Option<&Repaint>) {
        let Some(job) = self.organization_job.take() else {
            return;
        };
        let outcome = job.worker.join();
        if self.model.project_root.as_ref() != Some(&job.root)
            || self.model.tag_path.as_ref() != Some(&job.database)
            || self.model.scan_generation != job.generation
        {
            return;
        }
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(_) => {
                // A panic can follow successful disk changes. Never save the
                // stale in-memory snapshot over the worker's durable progress.
                self.model.tag_path = None;
                self.model.tag_load_error =
                    Some("整理工作线程异常退出，请重新打开项目检查结果".into());
                self.model.message = self.model.tag_load_error.clone().unwrap();
                return;
            }
        };
        match outcome.tags {
            Ok(tags) => {
                self.model.tags = tags;
                self.model.invalidate_video_map();
            }
            Err(error) => {
                self.model.tag_path = None;
                self.model.tag_load_error = Some(error.clone());
                self.model.message = format!("{}；无法重新读取项目数据库：{error}", outcome.report);
                self.model.organization_report = Some(self.model.message.clone());
                return;
            }
        }
        self.model.message = outcome.report.clone();
        if let Some(plan) = outcome.changed_plan {
            self.model.organize_plan = plan;
            self.model.show_organize_plan = true;
        } else {
            self.model.organization_report = Some(outcome.report);
            if let Some(context) = context {
                self.scan_current_project(context);
            }
        }
    }
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err("目录整理已取消".into())
    } else {
        Ok(())
    }
}

fn organize(
    input: OrganizationInput,
    cancelled: &AtomicBool,
    move_file: impl FnMut(
        &Path,
        &Path,
        folder::file_ops::CopyOptions,
        &AtomicBool,
    ) -> std::io::Result<()>,
) -> OrganizationOutcome {
    organize_with_io(input, cancelled, move_file, |tags, database| {
        tags.save_project_refresh(database)
    })
}

fn organize_with_io(
    input: OrganizationInput,
    cancelled: &AtomicBool,
    mut move_file: impl FnMut(
        &Path,
        &Path,
        folder::file_ops::CopyOptions,
        &AtomicBool,
    ) -> std::io::Result<()>,
    mut save_tags: impl FnMut(&mut TagStore, &Path) -> Result<(), String>,
) -> OrganizationOutcome {
    let finish = |report, changed_plan| OrganizationOutcome {
        tags: TagStore::load_project_readonly(&input.database),
        report,
        changed_plan,
    };
    let plan = match build_plan(
        &input.root,
        &input.items,
        &input.tags,
        &input.preferences,
        cancelled,
    ) {
        Ok(plan) => plan,
        Err(error) => return finish(error, None),
    };
    if plan.len() != input.reviewed_plan.len()
        || plan
            .iter()
            .zip(&input.reviewed_plan)
            .any(|(current, reviewed)| {
                current.source != reviewed.source
                    || current.destination != reviewed.destination
                    || current.state.is_ok() != reviewed.state.is_ok()
            })
    {
        return finish(
            "项目文件或目录已变化，已重新生成计划，请再次检查后执行".into(),
            Some(plan),
        );
    }
    let mut tags = input.tags.clone();
    let mut moved = 0_usize;
    let mut failed = 0_usize;
    let mut first_error = None;
    let options = folder::file_ops::CopyOptions {
        verify_hash: input.preferences.copy_verify_hash,
    };
    for operation in plan {
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        if operation.source == operation.destination {
            continue;
        }
        let (Ok(old_relative), Ok(new_relative)) = (
            operation.source.strip_prefix(&input.root),
            operation.destination.strip_prefix(&input.root),
        ) else {
            failed += 1;
            first_error.get_or_insert_with(|| "整理路径不在项目目录内，已跳过".into());
            continue;
        };
        let old_relative = old_relative.to_path_buf();
        let new_relative = new_relative.to_path_buf();
        let log_id = match TagStore::log_directory_operation(
            &input.database,
            &old_relative,
            &new_relative,
            "planned",
            operation.state.as_ref().err().map(String::as_str),
        ) {
            Ok(id) => id,
            Err(error) => {
                failed += 1;
                first_error.get_or_insert_with(|| {
                    format!(
                        "无法写入整理日志，已跳过 {}：{error}",
                        old_relative.display()
                    )
                });
                continue;
            }
        };
        let result = operation.state.and_then(|()| {
            check_cancelled(cancelled)?;
            let cache = input.preferences.resolved_proxy_directory(&input.root);
            // A planned ancestor may have become a symlink since validation.
            // Reject escapes before creating any destination directories.
            validate_organization_paths(
                &input.root,
                &operation.source,
                &operation.destination,
                cache.as_deref(),
            )?;
            if let Some(parent) = operation.destination.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            // Recheck containment immediately before moving, after creating parents.
            validate_organization_paths(
                &input.root,
                &operation.source,
                &operation.destination,
                cache.as_deref(),
            )?;
            if let Some(item) = input
                .items
                .iter()
                .find(|item| item.absolute_path == operation.source)
            {
                let metadata =
                    std::fs::metadata(&operation.source).map_err(|error| error.to_string())?;
                if metadata.len() != item.size
                    || item
                        .modified
                        .is_some_and(|modified| metadata.modified().ok() != Some(modified))
                {
                    return Err("源素材已变化，请刷新项目后重新生成计划".into());
                }
            }
            move_file(
                &operation.source,
                &operation.destination,
                options,
                cancelled,
            )
            .map_err(|error| error.to_string())
        });
        if let Err(error) = result {
            let _ = TagStore::update_directory_operation(
                &input.database,
                log_id,
                "failed",
                Some(&error),
            );
            first_error.get_or_insert_with(|| format!("{}：{error}", old_relative.display()));
            if cancelled.load(Ordering::Acquire) {
                break;
            }
            failed += 1;
            continue;
        }
        // A published move is committed or rolled back even if cancellation
        // arrived during the last copy step. Never leave it between those states.
        let mut next = tags.clone();
        next.relocate_media_record(&old_relative, new_relative);
        if let Err(error) = save_tags(&mut next, &input.database) {
            let rollback = move_file(
                &operation.destination,
                &operation.source,
                options,
                &AtomicBool::new(false),
            );
            let rollback_failed = rollback.is_err();
            let reason = match rollback {
                Ok(()) => format!("数据库保存失败，文件已回滚：{error}"),
                Err(rollback_error) => format!(
                    "数据库保存失败：{error}；文件回滚失败：{rollback_error}；请检查 {} 和 {}",
                    operation.source.display(),
                    operation.destination.display()
                ),
            };
            let _ = TagStore::update_directory_operation(
                &input.database,
                log_id,
                "failed",
                Some(&reason),
            );
            first_error.get_or_insert_with(|| format!("{}：{reason}", old_relative.display()));
            failed += 1;
            if rollback_failed {
                break;
            }
            continue;
        }
        tags = next;
        moved += 1;
        if let Err(error) =
            TagStore::update_directory_operation(&input.database, log_id, "moved", None)
        {
            first_error.get_or_insert_with(|| {
                format!(
                    "{}：素材已移动但整理日志更新失败：{error}",
                    old_relative.display()
                )
            });
        }
    }
    let status = if cancelled.load(Ordering::Acquire) {
        "目录整理已取消"
    } else {
        "目录整理完成"
    };
    finish(
        format!(
            "{status}：移动 {moved} 个，失败 {failed} 个；已完成的移动和标签已保留{}",
            first_error.map_or(String::new(), |error| format!("；首个问题：{error}"))
        ),
        None,
    )
}

fn build_plan(
    root: &Path,
    items: &[folder::MediaItem],
    tags: &TagStore,
    config: &ProjectConfig,
    cancelled: &AtomicBool,
) -> Result<Vec<OrganizeMove>, String> {
    let mut items = items.to_vec();
    items.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    let mut reserved = HashSet::new();
    let mut plan = Vec::new();
    for item in items {
        check_cancelled(cancelled)?;
        let mut folders = Vec::new();
        let mut categorized = false;
        if let Some(mark) = tags.marks.get(&item.relative_path)
            && !mark.category.is_empty()
        {
            categorized = true;
            folders.extend(
                tags.path_names(&mark.category)
                    .iter()
                    .map(|name| safe_filename_component(name)),
            );
            folders.extend(
                tags.path_names(&mark.shot)
                    .iter()
                    .map(|name| safe_filename_component(name)),
            );
        }
        let mut requested = if categorized {
            root.to_path_buf()
        } else {
            item.absolute_path.parent().unwrap_or(root).to_path_buf()
        };
        for folder in folders {
            requested.push(folder);
        }
        let filename = item
            .absolute_path
            .file_name()
            .map(PathBuf::from)
            .unwrap_or_default();
        requested.push(filename);
        let unchanged = requested == item.absolute_path;
        let mut destination = requested.clone();
        if !unchanged {
            let mut suffix = 1_u64;
            while destination.exists()
                || reserved.contains(&destination.to_string_lossy().to_lowercase())
            {
                check_cancelled(cancelled)?;
                let parent = requested.parent().unwrap_or(root);
                let stem = requested.file_stem().unwrap_or_default().to_string_lossy();
                let extension = requested.extension().map(|value| value.to_string_lossy());
                let name = extension.map_or_else(
                    || format!("{stem}_{suffix}"),
                    |extension| format!("{stem}_{suffix}.{extension}"),
                );
                destination = parent.join(name);
                suffix += 1;
            }
        }
        reserved.insert(destination.to_string_lossy().to_lowercase());

        let state = if unchanged {
            Ok(())
        } else {
            validate_organization_paths(
                root,
                &item.absolute_path,
                &destination,
                config.resolved_proxy_directory(root).as_deref(),
            )
            .and_then(|()| {
                let source_metadata = std::fs::metadata(&item.absolute_path)
                    .map_err(|error| format!("无法检查源素材：{error}"))?;
                if source_metadata.len() != item.size
                    || item
                        .modified
                        .is_some_and(|modified| source_metadata.modified().ok() != Some(modified))
                {
                    return Err("源素材已变化，请刷新项目后重新生成计划".into());
                }
                let mut writable_parent = destination.parent().unwrap_or(root);
                while !writable_parent.exists() {
                    if let Some(parent) = writable_parent.parent() {
                        writable_parent = parent;
                    } else {
                        break;
                    }
                }
                match std::fs::metadata(writable_parent) {
                    Ok(metadata) if metadata.permissions().readonly() => {
                        Err(format!("目标目录不可写：{}", writable_parent.display()))
                    }
                    Ok(_) => Ok(()),
                    Err(error) => Err(format!("无法检查目标目录权限：{error}")),
                }
            })
        };
        plan.push(OrganizeMove {
            source: item.absolute_path,
            destination,
            state,
        });
    }
    Ok(plan)
}

fn validate_organization_paths(
    root: &std::path::Path,
    source: &std::path::Path,
    destination: &std::path::Path,
    cache: Option<&std::path::Path>,
) -> Result<(), String> {
    let canonical_root = root
        .canonicalize()
        .map_err(|error| format!("无法检查项目目录：{error}"))?;
    let source_relative = source
        .strip_prefix(root)
        .map_err(|_| "源素材不在项目目录内")?;
    let destination_relative = destination
        .strip_prefix(root)
        .map_err(|_| "目标路径不在项目目录内")?;
    if source_relative == destination_relative {
        return Ok(());
    }
    let metadata =
        std::fs::symlink_metadata(source).map_err(|error| format!("源素材不可用：{error}"))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("源素材不存在、不是普通文件或是符号链接".into());
    }
    let canonical_source = source
        .canonicalize()
        .map_err(|error| format!("无法检查源素材：{error}"))?;
    if !canonical_source.starts_with(&canonical_root) {
        return Err("源素材指向项目目录外".into());
    }
    if destination_relative
        .components()
        .next()
        .is_some_and(|component| {
            matches!(
                component.as_os_str().to_str(),
                Some(".dit-folder" | ".folder-dit-proxies")
            )
        })
        || cache.is_some_and(|cache| destination.starts_with(cache))
    {
        return Err("目标路径位于项目元数据或代理目录".into());
    }
    let mut existing_parent = destination.parent().ok_or("目标路径无父目录")?;
    while !existing_parent.exists() {
        existing_parent = existing_parent.parent().ok_or("无法检查目标路径")?;
    }
    let canonical_parent = existing_parent
        .canonicalize()
        .map_err(|error| format!("无法检查目标目录：{error}"))?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err("目标目录指向项目目录外".into());
    }
    Ok(())
}

#[cfg(test)]
mod organization_path_tests {
    use super::validate_organization_paths;
    use std::fs;

    #[test]
    fn organization_rejects_metadata_and_cache_destinations() {
        let root = std::env::temp_dir().join(format!(
            "folder-organize-paths-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let source = root.join("source.jpg");
        fs::write(&source, b"fixture").unwrap();
        let cache = root.join("custom-cache");
        for destination in [
            root.join(".dit-folder/source.jpg"),
            root.join(".folder-dit-proxies/source.jpg"),
            cache.join("source.jpg"),
        ] {
            assert!(
                validate_organization_paths(&root, &source, &destination, Some(&cache)).is_err()
            );
        }
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod execution_tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::AtomicU64;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "folder-organization-worker-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(root.join("imports")).unwrap();
            Self(root)
        }

        fn controller(&self) -> Controller {
            let (database, mut tags) =
                folder::project_storage::open_project_database(&self.0, None, None).unwrap();
            let mut rule = empty_rule(TagTree::Category, None);
            rule.name = "Category".into();
            let category = tags.upsert(rule).unwrap();
            let mut items = Vec::new();
            for index in 0..2 {
                let relative = PathBuf::from(format!("imports/{index}.jpg"));
                let absolute = self.0.join(&relative);
                fs::write(&absolute, format!("source {index}")).unwrap();
                let metadata = fs::metadata(&absolute).unwrap();
                tags.apply(&relative, category).unwrap();
                tags.display_labels
                    .insert(relative.clone(), format!("label {index}"));
                items.push(folder::MediaItem {
                    relative_path: relative,
                    absolute_path: absolute,
                    media_type: folder::MediaType::Image,
                    status: folder::MediaStatus::Ready,
                    size: metadata.len(),
                    modified: metadata.modified().ok(),
                    metadata: None,
                    probe_error: None,
                });
            }
            tags.save_project_refresh(&database).unwrap();
            let mut controller = Controller::default();
            controller.model.project_root = Some(self.0.clone());
            controller.model.tag_path = Some(database);
            controller.model.tags = tags;
            controller.model.items = items;
            controller.model.selected = Some(0);
            controller.prepare_organization();
            controller
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn input(controller: &Controller) -> OrganizationInput {
        OrganizationInput {
            root: controller.model.project_root.clone().unwrap(),
            database: controller.model.tag_path.clone().unwrap(),
            items: controller.model.items.clone(),
            tags: controller.model.tags.clone(),
            preferences: controller.model.preferences.clone(),
            reviewed_plan: controller.model.organize_plan.clone(),
        }
    }

    fn finish(controller: &mut Controller) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !controller
            .organization_job
            .as_ref()
            .unwrap()
            .worker
            .is_finished()
        {
            assert!(
                Instant::now() < deadline,
                "organization worker did not finish"
            );
            thread::sleep(Duration::from_millis(1));
        }
        controller.complete_organization(None);
    }

    #[test]
    fn execution_returns_while_copy_waits_and_guards_mutations_until_cancelled() {
        let fixture = Fixture::new();
        let mut controller = fixture.controller();
        let database = controller.model.tag_path.clone().unwrap();
        let (entered, waiting) = mpsc::channel();
        controller
            .start_organization(&Repaint::default(), move |input, cancelled| {
                organize(input, cancelled, |_, _, _, cancelled| {
                    entered.send(()).unwrap();
                    while !cancelled.load(Ordering::Acquire) {
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "injected cancellation",
                    ))
                })
            })
            .unwrap();
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(controller.organization_running());
        assert!(!controller.model.show_organize_plan);
        assert!(!controller.commit_tags(TagStore::default()));
        let generation = controller.model.scan_generation;
        controller.scan_current_project(&Repaint::default());
        controller.open_project(fixture.0.join("different"), &Repaint::default());
        controller.delete_selected();
        assert_eq!(controller.model.project_root.as_ref(), Some(&fixture.0));
        assert_eq!(controller.model.scan_generation, generation);
        assert!(controller.set_copy_verification(false).is_err());
        assert!(fixture.0.join("imports/0.jpg").exists());
        controller.cancel_organization();
        finish(&mut controller);
        assert!(!controller.organization_running());
        assert!(
            controller
                .model
                .organization_report
                .as_ref()
                .unwrap()
                .contains("已取消")
        );
        assert_eq!(
            TagStore::load_project_readonly(&database)
                .unwrap()
                .display_label(Path::new("imports/0.jpg")),
            Some("label 0")
        );
        assert!(!fixture.0.join("Category/0.jpg").exists());
    }

    #[test]
    fn cancelled_completed_move_keeps_its_metadata_and_skips_the_next_file() {
        let fixture = Fixture::new();
        let controller = fixture.controller();
        let cancelled = AtomicBool::new(false);
        let mut calls = 0;
        let result = organize(
            input(&controller),
            &cancelled,
            |source, destination, options, token| {
                calls += 1;
                folder::file_ops::move_file_without_overwrite_cancellable(
                    source,
                    destination,
                    options,
                    token,
                )?;
                cancelled.store(true, Ordering::Release);
                Ok(())
            },
        );
        assert_eq!(calls, 1);
        assert!(result.report.contains("已取消：移动 1 个"));
        let tags = result.tags.unwrap();
        assert_eq!(
            tags.display_label(Path::new("Category/0.jpg")),
            Some("label 0")
        );
        assert_eq!(
            tags.display_label(Path::new("imports/1.jpg")),
            Some("label 1")
        );
        assert!(!fixture.0.join("imports/0.jpg").exists());
        assert!(fixture.0.join("imports/1.jpg").exists());
        // This test invoked the worker directly; avoid a stale fixture snapshot save.
        let mut controller = controller;
        controller.model.tags = tags;
    }

    #[test]
    fn metadata_failure_rolls_back_even_after_cancellation() {
        let fixture = Fixture::new();
        let controller = fixture.controller();
        let cancelled = AtomicBool::new(false);
        let mut calls = 0;
        let result = organize_with_io(
            input(&controller),
            &cancelled,
            |source, destination, options, token| {
                calls += 1;
                assert!(
                    !token.load(Ordering::Acquire),
                    "rollback inherited the cancellation token"
                );
                folder::file_ops::move_file_without_overwrite_cancellable(
                    source,
                    destination,
                    options,
                    token,
                )?;
                cancelled.store(true, Ordering::Release);
                Ok(())
            },
            |_, _| Err("injected metadata failure".into()),
        );
        assert_eq!(calls, 2);
        assert!(result.report.contains("文件已回滚"));
        assert!(fixture.0.join("imports/0.jpg").exists());
        assert!(!fixture.0.join("Category/0.jpg").exists());
        assert_eq!(
            result
                .tags
                .unwrap()
                .display_label(Path::new("imports/0.jpg")),
            Some("label 0")
        );
    }

    #[test]
    fn destination_drift_returns_a_new_review_without_moving_files() {
        let fixture = Fixture::new();
        let controller = fixture.controller();
        fs::create_dir_all(fixture.0.join("Category")).unwrap();
        fs::write(fixture.0.join("Category/0.jpg"), b"keep this destination").unwrap();
        let outcome = organize(input(&controller), &AtomicBool::new(false), |_, _, _, _| {
            panic!("a changed plan must not execute")
        });
        assert!(outcome.changed_plan.is_some());
        assert!(outcome.report.contains("再次检查"));
        assert!(fixture.0.join("imports/0.jpg").exists());
        assert_eq!(
            fs::read(fixture.0.join("Category/0.jpg")).unwrap(),
            b"keep this destination"
        );
    }

    #[cfg(unix)]
    #[test]
    fn changed_parent_symlink_cannot_create_directories_outside_the_project() {
        let fixture = Fixture::new();
        let outside = Fixture::new();
        let mut controller = fixture.controller();
        let mut rule = empty_rule(TagTree::Category, None);
        rule.name = "Redirect".into();
        let parent = controller.model.tags.upsert(rule).unwrap();
        let mut rule = empty_rule(TagTree::Category, Some(parent));
        rule.name = "Nested".into();
        let category = controller.model.tags.upsert(rule).unwrap();
        controller
            .model
            .tags
            .apply(Path::new("imports/1.jpg"), parent)
            .unwrap();
        controller
            .model
            .tags
            .apply(Path::new("imports/1.jpg"), category)
            .unwrap();
        controller
            .model
            .tags
            .save_project_refresh(controller.model.tag_path.as_ref().unwrap())
            .unwrap();
        let redirect = fixture.0.join("Redirect");
        fs::create_dir(&redirect).unwrap();
        controller.prepare_organization();
        assert!(
            controller
                .model
                .organize_plan
                .iter()
                .all(|item| item.state.is_ok())
        );
        assert_eq!(
            controller.model.organize_plan[1].destination,
            redirect.join("Nested/1.jpg")
        );

        let mut calls = 0;
        let outcome = organize(
            input(&controller),
            &AtomicBool::new(false),
            |source, destination, options, cancelled| {
                calls += 1;
                folder::file_ops::move_file_without_overwrite_cancellable(
                    source,
                    destination,
                    options,
                    cancelled,
                )?;
                // The worker has already validated the whole plan. Simulate
                // an external change before it starts the second operation.
                fs::remove_dir(&redirect)?;
                std::os::unix::fs::symlink(&outside.0, &redirect)
            },
        );
        assert_eq!(calls, 1);
        assert!(outcome.report.contains("移动 1 个，失败 1 个"));
        assert!(outcome.report.contains("目标目录指向项目目录外"));
        assert!(!outside.0.join("Nested").exists());
        assert_eq!(
            fs::read(fixture.0.join("imports/1.jpg")).unwrap(),
            b"source 1"
        );
        let tags = outcome.tags.unwrap();
        assert_eq!(
            tags.display_label(Path::new("imports/1.jpg")),
            Some("label 1")
        );
        assert_eq!(
            tags.display_label(Path::new("Category/0.jpg")),
            Some("label 0")
        );
        // The direct worker invocation bypassed the controller completion path.
        controller.model.tags = tags;
    }

    #[test]
    fn changed_plan_preserves_acknowledged_thumbnail_demand() {
        let fixture = Fixture::new();
        let mut controller = fixture.controller();
        let path = controller.model.items[0].absolute_path.clone();
        let generation = controller.model.scan_generation;
        assert!(controller.request_thumbnail(
            path.clone(),
            folder::MediaType::Image,
            &Repaint::default()
        ));
        fs::create_dir_all(fixture.0.join("Category")).unwrap();
        fs::write(fixture.0.join("Category/0.jpg"), b"new destination").unwrap();
        controller
            .execute_organization(&Repaint::default())
            .unwrap();
        assert!(controller.pending_thumbnails.contains(&path));
        finish(&mut controller);
        assert!(controller.model.show_organize_plan);
        assert!(controller.pending_thumbnails.contains(&path));
        assert_eq!(controller.model.scan_generation, generation);
    }

    #[test]
    fn shutdown_waits_for_commit_and_never_saves_the_stale_tag_snapshot() {
        let fixture = Fixture::new();
        let mut controller = fixture.controller();
        let database = controller.model.tag_path.clone().unwrap();
        let (moved, entered) = mpsc::channel();
        controller
            .start_organization(&Repaint::default(), move |input, cancelled| {
                organize(input, cancelled, |source, destination, options, token| {
                    folder::file_ops::move_file_without_overwrite_cancellable(
                        source,
                        destination,
                        options,
                        token,
                    )?;
                    moved.send(()).unwrap();
                    while !cancelled.load(Ordering::Acquire) {
                        thread::sleep(Duration::from_millis(1));
                    }
                    Ok(())
                })
            })
            .unwrap();
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        drop(controller);
        let tags = TagStore::load_project_readonly(&database).unwrap();
        assert_eq!(
            tags.display_label(Path::new("Category/0.jpg")),
            Some("label 0")
        );
        assert!(tags.display_label(Path::new("imports/0.jpg")).is_none());
        assert_eq!(
            tags.display_label(Path::new("imports/1.jpg")),
            Some("label 1")
        );
    }

    #[test]
    fn stale_project_completion_does_not_replace_current_tags() {
        let fixture = Fixture::new();
        let mut controller = fixture.controller();
        let (release, waiting) = mpsc::channel();
        controller
            .start_organization(&Repaint::default(), move |input, cancelled| {
                waiting.recv().unwrap();
                organize(
                    input,
                    cancelled,
                    folder::file_ops::move_file_without_overwrite_cancellable,
                )
            })
            .unwrap();
        controller.model.project_root = Some(fixture.0.join("replacement"));
        controller.model.tag_path = None;
        controller.model.tags = TagStore::default();
        release.send(()).unwrap();
        finish(&mut controller);
        assert!(controller.model.tags.display_labels.is_empty());
        assert!(controller.model.organization_report.is_none());
    }
}
