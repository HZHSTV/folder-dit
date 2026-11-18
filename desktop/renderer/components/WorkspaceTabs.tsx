import { useI18n } from "../i18n";

export type WorkspacePage = "tags" | "preview" | "map";

export function WorkspaceTabs({ active, disabled, isHost, onChange }: {
  active: WorkspacePage;
  disabled: boolean;
  isHost: boolean;
  onChange: (page: WorkspacePage) => void;
}) {
  const { t, locale } = useI18n();
  const pages: WorkspacePage[] = isHost ? ["tags", "preview", "map"] : ["preview", "map"];
  return <nav className="workspace-tabs" role="tablist" aria-label={t("工作区页面")}>
    {pages.map((page) => <button
      key={page} type="button" role="tab" id={`workspace-tab-${page}`}
      aria-controls={`workspace-page-${page}`} aria-selected={active === page}
      tabIndex={active === page ? 0 : -1} disabled={disabled}
      onClick={() => onChange(page)}
      onKeyDown={(event) => {
        let next: WorkspacePage;
        if (event.key === "ArrowLeft" || event.key === "ArrowRight") next = pages[(pages.indexOf(page) + (event.key === "ArrowLeft" ? pages.length - 1 : 1)) % pages.length];
        else if (event.key === "Home") next = pages[0];
        else if (event.key === "End") next = "map";
        else return;
        event.preventDefault();
        event.stopPropagation();
        onChange(next);
        event.currentTarget.parentElement?.querySelector<HTMLButtonElement>(`#workspace-tab-${next}`)?.focus();
      }}
    >{page === "tags" ? (locale === "en" ? "Tag Settings" : "标签设置") : page === "preview" ? t("预览") : t("视频地图")}</button>)}
  </nav>;
}
