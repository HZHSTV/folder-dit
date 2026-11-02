import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nProvider, resolveLocale, translate, translateBackend, useI18n } from '../renderer/i18n';

test('Auto uses the first supported browser language; explicit preferences override it', () => {
  assert.equal(resolveLocale('auto', ['fr-CA', 'en-GB', 'zh-CN']), 'en');
  assert.equal(resolveLocale('auto', ['de', 'zh-Hant-TW', 'en']), 'zh-CN');
  assert.equal(resolveLocale('auto', ['ZH_cn']), 'zh-CN');
  assert.equal(resolveLocale('auto', ['ja-JP']), 'en');
  assert.equal(resolveLocale('auto', []), 'en');
  assert.equal(resolveLocale('zh-CN', ['en-US']), 'zh-CN');
  assert.equal(resolveLocale('en', ['zh-CN']), 'en');
});

test('the controlled React provider switches rendered controls between both languages', () => {
  function Control() {
    const { t } = useI18n();
    return createElement('button', { 'aria-label': t('播放视频') }, t('播放'));
  }
  const render = (locale: 'zh-CN' | 'en') => renderToStaticMarkup(createElement(I18nProvider, { locale, children: createElement(Control) }));
  assert.equal(render('zh-CN'), '<button aria-label="播放视频">播放</button>');
  assert.equal(render('en'), '<button aria-label="Play video">Play</button>');
  assert.equal(render('zh-CN'), '<button aria-label="播放视频">播放</button>');
});

test('translation interpolation preserves literal user names, paths, braces, and dollar signs', () => {
  const name = '旅行/播放/{value1}/$&.mp4';
  assert.equal(translate('在 {value0} 下添加子标签', 'en', { value0: name }), `Add a child tag under ${name}`);
  assert.equal(translate('在 {value0} 下添加子标签', 'zh-CN', { value0: name }), `在 ${name} 下添加子标签`);
  assert.equal(translate('未登记的用户文本', 'en'), '未登记的用户文本');
  assert.equal(translate('选中 {seconds} 秒', 'en', { seconds: '1.250' }), 'Selected 1.250 s');
});

test('backend status templates translate only application text and retain original paths and labels', () => {
  assert.equal(translateBackend('扫描完成：12 个素材', 'en'), 'Scan complete: 12 media items');
  assert.equal(translateBackend('当前视频缓冲：第 3 段', 'en'), 'Current video buffer: chunk 3');
  assert.equal(translateBackend('项目播放速度已设为 1.5 倍', 'en'), 'Project playback speed set to 1.5×');
  assert.equal(translateBackend('已保存显示名称：不支持（原文件名未改变）', 'en'), 'Display name saved: 不支持 (source filename unchanged)');
  assert.equal(translateBackend('已导出选中范围：/媒体/不支持/$&.mp4（原视频未修改）', 'en'), 'Selected range exported: /媒体/不支持/$&.mp4 (source video unchanged)');
  assert.equal(translateBackend('闲时代理：视频_等待系统闲置.mov · 第 9 段', 'en'), 'Idle proxies: 视频_等待系统闲置.mov · chunk 9');
  assert.equal(translateBackend('项目设置读取失败：无法读取 config.json：permission denied', 'en'), 'Unable to read project settings: Unable to read config.json: permission denied');
  assert.equal(translateBackend('未识别的外部诊断：/媒体/不支持.mov', 'en'), '未识别的外部诊断：/媒体/不支持.mov');
  assert.equal(translateBackend('当前视频缓冲：第 3 段', 'zh-CN'), '当前视频缓冲：第 3 段');
});

test('every source-language translation key used by the browser interface has an English entry', async () => {
  const { readFile, readdir } = await import('node:fs/promises');
  const paths = [new URL('../renderer/App.tsx', import.meta.url)];
  const components = new URL('../renderer/components/', import.meta.url);
  for (const name of await readdir(components)) if (name.endsWith('.tsx')) paths.push(new URL(name, components));
  const { componentEnglish } = await import('../renderer/translations');
  const { appEnglish } = await import('../renderer/app-translations');
  const { workspaceEnglish } = await import('../renderer/workspace-translations');
  const entries = { ...componentEnglish, ...appEnglish, ...workspaceEnglish };
  const missing: string[] = [];
  for (const path of paths) {
    const source = await readFile(path, 'utf8');
    for (const match of source.matchAll(/\bt\(("(?:\\.|[^"\\])*")/g)) {
      const key = JSON.parse(match[1]) as string;
      if (/\p{Script=Han}/u.test(key) && !Object.hasOwn(entries, key)) missing.push(key);
    }
  }
  assert.deepEqual([...new Set(missing)], []);
});
