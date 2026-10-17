use super::Controller;
use folder::appearance::{self, AppearanceMode};
use std::path::PathBuf;

impl Controller {
    /// Only the browser IPC startup calls this with the real global path.
    /// Controller::default stays free of settings I/O for native views and tests.
    pub(crate) fn load_appearance(&mut self, path: Result<PathBuf, String>) {
        self.model.appearance_mode = AppearanceMode::Auto;
        self.model.appearance_path = None;
        let result = path.and_then(|path| {
            self.model.appearance_path = Some(path.clone());
            appearance::load(&path)
        });
        match result {
            Ok(mode) => {
                self.model.appearance_mode = mode;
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
}
