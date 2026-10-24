//! Still-image and video-thumbnail decoding, independent of the GUI.

use super::playback::{
    PlaybackControl, finish_process, read_cached_frame, seek_frame, spawn_cached_decoder,
};
use folder::proxy::{PROXY_FPS, ProxyCache, ProxySize};
use std::sync::atomic::Ordering;

/// Unmultiplied RGBA pixels. The view owns conversion into GUI images/textures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DecodedImage {
    pub(crate) size: [usize; 2],
    pub(crate) rgba: Vec<u8>,
}

pub(crate) fn load_thumbnail(
    path: &std::path::Path,
    media_type: folder::MediaType,
    hardware_decode: bool,
) -> Result<DecodedImage, String> {
    const WIDTH: usize = 112;
    const HEIGHT: usize = 63;
    match media_type {
        folder::MediaType::Image => {
            let image = image::open(path)
                .map_err(|error| format!("图片无法读取：{error}"))?
                .thumbnail(WIDTH as u32, HEIGHT as u32)
                .to_rgba8();
            Ok(DecodedImage {
                size: [image.width() as usize, image.height() as usize],
                rgba: image.into_raw(),
            })
        }
        folder::MediaType::Video => {
            let executable = std::env::var_os("FOLDER_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
            for use_hardware in [true, false]
                .into_iter()
                .filter(|enabled| !enabled || cfg!(target_os = "macos") && hardware_decode)
            {
                let mut command = std::process::Command::new(&executable);
                if use_hardware {
                    command.args(["-hwaccel", "videotoolbox"]);
                }
                let output = command
                    .args(["-hide_banner", "-loglevel", "error", "-i"])
                    .arg(path)
                    .args([
                        "-map",
                        "0:v:0",
                        "-an",
                        "-sn",
                        "-dn",
                        "-frames:v",
                        "1",
                        "-vf",
                        "scale=112:63:force_original_aspect_ratio=decrease,pad=112:63:(ow-iw)/2:(oh-ih)/2",
                        "-f",
                        "rawvideo",
                        "-pix_fmt",
                        "rgb24",
                        "-",
                    ])
                    .output()
                    .map_err(|error| format!("无法启动 FFmpeg：{error}"))?;
                if output.status.success() && output.stdout.len() == WIDTH * HEIGHT * 3 {
                    return Ok(DecodedImage {
                        size: [WIDTH, HEIGHT],
                        rgba: output
                            .stdout
                            .chunks_exact(3)
                            .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], u8::MAX])
                            .collect(),
                    });
                }
                if !use_hardware {
                    let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
                    return Err(if !output.status.success() && !error.is_empty() {
                        error
                    } else {
                        format!("FFmpeg 缩略帧大小不正确：{} 字节", output.stdout.len())
                    });
                }
            }
            unreachable!("软件解码始终会尝试")
        }
        folder::MediaType::Unknown => Err("不支持预览此文件".to_string()),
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
    let mut hardware_decode = cache.hardware_decode();
    let mut stdout = spawn_cached_decoder(&chunk, control, hardware_decode)?;
    let result = (|| {
        let mut rgba = vec![0; size.width * size.height * 4];
        for frame_index in 0..=target {
            if control.stop.load(Ordering::Relaxed) {
                return Err("预览已取消".into());
            }
            read_cached_frame(
                &chunk,
                control,
                &mut stdout,
                &mut hardware_decode,
                frame_index,
                &mut rgba,
            )?;
        }
        Ok((
            DecodedImage {
                size: [size.width, size.height],
                rgba,
            },
            Some(chunk.start_seconds + target as f64 / PROXY_FPS),
        ))
    })();
    drop(stdout);
    let _ = finish_process(&control.process, true);
    result
}
