//! Application data, independent of egui, native dialogs, and worker lifetimes.
mod filter_expression;
mod filters;
mod source_tape;
use crate::services::media::DecodedImage;
pub(crate) use filter_expression::FilterExpression;
pub(crate) use filters::{AdvancedFilters, FilterCriteria, STALE_MAP_SEARCH};
use folder::appearance::{AppearanceMode, Language, PreviewAudio};
use folder::preferences::ProjectConfig;
use folder::proxy::ProxySize;
use folder::tagging::{TagRule, TagStore, TagTree};
use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum InstallStatus {
    #[default]
    Idle,
    Installing,
    Retrying,
    Failed,
    Support,
    Configuration,
}

pub(crate) struct AppModel {
    source_tape_cache: std::cell::RefCell<Option<source_tape::CachedTape>>,
    pub(crate) media_tools_checking: bool,
    pub(crate) media_tools_error: Option<String>,
    pub(crate) media_package_manager: Option<&'static str>,
    pub(crate) windows_build: Option<u32>,
    pub(crate) install_status: InstallStatus,
    pub(crate) install_log: Option<String>,
    pub(crate) onboarding_complete: bool,
    pub(crate) appearance_mode: AppearanceMode,
    pub(crate) language: Language,
    pub(crate) fullscreen: bool,
    pub(crate) preview_audio: PreviewAudio,
    pub(crate) appearance_path: Option<PathBuf>,
    pub(crate) appearance_error: Option<String>,
    pub(crate) project_input: String,
    pub(crate) project_root: Option<PathBuf>,
    pub(crate) items: Vec<folder::MediaItem>,
    /// Changes only with the map's media/metadata inputs, never playback ticks.
    pub(crate) map_revision: u64,
    pub(crate) selected: Option<usize>,
    pub(crate) message: String,
    pub(crate) query: String,
    pub(crate) tag_query: String,
    pub(crate) filter_expression: Option<FilterExpression>,
    pub(crate) date_from_query: String,
    pub(crate) date_to_query: String,
    pub(crate) advanced_filters: AdvancedFilters,
    pub(crate) preview_path: Option<PathBuf>,
    pub(crate) preview_image: Option<DecodedImage>,
    pub(crate) preview_error: Option<String>,
    pub(crate) preview_seconds: f64,
    pub(crate) split_in: Option<f64>,
    pub(crate) split_out: Option<f64>,
    pub(crate) split_source: Option<PathBuf>,
    pub(crate) loaded_preview_seconds: Option<f64>,
    pub(crate) preview_proxy_size: Option<ProxySize>,
    pub(crate) preferences: ProjectConfig,
    pub(crate) autoplay_pending: bool,
    pub(crate) buffered_ranges: Vec<(f64, f64)>,
    pub(crate) buffered_source: Option<BufferedProxySource>,
    pub(crate) buffered_error: Option<String>,
    pub(crate) show_proxy_location: bool,
    pub(crate) config_error: Option<String>,
    pub(crate) playback_image: Option<DecodedImage>,
    pub(crate) is_playing: bool,
    pub(crate) thumbnails: std::collections::HashMap<PathBuf, DecodedImage>,
    pub(crate) preview_available_width: f32,
    pub(crate) scroll_to_selected: bool,
    pub(crate) scanning: bool,
    pub(crate) scan_generation: u64,
    pub(crate) tags: TagStore,
    pub(crate) tag_path: Option<PathBuf>,
    pub(crate) tag_load_error: Option<String>,
    pub(crate) show_rules: bool,
    pub(crate) show_organize_plan: bool,
    pub(crate) organize_plan: Vec<OrganizeMove>,
    pub(crate) organization_report: Option<String>,
    pub(crate) draft_rule: TagRule,
    pub(crate) manual_date_input: String,
}

impl Default for AppModel {
    fn default() -> Self {
        Self {
            source_tape_cache: std::cell::RefCell::new(None),
            media_tools_checking: false,
            media_tools_error: None,
            media_package_manager: None,
            windows_build: None,
            install_status: InstallStatus::Idle,
            install_log: None,
            onboarding_complete: false,
            appearance_mode: AppearanceMode::default(),
            language: Language::default(),
            fullscreen: false,
            preview_audio: PreviewAudio::default(),
            appearance_path: None,
            appearance_error: None,
            project_input: String::new(),
            project_root: None,
            items: Vec::new(),
            map_revision: 0,
            selected: None,
            message: "请选择一个项目文件夹开始".to_string(),
            query: String::new(),
            tag_query: String::new(),
            filter_expression: None,
            date_from_query: String::new(),
            date_to_query: String::new(),
            advanced_filters: AdvancedFilters::default(),
            preview_path: None,
            preview_image: None,
            preview_error: None,
            preview_seconds: 0.0,
            split_in: None,
            split_out: None,
            split_source: None,
            loaded_preview_seconds: None,
            preview_proxy_size: None,
            preferences: ProjectConfig::default(),
            autoplay_pending: false,
            buffered_ranges: Vec::new(),
            buffered_source: None,
            buffered_error: None,
            show_proxy_location: false,
            config_error: None,
            playback_image: None,
            is_playing: false,
            thumbnails: std::collections::HashMap::new(),
            preview_available_width: 800.0,
            scroll_to_selected: false,
            scanning: false,
            scan_generation: 0,
            tags: TagStore::default(),
            tag_path: None,
            tag_load_error: None,
            show_rules: false,
            show_organize_plan: false,
            organize_plan: Vec::new(),
            organization_report: None,
            draft_rule: empty_rule(TagTree::Category, None),
            manual_date_input: String::new(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct OrganizeMove {
    pub(crate) source: PathBuf,
    pub(crate) destination: PathBuf,
    pub(crate) state: Result<(), String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProxySource {
    pub(crate) path: PathBuf,
    pub(crate) bytes: u64,
    pub(crate) modified: Option<SystemTime>,
}

impl From<&folder::MediaItem> for ProxySource {
    fn from(item: &folder::MediaItem) -> Self {
        Self {
            path: item.absolute_path.clone(),
            bytes: item.size,
            modified: item.modified,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BufferedProxySource {
    pub(crate) source: ProxySource,
    pub(crate) size: ProxySize,
}

pub(crate) fn empty_rule(tree: TagTree, parent: Option<u64>) -> TagRule {
    TagRule {
        id: 0,
        tree,
        parent,
        name: String::new(),
        shortcut: None,
        order: 0,
        ignore_short_media: None,
    }
}

impl AppModel {
    pub(crate) fn invalidate_video_map(&mut self) {
        self.map_revision = self.map_revision.wrapping_add(1);
    }

    pub(crate) fn item_matches_search(&self, item: &folder::MediaItem) -> bool {
        self.filter_expression.as_ref().map_or_else(
            || {
                if item.media_type == folder::MediaType::Unknown {
                    return false;
                }
                filters::matches_criteria(
                    item,
                    &self.tags,
                    &self.query,
                    &self.tag_query,
                    &self.date_from_query,
                    &self.date_to_query,
                    &self.advanced_filters,
                )
            },
            |expression| expression.matches(item, &self.tags),
        )
    }
    pub(crate) fn generated_display_label(
        &self,
        item: &folder::MediaItem,
        probe_pending: bool,
    ) -> Result<String, String> {
        let mark = self
            .tags
            .marks
            .get(&item.relative_path)
            .filter(|mark| !mark.category.is_empty())
            .ok_or("请先完成分类标记，再生成显示名称；镜头类别为可选项")?;
        if item.media_type == folder::MediaType::Video && item.metadata.is_none() && probe_pending {
            return Err("正在读取视频拍摄时间，请稍后再生成显示名称".into());
        }
        let date = item
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.capture_time.as_deref())
            .and_then(folder::file_ops::media_date_from_capture_time)
            .or_else(|| {
                item.modified
                    .and_then(folder::file_ops::media_date_from_modified)
            })
            .or_else(|| self.tags.manual_dates.get(&item.relative_path).cloned())
            .ok_or("素材没有可用日期，无法生成显示名称")?;
        let category = self.tags.path_names(&mark.category).join("-");
        let shot = self.tags.path_names(&mark.shot).join("-");
        if category.is_empty() {
            return Err("分类路径无效，无法生成显示名称".into());
        }
        // Keep legacy stems for files physically renamed by older releases. New labels
        // never change either the source path or that historical record.
        let original_stem = self
            .tags
            .original_names
            .get(&item.relative_path)
            .cloned()
            .or_else(|| {
                item.absolute_path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .filter(|stem| !stem.is_empty())
            .ok_or("无法读取素材原始名称")?;
        let category = safe_filename_component(&category);
        let original_stem = safe_filename_component(&original_stem);
        let base = if shot.is_empty() {
            format!("{date}_{category}_{original_stem}")
        } else {
            format!(
                "{date}_{category}_{}_{original_stem}",
                safe_filename_component(&shot)
            )
        };
        Ok(item.absolute_path.extension().map_or_else(
            || base.clone(),
            |extension| format!("{base}.{}", extension.to_string_lossy()),
        ))
    }
    #[cfg(feature = "native-gui")]
    pub(crate) fn tag_depth(&self, id: u64) -> usize {
        let mut depth = 0;
        let mut current = self
            .tags
            .rules
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.parent);
        while let Some(parent) = current {
            depth += 1;
            current = self
                .tags
                .rules
                .iter()
                .find(|r| r.id == parent)
                .and_then(|r| r.parent);
            if depth > self.tags.rules.len() {
                break;
            }
        }
        depth
    }
    pub(crate) fn selected_video_duration(&self) -> Option<f64> {
        let item = self.selected.and_then(|index| self.items.get(index))?;
        if item.media_type != folder::MediaType::Video {
            return None;
        }
        item.metadata
            .as_ref()?
            .duration_seconds
            .filter(|duration| duration.is_finite() && *duration > 0.0)
    }
    pub(crate) fn selected_video_range(&self) -> Option<(f64, f64)> {
        let duration = self.selected_video_duration()?;
        if self.split_source.as_ref() != Some(&self.items[self.selected?].absolute_path) {
            return None;
        }
        let (start, end) = (self.split_in?, self.split_out?);
        (start.is_finite() && end.is_finite() && start >= 0.0 && start < end && end <= duration)
            .then_some((start, end))
    }
}

pub(crate) fn safe_filename_component(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.');
    if cleaned.is_empty() {
        "未命名".into()
    } else {
        cleaned.to_string()
    }
}
