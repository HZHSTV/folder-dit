//! Validated JSONL wire messages. Keep synchronized with desktop/shared/protocol.ts.
use crate::model::{AdvancedFilters, FilterExpression};
use folder::appearance::{AppearanceMode, Language, VolumePercent};
use folder::preferences::{AccelerationMode, FileView, PlaybackMode};
use folder::tagging::{TagRule, TagTree};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Request {
    pub id: u64,
    pub command: Command,
    pub expected_generation: Option<u64>,
    pub expected_selection: Option<SelectionGuard>,
}

/// A wrapper distinguishes an omitted guard from an explicitly empty selection.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SelectionGuard {
    pub index: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum Command {
    Appearance {
        mode: AppearanceMode,
    },
    Language {
        language: Language,
    },
    FullscreenDefault {
        enabled: bool,
    },
    TogglePreviewMute,
    PreviewVolume {
        volume: VolumePercent,
    },
    MergeDuplicateRules {
        expected_revision: String,
    },
    ImportPreset {
        path: String,
    },
    ExportPreset {
        path: String,
    },
    CheckMediaTools,
    InstallMediaTools {
        retry: bool,
    },
    FinishOnboarding,
    MediaToolsLocation {
        path: String,
    },
    Refresh,
    PrepareOrganization,
    ExecuteOrganization,
    CancelOrganization,
    CloseOrganization,
    CopyVerification {
        enabled: bool,
    },
    PausePreview,
    Select {
        index: usize,
        #[serde(default)]
        preview_paused: bool,
    },
    Navigate {
        forward: bool,
    },
    SearchVideoMap {
        project_generation: u64,
        map_revision: String,
        criteria: crate::model::FilterCriteria,
        #[serde(default)]
        expression: Option<Box<FilterExpression>>,
    },
    Filters {
        query: String,
        tag_query: String,
        #[serde(default)]
        expression: Option<Box<FilterExpression>>,
        date_from: String,
        date_to: String,
        #[serde(default)]
        advanced: AdvancedFilters,
        expected_revision: String,
    },
    Autoplay {
        enabled: bool,
    },
    PlaybackSpeed {
        speed: f64,
    },
    PlaybackMode {
        mode: PlaybackMode,
    },
    SourceTapeSeek {
        seconds: f64,
        revision: String,
    },
    FileView {
        value: FileView,
    },
    IdleRender {
        enabled: bool,
    },
    IdleDelay {
        seconds: u64,
    },
    HardwareDecode {
        enabled: bool,
    },
    VideoAcceleration {
        decode: AccelerationMode,
        encode: AccelerationMode,
    },
    PreviewWidth {
        width: f32,
    },
    TogglePlayback,
    Seek {
        seconds: f64,
    },
    Step {
        forward: bool,
    },
    Mark {
        mark_in: bool,
    },
    ClearMark {
        mark_in: bool,
    },
    ClearRange,
    CancelExport,
    GenerateLabel,
    GenerateAllLabels,
    ClearLabel,
    Trash,
    ApplyTag {
        id: u64,
        #[serde(default)]
        toggle: bool,
    },
    ApplyTags {
        ids: Vec<u64>,
        #[serde(default)]
        toggle: bool,
    },
    ClearTag {
        tree: WireTree,
    },
    MapReclassify {
        index: usize,
        media_id: Option<i64>,
        project_generation: u64,
        expected_revision: String,
        assignments: Vec<(TagTree, Option<u64>)>,
    },
    ManualDate {
        value: String,
    },
    SaveDimension {
        id: Option<WireTree>,
        name: String,
        order: u32,
        expected_revision: String,
    },
    SaveRule {
        rule: WireRule,
        expected_revision: String,
    },
    DeleteRule {
        id: u64,
        expected_revision: String,
    },
    Shortcut {
        key: String,
        tree: Option<WireTree>,
    },
    Thumbnails {
        indices: Vec<usize>,
    },
    Dialog {
        open: bool,
    },
    CloseProxyDialog,
    OpenProject {
        path: String,
    },
    ProxyLocation {
        path: String,
    },
    OpenProxyDialog,
    ImportDatabase {
        path: String,
    },
    ExportDatabase {
        path: String,
    },
    ExportRange {
        path: String,
    },
    Snapshot,
    Shutdown,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(transparent)]
pub(super) struct WireTree(pub TagTree);
impl From<WireTree> for TagTree {
    fn from(value: WireTree) -> Self {
        value.0
    }
}
impl From<TagTree> for WireTree {
    fn from(value: TagTree) -> Self {
        Self(value)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WireRule {
    pub id: u64,
    pub tree: WireTree,
    pub parent: Option<u64>,
    pub name: String,
    pub shortcut: Option<String>,
    pub order: u32,
    pub ignore_short_media: Option<bool>,
}
impl From<&TagRule> for WireRule {
    fn from(rule: &TagRule) -> Self {
        Self {
            id: rule.id,
            tree: rule.tree.into(),
            parent: rule.parent,
            name: rule.name.clone(),
            shortcut: rule.shortcut.clone(),
            order: rule.order,
            ignore_short_media: rule.ignore_short_media,
        }
    }
}
impl From<WireRule> for TagRule {
    fn from(rule: WireRule) -> Self {
        Self {
            id: rule.id,
            tree: rule.tree.into(),
            parent: rule.parent,
            name: rule.name,
            shortcut: rule.shortcut,
            order: rule.order,
            ignore_short_media: rule.ignore_short_media,
        }
    }
}

pub(super) const MAX_SAFE_ID: u64 = 9_007_199_254_740_991;
pub(super) fn parse_request(line: &[u8]) -> Result<Request, (u64, String)> {
    let value: serde_json::Value =
        serde_json::from_slice(line).map_err(|error| (0, format!("Invalid JSON: {error}")))?;
    let id = value
        .get("id")
        .and_then(serde_json::Value::as_u64)
        .filter(|id| *id > 0 && *id <= MAX_SAFE_ID)
        .ok_or((0, "Invalid request id".into()))?;
    let request =
        serde_json::from_value(value).map_err(|error| (id, format!("Invalid command: {error}")))?;
    Ok(request)
}
