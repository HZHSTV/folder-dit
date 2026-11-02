import { useI18n } from "../i18n";
import { useMemo } from "react";
import { Button, Empty } from "antd";
import { LeftOutlined, RightOutlined } from "@ant-design/icons";
import type { AppState } from "../../shared/protocol";
import type { Send } from "../useBackend";
import { visibleMediaItems } from "../mediaTree";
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
  return <section className="media-strip panel" aria-label={t("素材串")}>
    <div className="strip-heading">
      <h2>{t("素材串")}</h2>
      <span className="muted">{position < 0 ? "—" : position + 1} / {items.length}</span>
      <Button type="text" size="small" aria-label={t("上一素材")} icon={<LeftOutlined />} disabled={!items.length} onClick={() => { void send({ type: "navigate", forward: false }); }} />
      <Button type="text" size="small" aria-label={t("下一素材")} icon={<RightOutlined />} disabled={!items.length} onClick={() => { void send({ type: "navigate", forward: true }); }} />
    </div>
    <div className="strip-scroll">
      {items.length ? items.map((item) => <MediaRow key={item.index} item={item} selected={state.selected === item.index} thumbnail={thumbnails.get(item.index)} depth={0}
        select={() => { void send({ type: "select", index: item.index }); }} requestThumbnail={requestThumbnail} />) : <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={t("暂无符合筛选的素材")} />}
    </div>
  </section>;
}
