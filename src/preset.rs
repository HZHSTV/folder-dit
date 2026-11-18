//! Portable tag preferences only: never application preferences or media data.
use crate::tagging::{TagDimension, TagRule, TagStore};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub dimensions: Vec<TagDimension>,
    pub rules: Vec<TagRule>,
}

impl Preset {
    /// Copy portable tag preferences without changing the source project.
    /// App commands own Ctrl/Command+R/D/I/O. Keep their labels, omit those
    /// reserved bindings, and preserve plain letters in each dimension.
    pub fn new(tags: &TagStore) -> Self {
        Self {
            format: "folder-dit-tag-preset".into(),
            version: 2,
            dimensions: tags.dimensions.clone(),
            rules: tags
                .rules
                .iter()
                .cloned()
                .map(|mut rule| {
                    if rule
                        .shortcut
                        .as_deref()
                        .is_some_and(crate::tagging::is_reserved_shortcut)
                    {
                        rule.shortcut = None;
                    }
                    rule
                })
                .collect(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.format != "folder-dit-tag-preset" || !matches!(self.version, 1 | 2) {
            return Err("不支持的标签预设格式或版本".into());
        }
        let mut tags = TagStore::default();
        self.apply(&mut tags)?;
        Ok(())
    }

    pub fn apply(&self, tags: &mut TagStore) -> Result<usize, String> {
        if self.version == 1 {
            if !self.dimensions.is_empty()
                || self
                    .rules
                    .iter()
                    .any(|r| matches!(r.tree, crate::tagging::TagTree::Dimension(_)))
            {
                return Err("Version 1 presets cannot contain custom dimensions".into());
            }
            return tags.import_rules(&self.rules);
        }
        if self.dimensions.is_empty() || self.dimensions.len() > 64 {
            return Err("Invalid preset dimensions".into());
        }
        tags.import_dimensions(&self.dimensions, &self.rules)
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let file = fs::File::open(path).map_err(|error| error.to_string())?;
        if !file
            .metadata()
            .map_err(|error| error.to_string())?
            .is_file()
        {
            return Err("请选择有效的标签预设文件".into());
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("标签预设不能超过 1 MiB".into());
        }
        let preset: Self =
            serde_json::from_slice(&bytes).map_err(|error| format!("标签预设格式无效：{error}"))?;
        preset.validate()?;
        Ok(preset)
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        let mut bytes = serde_json::to_vec_pretty(self).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_BYTES {
            return Err("标签预设不能超过 1 MiB".into());
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|error| error.to_string())?;
        let temporary = path.with_file_name(format!(
            ".folder-preset-{:x}.tmp",
            u128::from_ne_bytes(random)
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        let result = (|| {
            file.write_all(&bytes)
                .and_then(|()| file.sync_all())
                .map_err(|error| error.to_string())?;
            drop(file);
            crate::file_ops::publish_file_without_overwrite(&temporary, path)
                .map_err(|error| error.to_string())
        })();
        let _ = fs::remove_file(temporary);
        result
    }
}
