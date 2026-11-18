//! Still-image and video-thumbnail decoding, independent of the GUI.

use super::playback::{CachedDecoder, PlaybackControl, finish_process, seek_frame};
use folder::preferences::AccelerationMode;
use folder::proxy::{PROXY_FPS, ProxyCache, ProxySize};
use folder::video_decode::{THUMBNAIL_SIZE, ThumbnailError};
use std::sync::atomic::{AtomicBool, Ordering};

/// Unmultiplied RGBA pixels. The view owns conversion into GUI images/textures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DecodedImage {
    pub(crate) size: [usize; 2],
    pub(crate) rgba: Vec<u8>,
}

#[cfg(all(test, feature = "native-gui"))]
pub(crate) fn load_thumbnail(
    path: &std::path::Path,
    media_type: folder::MediaType,
    decode: AccelerationMode,
) -> Result<DecodedImage, String> {
    load_thumbnail_with_cancel(path, media_type, decode, &AtomicBool::new(false))
        .map_err(|error| error.to_string())
}

pub(crate) fn load_thumbnail_with_cancel(
    path: &std::path::Path,
    media_type: folder::MediaType,
    decode: AccelerationMode,
    cancelled: &AtomicBool,
) -> Result<DecodedImage, ThumbnailError> {
    if cancelled.load(Ordering::Acquire) {
        return Err(ThumbnailError::Cancelled);
    }
    let [width, height] = THUMBNAIL_SIZE;
    let result = (|| match media_type {
        folder::MediaType::Image => {
            let image = image::open(path)
                .map_err(|error| ThumbnailError::Failed(format!("图片无法读取：{error}")))?
                .thumbnail(width as u32, height as u32)
                .to_rgba8();
            Ok(DecodedImage {
                size: [image.width() as usize, image.height() as usize],
                rgba: image.into_raw(),
            })
        }
        folder::MediaType::Video => {
            let rgb = folder::video_decode::thumbnail_with_cancel(path, decode, cancelled)?;
            Ok(DecodedImage {
                size: THUMBNAIL_SIZE,
                rgba: rgb
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], u8::MAX])
                    .collect(),
            })
        }

        folder::MediaType::Unknown => Err(ThumbnailError::Failed("不支持预览此文件".to_string())),
    })();
    if cancelled.load(Ordering::Acquire) {
        Err(ThumbnailError::Cancelled)
    } else {
        result
    }
}

pub(crate) fn load_preview_image(
    path: &std::path::Path,
    media_type: folder::MediaType,
    seconds: f64,
    control: &PlaybackControl,
    cache: Option<&ProxyCache>,
    size: ProxySize,
) -> Result<(DecodedImage, Option<f64>), String> {
    let image = match media_type {
        folder::MediaType::Image => {
            image::open(path).map_err(|error| format!("图片无法读取：{error}"))?
        }
        folder::MediaType::Video => {
            return extract_video_frame(
                path,
                seconds,
                control,
                cache.ok_or("请先选择代理缓存位置")?,
                size,
            );
        }
        folder::MediaType::Unknown => return Err("不支持预览此文件".to_string()),
    };
    let image = image.thumbnail(960, 540).to_rgba8();
    Ok((
        DecodedImage {
            size: [image.width() as usize, image.height() as usize],
            rgba: image.into_raw(),
        },
        None,
    ))
}

pub(crate) fn extract_video_frame(
    path: &std::path::Path,
    seconds: f64,
    control: &PlaybackControl,
    cache: &ProxyCache,
    size: ProxySize,
) -> Result<(DecodedImage, Option<f64>), String> {
    let (mut index, mut frame) = seek_frame(seconds)?;
    let mut chunk = cache.ensure_chunk(path, index, size, &control.stop, &control.encoder)?;
    // The slider includes the duration endpoint. Show the last frame there.
    if chunk.is_none() && index > 0 {
        index -= 1;
        chunk = cache.ensure_chunk(path, index, size, &control.stop, &control.encoder)?;
        frame = u64::MAX;
    }
    let chunk = chunk.ok_or("此位置没有可预览的视频帧")?;
    let target = frame.min(chunk.frame_count.saturating_sub(1));
    let mut decoder = CachedDecoder::new(&chunk, control, cache.video_preferences().decode, size)?;
    let result = (|| {
        let mut rgba = vec![0; size.width * size.height * 4];
        for _ in 0..=target {
            if control.stop.load(Ordering::Relaxed) {
                return Err("预览已取消".into());
            }
            decoder.read_frame(&mut rgba)?;
        }
        Ok((
            DecodedImage {
                size: [size.width, size.height],
                rgba,
            },
            Some(chunk.start_seconds + target as f64 / PROXY_FPS),
        ))
    })();
    drop(decoder);
    let _ = finish_process(&control.process, true);
    result
}
