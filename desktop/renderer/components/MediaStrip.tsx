import { useI18n } from "../i18n";
import React, { useLayoutEffect, useMemo, useRef, useState } from "react";
import { Button, Empty } from "antd";
import { LeftOutlined, RightOutlined } from "@ant-design/icons";
import type { AppState } from "../../shared/protocol";
import type { Send } from "../useBackend";
import { visibleMediaItems } from "../mediaTree";
import { revealStripItem, stripWidth, stripWindow, STRIP_STEP } from "../mediaStrip";
import { MediaRow } from "./Library";

interface Props {
  state: AppState;
  send: Send;
  thumbnails: Map<number, string | null>;
  requestThumbnail: (index: number) => void;
}

export function MediaStrip({ state, send, thumbnails, requestThumbnail }: Props) {
  const { t } = useI18n();
  const items = useMemo(() => visibleMediaItems(state.items, state.visibleIndices), [state.items, state.visibleIndices]);
  const position = items.findIndex((item) => item.index === state.selected);
  const scroll = useRef<HTMLDivElement>(null);
  const [viewport, setViewport] = useState({ width: 0, left: 0 });
  const [focusedIndex, setFocusedIndex] = useState<number | null>(null);
  useLayoutEffect(() => {
    const node = scroll.current;
    if (!node) return;
    const measure = () => setViewport({ width: Math.max(0, node.clientWidth - 16), left: node.scrollLeft });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  useLayoutEffect(() => {
    const node = scroll.current;
    if (!node) return;
    const width = Math.max(0, node.clientWidth - 16);
    node.scrollLeft = revealStripItem(position, items.length, width, node.scrollLeft);
    setViewport({ width, left: node.scrollLeft });
  }, [position, items.length, state.projectGeneration, viewport.width]);
  const window = stripWindow(items.length, viewport.width, viewport.left);
  const positions = Array.from({ length: window.end - window.start }, (_, index) => window.start + index);
  // A wheel/trackpad scroll must not unmount the button holding keyboard focus.
  const focusedPosition = focusedIndex === null ? -1 : items.findIndex((item) => item.index === focusedIndex);
  if (focusedPosition >= 0 && !positions.includes(focusedPosition)) positions.push(focusedPosition);
  positions.sort((a, b) => a - b);
  return <section className="media-strip panel" aria-label={t("素材串")}>
    <div className="strip-heading">
      <h2>{t("素材串")}</h2>
      <span className="muted">{position < 0 ? "—" : position + 1} / {items.length}</span>
      <Button type="text" size="small" aria-label={t("上一素材")} icon={<LeftOutlined />} disabled={!items.length} onClick={() => { void send({ type: "navigate", forward: false }); }} />
      <Button type="text" size="small" aria-label={t("下一素材")} icon={<RightOutlined />} disabled={!items.length} onClick={() => { void send({ type: "navigate", forward: true }); }} />
    </div>
    <div className="strip-scroll" ref={scroll} onScroll={(event) => {
      const node = event.currentTarget;
      setViewport({ width: Math.max(0, node.clientWidth - 16), left: node.scrollLeft });
    }} onBlurCapture={(event) => {
      if (!event.currentTarget.contains(event.relatedTarget)) setFocusedIndex(null);
    }}>
      {items.length ? <div className="strip-track" style={{ width: stripWidth(items.length) }}>
        {positions.map((position) => {
          const item = items[position];
          return <div className="strip-cell" key={item.index} style={{ left: position * STRIP_STEP }} onFocusCapture={() => setFocusedIndex(item.index)}>
            <MediaRow item={item} selected={state.selected === item.index} thumbnail={thumbnails.get(item.index)} depth={0} revealSelection={false}
              select={() => { void send({ type: "select", index: item.index }); }} requestThumbnail={requestThumbnail} />
          </div>;
        })}
      </div> : <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={t("暂无符合筛选的素材")} />}
    </div>
  </section>;
}
