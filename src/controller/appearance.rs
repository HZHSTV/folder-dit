use super::Controller;
use folder::appearance::{self, AppearanceMode, Language};
use std::path::PathBuf;

impl Controller {
    /// Only the browser IPC startup calls this with the real global path.
    /// Controller::default stays free of settings I/O for native views and tests.
    pub(crate) fn load_appearance(&mut self, path: Result<PathBuf, String>) {
        self.model.appearance_mode = AppearanceMode::Auto;
        self.model.language = Language::default();
        self.model.fullscreen = false;
        self.model.appearance_path = None;
        let result = path.and_then(|path| {
            self.model.appearance_path = Some(path.clone());
            appearance::load_config(&path)
        });
        match result {
            Ok(config) => {
                self.model.appearance_mode = config.mode;
                self.model.language = config.language;
                self.model.fullscreen = config.fullscreen;
                self.model.appearance_error = None;
            }
            Err(error) => self.model.appearance_error = Some(error),
        }
    }

    pub(crate) fn set_appearance(&mut self, mode: AppearanceMode) -> Result<(), String> {
        let result = self
            .model
            .appearance_path
            .as_ref()
            .ok_or_else(|| {
                self.model
                    .appearance_error
                    .clone()
                    .unwrap_or_else(|| "外观配置尚未初始化".into())
            })
            .and_then(|path| appearance::save(path, mode));
        match result {
            Ok(()) => {
                self.model.appearance_mode = mode;
                self.model.appearance_error = None;
                Ok(())
            }
            Err(error) => {
                self.model.appearance_error = Some(error.clone());
                Err(error)
            }
        }
    }

    pub(crate) fn set_fullscreen(&mut self, enabled: bool) -> Result<(), String> {
        let result = self
            .model
            .appearance_path
            .as_ref()
            .ok_or_else(|| {
                self.model
                    .appearance_error
                    .clone()
                    .unwrap_or_else(|| "外观配置尚未初始化".into())
            })
            .and_then(|path| appearance::save_fullscreen(path, enabled));
        match result {
            Ok(()) => {
                self.model.fullscreen = enabled;
                self.model.appearance_error = None;
                Ok(())
            }
            Err(error) => {
                self.model.appearance_error = Some(error.clone());
                Err(error)
            }
        }
    }

    pub(crate) fn set_language(&mut self, language: Language) -> Result<(), String> {
        let result = self
            .model
            .appearance_path
            .as_ref()
            .ok_or_else(|| {
                self.model
                    .appearance_error
                    .clone()
                    .unwrap_or_else(|| "外观配置尚未初始化".into())
            })
            .and_then(|path| appearance::save_language(path, language));
        match result {
            Ok(()) => {
                self.model.language = language;
                self.model.appearance_error = None;
                Ok(())
            }
            Err(error) => {
                self.model.appearance_error = Some(error.clone());
                Err(error)
            }
        }
    }
}
