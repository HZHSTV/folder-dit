import React, { useMemo } from "react";
import { describeSearch } from "../searchChips";
import { useI18n } from "../i18n";

/** Compact in-field presentation; the native input takes over for text editing. */
export function SearchChips({ query, disabled, invalid, onEdit }: {
  query: string;
  disabled: boolean;
  invalid: boolean;
  onEdit: (start: number, end: number) => void;
}) {
  const { t } = useI18n();
  const chips = useMemo(() => describeSearch(query), [query]);
  if (!chips.length) return null;
  return <div className="search-chips" role="group" aria-label={t("搜索条件预览")}
    data-invalid={invalid || undefined} onKeyDown={(event) => event.stopPropagation()}
    onClick={(event) => { if (event.target === event.currentTarget) onEdit(query.length, query.length); }}>
    {chips.map((chip, index) => chip.implicit
      ? <button key={`implicit-${index}`} type="button" disabled={disabled}
          className="search-chip search-chip-operator search-chip-implicit"
          title={t("省略的 AND")} aria-label={t("省略的 AND")}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => onEdit(chip.start, chip.end)}>{chip.value}</button>
      : <button key={`${chip.start}-${chip.end}-${index}`} type="button" disabled={disabled}
          className={`search-chip search-chip-${chip.kind}`}
          title={t("点击编辑：{value}", { value: chip.raw })}
          aria-label={t("编辑搜索片段：{value}", { value: chip.raw })}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => onEdit(chip.start, chip.end)}>
          {chip.labelKey && <span className="search-chip-label">{t(chip.labelKey)}</span>}
          <span className="search-chip-value">{chip.valueKey ? t(chip.valueKey) : chip.value}</span>
          {chip.kind === "draft" && <span className="search-chip-draft-mark">{t("未完成")}</span>}
        </button>)}
  </div>;
}
