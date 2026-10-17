import { useEffect, useRef, useState } from "react";
import { Button, Empty, InputNumber, Tooltip } from "antd";
import {
  ExportOutlined,
  PauseOutlined,
  PlayCircleOutlined,
  StepBackwardOutlined,
  StepForwardOutlined,
} from "@ant-design/icons";
import type { AppState, ImageEvent, MediaItem } from "../../shared/protocol";
import type { Run, Send } from "../useBackend";
import { duration } from "../format";

interface Props {
  state: AppState;
  item: MediaItem | undefined;
  image: ImageEvent | null;
  send: Send;
  run: Run;
}

function Timeline({ state, send }: Pick<Props, "state" | "send">) {
  const preview = state.preview;
  const length = preview.duration;
  const [scrub, setScrub] = useState<number | null>(null);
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
  }, [state.selected, state.projectGeneration]);
  function commit(value: number) {
    setScrub(null);
    void send({ type: "seek", seconds: value });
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
            title={`入点 ${duration(preview.splitIn, true)}`}
          />
        )}
        {preview.splitOut !== null && (
          <span
            className="range-bracket out"
            style={{ left: percent(preview.splitOut) }}
            title={`出点 ${duration(preview.splitOut, true)}`}
          />
        )}
        <span className="playhead" style={{ left: percent(position) }} />
        <input
          type="range"
          data-timeline="true"
          className="timeline-input"
          aria-label="视频时间线"
          aria-valuetext={duration(position, true)}
          min={0}
          max={total}
          step={1 / 24}
          value={Math.max(0, Math.min(total, position))}
          disabled={!validLength}
          onChange={(event) => setScrub(Number(event.target.value))}
          onPointerUp={(event) => commit(Number(event.currentTarget.value))}
          onPointerCancel={() => setScrub(null)}
          onBlur={() => {
            if (scrub !== null) commit(scrub);
          }}
          onKeyUp={(event) => {
            if (["Home", "End", "PageUp", "PageDown"].includes(event.key))
              commit(Number(event.currentTarget.value));
          }}
        />
      </div>
      <div className="time-readouts">
        <span className="timecode">{duration(position, true)}</span>
        <span
          className="buffer-caption"
          title="蓝色底线表示已完成且匹配当前源文件和预览尺寸的代理片段"
        >
          已代理 {duration(completed)} / {duration(length)} ·{" "}
          {validLength
            ? Math.min(100, Math.round((completed / total) * 100))
            : 0}
          %
        </span>
        <span className="timecode muted">{duration(length, true)}</span>
      </div>
      <div className="precise-time">
        <span>预览时间</span>
        <InputNumber
          aria-label="预览时间（秒）"
          min={0}
          max={validLength ? total : undefined}
          step={1 / 24}
          precision={3}
          value={position}
          disabled={!validLength}
          onChange={(value) => {
            if (value !== null) commit(value);
          }}
        />
        <span>秒</span>
        <span className="muted">24 fps · ← → 逐帧预览</span>
      </div>
    </div>
  );
}

export function Preview({ state, item, image, send, run }: Props) {
  const stage = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!stage.current) return;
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
  }, [send]);
  const visibleImage =
    image?.projectGeneration === state.projectGeneration &&
    image.index === state.selected
      ? image.dataUrl
      : null;
  const video = item?.mediaType === "video";
  const preview = state.preview;
  const canMark =
    video &&
    preview.duration !== null &&
    Number.isFinite(preview.duration) &&
    preview.duration > 0;
  return (
    <section className="preview-panel panel">
      <div className="panel-heading preview-heading">
        <h2>预览区</h2>
        {item && (
          <span className="preview-filename" title={item.path}>
            {item.displayLabel || item.name}
          </span>
        )}
        <span className="local-label">本地处理</span>
      </div>
      <div
        className={`preview-stage ${video ? "video-stage" : ""}`}
        ref={stage}
        tabIndex={video ? 0 : undefined}
        role={video ? "button" : undefined}
        aria-label={
          video ? (preview.playing ? "暂停视频" : "播放视频") : "素材预览"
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
            alt={item?.displayLabel || item?.name || "素材预览"}
            draggable={false}
          />
        ) : (
          <div className="preview-placeholder">
            {item ? (
              <>
                <PlayCircleOutlined />
                <p>
                  {preview.error ||
                    (video
                      ? state.proxyLocationNeeded
                        ? "请先选择代理缓存位置"
                        : preview.playing
                          ? "正在启动播放…"
                          : "正在准备预览代理…"
                      : "当前素材暂无可用预览")}
                </p>
              </>
            ) : (
              <Empty
                image={Empty.PRESENTED_IMAGE_SIMPLE}
                description="在左侧选择素材以开始预览"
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
        <p className="inline-error padded-error">{preview.error}</p>
      )}
      {video && (
        <div className="video-controls">
          <Timeline state={state} send={send} />
          <div className="playback-controls">
            <div className="button-row">
              <Tooltip title="上一预览帧（←）">
                <Button
                  aria-label="上一预览帧"
                  icon={<StepBackwardOutlined />}
                  disabled={preview.playing}
                  onClick={() => {
                    void send({ type: "step", forward: false });
                  }}
                />
              </Tooltip>
              <Button
                type="primary"
                icon={
                  preview.playing ? <PauseOutlined /> : <PlayCircleOutlined />
                }
                onClick={() => {
                  void send({ type: "toggle_playback" });
                }}
              >
                {preview.playing ? "暂停" : "播放"}{" "}
                <span className="key-hint">空格</span>
              </Button>
              <Tooltip title="下一预览帧（→）">
                <Button
                  aria-label="下一预览帧"
                  icon={<StepForwardOutlined />}
                  disabled={preview.playing}
                  onClick={() => {
                    void send({ type: "step", forward: true });
                  }}
                />
              </Tooltip>
            </div>
            <span className="muted">分段代理预览</span>
          </div>
          <div className="range-controls">
            <div className="button-row">
              <Button
                disabled={!canMark}
                onClick={() => {
                  void send({ type: "mark", markIn: true });
                }}
              >
                标记入点 <kbd>I</kbd>
              </Button>
              <Button
                disabled={!canMark}
                onClick={() => {
                  void send({ type: "mark", markIn: false });
                }}
              >
                标记出点 <kbd>O</kbd>
              </Button>
              <span className="range-readout">
                {preview.splitIn === null
                  ? "未标记"
                  : duration(preview.splitIn, true)}{" "}
                <span>→</span>{" "}
                {preview.splitOut === null
                  ? "未标记"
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
              >
                清除入点
              </Button>
              <Button
                type="text"
                size="small"
                disabled={preview.splitOut === null}
                onClick={() => {
                  void send({ type: "clear_mark", markIn: false });
                }}
              >
                清除出点
              </Button>
              <Button
                type="text"
                size="small"
                disabled={preview.splitIn === null && preview.splitOut === null}
                onClick={() => {
                  void send({ type: "clear_range" });
                }}
              >
                清除范围
              </Button>
              {preview.canExport &&
                preview.splitIn !== null &&
                preview.splitOut !== null && (
                  <span className="muted">
                    选中 {(preview.splitOut - preview.splitIn).toFixed(3)} 秒
                  </span>
                )}
            </div>
            {preview.splitIn !== null &&
              preview.splitOut !== null &&
              preview.splitIn >= preview.splitOut && (
                <p className="inline-error">出点必须晚于入点</p>
              )}
            <div className="button-row">
              <Button
                icon={<ExportOutlined />}
                disabled={!preview.canExport || state.exporting}
                loading={state.exporting}
                onClick={() => {
                  void run(() => window.folder.exportRange());
                }}
              >
                导出选中范围…
              </Button>
              <Button
                disabled={!preview.canExport || state.exporting}
                onClick={() => {
                  void run(() => window.folder.exportRange());
                }}
              >
                分割视频
              </Button>
              <span className="muted export-caption">
                导出新 MP4 · 保留原文件
              </span>
            </div>
          </div>
        </div>
      )}
    </section>
  );
}
