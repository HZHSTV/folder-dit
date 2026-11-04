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

test('prototype-name messages remain literal instead of resolving inherited catalog properties', () => {
  for (const value of Object.getOwnPropertyNames(Object.prototype)) {
    assert.equal(translate(value, 'en'), value, `UI key ${value}`);
    assert.equal(translate(value, 'zh-CN'), value);
    assert.equal(translateBackend(value, 'en'), value, `Backend diagnostic ${value}`);
    assert.equal(translateBackend(value, 'zh-CN'), value);
    // A recognized error wrapper may contain an unknown external diagnostic.
    assert.equal(translateBackend(`导出失败：${value}`, 'en'), `Export failed: ${value}`);
    assert.equal(translateBackend(`项目设置读取失败：${value}`, 'en'), `Unable to read project settings: ${value}`);
    // Opaque status captures and user-provided names must also remain literal.
    assert.equal(translateBackend(`闲时代理：${value}`, 'en'), `Idle proxies: ${value}`);
    assert.equal(translateBackend(`已保存显示名称：${value}（原文件名未改变）`, 'en'), `Display name saved: ${value} (source filename unchanged)`);
  }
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

test('scan notices translate their templates while paths and external errors remain literal', () => {
  const path = '/素材/不支持/{value}/$&\nclip.mp4';
  const error = '不支持：permission denied ($&)';
  const notices = [
    [`无法读取 ${path} 中的目录项：${error}`, `Unable to read a directory entry in ${path}: ${error}`],
    [`无法读取 ${path} 的属性：${error}`, `Unable to read attributes for ${path}: ${error}`],
    [`无效的素材相对路径：${path}`, `Invalid relative media path: ${path}`],
    [`${path}：扫描中出现重复路径；保留已有素材记录`, `${path}: Duplicate path found during scanning; existing media record preserved`],
    [`${path}：读取素材首段失败：${error}；保留已有素材记录`, `${path}: Unable to read the initial media chunk: ${error}; existing media record preserved`],
  ];
  for (const [source, expected] of notices) {
    assert.equal(translateBackend(source, 'en'), expected);
    assert.equal(translateBackend(`扫描完成：2 个素材；1 条提示：${source}`, 'en'), `Scan complete: 2 media items; 1 notices: ${expected}`);
    assert.equal(translateBackend(source, 'zh-CN'), source);
    if (source.startsWith('无法读取') || source.startsWith('无效的素材')) {
      assert.equal(translateBackend(`external diagnostic: ${source}`, 'en'), `external diagnostic: ${source}`);
    }
  }
});

test('tag shortcut statuses retain literal shortcuts and tag paths', () => {
  assert.equal(translateBackend('请先打开项目，再使用标记快捷键', 'en'), 'Open a project before using tag shortcuts');
  assert.equal(translateBackend('请先选择一个素材，再使用标记快捷键', 'en'), 'Select media before using tag shortcuts');
  assert.equal(translateBackend('快捷键 Ctrl+Shift+1 已被其他标签使用', 'en'), 'Shortcut Ctrl+Shift+1 is already assigned to another tag');
  assert.equal(translateBackend('请先选择上级标签：不支持 / $&', 'en'), 'Select the parent tag first: 不支持 / $&');
});

test('organization reports translate known first failures without changing source paths or diagnostics', () => {
  const path = '素材/目录整理已取消：源素材已变化/{value}/$&\nclip.mp4';
  const reason = '源素材已变化，请刷新项目后重新生成计划';
  const translatedReason = 'The source media changed; refresh the project and generate a new plan';
  const diagnostic = `external diagnostic: ${path}：不支持：permission denied ($&)`;
  const failures = [
    [reason, translatedReason],
    [`${path}：${reason}`, `${path}: ${translatedReason}`],
    [`${path}：源素材指向项目目录外`, `${path}: The source points outside the project folder`],
    [`目标目录不可写：${path}`, `Destination folder is not writable: ${path}`],
    [diagnostic, diagnostic],
    ['', ''],
  ];
  for (const [status, translatedStatus] of [['目录整理完成', 'Organization complete'], ['目录整理已取消', 'Organization cancelled']]) {
    for (const [failure, expectedFailure] of failures) {
      const source = `${status}：移动 2 个，失败 1 个；已完成的移动和标签已保留${failure ? `；首个问题：${failure}` : ''}`;
      const expected = `${translatedStatus}: moved 2, failed 1. Completed moves and tags were retained${failure ? `; first issue: ${expectedFailure}` : ''}`;
      assert.equal(translateBackend(source, 'en'), expected);
      assert.equal(translateBackend(source, 'zh-CN'), source);
    }
  }
  // Path-prefixed issue recognition belongs only to the organization envelope.
  assert.equal(translateBackend(`${path}：${reason}`, 'en'), `${path}：${reason}`);
});

test('metadata codec and encoding controls have distinct canonical translations', async () => {
  const { componentEnglish } = await import('../renderer/translations');
  const { appEnglish } = await import('../renderer/app-translations');
  const conflicts = Object.keys(componentEnglish).filter((key) => key in appEnglish && componentEnglish[key] !== appEnglish[key]);
  assert.deepEqual(conflicts, []);
  assert.equal(translate('视频编码', 'en'), 'Video codec');
  assert.equal(translate('视频编码方式', 'en'), 'Video encoding');
  assert.equal(translate('已代理 {completed} / {total}', 'en', { completed: '00:02', total: '00:05' }), 'Buffered 00:02 / 00:05');
});

test('idle proxy status translates known states but retains opaque diagnostics and filenames', () => {
  for (const [source, expected] of [
    ['闲时代理：等待系统闲置', 'Idle proxies: waiting for system inactivity'],
    ['闲时代理：缓存已满', 'Idle proxies: cache full'],
    ['闲时代理：已完成', 'Idle proxies: complete'],
    ['闲时代理：当前视频缓冲：第 3 段', 'Idle proxies: 当前视频缓冲：第 3 段'],
    ['闲时代理：目录整理已取消', 'Idle proxies: 目录整理已取消'],
    ['闲时代理：当前视频缓冲：第 3 段 · 第 9 段', 'Idle proxies: 当前视频缓冲：第 3 段 · chunk 9'],
    ['闲时代理：素材/{value}/$&\n目录整理已取消.mov', 'Idle proxies: 素材/{value}/$&\n目录整理已取消.mov'],
  ]) {
    assert.equal(translateBackend(source, 'en'), expected);
    assert.equal(translateBackend(source, 'zh-CN'), source);
  }
});

test('FastCopy errors translate at the leaf and inside the actual organization report', () => {
  const path = 'FastCopy 复制超时\\素材：目录整理已取消\\{value}\\$&.mp4';
  const failures = [
    ['只能复制文件', 'Only regular files can be copied'],
    ['文件操作已取消', 'File operation cancelled'],
    ['复制后的文件大小与原文件不一致', 'The copied file size does not match the source'],
    ['复制后的文件哈希校验失败，原文件已保留', 'Copied file hash verification failed; the source was preserved'],
    ['FastCopy 复制后的文件大小与原文件不一致', 'The FastCopy output size does not match the source'],
    ['FastCopy 复制超时', 'FastCopy timed out'],
    ['FastCopy 初始线程挂起状态无效', 'Invalid FastCopy initial thread suspension state'],
    ['无法找到 FastCopy 初始线程', 'Unable to find the FastCopy initial thread'],
    ['FastCopy 进程清理超时', 'FastCopy process cleanup timed out'],
    ['FastCopy 进程列表不完整', 'The FastCopy process list is incomplete'],
    ['FastCopy 进程标识无效', 'Invalid FastCopy process identifier'],
    ['无法创建 FastCopy 临时目录', 'Unable to create a FastCopy temporary folder'],
    ['FastCopy 复制失败（exit code: 1）', 'FastCopy failed (exit code: 1)'],
  ];
  for (const [source, expected] of failures) {
    assert.equal(translateBackend(source, 'en'), expected);
    const report = `目录整理完成：移动 0 个，失败 1 个；已完成的移动和标签已保留；首个问题：${path}：${source}`;
    assert.equal(translateBackend(report, 'en'), `Organization complete: moved 0, failed 1. Completed moves and tags were retained; first issue: ${path}: ${expected}`);
    assert.equal(translateBackend(report, 'zh-CN'), report);
    assert.equal(translateBackend(`${path}：${source}`, 'en'), `${path}：${source}`);
  }
});

test('FastCopy cleanup envelopes retain literal paths and opaque operation and cleanup diagnostics', () => {
  const source = 'FastCopy 复制超时\\标签：不支持\\$&.mp4';
  const retained = 'D:\\素材：FastCopy 进程标识无效\\.folder-fastcopy-1\\；已保留临时目录 {value}\\$&\n尾部';
  const diagnostic = '导出失败：无法找到 FastCopy 初始线程\\用户文件 (os error 5)';
  const cases = [
    ['', 'FastCopy 进程列表不完整', '', 'The FastCopy process list is incomplete'],
    ['FastCopy 复制超时', 'FastCopy 进程清理超时', 'FastCopy timed out; ', 'FastCopy process cleanup timed out'],
    ['文件操作已取消', 'FastCopy 进程标识无效', 'File operation cancelled; ', 'Invalid FastCopy process identifier'],
    ['FastCopy 复制失败（exit code: 5）', diagnostic, 'FastCopy failed (exit code: 5); ', diagnostic],
    [diagnostic, 'FastCopy 进程清理超时', `${diagnostic}; `, 'FastCopy process cleanup timed out'],
  ];
  for (const [operation, cleanup, translatedOperation, translatedCleanup] of cases) {
    const error = `${operation ? `${operation}；` : ''}无法确认 FastCopy 进程已退出：${cleanup}`;
    const expected = `${translatedOperation}Unable to confirm that the FastCopy process exited: ${translatedCleanup}`;
    if (operation !== diagnostic) {
      assert.equal(translateBackend(error, 'en'), expected);
      assert.equal(translateBackend(`${error}；已保留临时目录 ${retained}`, 'en'), `${expected}; temporary folder retained: ${retained}`);
    }
    assert.equal(translateBackend(`${error}；已保留临时目录 ${retained}`, 'zh-CN'), `${error}；已保留临时目录 ${retained}`);
    const report = `目录整理已取消：移动 0 个，失败 0 个；已完成的移动和标签已保留；首个问题：${source}：${error}；已保留临时目录 ${retained}`;
    // Path-prefixed cleanup envelopes are ambiguous: a filename can contain
    // the same markers. Keep the complete issue literal in this report.
    const firstIssue = `${source}：${error}；已保留临时目录 ${retained}`;
    assert.equal(translateBackend(report, 'en'), `Organization cancelled: moved 0, failed 0. Completed moves and tags were retained; first issue: ${firstIssue}`);
  }
  assert.equal(translateBackend(`external diagnostic: FastCopy 进程列表不完整`, 'en'), 'external diagnostic: FastCopy 进程列表不完整');
  const name = 'FastCopy 复制超时；无法确认 FastCopy 进程已退出：FastCopy 进程列表不完整；已保留临时目录 用户文件.mov';
  assert.equal(translateBackend(`闲时代理：${name}`, 'en'), `Idle proxies: ${name}`);
  assert.equal(translateBackend(`已保存显示名称：${name}（原文件名未改变）`, 'en'), `Display name saved: ${name} (source filename unchanged)`);
});


test('cleanup-like filenames remain literal in reports with opaque copy failures', () => {
  for (const source of [
    '素材；无法确认 FastCopy 进程已退出：字面文件名.mp4',
    '素材：未知操作；无法确认 FastCopy 进程已退出：FastCopy 进程列表不完整.mp4',
    '素材：无法确认 FastCopy 进程已退出：字面文件名.mp4',
    '素材：FastCopy 复制超时；无法确认 FastCopy 进程已退出：字面文件名.mp4',
    'FastCopy 复制超时；无法确认 FastCopy 进程已退出：字面文件名.mp4',
  ]) {
    const issue = `${source}：Permission denied (os error 13)`;
    const report = `目录整理完成：移动 0 个，失败 1 个；已完成的移动和标签已保留；首个问题：${issue}`;
    assert.equal(translateBackend(report, 'en'), `Organization complete: moved 0, failed 1. Completed moves and tags were retained; first issue: ${issue}`);
    assert.equal(translateBackend(report, 'zh-CN'), report);
  }
});
