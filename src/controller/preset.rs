use super::*;
use folder::preset::Preset;
use std::path::Path;

impl Controller {
    pub(crate) fn export_preset(&mut self, destination: &Path) -> Result<(), String> {
        self.organization_guard()?;
        let preset = Preset::new(&self.model.tags);
        let omitted_legacy_shortcuts = self
            .model
            .tags
            .rules
            .iter()
            .zip(&preset.rules)
            .any(|(original, exported)| original.shortcut != exported.shortcut);
        preset.write(destination)?;
        self.model.message = if omitted_legacy_shortcuts {
            "标签预设已导出；已省略保留快捷键 I / O，原项目未修改"
        } else {
            "标签预设已导出"
        }
        .into();
        Ok(())
    }

    pub(crate) fn import_preset(&mut self, source: &Path) -> Result<(), String> {
        self.organization_guard()?;
        let preset = Preset::read(source)?;
        let mut tags = self.model.tags.clone();
        tags.import_rules(&preset.rules)?;
        // commit_tags publishes the complete rule update in one transaction;
        // project/browser preferences and playback workers are not involved.
        if !self.commit_tags(tags) {
            return Err(self.model.message.clone());
        }
        self.model.draft_rule = empty_rule(TagTree::Category, None);
        self.model.message = "标签预设已导入，素材标记已保留".into();
        Ok(())
    }
}
