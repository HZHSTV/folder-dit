import { useI18n } from "../i18n";

export type WorkspacePage = "preview" | "map";

export function WorkspaceTabs({ active, disabled, onChange }: {
  active: WorkspacePage;
  disabled: boolean;
  onChange: (page: WorkspacePage) => void;
}) {
  const { t } = useI18n();
  return <nav className="workspace-tabs" role="tablist" aria-label={t("工作区页面")}>
    {([['preview', t("预览")], ['map', t("视频地图")]] as const).map(([page, label]) => <button
      key={page} type="button" role="tab" id={`workspace-tab-${page}`}
      aria-controls={`workspace-page-${page}`} aria-selected={active === page}
      tabIndex={active === page ? 0 : -1} disabled={disabled}
      onClick={() => onChange(page)}
      onKeyDown={(event) => {
        let next: WorkspacePage;
        if (event.key === "ArrowLeft" || event.key === "ArrowRight") next = page === "preview" ? "map" : "preview";
        else if (event.key === "Home") next = "preview";
        else if (event.key === "End") next = "map";
        else return;
        event.preventDefault();
        event.stopPropagation();
        onChange(next);
        event.currentTarget.parentElement?.querySelector<HTMLButtonElement>(`#workspace-tab-${next}`)?.focus();
      }}
    >{label}</button>)}
  </nav>;
}
