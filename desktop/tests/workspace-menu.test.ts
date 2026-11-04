import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { Menu } from 'antd';
import { createWorkspaceLayout } from '../renderer/workspace';
import { workspacePanelMenuItems } from '../renderer/workspaceMenu';
import { translate } from '../renderer/i18n';
import { appEnglish } from '../renderer/app-translations';
import { componentEnglish } from '../renderer/translations';
import { workspaceEnglish } from '../renderer/workspace-translations';

test('workspace panel controls expose checked state and localized labels to assistive technology', () => {
  const layout = createWorkspaceLayout();
  layout.visible.library = false;
  for (const locale of ['zh-CN', 'en'] as const) {
    const items = workspacePanelMenuItems(layout, (key) => translate(key, locale));
    const markup = renderToStaticMarkup(createElement(Menu, { items }));
    assert.equal((markup.match(/role="menuitemcheckbox"/g) ?? []).length, 5);
    assert.equal((markup.match(/aria-checked="true"/g) ?? []).length, 4);
    assert.equal((markup.match(/aria-checked="false"/g) ?? []).length, 1);
    assert.ok(markup.includes(locale === 'en' ? 'Show media browser' : '显示素材管理'));
  }
});

test('workspace labels have one canonical catalog and preserve their visible English wording', () => {
  const duplicates = Object.keys(workspaceEnglish).filter((key) => key in componentEnglish || key in appEnglish);
  assert.deepEqual(duplicates, []);
  assert.equal(translate('素材管理', 'en'), 'Media browser');
  assert.equal(translate('素材串', 'en'), 'Filmstrip');
  assert.equal(translate('素材信息', 'en'), 'Media information');
});
