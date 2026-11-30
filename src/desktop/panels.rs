use super::*;
use std::rc::Rc;

const DIRECTORY_ROW_HEIGHT: f32 = 28.;
const MEDIA_ROW_HEIGHT: f32 = 58.;
const TREE_INDENT: f32 = 10.;

#[derive(Default)]
pub(super) struct PreviewWidth {
    measured: Option<(u32, std::time::Instant)>,
    sent: Option<u32>,
}

impl PreviewWidth {
    fn observe(&mut self, width: f32, now: std::time::Instant) {
        if !width.is_finite() || width <= 0. {
            return;
        }
        let width = width.round().clamp(160., 8192.) as u32;
        if self.measured.is_none_or(|(previous, _)| {
            previous.abs_diff(width) >= 8
                || folder::proxy::ProxySize::for_preview_width(previous as f32)
                    != folder::proxy::ProxySize::for_preview_width(width as f32)
        }) {
            self.measured = Some((width, now));
        }
    }

    pub(super) fn pending(&self, now: std::time::Instant) -> Option<u32> {
        let (width, changed) = self.measured?;
        (self.sent != Some(width)
            && now.saturating_duration_since(changed) >= Duration::from_millis(180))
        .then_some(width)
    }

    pub(super) fn sent(&mut self, width: u32) {
        self.sent = Some(width);
    }
}

pub(super) struct ScrubGesture {
    id: u64,
    snapshot: Value,
    duration: f64,
    tape: bool,
    last_preview: Option<(std::time::Instant, f64)>,
}

fn adjacent_tape_seek(state: &Value, forward: bool) -> Option<Value> {
    if state["preferences"]["playbackMode"] != "source_tape" {
        return None;
    }
    let tape = &state["sourceTape"];
    let segments = tape["segments"].as_array()?;
    let current = segments
        .iter()
        .position(|segment| segment["index"] == state["selected"]);
    let target = if forward {
        current.map_or(Some(0), |index| index.checked_add(1))?
    } else {
        current?.checked_sub(1)?
    };
    let seconds = segments.get(target)?["start"].as_f64()?;
    Some(
        json!({"type":"source_tape_seek", "seconds":seconds, "revision":tape["revision"].as_str()?}),
    )
}

fn range_markers(preview: &Value, duration: f64, offset: Option<f64>) -> [Option<f32>; 2] {
    ["splitIn", "splitOut"].map(|key| {
        let offset = offset.filter(|value| value.is_finite())?;
        let seconds = preview[key].as_f64().filter(|value| value.is_finite())?;
        (duration.is_finite() && duration > 0.)
            .then(|| ((seconds + offset) / duration).clamp(0., 1.) as f32)
    })
}

pub(super) fn playback_available(state: &Value) -> bool {
    if state["preferences"]["playbackMode"] == "source_tape" {
        state["sourceTape"]["segments"]
            .as_array()
            .is_some_and(|segments| !segments.is_empty())
    } else {
        state["selected"].as_u64().is_some_and(|selected| {
            state["items"].as_array().is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["index"] == selected && item["mediaType"] == "video")
            })
        })
    }
}

impl Desktop {
    pub(super) fn strip_item_stride(&self) -> f32 {
        140. * self.ui_scale
    }

    fn preview_audio_controls(&self, cx: &Context<Self>) -> impl IntoElement {
        let audio = &self.state()["previewAudio"];
        let muted = audio["muted"] == true;
        let volume = self.volume_slider.read(cx).value().end() as u8;
        let mute = self.t("Mute preview audio", "预览静音");
        let gain = self.t("Preview volume", "预览音量");
        div()
            .h_flex()
            .gap_1()
            .child(
                Button::new("preview-mute")
                    .ghost()
                    .small()
                    .toggled(muted)
                    .icon(Icon::default().path(if muted {
                        "icons/volume-x.svg"
                    } else {
                        "icons/volume-2.svg"
                    }))
                    .accessibility_label(mute)
                    .tooltip(if muted {
                        self.t("Unmute preview audio", "取消预览静音")
                    } else {
                        mute
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send(json!({"type":"toggle_preview_mute"}));
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("preview-volume")
                    .w(rems(74. / 16.))
                    .mx_1()
                    .track_focus(&self.volume_focus)
                    .focus_visible(|style| style.border_1().border_color(cx.theme().ring))
                    .capture_any_mouse_down(cx.listener(
                        |this, event: &MouseDownEvent, window, cx| {
                            if event.button == MouseButton::Left {
                                this.volume_focus.focus(window, cx);
                            }
                        },
                    ))
                    .child(Slider::new(&self.volume_slider).accessibility_label(gain)),
            )
            .child(
                div()
                    .flex_none()
                    .w(rems(2.5))
                    .whitespace_nowrap()
                    .text_right()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{volume}%")),
            )
    }

    pub(super) fn commit_preview_volume(&mut self, cx: &Context<Self>) {
        if self.volume_save_due.take().is_none() {
            return;
        }
        let volume = self.volume_slider.read(cx).value().end() as u8;
        let last = self.pending_volume.or_else(|| {
            self.state()["previewAudio"]["volume"]
                .as_u64()
                .map(|v| v as u8)
        });
        if last != Some(volume) && self.send(json!({"type":"preview_volume","volume":volume})) {
            self.pending_volume = Some(volume);
        }
    }

    pub(super) fn preview_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        let playing = self.state()["preview"]["playing"] == true;
        let video = self
            .selected()
            .is_some_and(|item| item["mediaType"] == "video");
        let playable = playback_available(self.state());
        let seconds = self
            .scrub_seconds
            .or_else(|| {
                if self.tape() {
                    self.state()["sourceTape"]["seconds"].as_f64()
                } else {
                    self.state()["preview"]["seconds"].as_f64()
                }
            })
            .unwrap_or(0.);
        let mut image = div()
            .id("preview-stage")
            .relative()
            .flex_1()
            .min_h_0()
            .mx_3()
            .mt_2()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x090b10))
            .border_1()
            .border_color(rgb(0x303b4d))
            .rounded_md()
            .overflow_hidden()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                if playable {
                    this.send(json!({"type":"toggle_playback"}));
                }
                cx.notify();
            }));
        if let Some(preview) = &self.preview {
            image = image.child(
                img(Arc::clone(preview))
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        } else {
            image = image.child(
                div()
                    .text_color(rgb(0x8b95a8))
                    .child(self.t("Select media to preview", "选择素材以预览")),
            );
        }
        let entity = cx.entity();
        image = image.child(
            canvas(
                move |bounds, _, cx| {
                    entity.update(cx, |this, _| {
                        this.preview_width
                            .observe(bounds.size.width.as_f32(), std::time::Instant::now());
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );
        let speed = self.state()["preferences"]["playbackSpeed"]
            .as_f64()
            .unwrap_or(1.);
        let speeds = [0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 4.];
        let speed_index = speeds.iter().position(|value| *value == speed).unwrap_or(3);
        let transport =
            |id: &'static str, icon: icons::TransportIcon, tip: &'static str, command: Value| {
                Button::new(id)
                    .ghost()
                    .small()
                    .w(rems(28. / 16.))
                    .min_h(rems(28. / 16.))
                    .p_0()
                    .icon(Icon::new(icon).size(px(17. * self.ui_scale)))
                    .tooltip(tip)
                    .accessibility_label(tip)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send(command.clone());
                        cx.notify();
                    }))
            };
        let controls = div().h_flex().flex_none().justify_center().items_center()
            .px_3().pb_1().gap_2().flex_wrap()
            .child(div().h_flex().items_center().gap(rems(6. / 16.))
                .child(transport("back-frame", icons::TransportIcon::PreviousFrame,
                    self.t("Previous preview frame (←)", "上一预览帧（←）"), json!({"type":"step","forward":false})).disabled(playing || !video))
                .child(transport("slower", icons::TransportIcon::Slower,
                    self.t("Slower playback", "减慢播放速度"), json!({"type":"playback_speed","speed":speeds[speed_index.saturating_sub(1)]})).disabled(speed_index == 0 || self.state()["exporting"] == true))
                .child(transport("play", if playing { icons::TransportIcon::Pause } else { icons::TransportIcon::Play },
                    if playing { self.t("Pause (Space)", "暂停（空格）") } else { self.t("Play (Space)", "播放（空格）") },
                    json!({"type":"toggle_playback"})).icon(Icon::new(if playing { icons::TransportIcon::Pause } else { icons::TransportIcon::Play }).size(px(23. * self.ui_scale))).disabled(!playable))
                .child(transport("faster", icons::TransportIcon::Faster,
                    self.t("Faster playback", "加快播放速度"), json!({"type":"playback_speed","speed":speeds[(speed_index+1).min(7)]})).disabled(speed_index == 7 || self.state()["exporting"] == true))
                .child(transport("next-frame", icons::TransportIcon::NextFrame,
                    self.t("Next preview frame (→)", "下一预览帧（→）"), json!({"type":"step","forward":true})).disabled(playing || !video))
                .when(self.state()["previewAudio"].is_object(), |row| row.child(self.preview_audio_controls(cx))))
            .child(self.command_button("speed", format!("{speed}×"), json!({"type":"playback_speed","speed":1.}), cx)
                .ghost().tooltip(self.t("Reset speed to 1×", "恢复正常速度（1×）")));
        let heading = self
            .heading(self.t("Preview", "预览区"), cx)
            .child(
                self.command_button(
                    "clip-mode",
                    "▣",
                    json!({"type":"playback_mode","mode":"clip"}),
                    cx,
                )
                .accessibility_label(self.t("Clip playback", "片段播放"))
                .choice(!self.tape()),
            )
            .child(
                self.command_button(
                    "tape-mode",
                    "▥",
                    json!({"type":"playback_mode","mode":"source_tape"}),
                    cx,
                )
                .accessibility_label(self.t("Source Tape playback", "源磁带播放"))
                .choice(self.tape()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(10. / 16.))
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        self.selected()
                            .and_then(|item| {
                                item["displayLabel"].as_str().or(item["name"].as_str())
                            })
                            .unwrap_or("")
                            .to_owned(),
                    ),
            )
            .child(
                div()
                    .text_size(rems(9. / 16.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(cx.theme().muted_foreground)
                    .child(self.t("Local processing", "本地处理")),
            );
        let mut panel = div()
            .v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(heading)
            .child(image)
            .child(div().flex_none().px_3().child(self.timeline(cx)))
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .px_3()
                    .pb_1()
                    .gap_2()
                    .items_center()
                    .text_size(rems(10. / 16.))
                    .child(
                        Button::new("precise-time")
                            .ghost()
                            .small()
                            .text_size(rems(10. / 16.))
                            .label(precise_time(seconds))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.precise_open = !this.precise_open;
                                if this.precise_open {
                                    let seconds = if this.tape() {
                                        this.state()["sourceTape"]["seconds"].as_f64()
                                    } else {
                                        this.state()["preview"]["seconds"].as_f64()
                                    }
                                    .unwrap_or(0.);
                                    this.set_value("time", format!("{seconds:.3}"), window, cx);
                                }
                                cx.notify();
                            })),
                    )
                    .when(self.tape(), |row| {
                        row.children(
                            [
                                (
                                    false,
                                    "tape-previous",
                                    IconName::ChevronLeft,
                                    self.t("Previous clip", "上一片段"),
                                ),
                                (
                                    true,
                                    "tape-next",
                                    IconName::ChevronRight,
                                    self.t("Next clip", "下一片段"),
                                ),
                            ]
                            .into_iter()
                            .map(|(forward, id, icon, tip)| {
                                Button::new(id)
                                    .ghost()
                                    .small()
                                    .w(rems(24. / 16.))
                                    .min_h(rems(24. / 16.))
                                    .p_0()
                                    .icon(icon)
                                    .tooltip(tip)
                                    .disabled(adjacent_tape_seek(self.state(), forward).is_none())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(command) =
                                            adjacent_tape_seek(this.state(), forward)
                                        {
                                            this.send(command);
                                            cx.notify();
                                        }
                                    }))
                            }),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(self.tape(), |label| {
                                let count = self.state()["sourceTape"]["segments"]
                                    .as_array()
                                    .map_or(0, Vec::len);
                                let skipped = self.state()["sourceTape"]["excludedCount"]
                                    .as_u64()
                                    .unwrap_or(0);
                                label.child(if self.english {
                                    format!("{count} videos · {skipped} skipped")
                                } else {
                                    format!("{count} 个视频 · 跳过 {skipped} 个")
                                })
                            }),
                    )
                    .child(precise_time(self.timeline_duration()))
                    .when(self.precise_open, |row| {
                        row.child(
                            Input::new(&self.inputs["time"])
                                .aria_label(self.t("Position in seconds", "播放位置（秒）"))
                                .small()
                                .w(rems(90. / 16.)),
                        )
                    }),
            )
            .child(controls)
            .child(
                Button::new("range")
                    .ghost()
                    .small()
                    .justify_start()
                    .label(format!(
                        "{} {}   Ctrl/⌘ I / O",
                        if self.range_open { "▾" } else { "▸" },
                        self.t("Range and export", "片段范围与导出")
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.range_open = !this.range_open;
                        cx.notify();
                    })),
            );
        if self.range_open {
            let modifier = if cfg!(target_os = "macos") {
                "⌘"
            } else {
                "Ctrl+"
            };
            panel = panel.child(
                div()
                    .h_flex()
                    .flex_none()
                    .px_3()
                    .pb_2()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        self.command_button(
                            "in",
                            format!(
                                "{} ({modifier}I) · {}",
                                self.t("Mark In", "标记入点"),
                                optional_time(&self.state()["preview"]["splitIn"])
                            ),
                            json!({"type":"mark","markIn":true}),
                            cx,
                        )
                        .disabled(!video),
                    )
                    .child(
                        self.command_button(
                            "clear-in",
                            self.t("Clear In", "清除入点"),
                            json!({"type":"clear_mark","markIn":true}),
                            cx,
                        )
                        .ghost()
                        .disabled(self.state()["preview"]["splitIn"].is_null()),
                    )
                    .child(
                        self.command_button(
                            "out",
                            format!(
                                "{} ({modifier}O) · {}",
                                self.t("Mark Out", "标记出点"),
                                optional_time(&self.state()["preview"]["splitOut"])
                            ),
                            json!({"type":"mark","markIn":false}),
                            cx,
                        )
                        .disabled(!video),
                    )
                    .child(
                        self.command_button(
                            "clear-out",
                            self.t("Clear Out", "清除出点"),
                            json!({"type":"clear_mark","markIn":false}),
                            cx,
                        )
                        .ghost()
                        .disabled(self.state()["preview"]["splitOut"].is_null()),
                    )
                    .child(
                        self.command_button(
                            "clear-range",
                            self.t("Clear range", "清除范围"),
                            json!({"type":"clear_range"}),
                            cx,
                        )
                        .disabled(
                            self.state()["preview"]["splitIn"].is_null()
                                && self.state()["preview"]["splitOut"].is_null(),
                        ),
                    )
                    .child(
                        self.dialog_button("export", self.t("Export…", "导出…"), "exportRange", cx)
                            .disabled(self.state()["preview"]["canExport"] != true),
                    )
                    .child(
                        self.command_button(
                            "cancel-export",
                            self.t("Cancel export", "取消导出"),
                            json!({"type":"cancel_export"}),
                            cx,
                        )
                        .disabled(self.state()["exporting"] != true),
                    ),
            );
        }
        panel
    }

    fn timeline(&self, cx: &Context<Self>) -> impl IntoElement {
        let duration = self.timeline_duration();
        let mut bar = div()
            .relative()
            .h(rems(if self.tape() { 36. / 16. } else { 14. / 16. }))
            .w_full()
            .bg(ui_color("timeline-surface", cx));
        let active = self.state()["sourceTape"]["segments"]
            .as_array()
            .and_then(|segments| {
                segments
                    .iter()
                    .find(|s| s["index"] == self.state()["selected"])
            });
        let offset = if self.tape() {
            active.and_then(|s| s["start"].as_f64()).unwrap_or(0.)
        } else {
            0.
        };
        if duration > 0. {
            if self.tape() {
                for (position, segment) in self.state()["sourceTape"]["segments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let start = segment["start"].as_f64().unwrap_or(0.);
                    let length = segment["duration"].as_f64().unwrap_or(0.);
                    let item = segment["index"]
                        .as_u64()
                        .map(|index| &self.state()["items"][index as usize]);
                    let name = item
                        .and_then(|item| item["displayLabel"].as_str().or(item["name"].as_str()))
                        .unwrap_or("");
                    bar = bar.child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom(rems(5. / 16.))
                            .left(relative((start / duration) as f32))
                            .w(relative((length / duration) as f32))
                            .overflow_hidden()
                            .border_r_2()
                            .border_color(cx.theme().muted_foreground)
                            .border_t_1()
                            .bg(if segment["index"] == self.state()["selected"] {
                                cx.theme().accent
                            } else if position % 2 == 0 {
                                cx.theme().secondary
                            } else {
                                cx.theme().background
                            })
                            .px_1()
                            .py_1()
                            .flex()
                            .items_center()
                            .text_size(rems(10. / 16.))
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(format!("{} · {name}", position + 1)),
                            ),
                    );
                }
            }
            let preview = &self.state()["preview"];
            if !self.tape() || active.is_some() {
                let markers = range_markers(preview, duration, Some(offset));
                if let [Some(start), Some(end)] = markers {
                    bar = bar.child(
                        div()
                            .absolute()
                            .bottom(rems(4. / 16.))
                            .h(rems(4. / 16.))
                            .left(relative(start))
                            .w(relative((end - start).max(0.)))
                            .bg(ui_color("timeline-range", cx)),
                    );
                }
                for range in preview["bufferedRanges"].as_array().into_iter().flatten() {
                    if let (Some(start), Some(end)) = (range[0].as_f64(), range[1].as_f64()) {
                        bar = bar.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .h(rems(3. / 16.))
                                .left(relative(((start + offset) / duration) as f32))
                                .w(relative(((end - start) / duration) as f32))
                                .bg(ui_color("timeline-buffer", cx)),
                        );
                    }
                }
                for (index, position) in markers.into_iter().enumerate() {
                    if let Some(position) = position {
                        bar = bar.child(
                            div()
                                .absolute()
                                .top(rems(if self.tape() { 30. / 16. } else { -3. / 16. }))
                                .bottom(rems(-3. / 16.))
                                .left(relative(position))
                                .w(rems(6. / 16.))
                                .border_t_2()
                                .border_b_2()
                                .border_color(ui_color("timeline-marker", cx))
                                .when(index == 0, |marker| marker.border_l_2())
                                .when(index == 1, |marker| marker.border_r_2().ml(rems(-6. / 16.))),
                        );
                    }
                }
            }
            let seconds = self.scrub_seconds.or_else(|| {
                if self.tape() {
                    self.state()["sourceTape"]["seconds"].as_f64()
                } else {
                    preview["seconds"].as_f64()
                }
            });
            if let Some(seconds) = seconds {
                bar = bar.child(
                    div()
                        .absolute()
                        .top(rems(if self.tape() { 30. / 16. } else { -3. / 16. }))
                        .bottom(rems(-3. / 16.))
                        .w(rems(2. / 16.))
                        .left(relative((seconds / duration).clamp(0., 1.) as f32))
                        .bg(ui_color("timeline-playhead", cx)),
                );
            }
        }
        let entity = cx.entity();
        div()
            .id("timeline")
            .relative()
            .h(rems(if self.tape() { 46. / 16. } else { 30. / 16. }))
            .w_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.scrub_sequence = this.scrub_sequence.wrapping_add(1);
                    this.timeline_gesture = Some(ScrubGesture {
                        id: this.scrub_sequence,
                        snapshot: this.snapshot.clone(),
                        duration: this.timeline_duration(),
                        tape: this.tape(),
                        last_preview: None,
                    });
                    this.scrub_at(event.position);
                    this.preview_scrub(false);
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.timeline_gesture.is_some() {
                    this.scrub_at(event.position);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    this.finish_scrub(event.position);
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    this.finish_scrub(event.position);
                    cx.notify();
                }),
            )
            .child(bar)
            .child(
                canvas(
                    move |bounds, _, cx| entity.update(cx, |this, _| this.timeline_bounds = bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
    }

    fn scrub_at(&mut self, point: Point<Pixels>) {
        if let Some(gesture) = &self.timeline_gesture
            && self.timeline_bounds.size.width > px(0.)
            && gesture.duration > 0.
        {
            let fraction =
                (point.x - self.timeline_bounds.left()) / self.timeline_bounds.size.width;
            self.scrub_seconds = Some(f64::from(fraction.clamp(0., 1.)) * gesture.duration);
        }
    }
    fn finish_scrub(&mut self, point: Point<Pixels>) {
        self.scrub_at(point);
        self.preview_scrub(true);
        self.timeline_gesture = None;
        self.scrub_seconds = None;
    }
    pub(super) fn preview_scrub(&mut self, final_position: bool) {
        if let Some(gesture) = &mut self.timeline_gesture
            && let Some(seconds) = self.scrub_seconds
        {
            if gesture.last_preview.is_some_and(|(time, previous)| {
                previous == seconds
                    || (!final_position && time.elapsed() < Duration::from_millis(120))
            }) {
                return;
            }
            let command = if gesture.tape {
                json!({"type":"source_tape_seek", "seconds":seconds, "revision":gesture.snapshot["state"]["sourceTape"]["revision"]})
            } else {
                json!({"type":"seek", "seconds":seconds})
            };
            if let Err(error) = self.host.scrub(gesture.id, command, &gesture.snapshot) {
                self.error = Some(error);
            } else {
                gesture.last_preview = Some((std::time::Instant::now(), seconds));
            }
        }
    }

    pub(super) fn library(&self, cx: &Context<Self>) -> impl IntoElement {
        let rows = self.library_rows();
        let row_sizes = Rc::new(
            rows.iter()
                .map(|(_, index, _)| {
                    size(
                        px(0.),
                        px(if index.is_some() {
                            MEDIA_ROW_HEIGHT * self.ui_scale
                        } else {
                            DIRECTORY_ROW_HEIGHT * self.ui_scale
                        }),
                    )
                })
                .collect(),
        );
        let count = self.visible_indices().len();
        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .child(
                self.heading(self.t("Media library", "素材管理"), cx).child(
                    div()
                        .font_weight(FontWeight::NORMAL)
                        .text_size(rems(11. / 16.))
                        .child(format!(
                            "{count} / {}",
                            self.state()["items"].as_array().map_or(0, Vec::len)
                        )),
                ),
            )
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .px_3()
                    .pt_2()
                    .gap_2()
                    .child(
                        self.command_button(
                            "tree",
                            self.t("Directory tree", "目录树"),
                            json!({"type":"file_view","value":"tree"}),
                            cx,
                        )
                        .choice(self.state()["preferences"]["fileView"] != "list"),
                    )
                    .child(
                        self.command_button(
                            "list",
                            self.t("List", "列表"),
                            json!({"type":"file_view","value":"list"}),
                            cx,
                        )
                        .choice(self.state()["preferences"]["fileView"] == "list"),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .p_3()
                    .gap_2()
                    .child(self.completion_field(self.t("Search media", "搜索素材"), cx))
                    .child(
                        Button::new("search")
                            .accessibility_label(self.t("Search media", "搜索素材"))
                            .small()
                            .icon(IconName::Search)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.search(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("clear-search")
                            .accessibility_label(self.t("Clear search", "清除搜索"))
                            .ghost()
                            .small()
                            .label("×")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_value("search", "", window, cx);
                                this.filter_baseline = None;
                                this.search(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .pb_2()
                    .text_size(rems(10. / 16.))
                    .text_color(cx.theme().muted_foreground)
                    .child(self.t(
                        "type:video  tag:\"Category\"  duration:>10s  AND / OR / NOT",
                        "type:video  tag:\"分类\"  duration:>10s  AND / OR / NOT",
                    )),
            )
            .child(
                div().flex_1().min_h_0().w_full().child(
                    v_virtual_list(
                        cx.entity(),
                        "media-list",
                        row_sizes,
                        move |this, range: std::ops::Range<usize>, _, cx| {
                            this.request_thumbnails(
                                range
                                    .clone()
                                    .filter_map(|row| rows.get(row).and_then(|row| row.1)),
                            );
                            range
                                .filter_map(|row| rows.get(row))
                                .map(|(path, index, depth)| {
                                    if let Some(index) = index {
                                        this.media_row(*index, *depth, false, cx).into_any_element()
                                    } else {
                                        let path = path.clone();
                                        let closed = this.tree_collapsed.contains(&path);
                                        let label =
                                            path.rsplit('/').next().unwrap_or("").to_owned();
                                        div()
                                            .id(SharedString::from(format!("folder-{path}")))
                                            .role(Role::Button)
                                            .aria_label(label.clone())
                                            .aria_expanded(!closed)
                                            .focusable()
                                            .tab_stop(true)
                                            .focus_visible(|style| {
                                                style.border_2().border_color(cx.theme().ring)
                                            })
                                            .on_key_down(|event, window, cx| {
                                                if matches!(
                                                    event.keystroke.key.as_str(),
                                                    "space" | "enter"
                                                ) {
                                                    if event.is_held {
                                                        window.prevent_default();
                                                    }
                                                    cx.stop_propagation();
                                                }
                                            })
                                            .h(px(DIRECTORY_ROW_HEIGHT * this.ui_scale))
                                            .w_full()
                                            .h_flex()
                                            .gap_1()
                                            .pl(rems((8. + *depth as f32 * TREE_INDENT) / 16.))
                                            .pr(rems(8. / 16.))
                                            .text_size(rems(11. / 16.))
                                            .text_color(cx.theme().muted_foreground)
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .w(rems(12. / 16.))
                                                    .child(if closed { "▸" } else { "▾" }),
                                            )
                                            .child(div().flex_1().min_w_0().truncate().child(label))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if !this.tree_collapsed.remove(&path) {
                                                    this.tree_collapsed.insert(path.clone());
                                                }
                                                cx.notify();
                                            }))
                                            .into_any_element()
                                    }
                                })
                                .collect::<Vec<_>>()
                        },
                    )
                    .track_scroll(&self.library_scroll)
                    .size_full(),
                ),
            )
            .child(
                div()
                    .h_flex()
                    .min_h(rems(24. / 16.))
                    .flex_none()
                    .px_3()
                    .justify_end()
                    .text_size(rems(10. / 16.))
                    .text_color(cx.theme().muted_foreground)
                    .child(self.t("↑ ↓ Switch media", "↑ ↓ 切换素材")),
            )
    }
    pub(super) fn visible_indices(&self) -> Vec<usize> {
        self.state()["visibleIndices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .map(|v| v as usize)
            .collect()
    }
    pub(super) fn library_rows(&self) -> Vec<(String, Option<usize>, usize)> {
        let mut rows = Vec::new();
        let mut folders = HashSet::new();
        let tree = self.state()["preferences"]["fileView"] != "list";
        for index in self.visible_indices() {
            let path = self.state()["items"][index]["path"].as_str().unwrap_or("");
            let parts = workspace::path_components(&self.state()["items"][index]);
            let mut hidden = false;
            if tree {
                for depth in 0..parts.len().saturating_sub(1) {
                    let folder = parts[..=depth].join("/");
                    if folders.insert(folder.clone()) {
                        rows.push((folder.clone(), None, depth));
                    }
                    if self.tree_collapsed.contains(&folder) {
                        hidden = true;
                        break;
                    }
                }
            }
            if !hidden {
                rows.push((
                    path.to_owned(),
                    Some(index),
                    if tree {
                        parts.len().saturating_sub(1)
                    } else {
                        0
                    },
                ));
            }
        }
        rows
    }
    pub(super) fn request_thumbnails(&mut self, indices: impl IntoIterator<Item = usize>) {
        if self.native_dialog_pending {
            return;
        }
        let wanted = indices
            .into_iter()
            .filter(|index| !self.requested.contains(index))
            .take(64)
            .collect::<Vec<_>>();
        if !wanted.is_empty() && self.send(json!({"type":"thumbnails","indices":wanted})) {
            self.requested.extend(wanted);
        }
    }
    fn media_row(
        &self,
        index: usize,
        depth: usize,
        strip: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let item = &self.state()["items"][index];
        let selected = self.state()["selected"] == index;
        let mut thumb = div()
            .relative()
            .flex_none()
            .w(rems(if strip { 126. / 16. } else { 72. / 16. }))
            .h(rems(if strip { 52. / 16. } else { 42. / 16. }))
            .bg(rgb(0x0e1219))
            .rounded_sm()
            .overflow_hidden();
        if let Some(image) = self.thumbnails.get(&index) {
            thumb = thumb.child(
                img(Arc::clone(image))
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        }
        if item["mediaType"] == "video" {
            thumb = thumb.child(
                div()
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .px_1()
                    .text_size(rems(9. / 16.))
                    .bg(gpui::black().opacity(0.7))
                    .text_color(gpui::white())
                    .child(if item["durationState"] == "loading" {
                        "…".into()
                    } else {
                        optional_time(&item["duration"])
                    }),
            );
        }
        let label = item["displayLabel"]
            .as_str()
            .or(item["name"].as_str())
            .unwrap_or("")
            .to_owned();
        let mut row = div()
            .id((if strip { "strip-item" } else { "media" }, index))
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_toggled(if selected {
                accesskit::Toggled::True
            } else {
                accesskit::Toggled::False
            })
            .focusable()
            .tab_stop(true)
            .focus_visible(|style| style.border_2().border_color(cx.theme().ring))
            .flex()
            .items_start()
            .gap_1()
            .p_1()
            .pl(rems((4. + depth as f32 * TREE_INDENT) / 16.))
            .border_1()
            .border_color(if selected {
                cx.theme().primary
            } else {
                gpui::transparent_black()
            })
            .bg(if selected {
                cx.theme().accent
            } else {
                cx.theme().background
            })
            .cursor_pointer();
        row = if strip {
            row.flex_col().w(rems(136. / 16.)).h(rems(88. / 16.))
        } else {
            row.flex_row()
                .items_center()
                .h(px(MEDIA_ROW_HEIGHT * self.ui_scale))
                .w_full()
        };
        row.child(thumb)
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .text_size(rems(if strip { 10. / 16. } else { 12. / 16. }))
                    .child(div().truncate().child(label))
                    .when(!strip, |row| {
                        row.child(
                            div()
                                .truncate()
                                .text_size(rems(10. / 16.))
                                .text_color(cx.theme().muted_foreground)
                                .child(item["path"].as_str().unwrap_or("").to_owned()),
                        )
                    }),
            )
            .on_key_down(|event, window, cx| {
                if matches!(event.keystroke.key.as_str(), "space" | "enter") {
                    if event.is_held { window.prevent_default(); }
                    cx.stop_propagation();
                }
            })
            .on_click(cx.listener(move |this, event, window, cx| {
                if selected && matches!(event, ClickEvent::Keyboard(key) if key.button == KeyboardButton::Space) {
                    if playback_available(this.state()) {
                        this.send(json!({"type":"toggle_playback"}));
                    }
                } else {
                    if !matches!(event, ClickEvent::Keyboard(_)) {
                        this.focus.focus(window, cx);
                    }
                    this.send(json!({"type":"select","index":index}));
                }
                cx.notify();
            }))
    }

    pub(super) fn filmstrip(&self, cx: &Context<Self>) -> impl IntoElement {
        let stride = self.strip_item_stride();
        let indices = self.visible_indices();
        let count = indices.len();
        let selected = self.state()["selected"].as_u64().map(|v| v as usize);
        let position = indices
            .iter()
            .position(|v| Some(*v) == selected)
            .map(|v| v + 1)
            .unwrap_or(0);
        let scroll = self.strip_scroll.clone();
        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .child(
                self.heading(self.t("Media strip", "素材串"), cx)
                    .min_h(rems(28. / 16.))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(rems(11. / 16.))
                            .child(format!("{position} / {count}")),
                    )
                    .child(
                        self.command_button(
                            "strip-prev",
                            "‹",
                            json!({"type":"navigate","forward":false}),
                            cx,
                        )
                        .accessibility_label(self.t("Previous media", "上一个素材")),
                    )
                    .child(
                        self.command_button(
                            "strip-next",
                            "›",
                            json!({"type":"navigate","forward":true}),
                            cx,
                        )
                        .accessibility_label(self.t("Next media", "下一个素材")),
                    ),
            )
            .child(
                div()
                    .id("strip-scroll")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_x_scroll()
                    .track_scroll(&scroll)
                    .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                    .child(
                        div()
                            .relative()
                            .w(px(count as f32 * stride))
                            .h_full()
                            .min_h(rems(96. / 16.))
                            .children({
                                let first = (-self.strip_scroll.offset().x.as_f32() / stride)
                                    .floor()
                                    .max(0.) as usize;
                                let visible = (self.strip_scroll.bounds().size.width.as_f32()
                                    / stride)
                                    .ceil()
                                    .max(1.) as usize
                                    + 2;
                                indices
                                    .into_iter()
                                    .enumerate()
                                    .skip(first)
                                    .take(visible)
                                    .map(|(position, index)| {
                                        div()
                                            .absolute()
                                            .top(rems(4. / 16.))
                                            .left(px(position as f32 * stride + 4. * self.ui_scale))
                                            .child(self.media_row(index, 0, true, cx))
                                    })
                                    .collect::<Vec<_>>()
                            }),
                    ),
            )
    }

    pub(super) fn tags(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut content = div()
            .id("tag-groups")
            .track_focus(&self.classification_focus)
            .h_flex()
            .items_start()
            .flex_wrap()
            .content_start()
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_2()
            .overflow_y_scroll();
        let mut dimensions = div()
            .id("classification-dimensions")
            .h_flex()
            .gap_2()
            .overflow_x_scroll()
            .flex_none()
            .p_2();
        for dimension in self.state()["dimensions"].as_array().into_iter().flatten() {
            let id = dimension["id"].as_str().unwrap_or_default().to_owned();
            let key = id.clone();
            let name = dimension["name"].as_str().unwrap_or_default();
            dimensions = dimensions.child(
                Button::new(SharedString::from(format!("dimension-{id}")))
                    .label(name.to_owned())
                    .accessibility_label(format!(
                        "{} {name} {}",
                        self.t("Show", "显示"),
                        self.t("pane", "面板")
                    ))
                    .choice(!self.classification.hidden.contains(&id))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_pane(key.clone());
                        cx.notify();
                    })),
            );
        }
        for dimension in self.state()["dimensions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| {
                d["id"]
                    .as_str()
                    .is_some_and(|id| !self.classification.hidden.contains(id))
            })
        {
            let tree = dimension["id"].as_str().unwrap_or_default();
            let title = dimension["name"].as_str().unwrap_or_default().to_owned();
            let assigned = self
                .selected()
                .and_then(|item| item["assignments"][tree].as_array())
                .and_then(|ids| ids.last())
                .and_then(Value::as_u64);
            let focus_tree = tree.to_owned();
            let clear_tree = tree.to_owned();
            let active = self.classification.active == tree;
            let mut group = div()
                .id(SharedString::from(format!("classification-pane-{tree}")))
                .role(Role::Group)
                .aria_label(format!("{} · {title}", self.t("Classification", "分类")))
                .v_flex()
                .flex_grow(1.)
                .flex_basis(rems(175. / 16.))
                .min_w_0()
                .border_1()
                .border_color(if active {
                    cx.theme().ring
                } else {
                    cx.theme().border
                })
                .rounded_md()
                .p_2()
                .gap_2()
                .child(
                    div()
                        .h_flex()
                        .justify_between()
                        .child(
                            Button::new(SharedString::from(format!("focus-pane-{tree}")))
                                .small()
                                .choice(active)
                                .flex_shrink(1.)
                                .min_w_0()
                                .tooltip(title.clone())
                                .accessibility_label(format!(
                                    "{} {title}",
                                    self.t("Active shortcut dimension", "当前快捷键维度")
                                ))
                                .label(title.clone())
                                .when_some(
                                    self.classification.pane_focus.get(tree),
                                    |button, handle| button.track_focus(handle),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.classification.focus(focus_tree.clone());
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("clear-{tree}")))
                                .small()
                                .accessibility_label(format!("{} {title}", self.t("Clear", "清除")))
                                .label(self.t("Clear", "清除"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.classification.focus(clear_tree.clone());
                                    this.send(json!({"type":"clear_tag","tree":clear_tree}));
                                    cx.notify();
                                }))
                                .ghost()
                                .disabled(assigned.is_none()),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_ellipsis()
                        .text_size(rems(11. / 16.))
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            assigned
                                .map(|id| self.tag_path(id))
                                .unwrap_or_else(|| self.t("Unmarked", "未标记").into()),
                        ),
                );
            let mut choices = div().v_flex().min_w_0().gap_1();
            let mut any = false;
            for rule in self.state()["rules"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|rule| rule["tree"] == tree)
            {
                any = true;
                let id = rule["id"].as_u64().unwrap_or(0);
                let name = rule["name"].as_str().unwrap_or("");
                let shortcut = rule["shortcut"].as_str();
                let label_tree = tree.to_owned();
                choices = choices.child(
                    classification::tag_button(
                        Button::new(("tag", id)).small(),
                        name,
                        &self.tag_path(id),
                        shortcut,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.classify(
                            json!({"type":"apply_tag","id":id,"toggle":true}),
                            label_tree.clone(),
                            id,
                            None,
                        );
                        cx.notify();
                    }))
                    .justify_start()
                    .choice(assigned == Some(id))
                    .disabled(self.selected().is_none() || !self.state()["tagError"].is_null()),
                );
            }
            if !any {
                group = group.child(
                    div()
                        .text_size(rems(11. / 16.))
                        .text_color(cx.theme().muted_foreground)
                        .child(self.t("Add tags in Tag rules", "在“标签规则”中添加标签")),
                );
            }
            content = content.child(group.child(choices));
        }
        if self.classification.active.is_empty() {
            content = content.child(self.t(
                "Select a dimension to show its labels.",
                "选择维度以显示其标签。",
            ));
        }
        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .child(self.heading(self.t("Classification", "分类操作区"), cx))
            .child(dimensions)
            .child(content)
    }
    pub(super) fn metadata(&self, cx: &Context<Self>) -> impl IntoElement {
        let item = self.selected();
        let mut content = div()
            .id("metadata-scroll")
            .v_flex()
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_2()
            .overflow_y_scroll()
            .child(
                Button::new("metadata-toggle")
                    .ghost()
                    .small()
                    .justify_start()
                    .label(format!(
                        "{} {}",
                        if self.metadata_open { "▾" } else { "▸" },
                        self.t(
                            "Media information and capture settings",
                            "素材信息与拍摄参数"
                        )
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.metadata_open = !this.metadata_open;
                        cx.notify();
                    })),
            );
        if self.metadata_open {
            for (key, label) in [
                ("displayLabel", self.t("Display name", "显示名称")),
                ("bytes", self.t("Size (bytes)", "大小（字节）")),
                ("duration", self.t("Duration (s)", "时长（秒）")),
                ("videoCodec", self.t("Video codec", "视频编码")),
                ("frameRate", self.t("Frame rate", "帧率")),
                ("captureTime", self.t("Capture time", "拍摄时间")),
            ] {
                let value = item.map(|item| &item[key]).unwrap_or(&Value::Null);
                content = content.child(
                    div()
                        .h_flex()
                        .gap_3()
                        .text_size(rems(11. / 16.))
                        .child(div().w(rems(120. / 16.)).child(label))
                        .child(
                            value
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| value.to_string()),
                        ),
                );
            }
        }
        content = content
            .child(
                div()
                    .h_flex()
                    .gap_3()
                    .child(
                        div()
                            .text_size(rems(11. / 16.))
                            .text_color(cx.theme().muted_foreground)
                            .child(self.t("Disk file", "磁盘文件")),
                    )
                    .child(
                        div().flex_1().truncate().text_size(rems(11. / 16.)).child(
                            item.and_then(|item| item["path"].as_str())
                                .unwrap_or("—")
                                .to_owned(),
                        ),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        self.command_button(
                            "generate-label",
                            self.t("Generate name  Ctrl/⌘ R", "生成名称  Ctrl/⌘ R"),
                            json!({"type":"generate_label"}),
                            cx,
                        )
                        .flex_1()
                        .disabled(item.is_none()),
                    )
                    .child(
                        self.command_button(
                            "clear-label",
                            self.t("Clear display name", "清除显示名称"),
                            json!({"type":"clear_label"}),
                            cx,
                        )
                        .flex_1()
                        .disabled(item.is_none()),
                    ),
            );
        if item.is_some_and(|item| item["automaticDate"].is_null()) {
            content = content.child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(self.t("Manual date", "手动日期"))
                    .child(
                        Input::new(&self.inputs["date"])
                            .aria_label(self.t("Date YYYYMMDD", "日期 YYYYMMDD"))
                            .small(),
                    )
                    .child(
                        Button::new("save-date")
                            .small()
                            .label(self.t("Save", "保存"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_date(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("reload-date")
                            .small()
                            .ghost()
                            .label(self.t("Reload", "重新载入"))
                            .disabled(!self.date_dirty)
                            .tooltip(self.t(
                                "Discard draft and load the current saved date",
                                "放弃草稿并载入当前保存的日期",
                            ))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reload_date(window, cx);
                                cx.notify();
                            })),
                    ),
            );
        }
        content = content.child(
            Button::new("trash")
                .small()
                .label(self.t("Move to Trash…", "移到废纸篓…"))
                .disabled(item.is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.send(json!({"type":"trash"}));
                    cx.notify();
                })),
        );
        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .child(self.heading(self.t("Media information", "素材信息"), cx))
            .child(content)
    }
}
pub(super) fn timecode(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0. {
        return "--:--".into();
    }
    let whole = seconds as u64;
    if whole >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            whole / 3600,
            (whole / 60) % 60,
            whole % 60
        )
    } else {
        format!("{:02}:{:02}", whole / 60, whole % 60)
    }
}
fn precise_time(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0. {
        return "--:--".into();
    }
    let millis = (seconds * 1000.).round() as u64;
    format!("{}.{:03}", timecode((millis / 1000) as f64), millis % 1000)
}
fn optional_time(value: &Value) -> String {
    value
        .as_f64()
        .map(timecode)
        .unwrap_or_else(|| "--:--".into())
}

#[cfg(test)]
mod tests {
    use super::{
        PreviewWidth, adjacent_tape_seek, playback_available, precise_time, range_markers,
    };
    use serde_json::{Value, json};
    use std::time::Duration;

    #[test]
    fn playback_availability_uses_tape_segments_or_the_selected_clip() {
        let mut state = json!({
            "preferences":{"playbackMode":"source_tape"},
            "selected":7,
            "items":[{"index":7,"mediaType":"video"},{"index":12,"mediaType":"image"}],
            "sourceTape":{"segments":[]}
        });
        assert!(!playback_available(&state)); // Filtered or unsupported selected video.
        state["sourceTape"]["segments"] = json!([{"index":7}]);
        assert!(playback_available(&state));
        state["selected"] = json!(12);
        assert!(playback_available(&state)); // Tape can start from an image selection.
        state["preferences"]["playbackMode"] = json!("clip");
        assert!(!playback_available(&state));
        state["selected"] = json!(7);
        assert!(playback_available(&state));
        state["selected"] = Value::Null;
        assert!(!playback_available(&state));
    }

    #[test]
    fn tape_navigation_uses_eligible_segments_and_current_revision() {
        let mut state = json!({
            "preferences":{"playbackMode":"source_tape"}, "selected":7,
            "sourceTape":{"revision":"current-tape", "segments":[
                {"index":2,"start":0.}, {"index":7,"start":4.}, {"index":12,"start":10.}
            ]}
        });
        assert_eq!(
            adjacent_tape_seek(&state, false).unwrap(),
            json!({"type":"source_tape_seek","seconds":0.,"revision":"current-tape"})
        );
        assert_eq!(adjacent_tape_seek(&state, true).unwrap()["seconds"], 10.);
        state["selected"] = json!(2);
        assert!(adjacent_tape_seek(&state, false).is_none());
        state["selected"] = json!(12);
        assert!(adjacent_tape_seek(&state, true).is_none());
        state["selected"] = json!(5); // An image or ineligible video, outside the tape.
        assert!(adjacent_tape_seek(&state, false).is_none());
        assert_eq!(adjacent_tape_seek(&state, true).unwrap()["seconds"], 0.);
        state["sourceTape"]["segments"] = json!([]);
        assert!(adjacent_tape_seek(&state, true).is_none());
        state["preferences"]["playbackMode"] = json!("clip");
        assert!(adjacent_tape_seek(&state, false).is_none());
    }

    #[test]
    fn range_endpoints_are_independent_and_offset_into_the_selected_tape_segment() {
        let preview = json!({"splitIn":2., "splitOut":null});
        assert_eq!(range_markers(&preview, 10., Some(0.)), [Some(0.2), None]);
        assert_eq!(range_markers(&preview, 20., Some(4.)), [Some(0.3), None]);
        let preview = json!({"splitIn":null, "splitOut":6.});
        assert_eq!(range_markers(&preview, 10., Some(0.)), [None, Some(0.6)]);
        assert_eq!(range_markers(&preview, 20., Some(4.)), [None, Some(0.5)]);
        assert_eq!(range_markers(&preview, 20., None), [None, None]);
        assert_eq!(range_markers(&preview, 0., Some(0.)), [None, None]);
        let preview = json!({"splitIn":0., "splitOut":10.});
        assert_eq!(range_markers(&preview, 10., Some(0.)), [Some(0.), Some(1.)]);
    }

    #[test]
    fn timecode_rounding_carries_across_seconds_minutes_and_hours() {
        assert_eq!(super::timecode(65.), "01:05");
        assert_eq!(super::timecode(3600.), "1:00:00");
        for (seconds, expected) in [
            (1.9996, "00:02.000"),
            (59.9996, "01:00.000"),
            (3599.9996, "1:00:00.000"),
            (60.042, "01:00.042"),
            (-1., "--:--"),
            (f64::NAN, "--:--"),
        ] {
            assert_eq!(precise_time(seconds), expected);
        }
    }

    #[test]
    fn preview_resize_waits_for_stable_bounds_and_ignores_repaints() {
        let now = std::time::Instant::now();
        let mut width = PreviewWidth::default();
        width.observe(640., now);
        assert_eq!(width.pending(now + Duration::from_millis(179)), None);
        width.observe(900., now + Duration::from_millis(100));
        assert_eq!(width.pending(now + Duration::from_millis(200)), None);
        width.observe(903., now + Duration::from_millis(250));
        assert_eq!(width.pending(now + Duration::from_millis(280)), Some(900));
        width.sent(900);
        width.observe(900., now + Duration::from_secs(1));
        assert_eq!(width.pending(now + Duration::from_secs(2)), None);
    }

    #[test]
    fn preview_resize_bounds_requests_and_preserves_resolution_thresholds() {
        let now = std::time::Instant::now();
        let settled = now + Duration::from_secs(1);
        let mut width = PreviewWidth::default();
        for invalid in [0., -1., f32::NAN, f32::INFINITY] {
            width.observe(invalid, now);
            assert_eq!(width.pending(settled), None);
        }
        for (measured, expected) in [
            (10., 160),
            (20000., 8192),
            (699., 699),
            (700., 700),
            (1099., 1099),
            (1100., 1100),
        ] {
            width.observe(measured, now);
            assert_eq!(width.pending(settled), Some(expected));
            width.sent(expected);
        }
    }
}
