use super::Controller;
use folder::appearance::{self, AppearanceMode, Language, PreviewAudio, VolumePercent};
use std::path::PathBuf;

impl Controller {
    /// Load host preferences at startup. Controller::default stays free of settings I/O.
    pub(crate) fn load_appearance(&mut self, path: Result<PathBuf, String>) {
        self.model.appearance_mode = AppearanceMode::Auto;
        self.model.language = Language::default();
        self.model.fullscreen = false;
        self.model.onboarding_complete = false;
        self.model.preview_audio = PreviewAudio::default();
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
                self.model.onboarding_complete = config.onboarding_complete;
                self.model.preview_audio = config.preview_audio;
                self.model.appearance_error = None;
            }
            Err(error) => self.model.appearance_error = Some(error),
        }
    }

    pub(crate) fn finish_onboarding(&mut self) -> Result<(), String> {
        let result = self
            .model
            .appearance_path
            .as_deref()
            .ok_or_else(|| {
                self.model
                    .appearance_error
                    .clone()
                    .unwrap_or_else(|| "外观配置尚未初始化".into())
            })
            .and_then(appearance::finish_onboarding);
        self.model.appearance_error = result.as_ref().err().cloned();
        result?;
        self.model.onboarding_complete = true;
        Ok(())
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

    pub(crate) fn toggle_preview_mute(&mut self) -> Result<(), String> {
        self.set_preview_audio(PreviewAudio {
            muted: !self.model.preview_audio.muted,
            ..self.model.preview_audio
        })
    }

    pub(crate) fn set_preview_volume(&mut self, volume: VolumePercent) -> Result<(), String> {
        self.set_preview_audio(PreviewAudio {
            volume,
            ..self.model.preview_audio
        })
    }

    fn set_preview_audio(&mut self, audio: PreviewAudio) -> Result<(), String> {
        // Silence the current preview immediately, even if settings cannot be saved.
        self.model.preview_audio = audio;
        if let Some(playback) = &self.playback {
            playback.control.set_audio_volume(audio.effective_volume());
        }
        let result = self
            .model
            .appearance_path
            .as_deref()
            .ok_or_else(|| {
                self.model
                    .appearance_error
                    .clone()
                    .unwrap_or_else(|| "外观配置尚未初始化".into())
            })
            .and_then(|path| appearance::save_preview_audio(path, audio));
        self.model.appearance_error = result.as_ref().err().cloned();
        result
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
