import { useEffect, useMemo, useRef, useState } from "react";
import { Button, Tooltip } from "antd";
import { LeftOutlined, RightOutlined } from "@ant-design/icons";
import type { AppState } from "../../shared/protocol";
import type { Send } from "../useBackend";
import { duration } from "../format";
import { useI18n } from "../i18n";
type TapeScope = { revision: string; generation: number };

/** Tape coordinates are provided by Rust; scrubs carry the exact tape revision
 * so filtering or late metadata cannot silently redirect a seek to another file. */
export function SourceTapeTimeline({ state, send, active: visible }: { state: AppState; send: Send; active: boolean }) {
  const { t } = useI18n();
  const tape = state.sourceTape;
  const [scrub, setScrub] = useState<number | null>(null);
  const gesture = useRef<TapeScope | null>(null);
  const items = useMemo(() => new Map(state.items.map((item) => [item.index, item])), [state.items]);
  const hasPosition = scrub !== null || tape.seconds !== null;
  const position = scrub ?? tape.seconds ?? 0;
  const total = tape.duration;
  const active = tape.segments.find((segment) => segment.index === state.selected);
  const current = tape.segments.findIndex((segment) => segment.index === state.selected);
  const hovered = tape.segments.find((segment) => position >= segment.start && position < segment.start + segment.duration)
    ?? tape.segments.at(-1);
  const currentItem = hasPosition && hovered ? items.get(hovered.index) : undefined;
  const name = currentItem?.displayLabel || currentItem?.name || "";
  const percent = (seconds: number) => `${Math.max(0, Math.min(100, (seconds / (total || 1)) * 100))}%`;
  useEffect(() => { setScrub(null); gesture.current = null; }, [state.projectGeneration, tape.revision, visible]);
  function beginGesture() {
    if (visible) gesture.current = { revision: tape.revision, generation: state.projectGeneration };
  }
  function commit(seconds: number, started: TapeScope | null = null) {
    setScrub(null);
    if (!visible || (started && (started.generation !== state.projectGeneration || started.revision !== tape.revision))) return;
    if (total > 0) void send({ type: "source_tape_seek", seconds, revision: started?.revision ?? tape.revision });
  }
  function commitGesture(seconds: number) {
    if (gesture.current) commit(seconds, gesture.current);
    gesture.current = null;
  }
  return <div className="timeline-block source-tape-block">
    <div className="tape-heading">
      <span>{t("源磁带")}</span>
      <span className="muted">{tape.segments.length === 1 ? t("1 个视频") : t("{count} 个视频", { count: tape.segments.length })}</span>
      <Tooltip title={t("上一片段")}><Button size="small" type="text" aria-label={t("上一片段")} icon={<LeftOutlined />}
        disabled={current <= 0} onClick={() => commit(tape.segments[current - 1]!.start)} /></Tooltip>
      <Tooltip title={t("下一片段")}><Button size="small" type="text" aria-label={t("下一片段")} icon={<RightOutlined />}
        disabled={!tape.segments.length || current >= tape.segments.length - 1}
        onClick={() => commit(tape.segments[current + 1]!.start)} /></Tooltip>
    </div>
    <div className={`timeline source-tape-track ${!total ? "disabled" : ""}`}>
      <div className="tape-segments" aria-hidden="true">
        {tape.segments.map((segment, index) => {
          const item = items.get(segment.index);
          return <div key={segment.index} className={`tape-segment ${state.selected === segment.index ? "active" : ""}`}
            style={{ left: percent(segment.start), width: percent(segment.duration) }}>
            <span>{index + 1} · {item?.displayLabel || item?.name}</span>
          </div>;
        })}
      </div>
      {active && state.preview.splitIn !== null && state.preview.splitOut !== null &&
        <div className="range-band" style={{ left: percent(active.start + state.preview.splitIn), width: percent(state.preview.splitOut - state.preview.splitIn) }} />}
      <div className="buffer-track">
        {active && state.preview.bufferedRanges.map(([start, end]) =>
          <span key={start} style={{ left: percent(active.start + start), width: percent(Math.min(active.duration, end) - start) }} />)}
      </div>
      {active && state.preview.splitIn !== null && <span className="range-bracket in" style={{ left: percent(active.start + state.preview.splitIn) }} />}
      {active && state.preview.splitOut !== null && <span className="range-bracket out" style={{ left: percent(active.start + state.preview.splitOut) }} />}
      {hasPosition && <span className="playhead" style={{ left: percent(position) }} />}
      <input type="range" data-timeline="true" className="timeline-input"
        aria-label={t("源磁带时间线")} aria-valuetext={`${duration(position, true)} · ${name}`}
        min={0} max={total || 1} step={1 / 24} value={Math.max(0, Math.min(total, position))} disabled={!visible || !total}
        onPointerDown={beginGesture}
        onKeyDown={(event) => { if (["Home", "End", "PageUp", "PageDown"].includes(event.key)) beginGesture(); }}
        onChange={(event) => { if (visible) setScrub(Number(event.target.value)); }}
        onPointerUp={(event) => commitGesture(Number(event.currentTarget.value))}
        onPointerCancel={() => { setScrub(null); gesture.current = null; }}
        onBlur={() => { if (scrub !== null) commitGesture(scrub); gesture.current = null; }}
        onKeyUp={(event) => {
          if (["Home", "End", "PageUp", "PageDown"].includes(event.key)) commitGesture(Number(event.currentTarget.value));
        }} />
    </div>
    <div className="time-readouts tape-readouts">
      <span className="timecode">{duration(hasPosition ? position : null, true)}</span>
      <span className="tape-current" title={currentItem?.path}>{name || t("选择磁带中的视频")}</span>
      <span className="timecode muted">{duration(total, true)}</span>
    </div>
    {tape.excludedCount > 0 && <p className="tape-note muted">{t("{count} 个非视频或时长不可用的素材未加入磁带", { count: tape.excludedCount })}</p>}
  </div>;
}
