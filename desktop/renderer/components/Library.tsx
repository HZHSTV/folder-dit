import { useI18n } from "../i18n";
import React, { useEffect, useMemo, useRef, useState } from "react";
import { Empty, Segmented } from "antd";
import {
  CaretDownOutlined,
  CaretRightOutlined,
  FileImageOutlined,
  FolderOutlined,
  PlayCircleOutlined,
  SoundOutlined,
} from "@ant-design/icons";
import type { AppState, MediaItem } from "../../shared/protocol";
import type { Send } from "../useBackend";
import { badgeDuration } from "../format";
import { MediaFilters } from "./MediaFilters";
import { buildMediaTree, mediaTreeRows, visibleMediaItems } from "../mediaTree";

interface RowProps {
  item: MediaItem;
  selected: boolean;
  thumbnail: string | null | undefined;
  depth: number;
  select: () => void;
  requestThumbnail: (index: number) => void;
  revealSelection?: boolean;
}

export function MediaRow({
  item,
  selected,
  thumbnail,
  depth,
  select,
  requestThumbnail,
  revealSelection = true,
}: RowProps) {
  const { t } = useI18n();
  const ref = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const node = ref.current;
    if (!node || thumbnail !== undefined) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          requestThumbnail(item.index);
          observer.disconnect();
        }
      },
      { rootMargin: "150px" },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, [item.index, thumbnail, requestThumbnail]);
  useEffect(() => {
    if (selected && revealSelection) ref.current?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [selected, revealSelection]);
  return (
    <button
      ref={ref}
      className={`media-row ${selected ? "selected" : ""}`}
      style={{ paddingLeft: 10 + depth * 10 }}
      onClick={select}
      title={item.path}
      aria-pressed={selected}
    >
      <span className="thumbnail">
        {thumbnail ? (
          <img src={thumbnail} alt="" draggable={false} />
        ) : item.mediaType === "video" ? (
          <PlayCircleOutlined />
        ) : item.mediaType === "audio" ? (
          <SoundOutlined />
        ) : (
          <FileImageOutlined />
        )}
        {item.mediaType === "video" && (
          <span className="duration-badge">{badgeDuration(item)}</span>
        )}
      </span>
      <span className="media-row-copy">
        <span className="media-name">{item.displayLabel || item.name}</span>
        <span className="media-path">{item.path}</span>
      </span>
      <span
        className={`marked-dot ${item.category.length ? "has-category" : ""}`}
        title={item.category.length ? t("已分类") : t("未分类")}
      />
    </button>
  );
}

interface Props {
  state: AppState;
  send: Send;
  thumbnails: Map<number, string | null>;
  requestThumbnail: (index: number) => void;
  isHost: boolean;
}

export function Library({ state, send, thumbnails, requestThumbnail, isHost }: Props) {
  const { t } = useI18n();
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const visible = useMemo(
    () => visibleMediaItems(state.items, state.visibleIndices),
    [state.items, state.visibleIndices],
  );
  const tree = useMemo(() => buildMediaTree(visible), [visible]);
  const selectedParents = state.items
    .find((item) => item.index === state.selected)
    ?.pathComponents.slice(0, -1)
    .join("/");

  useEffect(() => { setCollapsed(new Set()); }, [state.projectGeneration]);
  useEffect(() => {
    if (!selectedParents) return;
    const parts = selectedParents.split("/");
    setCollapsed((previous) => {
      const next = new Set(previous);
      for (let level = 1; level <= parts.length; level += 1)
        next.delete(parts.slice(0, level).join("/"));
      return next;
    });
  }, [selectedParents]);

  function row(item: MediaItem, depth: number) {
    return (
      <MediaRow
        key={item.index}
        item={item}
        selected={state.selected === item.index}
        thumbnail={thumbnails.get(item.index)}
        depth={depth}
        select={() => {
          void send({ type: "select", index: item.index });
        }}
        requestThumbnail={requestThumbnail}
      />
    );
  }
  return (
    <aside className="library panel">
      <div className="panel-heading">
        <h2>{t("素材管理")}{" "}
          <span className="count">
            {visible.length}
            <span> / {state.items.length}</span>
          </span>
        </h2>
      </div>
      <div className="library-filters">
        <Segmented
          disabled={!isHost}
          block
          value={state.preferences.fileView}
          options={[
            { label: t("目录树"), value: "tree" },
            { label: t("列表"), value: "list" },
          ]}
          onChange={(value) => {
            void send({ type: "file_view", value: value as "tree" | "list" });
          }}
        />
        <MediaFilters state={state} />
      </div>
      <div className="media-scroll" role="group" aria-label={t("项目素材")}>
        {visible.length ? (
          state.preferences.fileView === "tree" ? (
            mediaTreeRows(tree, collapsed).map((entry) =>
              entry.kind === "file" ? (
                row(entry.item, entry.depth)
              ) : (
                <button
                  key={`directory:${entry.directory.path}`}
                  className="directory-row"
                  style={{ paddingLeft: 8 + entry.depth * 10 }}
                  aria-expanded={!collapsed.has(entry.directory.path)}
                  onClick={() =>
                    setCollapsed((previous) => {
                      const next = new Set(previous);
                      if (next.has(entry.directory.path))
                        next.delete(entry.directory.path);
                      else next.add(entry.directory.path);
                      return next;
                    })
                  }
                >
                  {collapsed.has(entry.directory.path) ? (
                    <CaretRightOutlined />
                  ) : (
                    <CaretDownOutlined />
                  )}
                  <FolderOutlined />
                  <span>{entry.directory.name}</span>
                </button>
              ),
            )
          ) : (
            visible.map((item) => row(item, 0))
          )
        ) : (
          <Empty
            image={Empty.PRESENTED_IMAGE_SIMPLE}
            description={
              state.scanning
                ? t("正在扫描素材…")
                : state.items.length
                  ? t("没有符合筛选条件的素材")
                  : t("暂无素材")
            }
          />
        )}
      </div>
      <div className="library-footer">
        <span>
          <span className="marked-dot has-category" />{" "}{t("已分类")}</span>
        <span>{t("↑ ↓ 切换素材")}</span>
      </div>
    </aside>
  );
}
