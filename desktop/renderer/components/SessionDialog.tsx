import { useI18n } from "../i18n";
import { useEffect, useState } from "react";
import { Alert, Button, Input, Modal, Typography } from "antd";
import { NamedSelect } from "./NamedSelect";
import type { BrowserSession } from "../../shared/protocol";
import type { Run } from "../useBackend";

export function useBrowserSession(run: Run) {
  const [session, setSession] = useState<BrowserSession | null>(null);
  useEffect(() => {
    let active = true;
    const off = window.folder.onSession((next) => { if (active) setSession(next); });
    void run(async () => { const next = await window.folder.getSession(); if (active) setSession(next); });
    return () => { active = false; off(); };
  }, [run]);
  return session;
}

export function SessionDialog({ session, open, close, run, projectReady }: {
  session: BrowserSession | null; open: boolean; close: () => void; run: Run; projectReady: boolean;
}) {
  const { t } = useI18n();
  const [address, setAddress] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => { if (open) setAddress(session?.addresses[0] ?? ""); }, [open, session?.addresses.join(",")]);
  const host = session?.role === "host";
  async function changeSharing(enabled: boolean) {
    setBusy(true);
    try { await run(async () => { await window.folder.setSharing(enabled, enabled ? address : undefined); }); }
    finally { setBusy(false); }
  }
  return <Modal title={t("局域网协作")} open={open} onCancel={close} footer={<Button onClick={close}>{t("关闭")}</Button>}>
    <div className="settings-form">
      <Alert type="info" showIcon title={host ? t("此电脑作为项目主机") : t("已加入主机的共享工作台")}
        description={t("所有成员共享素材选择、播放位置、筛选和分类结果。预览使用主机生成的代理，成员无需生成代理或安装 FFmpeg。音频在主机播放；媒体与数据库保存在主机。")} />
      <p>{t("成员可以预览、分类、生成显示名称。移动文件、回收站、导入导出及设置由主机操作。")}</p>
      {host && <>
        <p>{t("仅在可信任的局域网使用。邀请链接具有编辑权限，请只发给协作者。关闭共享会立即撤销当前链接；再次开启会生成新链接。")}</p>
        {!session?.sharing && <label className="setting-row"><span>{t("本机局域网地址")}</span>
          {session?.addresses.length ? <NamedSelect aria-label={t("本机局域网地址")} value={address} onChange={setAddress} options={session.addresses.map((value) => ({ value, label: value }))} /> :
            <Input aria-label={t("本机局域网地址")} placeholder={t("例如 192.168.1.10")} value={address} onChange={(event) => setAddress(event.target.value)} />}
        </label>}
        {session?.sharing && session.inviteUrl && <div className="invite-link"><span className="muted">{t("让同一网络中的同事在浏览器打开：")}</span><Typography.Paragraph copyable={{ text: session.inviteUrl }}>{session.inviteUrl}</Typography.Paragraph></div>}
        <Button type={session?.sharing ? "default" : "primary"} danger={session?.sharing} loading={busy} disabled={!session?.sharing && (!projectReady || !address.trim())}
          onClick={() => { void changeSharing(!session?.sharing); }}>{session?.sharing ? t("关闭共享并撤销邀请") : t("开启局域网共享")}</Button>
        <p className="muted">{t("无需互联网或云服务。如连接失败，请检查两台电脑是否在同一网络，以及主机防火墙是否允许 Folder DIT 的局域网连接。")}</p>
      </>}
    </div>
  </Modal>;
}
