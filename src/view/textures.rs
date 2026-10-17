//! Transfer decoded CPU images to view-owned GPU textures.
use super::*;

impl FolderApp {
    pub(crate) fn sync_textures(&mut self, context: &egui::Context) {
        fn sync(
            context: &egui::Context,
            name: &str,
            image: &mut Option<crate::services::media::DecodedImage>,
            texture: &mut Option<egui::TextureHandle>,
        ) {
            if let Some(image) = image {
                if !image.rgba.is_empty() {
                    let pixels = egui::ColorImage::from_rgba_unmultiplied(image.size, &image.rgba);
                    if let Some(texture) = texture {
                        texture.set(pixels, egui::TextureOptions::LINEAR);
                    } else {
                        *texture =
                            Some(context.load_texture(name, pixels, egui::TextureOptions::LINEAR));
                    }
                    image.rgba.clear();
                    image.rgba.shrink_to_fit();
                }
            } else {
                *texture = None;
            }
        }
        sync(
            context,
            "selected-preview",
            &mut self.controller.model.preview_image,
            &mut self.view.preview_texture,
        );
        sync(
            context,
            "proxy-playback",
            &mut self.controller.model.playback_image,
            &mut self.view.playback_texture,
        );
        self.view
            .thumbnails
            .retain(|path, _| self.controller.model.thumbnails.contains_key(path));
        for (path, image) in &mut self.controller.model.thumbnails {
            if !image.rgba.is_empty() {
                let pixels = egui::ColorImage::from_rgba_unmultiplied(image.size, &image.rgba);
                self.view.thumbnails.insert(
                    path.clone(),
                    context.load_texture(
                        format!("thumbnail:{}", path.display()),
                        pixels,
                        egui::TextureOptions::LINEAR,
                    ),
                );
                image.rgba.clear();
                image.rgba.shrink_to_fit();
            }
        }
    }
}
