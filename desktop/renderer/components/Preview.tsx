import { useI18n, translateBackend } from "../i18n";
import { useEffect, useRef, useState } from "react";
import { Button, Empty, InputNumber, Popover, Tooltip } from "antd";
import {
  ExportOutlined,
  PauseOutlined,
  PlayCircleOutlined,
  StepBackwardOutlined,
  StepForwardOutlined,
  VideoCameraOutlined,
  BackwardOutlined,
  ForwardOutlined,
  CaretRightOutlined,
  MutedOutlined,
  SoundOutlined,
} from "@ant-design/icons";
import type { AppState, ImageEvent, MediaItem } from "../../shared/protocol";
import type { Run, Send } from "../useBackend";
import { duration } from "../format";
import { SourceTapeTimeline } from "./SourceTapeTimeline";
const playbackSpeeds = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 4];

function SourceTapeIcon() {
  return <svg width="1em" height="1em" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true">
    <rect x="2" y="5" width="20" height="13" rx="1" />
    <path d="M8 5v13M15 5v13M2 21h20" />
  </svg>;
}

interface Props {
  active: boolean;
  state: AppState;
  item: MediaItem | undefined;
  image: ImageEvent | null;
  send: Send;
  run: Run;
  isHost: boolean;
}

function Timeline({ state, send, active }: Pick<Props, "state" | "send" | "active">) {
  const { t, locale } = useI18n();
  const preview = state.preview;
  const length = preview.duration;
  const [scrub, setScrub] = useState<number | null>(null);
  const gesture = useRef<{ selected: number | null; generation: number } | null>(null);
  const validLength = length !== null && Number.isFinite(length) && length > 0;
  const total = validLength ? length : 1;
  const position = scrub ?? preview.seconds;
  const percent = (seconds: number) =>
    `${Math.max(0, Math.min(100, (seconds / total) * 100))}%`;
  const completed = preview.bufferedRanges.reduce(
    (sum, [start, end]) =>
      sum + Math.max(0, Math.min(total, end) - Math.max(0, start)),
    0,
  );
  useEffect(() => {
    setScrub(null);
    gesture.current = null;
  }, [state.selected, state.projectGeneration, active]);
  function beginGesture() {
    if (active) gesture.current = { selected: state.selected, generation: state.projectGeneration };
  }
  function commit(value: number) {
    setScrub(null);
    if (active && validLength) void send({ type: "seek", seconds: value });
  }
  function commitGesture(value: number) {
    const started = gesture.current;
    gesture.current = null;
    if (started?.selected === state.selected && started?.generation === state.projectGeneration) commit(value);
  }
  return (
    <div className="timeline-block">
      <div className={`timeline ${!validLength ? "disabled" : ""}`}>
        <div className="timeline-base" />
        {preview.splitIn !== null && preview.splitOut !== null && (
          <div
            className="range-band"
            style={{
              left: percent(preview.splitIn),
              width: percent(preview.splitOut - preview.splitIn),
            }}
          />
        )}
        <div className="buffer-track">
          {preview.bufferedRanges.map(([start, end], index) => (
            <span
              key={`${start}-${end}-${index}`}
              style={{ left: percent(start), width: percent(end - start) }}
            />
          ))}
        </div>
        {preview.splitIn !== null && (
          <span
            className="range-bracket in"
            style={{ left: percent(preview.splitIn) }}
            title={t("入点 {value0}", { value0: duration(preview.splitIn, true) })}
          />
        )}
        {preview.splitOut !== null && (
          <span
            className="range-bracket out"
            style={{ left: percent(preview.splitOut) }}
            title={t("出点 {value0}", { value0: duration(preview.splitOut, true) })}
          />
        )}
        <span className="playhead" style={{ left: percent(position) }} />
        <input
          type="range"
          data-timeline="true"
          className="timeline-input"
          aria-label={t("视频时间线")}
          aria-valuetext={duration(position, true)}
          min={0}
          max={total}
          step={1 / 24}
          value={Math.max(0, Math.min(total, position))}
          disabled={!active || !validLength}
          onPointerDown={beginGesture}
          onKeyDown={(event) => { if (["Home", "End", "PageUp", "PageDown"].includes(event.key)) beginGesture(); }}
          onChange={(event) => { if (active) setScrub(Number(event.target.value)); }}
          onPointerUp={(event) => commitGesture(Number(event.currentTarget.value))}
          onPointerCancel={() => { setScrub(null); gesture.current = null; }}
          onBlur={() => {
            if (scrub !== null) commitGesture(scrub);
            gesture.current = null;
          }}
          onKeyUp={(event) => {
            if (["Home", "End", "PageUp", "PageDown"].includes(event.key))
              commitGesture(Number(event.currentTarget.value));
          }}
        />
      </div>
      <div className="time-readouts">
        <Popover trigger="click" title={t("预览时间")} content={<div className="precise-time">
          <InputNumber size="small" aria-label={t("预览时间（秒）")} min={0}
            max={validLength ? total : undefined} step={1 / 24} precision={3}
            value={position} disabled={!validLength}
            onChange={(value) => { if (value !== null) commit(value); }} />
          <span>{t("秒")}</span>
          <span className="muted">{t("24 fps · ← → 逐帧预览")}</span>
        </div>}>
          <button className="timecode timecode-edit" title={t("点击时间码精确定位")}
            onKeyDown={(event) => {
              // Keep native Space activation for this popover trigger.
              if (event.code === "Space") event.stopPropagation();
            }}>{duration(position, true)}</button>
        </Popover>
        <span
          className="buffer-caption"
          title={t("蓝色底线表示已完成且匹配当前源文件和预览尺寸的代理片段")}
        >{t("已代理 {completed} / {total}", { completed: duration(completed), total: duration(length) })} ·{" "}
          {validLength
            ? Math.min(100, Math.round((completed / total) * 100))
            : 0}
          %
        </span>
        <span className="timecode muted">{duration(length, true)}</span>
      </div>
    </div>
  );
}

function PreviewAudioControls({ audio, send, active }: {
  audio: AppState["previewAudio"];
  send: Send;
  active: boolean;
}) {
  const { t } = useI18n();
  const [draft, setDraft] = useState<number | null>(null);
  const pending = useRef<number | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const edit = useRef(0);
  const volume = draft ?? audio.volume;

  function commit() {
    clearTimeout(timer.current);
    const value = pending.current;
    if (value === null) return;
    pending.current = null;
    const version = edit.current;
    void send({ type: "preview_volume", volume: value }).finally(() => {
      if (version === edit.current) setDraft(null);
    });
  }
  function change(value: number) {
    ++edit.current;
    pending.current = value;
    setDraft(value);
    clearTimeout(timer.current);
    // The thumb tracks every move. Coalesce FFplay restarts until the hand
    // settles, and apply the final level immediately on release.
    timer.current = setTimeout(commit, 150);
  }
  useEffect(() => {
    if (!active) {
      ++edit.current;
      pending.current = null;
      setDraft(null);
    }
    return () => clearTimeout(timer.current);
  }, [active]);

  return <div className="preview-audio-controls" role="group" aria-label={t("预览声音")}>
    <Tooltip title={t(audio.muted ? "取消预览静音" : "预览静音")}>
      <Button type="text" aria-label={t("预览静音")} aria-pressed={audio.muted}
        icon={audio.muted ? <MutedOutlined /> : <SoundOutlined />}
        onClick={() => void send({ type: "toggle_preview_mute" })} />
    </Tooltip>
    <input type="range" min={0} max={100} step={1} value={volume}
      aria-label={t("预览音量")} aria-valuetext={volume + "%"} disabled={!active}
      onChange={(event) => change(event.currentTarget.valueAsNumber)}
      onPointerUp={commit} onKeyUp={commit} onBlur={commit} />
    <span className="volume-readout" aria-hidden="true">{volume}%</span>
  </div>;
}

export function Preview({ state, item, image, send, run, isHost, active }: Props) {
  const { t, locale } = useI18n();
  const stage = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!stage.current || !isHost) return;
    let timeout: ReturnType<typeof setTimeout> | undefined;
    let previous = 0;
    const observer = new ResizeObserver(([entry]) => {
      if (!entry) return;
      const width = Math.round(entry.contentRect.width);
      if (width <= 0 || Math.abs(width - previous) < 8) return;
      previous = width;
      if (timeout) clearTimeout(timeout);
      timeout = setTimeout(() => {
        void send({ type: "preview_width", width });
      }, 180);
    });
    observer.observe(stage.current);
    return () => {
      observer.disconnect();
      if (timeout) clearTimeout(timeout);
    };
  }, [send, isHost]);
  const visibleImage =
    image?.projectGeneration === state.projectGeneration &&
    image.index === state.selected
      ? image.dataUrl
      : null;
  const video = item?.mediaType === "video";
  const preview = state.preview;
  const macShortcuts = navigator.platform.includes("Mac");
  const rangeModifier = macShortcuts ? "⌘" : "Ctrl+";
  const canMark =
    video &&
    preview.duration !== null &&
    Number.isFinite(preview.duration) &&
    preview.duration > 0;
  const speedIndex = playbackSpeeds.indexOf(state.preferences.playbackSpeed);
  const tape = state.preferences.playbackMode === "source_tape";
  const hasTimeline = video || tape;
  const playable = video || (tape && state.sourceTape.segments.length > 0);
  const speedDisabled = !playable || !isHost || !state.projectRoot || Boolean(state.configError) || state.exporting;
  return (
    <section className="preview-panel panel">
      <div className="panel-heading preview-heading">
        <h2>{t("预览区")}</h2>
        <div className="timeline-mode-switch" role="group" aria-label={t("时间线模式")}>
          <Tooltip title={t("单素材模式")}>
            <Button size="small" type={state.preferences.playbackMode === "clip" ? "primary" : "text"}
              aria-label={t("单素材模式")} aria-pressed={state.preferences.playbackMode === "clip"}
              icon={<VideoCameraOutlined />} disabled={!isHost || !state.projectRoot || Boolean(state.configError) || state.exporting}
              onClick={() => { void send({ type: "playback_mode", mode: "clip" }); }} />
          </Tooltip>
          <Tooltip title={t("源磁带模式")}>
            <Button size="small" type={state.preferences.playbackMode === "source_tape" ? "primary" : "text"}
              aria-label={t("源磁带模式")} aria-pressed={state.preferences.playbackMode === "source_tape"}
              icon={<SourceTapeIcon />} disabled={!isHost || !state.projectRoot || Boolean(state.configError) || state.exporting}
              onClick={() => { void send({ type: "playback_mode", mode: "source_tape" }); }} />
          </Tooltip>
        </div>
        {item && (
          <span className="preview-filename" title={item.path}>
            {item.displayLabel || item.name}
          </span>
        )}
        <span className="local-label">{isHost ? t("本地处理") : t("主机预览 · 音频在主机播放")}</span>
      </div>
      <div
        className={`preview-stage ${video ? "video-stage" : ""}`}
        ref={stage}
        tabIndex={video ? 0 : undefined}
        role={video ? "button" : undefined}
        aria-label={
          video ? (preview.playing ? t("暂停视频") : t("播放视频")) : t("素材预览")
        }
        onKeyDown={(event) => {
          if (video && event.key === "Enter" && !event.repeat) {
            event.preventDefault();
            void send({ type: "toggle_playback" });
          }
        }}
        onClick={() => {
          if (video) void send({ type: "toggle_playback" });
        }}
      >
        {visibleImage ? (
          <img
            src={visibleImage}
            alt={item?.displayLabel || item?.name || t("素材预览")}
            draggable={false}
          />
        ) : (
          <div className="preview-placeholder">
            {item ? (
              <>
                <PlayCircleOutlined />
                <p>
                  {(preview.error ? translateBackend(preview.error, locale) : null) ||
                    (video
                      ? state.proxyLocationNeeded
                        ? t("请先选择代理缓存位置")
                        : preview.playing
                          ? t("正在启动播放…")
                          : t("正在准备预览代理…")
                      : t("当前素材暂无可用预览"))}
                </p>
              </>
            ) : (
              <Empty
                image={Empty.PRESENTED_IMAGE_SIMPLE}
                description={t("选择素材以开始预览")}
              />
            )}
          </div>
        )}
        {video && visibleImage && !preview.playing && (
          <span className="preview-play-overlay" aria-hidden="true">
            <PlayCircleOutlined />
          </span>
        )}
      </div>
      {preview.error && visibleImage && (
        <p className="inline-error padded-error">{translateBackend(preview.error, locale)}</p>
      )}
      {(isHost || hasTimeline) && (
        <div className="video-controls">
          {hasTimeline && (tape
            ? <SourceTapeTimeline active={active} state={state} send={send} />
            : <Timeline active={active} state={state} send={send} />)}
          <div className="playback-controls">
            <div className="transport-row" role="group" aria-label={t("播放控件")}>
              <Tooltip title={t("上一预览帧（←）")}>
                <Button
                  type="text"
                  aria-label={t("上一预览帧")}
                  icon={<StepBackwardOutlined />}
                  disabled={!video || preview.playing}
                  onClick={() => {
                    void send({ type: "step", forward: false });
                  }}
                />
              </Tooltip>
              <Tooltip title={t("减慢播放速度")}>
                <Button type="text" aria-label={t("减慢播放速度")} icon={<BackwardOutlined />}
                  disabled={speedDisabled || speedIndex <= 0}
                  onClick={() => { void send({ type: "playback_speed", speed: playbackSpeeds[speedIndex - 1]! }); }} />
              </Tooltip>
              <Tooltip title={preview.playing ? t("暂停（空格）") : t("播放（空格）")}><Button
                type="text" className="transport-play"
                aria-label={preview.playing ? t("暂停") : t("播放")}
                disabled={!playable}
                icon={
                  preview.playing ? <PauseOutlined /> : <CaretRightOutlined />
                }
                onClick={() => {
                  void send({ type: "toggle_playback" });
                }}
              /></Tooltip>
              <Tooltip title={t("加快播放速度")}>
                <Button type="text" aria-label={t("加快播放速度")} icon={<ForwardOutlined />}
                  disabled={speedDisabled || speedIndex < 0 || speedIndex >= playbackSpeeds.length - 1}
                  onClick={() => { void send({ type: "playback_speed", speed: playbackSpeeds[speedIndex + 1]! }); }} />
              </Tooltip>
              <Tooltip title={t("下一预览帧（→）")}>
                <Button
                  type="text"
                  aria-label={t("下一预览帧")}
                  icon={<StepForwardOutlined />}
                  disabled={!video || preview.playing}
                  onClick={() => {
                    void send({ type: "step", forward: true });
                  }}
                />
              </Tooltip>
              {isHost && <PreviewAudioControls audio={state.previewAudio} send={send} active={active} />}
            </div>
            <Tooltip title={t("恢复正常速度（1×）")}><Button type="text" size="small" className="speed-readout"
              aria-label={t("播放速度 {speed}×，点击恢复 1×", { speed: state.preferences.playbackSpeed })}
              disabled={speedDisabled} onClick={() => { void send({ type: "playback_speed", speed: 1 }); }}>
              <span aria-live="polite">{state.preferences.playbackSpeed}×</span>
            </Button></Tooltip>
          </div>
          {video && <details className="range-disclosure"><summary>{t("片段范围与导出")}{" "}<span className="muted">{`${rangeModifier}I / ${rangeModifier}O`}</span></summary><div className="range-controls">
            {state.preferences.playbackMode === "source_tape" && <span className="muted export-caption">{t("入点、出点与导出仅作用于当前素材")}</span>}
            <div className="button-row">
              <Button
                aria-keyshortcuts={macShortcuts ? "Meta+I" : "Control+I"}
                disabled={!canMark}
                onClick={() => {
                  void send({ type: "mark", markIn: true });
                }}
              >{t("标记入点")}{" "}<kbd>{rangeModifier}I</kbd>
              </Button>
              <Button
                aria-keyshortcuts={macShortcuts ? "Meta+O" : "Control+O"}
                disabled={!canMark}
                onClick={() => {
                  void send({ type: "mark", markIn: false });
                }}
              >{t("标记出点")}{" "}<kbd>{rangeModifier}O</kbd>
              </Button>
              <span className="range-readout">
                {preview.splitIn === null
                  ? t("未标记")
                  : duration(preview.splitIn, true)}{" "}
                <span>→</span>{" "}
                {preview.splitOut === null
                  ? t("未标记")
                  : duration(preview.splitOut, true)}
              </span>
            </div>
            <div className="button-row range-clear">
              <Button
                type="text"
                size="small"
                disabled={preview.splitIn === null}
                onClick={() => {
                  void send({ type: "clear_mark", markIn: true });
                }}
              >{t("清除入点")}</Button>
              <Button
                type="text"
                size="small"
                disabled={preview.splitOut === null}
                onClick={() => {
                  void send({ type: "clear_mark", markIn: false });
                }}
              >{t("清除出点")}</Button>
              <Button
                type="text"
                size="small"
                disabled={preview.splitIn === null && preview.splitOut === null}
                onClick={() => {
                  void send({ type: "clear_range" });
                }}
              >{t("清除范围")}</Button>
              {preview.canExport &&
                preview.splitIn !== null &&
                preview.splitOut !== null && (
                  <span className="muted">{t("选中 {seconds} 秒", { seconds: (preview.splitOut - preview.splitIn).toFixed(3) })}</span>
                )}
            </div>
            {preview.splitIn !== null &&
              preview.splitOut !== null &&
              preview.splitIn >= preview.splitOut && (
                <p className="inline-error">{t("出点必须晚于入点")}</p>
              )}
            <div className="button-row">
              <Button
                icon={<ExportOutlined />}
                disabled={!isHost || !preview.canExport || state.exporting}
                loading={state.exporting}
                onClick={() => {
                  void run(() => window.folder.exportRange());
                }}
              >{t("导出选中范围…")}</Button>
              <Button
                disabled={!isHost || !preview.canExport || state.exporting}
                onClick={() => {
                  void run(() => window.folder.exportRange());
                }}
              >{t("分割视频")}</Button>
              <span className="muted export-caption">{t("导出新 MP4 · 保留原文件")}</span>
            </div>
          </div></details>}
        </div>
      )}
    </section>
  );
}
