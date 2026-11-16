import { useI18n, translateBackend } from "../i18n";
import { useEffect, useState } from "react";
import { Button, Empty, Input, Tooltip } from "antd";
import { DeleteOutlined, EditOutlined } from "@ant-design/icons";
import type { AppState, MediaItem, TagTree } from "../../shared/protocol";
import type { Send } from "../useBackend";
import { duration, size, sortedRules, tagPath, validDate } from "../format";

interface Props {
  state: AppState;
  item: MediaItem | undefined;
  send: Send;
  mode: "classification" | "information";
  isHost: boolean;
  activeDimension?: TagTree;
  setActiveDimension?: (id: TagTree) => void;
}

export function Details({ state, item, send, mode, isHost, activeDimension = "category", setActiveDimension }: Props) {
  const { t, locale } = useI18n();
  const savedDate = item?.manualDate || "";
  const [manualDate, setManualDate] = useState(savedDate);
  const [dateBase, setDateBase] = useState(savedDate);
  const dateDirty = manualDate !== dateBase;
  const dateConflict = dateDirty && dateBase !== savedDate && manualDate !== savedDate;
  useEffect(() => {
    // Keep an untouched field current across collaborators; retain an unsaved
    // draft on conflict and require explicitly reloading before overwriting it.
    if (!dateDirty || manualDate === savedDate) {
      setManualDate(savedDate);
      setDateBase(savedDate);
    }
  }, [savedDate, dateDirty, manualDate]);
  const tagReady = Boolean(state.projectRoot && !state.tagError);
  const classification = mode === "classification";
  if (!item)
    return (
      <aside className={`details-panel panel ${mode}-panel`}>
        <div className="panel-heading">
          <h2>{classification ? t("分类操作区") : t("素材信息")}</h2>
        </div>
        <Empty
          image={Empty.PRESENTED_IMAGE_SIMPLE}
          description={t("尚未选择素材")}
        />
      </aside>
    );
  const types = {
    video: t("视频"),
    image: t("图片"),
    audio: t("音频"),
    unknown: t("未知"),
  };
  function tagGroup(tree: TagTree, title: string) {
    if (!item) return null;
    const marked = item.assignments[tree] ?? [];
    const endpoint = marked.at(-1);
    const rules = sortedRules(state.rules, tree);
    return (
      <section className="tag-group" key={tree}>
        <div className="section-label">
          <h3>{title}</h3>
          <Button
            type="text"
            size="small"
            disabled={!marked.length || !tagReady}
            onClick={() => {
              void send({ type: "clear_tag", tree });
            }}
          >{t("清除")}</Button>
        </div>
        <p className="applied-tag">
          {endpoint !== undefined ? tagPath(endpoint, state.rules) : t("未标记")}
        </p>
        <div className="tag-choices">
          {rules.length ? (
            rules.map((rule) => (
              <Button
                key={rule.id}
                block
                type={endpoint === rule.id ? "primary" : "default"}
                aria-pressed={endpoint === rule.id}
                disabled={!tagReady}
                title={tagPath(rule.id, state.rules)}
                onClick={() => {
                  void send({ type: "apply_tag", id: rule.id });
                }}
              >
                <span
                  className="tag-choice-name"
                  style={{
                    paddingLeft:
                      Math.max(
                        0,
                        tagPath(rule.id, state.rules).split(" / ").length - 1,
                      ) * 12,
                  }}
                >
                  {endpoint === rule.id && <span aria-hidden="true">✓ </span>}{rule.name}
                </span>
                {rule.shortcut && <kbd>{rule.shortcut}</kbd>}
              </Button>
            ))
          ) : (
            <span className="muted">{t("在“标签规则”中添加标签")}</span>
          )}
        </div>
      </section>
    );
  }
  return (
    <aside className={`details-panel panel ${mode}-panel`}>
      <div className="panel-heading">
        <h2>{classification ? t("分类操作区") : t("素材信息")}</h2>
      </div>
      <div className="details-scroll">
        {classification && <div className="classification-groups"><div className="dimension-strip" role="tablist" aria-label={locale === "en" ? "Dimensions" : "维度"}>
            {state.dimensions.map((dimension) => <Button key={dimension.id} role="tab" aria-selected={dimension.id === activeDimension} type={dimension.id === activeDimension ? "primary" : "default"} onClick={() => setActiveDimension?.(dimension.id)}>
              {dimension.name}<small>{item.assignments[dimension.id]?.length ? tagPath(item.assignments[dimension.id]!.at(-1)!, state.rules) : t("未标记")}</small>
            </Button>)}
          </div>
          {tagGroup(activeDimension, state.dimensions.find((d) => d.id === activeDimension)?.name ?? "")}</div>}
        {!classification && <details className="metadata-disclosure"><summary>{t("素材信息与拍摄参数")}<span className="muted">{t("点击展开")}</span></summary>
        <div className="section-label metadata-heading">
          <h3>{t("素材信息")}</h3>
          <span className="media-kind">{types[item.mediaType]}</span>
        </div>
        <dl className="metadata">
          <dt>{t("磁盘文件")}</dt>
          <dd className="source-path" title={item.path}>
            {item.path}
          </dd>
          <dt>{t("显示名称")}</dt>
          <dd>{item.displayLabel || <span className="muted">{t("未设置")}</span>}</dd>
          <dt>{t("大小")}</dt>
          <dd>{size(item.bytes)}</dd>
          {item.mediaType === "video" && (
            <>
              <dt>{t("时长")}</dt>
              <dd>
                {item.durationState === "loading"
                  ? t("正在读取…")
                  : duration(item.duration, true)}
              </dd>
            </>
          )}
          <dt>{t("状态")}</dt>
          <dd>{translateBackend(item.status, locale)}</dd>
          {(item.mediaType === "video" || item.mediaType === "image") && (
            <>
              <dt>{t("分辨率")}</dt>
              <dd>
                {item.width && item.height
                  ? `${item.width} × ${item.height}`
                  : t("未知")}
              </dd>
            </>
          )}
          {item.mediaType === "video" && (
            <>
              <dt>{t("视频编码")}</dt>
              <dd>{item.videoCodec || t("未知")}</dd>
              <dt>{t("帧率")}</dt>
              <dd>{item.frameRate !== null && Number.isFinite(item.frameRate) && item.frameRate > 0
                ? `${Number(item.frameRate.toFixed(3))} fps` : t("未知")}</dd>
            </>
          )}
          {(item.mediaType === "video" || item.mediaType === "audio") && (
            <>
              <dt>{t("音频")}</dt>
              <dd>
                {item.hasAudio === false
                  ? t("无音频")
                  : item.audioCodec || (item.hasAudio ? t("有音频") : t("未知"))}
              </dd>
            </>
          )}
          <dt>{t("拍摄时间（本地）")}</dt>
          <dd>{(item.captureTime?.replace(/（原始值，无有效时区）$/, locale === "en" ? " (original value; no valid timezone)" : "（原始值，无有效时区）")) || <span className="muted">{t("未读取到")}</span>}</dd>
          <dt>{t("名称日期")}</dt>
          <dd>
            {item.automaticDate || item.manualDate || (
              <span className="muted">{t("未设置")}</span>
            )}
          </dd>
        </dl>
        {item.error && <p className="inline-error">{t("媒体分析：")}{translateBackend(item.error, locale)}</p>}
        </details>}
        {!classification && <>
        <div className="selected-source"><span className="muted">{t("磁盘文件")}</span><span title={item.path}>{item.path}</span></div>
        <div className="label-actions">
          <Tooltip title={(locale === "en" ? "Save a display name; the source filename is preserved" : "保存显示名称，保留原文件名")}>
            <Button
              block
              icon={<EditOutlined />}
              disabled={!tagReady}
              onClick={() => {
                void send({ type: "generate_label" });
              }}
            >{t("生成名称")}{" "}<kbd>{navigator.platform.includes("Mac") ? "⌘R" : "Ctrl+R"}</kbd>
            </Button>
          </Tooltip>
          <Button
            block
            disabled={!tagReady || !item.displayLabel}
            onClick={() => {
              void send({ type: "clear_label" });
            }}
          >{t("清除显示名称")}</Button>
        </div>
        {!item.automaticDate && (
          <div className="manual-date">
            <label htmlFor="manual-date">{t("手动日期")}</label>
            <div className="button-row">
              <Input
                id="manual-date"
                placeholder="YYYYMMDD"
                value={manualDate}
                onChange={(event) => setManualDate(event.target.value)}
                status={
                  manualDate && !validDate(manualDate) ? "error" : undefined
                }
              />
              <Button
                disabled={
                  !tagReady || dateConflict || Boolean(manualDate && !validDate(manualDate))
                }
                onClick={() => {
                  void send({ type: "manual_date", value: manualDate });
                }}
              >{t("保存")}</Button>
            </div>
            {dateConflict && <p className="inline-error">{t("日期已由其他成员更新。")}<Button type="link" size="small" onClick={() => { setManualDate(savedDate); setDateBase(savedDate); }}>{t("重新载入日期")}</Button>
            </p>}
            {manualDate && !validDate(manualDate) && (
              <p className="inline-error">{t("请输入有效的 YYYYMMDD 日期")}</p>
            )}
          </div>
        )}
        {isHost && <div className="trash-action">
          <Button
            block
            danger
            icon={<DeleteOutlined />}
            onClick={() => {
              void send({ type: "trash" });
            }}
          >{t("移入回收站")}{" "}<kbd>{navigator.platform.includes("Mac") ? "⌘D" : "Ctrl+D"}</kbd>
          </Button>
        </div>}
        </>}
      </div>
    </aside>
  );
}
