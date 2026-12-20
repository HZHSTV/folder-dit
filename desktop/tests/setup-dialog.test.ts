import assert from "node:assert/strict";
import test from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { AppState } from "../shared/protocol";
import { SetupContent, setupPanel } from "../renderer/components/SetupDialog";
import { I18nProvider, type Locale } from "../renderer/i18n";

const missing = {
  checking: false,
  platform: "macos",
  error: "ffmpeg 无法运行（/tools/原始.mp4）：not found\nffplay 无法运行（ffplay）：not found",
  packageManager: "brew",
  installCommand: "brew install ffmpeg",
} satisfies AppState["mediaTools"];

test("only the host sees the guide, including when tools are missing", () => {
  const first = { onboardingComplete: false, mediaTools: missing };
  assert.equal(setupPanel(true, null, "startup"), null);
  for (const request of ["startup", "pending-check", "guide", "tools"] as const) {
    assert.equal(setupPanel(false, first, request), null);
    assert.equal(setupPanel(false, { mediaTools: missing }, request), null);
  }
  assert.equal(setupPanel(true, first, "startup"), "guide");
  assert.equal(setupPanel(true, first, null), null);
  assert.equal(setupPanel(true, { ...first, onboardingComplete: true }, "startup"), "tools");
  const ready = { onboardingComplete: true, mediaTools: { ...missing, error: null } };
  assert.equal(setupPanel(true, ready, "startup"), null);
  assert.equal(setupPanel(true, ready, "guide"), "guide");
  assert.equal(setupPanel(true, ready, "tools"), "tools");
});

test("skipping during startup still surfaces a late failure, and manual rechecks keep the panel", () => {
  const checking = { onboardingComplete: false, mediaTools: { ...missing, checking: true } };
  assert.equal(setupPanel(true, checking, "startup"), "guide");
  assert.equal(setupPanel(true, checking, "pending-check"), null);
  const failed = { onboardingComplete: true, mediaTools: missing };
  assert.equal(setupPanel(true, failed, "pending-check"), "tools");
  assert.equal(setupPanel(true, failed, null), null);
  assert.equal(setupPanel(true, { ...checking, onboardingComplete: true }, "tools"), "tools");
});

function render(tools: AppState["mediaTools"], guide = true, locale: Locale = "en") {
  return renderToStaticMarkup(createElement(I18nProvider, {
    locale, children: createElement(SetupContent, { tools, guide, busy: false, onChoose() {}, onRecheck() {}, onInstall() {} }),
  }));
}

test("the bilingual guide explains the workflow and distinguishes checking from ready", () => {
  const ready = { ...missing, error: null };
  const guide = render(ready);
  assert.match(guide, /Preview and press Space/);
  assert.match(guide, /Tag Settings.*Video Map/);
  assert.match(guide, /FFmpeg is ready/);
  assert.doesNotMatch(guide, /Copy command|install-ffmpeg/);
  assert.match(render(ready, true, "zh-CN"), /标签设置.*视频地图/);
  const checking = render({ ...missing, checking: true });
  assert.match(checking, /Checking FFmpeg/);
  assert.doesNotMatch(checking, /FFmpeg is ready|Copy command/);
});

test("the install panel uses the host's command and links to official downloads without a referrer", () => {
  const brew = render(missing);
  assert.match(brew, /Install with Homebrew/);
  assert.match(brew, /command in Terminal/);
  assert.match(brew, /<code>brew install ffmpeg<\/code>/);
  assert.match(brew, /ffmpeg could not run \(\/tools\/原始.mp4\).*\nffplay could not run \(ffplay\)/);
  assert.match(brew, /href="\/install-ffmpeg.sh"/);
  const installCommand = "winget install --id BtbN.FFmpeg.GPL --exact --source winget --architecture arm64";
  const windows = render({ ...missing, platform: "windows", packageManager: "winget", installCommand }, false);
  assert.match(windows, /Install with WinGet/);
  assert.match(windows, /command in PowerShell/);
  assert.ok(windows.includes(`<code>${installCommand}</code>`));
  assert.match(windows, /href="\/install-ffmpeg.ps1"/);
  for (const text of [windows, brew]) {
    assert.match(text, /Copy command/);
    assert.match(text, /Recheck/);
    assert.match(text, /Choose ffmpeg…/);
    assert.match(text, /href="https:\/\/ffmpeg.org\/download.html" target="_blank" rel="noopener noreferrer"/);
  }
});

test("installation and retry show progress without offering another install", () => {
  for (const installStatus of ["installing", "retrying"] as const) {
    const text = render({ ...missing, checking: true, installStatus });
    assert.match(text, installStatus === "installing" ? /Installing FFmpeg/ : /retrying FFmpeg installation/);
    assert.doesNotMatch(text, /Install with|Copy command|FFmpeg is ready/);
  }
});

test("the first failure offers manager-specific retry, then the owner can review a local log", () => {
  for (const packageManager of ["brew", "winget"] as const) {
    const tools = { ...missing, packageManager, platform: packageManager === "brew" ? "macos" : "windows" };
    const retry = packageManager === "brew" ? /Update Homebrew &amp; retry/ : /Refresh WinGet source &amp; retry/;
    const failed = render({ ...tools, installStatus: "failed", installLog: "First package manager attempt failed" });
    assert.match(failed, retry);
    assert.match(failed, /<details>.*First package manager attempt failed/);
    assert.doesNotMatch(failed, /Copy error log/);
    const support = render({ ...tools, installStatus: "support", installLog: "Local file <example> & path" });
    assert.match(support, /Tag Settings.*Video Map/);
    assert.match(support, retry);
    assert.match(support, /remove private details.*never sends the log automatically/);
    assert.match(support, /<textarea[^>]*aria-label="Error log"[^>]*>Local file &lt;example&gt; &amp; path<\/textarea>/);
    assert.match(support, /Copy error log/);
    assert.doesNotMatch(support, /mailto:|readonly/i);
  }
});

test("invalid settings ask for repair instead of an unnecessary installation", () => {
  const text = render({ ...missing, installStatus: "configuration" });
  assert.match(text, /Repair media-tools.json.*Recheck/);
  assert.doesNotMatch(text, /Install with|Copy command|install-ffmpeg/);
});

test("MacPorts uses a manual Terminal command and never offers in-app elevation", () => {
  const tools = { ...missing, packageManager: "port", installCommand: "sudo port install ffmpeg" } as const;
  for (const installStatus of ["idle", "failed", "support"] as const) {
    const text = render({ ...tools, installStatus });
    assert.match(text, /<code>sudo port install ffmpeg<\/code>/);
    assert.match(text, /Terminal/);
    assert.match(text, /Copy command/);
    assert.match(text, /Recheck/);
    assert.match(text, /Official FFmpeg downloads/);
    assert.doesNotMatch(text, /Install with|&amp; retry|WinGet|PowerShell/);
    if (installStatus === "idle") assert.doesNotMatch(text, /selfupdate/);
    else assert.match(text, /sudo port selfupdate.*MacPorts install command again/);
    if (installStatus === "support") assert.match(text, /Copy error log/);
  }
});

test("missing package managers get host-specific instructions and official links before FFmpeg setup", () => {
  for (const platform of ["linux", "macos", "windows"]) {
    const text = render({ ...missing, platform, packageManager: null, installCommand: null });
    assert.match(text, /click Recheck/);
    assert.match(text, /Choose ffmpeg…/);
    assert.match(text, /Official FFmpeg downloads/);
    assert.doesNotMatch(text, /Copy command|<code>/);
    if (platform === "linux") {
      assert.match(text, /distribution’s package manager.*ffmpeg, ffprobe and ffplay/);
      assert.doesNotMatch(text, /install-ffmpeg|Homebrew|MacPorts|PowerShell|WinGet/);
    } else if (platform === "macos") {
      assert.match(text, /First install Homebrew or MacPorts/);
      assert.match(text, /href="https:\/\/brew.sh\/" target="_blank" rel="noopener noreferrer"/);
      assert.match(text, /href="https:\/\/www.macports.org\/install.php" target="_blank" rel="noopener noreferrer"/);
      assert.doesNotMatch(text, /WinGet|apps.microsoft.com/);
    } else {
      assert.match(text, /Install or update Microsoft App Installer to get WinGet/);
      assert.match(text, /href="https:\/\/apps.microsoft.com\/detail\/9nblggh4nns1" target="_blank" rel="noopener noreferrer"/);
      assert.doesNotMatch(text, /Homebrew|MacPorts/);
    }
    const support = render({ ...missing, platform, packageManager: null, installCommand: null, installStatus: "support" });
    assert.match(support, /Copy error log/);
    assert.match(support, /Official FFmpeg downloads/);
    assert.doesNotMatch(support, /&amp; retry/);
  }
});

test("Windows setup handles the WinGet build boundary and unknown versions", () => {
  const tools = { ...missing, platform: "windows", packageManager: null, installCommand: null };
  const old = render({ ...tools, windowsBuild: 17762 });
  assert.match(old, /WinGet requires Windows 10 version 1809 \(build 17763\).*Upgrade Windows first.*Recheck/);
  assert.match(old, /href="https:\/\/www.microsoft.com\/software-download\/windows11"/);
  assert.doesNotMatch(old, /App Installer|apps.microsoft.com/);
  assert.match(old, /Official FFmpeg downloads/);
  assert.match(old, /Choose ffmpeg…/);
  for (const windowsBuild of [17763, 26100]) {
    const current = render({ ...tools, windowsBuild });
    assert.match(current, /Install or update Microsoft App Installer/);
    assert.doesNotMatch(current, /17763|Windows upgrade options/);
  }
  for (const windowsBuild of [undefined, null]) {
    const unknown = render({ ...tools, windowsBuild });
    assert.match(unknown, /If your PC runs.*17763.*upgrade Windows.*Install or update Microsoft App Installer/);
  }
});
