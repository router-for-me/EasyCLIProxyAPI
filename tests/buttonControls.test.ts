import { describe, expect, it } from 'bun:test';
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import postcss from 'postcss';
import ts from 'typescript';

const root = join(import.meta.dir, '..', 'src');
const trunk = ['primary-button', 'secondary-button', 'danger-button', 'icon-button', 'compact-button', 'small-button', 'tiny-button', 'link-button'];
const modifiers = new Set(['ghost', 'quiet', 'danger', 'muted', 'copied', 'active', 'selected', 'locked', 'open', 'disabled', 'is-hidden', 'is-expanded', 'has-accounts', 'highlight-save', 'spin', 'oauth', 'api']);
const trunkFiles = ['styles.css', 'styles/ui-refinements.css', 'styles/workspace-white.css', 'styles/theme-surfaces.css'];
const trunkOverrides: Record<string, string> = {
  'styles/usage-subpages.css': 'Usage panels recolor secondary buttons with page tokens (usage-page-*); moves into semantic tokens in stage 2.',
};
const allowedSelectors: Record<string, string> = {
  '.usage-records-page .usage-tab-panel .usage-price-row-actions button:hover': 'Keeps the page-token hover on the price table actions that the usage panel recolors above.',
};
// Limit existing custom controls by stylesheet, selector class and rule count.
const pageControlHooks: Record<string, [number, string[]]> = {
  'components/AuthFileDetailDrawer.css': [5, ['auth-drawer-copy-chip', 'auth-drawer-tab']],
  'components/AuthFileQuotaPanel.css': [4, ['credential-quota-fetch-inline', 'credential-quota-reset', 'credential-quota-retry']],
  'components/AutoUpdatePanel.css': [2, ['auto-update-actions', 'auto-update-row']],
  'components/CpaTargetSwitcher.css': [13, ['cpa-target-menu', 'cpa-target-trigger']],
  'components/ServerPathPickerModal.css': [3, ['server-path-picker-item']],
  'components/StructuredConfigEditor.css': [2, ['structured-field', 'structured-unset']],
  'components/WebLoginScreen.css': [2, ['web-login-toggle-visibility']],
  'pages/AcpAccessPage.css': [8, ['acp-access-page', 'acp-account-dialog', 'acp-code-heading', 'acp-more-trigger']],
  'pages/AgentUsageView.css': [4, ['agent-usage-ranking-tabs']],
  'pages/AntigravityManagePage.css': [14, ['agy-add-source-bar', 'agy-card-actions', 'agy-card-head', 'agy-dialog-action-buttons', 'agy-dialog-actions', 'agy-effort-btn', 'agy-header-actions', 'agy-manual-add', 'agy-model-actions', 'agy-path-row', 'agy-setup-strip-actions', 'agy-source-segmented']],
  'pages/AuthFileManagementPage.css': [20, ['auth-action-delete', 'auth-action-models', 'auth-action-refresh', 'auth-action-settings', 'auth-card-actions', 'auth-files-heading-actions', 'auth-files-tools-wrap', 'auth-heading-attention-pill', 'auth-list-details-button', 'auth-model-copy-btn', 'credential-tag-manager-actions']],
  'pages/EcpaPluginsPage.css': [6, ['ecpa-clear-filters', 'ecpa-tag-picker-clear', 'ecpa-tag-picker-option', 'ecpa-token-settings-link']],
  'pages/McpSkillsPage.css': [13, ['config-dialog-actions', 'mcp-delete-confirm-actions', 'mcp-detail-actions', 'mcp-header-actions', 'mcp-row-action-btn', 'mcp-row-action-btn--danger', 'mcp-server-row-select', 'mcp-sidebar-top', 'skill-card-select', 'skills-toolbar-right']],
  'pages/PluginResourcePage.css': [2, ['plugin-iframe-toolbar-btn']],
  'pages/QuotaPage.css': [10, ['quota-card-actions', 'quota-inspect-button', 'quota-layout-control', 'quota-note-cancel', 'quota-note-commit']],
  'pages/accountSwitch/accounts.css': [16, ['fd-card-icon', 'fd-copy-mini', 'fd-expiry-pill', 'fd-expiry-refresh-btn', 'fd-meta-tag', 'fd-platform-tag-btn', 'fd-tag-section-head']],
  'pages/accountSwitch/dialogs.css': [10, ['as-color-dot', 'as-mini-cancel', 'as-mini-danger', 'as-tag-chip', 'as-tag-suggest-btn']],
  'pages/accountSwitch/overview.css': [11, ['fd-available-brand', 'fd-available-more-add', 'fd-deck-brand', 'fd-deck-manage-link', 'fd-row-switch-btn', 'fd-status-chip', 'fd-text-action']],
  'pages/accountSwitch/shell.css': [35, ['as-filter-chip', 'as-floating-toast', 'as-plat-pill', 'fd-alert-cta', 'fd-batch-btn', 'fd-batch-close', 'fd-ghost-icon', 'fd-gpill-add', 'fd-subtle-btn', 'fd-switcher-opt', 'fd-tag-clear', 'fd-topbar-actions', 'fd-view-seg']],
  'pages/configManagement/configManagement.css': [5, ['config-dialog-actions', 'mock-config-modes', 'mock-config-small-button', 'mock-config-source-query-actions', 'mock-config-source-search']],
  'pages/ranking/RankingPage.css': [26, ['ranking-attribution', 'ranking-board-pill', 'ranking-formula-btn', 'ranking-interval-preset-chip', 'ranking-interval-step-btn', 'ranking-interval-tick', 'ranking-interval-unit-btn', 'ranking-schedule-pill-trigger']],
  'pages/routing/RoutingPage.css': [1, ['routing-actions']],
  'styles/agent-system-prompt.css': [1, ['agent-system-prompt-setting']],
  'styles/agents-page.css': [7, ['agent-connect-block-actions', 'codex-catalog-footer-sidebar', 'codex-catalog-order', 'codex-catalog-row']],
  'styles/config-settings.css': [14, ['config-github-token-create-button', 'config-github-token-toggle', 'config-heading-actions', 'config-key-actions', 'config-secret-toggle', 'config-sticky-save-chip', 'sw-inline-row']],
  'styles/shared-post-surface.css': [3, ['usage-column-dialog', 'usage-price-sync-dialog', 'usage-tab-panel']],
  'styles/sidebar.css': [8, ['cpa-target-trigger', 'nav-rail-flyout-item', 'sidebar-toggle-floating']],
  'styles/ui-refinements.css': [1, ['oauth-account-more-button']],
  'styles/versions-page.css': [4, ['core-version-option']],
};
const rowButtons: Record<string, [number, string]> = {
  'App.tsx': [7, 'Navigation, collapsed sidebar and language menu rows'],
  'components/AuthFileBatchDialog.tsx': [1, 'Inline editor controls'],
  'components/AuthFileDetailDrawer.tsx': [2, 'auth-drawer-copy-chip, auth-drawer-tab'],
  'components/CpaTargetSwitcher.tsx': [1, 'cpa-target-trigger'],
  'components/ServerPathPickerModal.tsx': [1, 'server-path-picker-item'],
  'components/WindowFrame.tsx': [2, 'Native window chrome uses caption button dimensions.'],
  'pages/AccountSwitchPage.tsx': [20, 'fd-card-icon, fd-meta-tag, as-filter-chip, fd-ghost-icon, as-plat-pill, fd-switcher-opt, fd-gpill-add, fd-subtle-btn, fd-tag-clear, fd-alert-cta, fd-tag-section-head, fd-batch-btn, fd-batch-close'],
  'pages/AgentClientList.tsx': [1, 'Client list rows (.agent-list-items).'],
  'pages/AgentConfigBackupDialog.tsx': [1, 'Backup version rows (.agent-backup-columns nav).'],
  'pages/AgentsPage.tsx': [1, 'Launch directory history rows (.agent-launch-directory-history-list).'],
  'pages/AntigravityManagePage.tsx': [1, 'agy-effort-btn'],
  'pages/ApiAccessPage.tsx': [2, 'Provider category rows and the thinking level tag remove control (.provider-category-panel, .thinking-level-tags).'],
  'pages/AuthFileManagementPage.tsx': [1, 'auth-heading-attention-pill'],
  'pages/CodexModelCatalogDialog.tsx': [2, 'Catalog model rows and ordering controls'],
  'pages/ConfigPanel.tsx': [2, 'config-sticky-save-chip'],
  'pages/DeepSeekHarnessCatalogDialog.tsx': [1, 'Harness model rows.'],
  'pages/EasyModePage.tsx': [1, 'Language menu items (.simple-mode-lang-menu).'],
  'pages/EcpaPluginsPage.tsx': [1, 'ecpa-tag-picker-option'],
  'pages/McpSkillsPage.tsx': [4, 'mcp-server-row-select, mcp-row-action-btn, skill-card-select'],
  'pages/OAuthAccountPreview.tsx': [1, 'oauth-account-more-button'],
  'pages/PluginResourcePage.tsx': [1, 'plugin-iframe-toolbar-btn'],
  'pages/ThinkingAliasesPage.tsx': [3, 'Model list rows and effort options (.thinking-model-list, .thinking-effort-options).'],
  'pages/VersionManagementPage.tsx': [1, 'core-version-option'],
  'pages/ZCodeModelCatalogDialog.tsx': [1, 'Catalog model rows'],
  'pages/accountSwitch/AccountSwitchDialogs.tsx': [8, 'as-tag-suggest-btn, as-color-dot, fd-card-icon, as-mini-danger, as-mini-cancel'],
  'pages/accountSwitch/AccountSwitchOverview.tsx': [11, 'fd-kpi, fd-platform-tag-btn, fd-deck-brand, fd-status-chip, fd-ghost-icon, fd-text-action, fd-deck-manage-link, fd-available-brand, fd-available-more-add, fd-available-cta'],
  'pages/accountSwitch/AccountSwitchParts.tsx': [5, 'fd-copy-mini, fd-row-switch-btn, fd-expiry-refresh-btn, fd-expiry-pill'],
  'pages/accountSwitch/SwitchQuickSettingsPopover.tsx': [2, 'fd-subtle-btn, fd-card-icon'],
  'pages/configManagement/ConfigManagementPage.tsx': [2, 'Inline editor controls'],
  'pages/configManagement/SensitiveReplacementEditor.tsx': [3, 'Inline editor controls'],
  'pages/configManagement/components/ConfigSearch.tsx': [1, 'Inline editor controls'],
  'pages/configManagement/components/ConfigSourceEditor.tsx': [1, 'Inline editor controls'],
  'pages/configManagement/components/blocks/ExpandableInput.tsx': [2, 'Inline editor controls'],
  'pages/configManagement/components/blocks/GitHubTokenField.tsx': [1, 'Inline editor controls'],
  'pages/configManagement/components/blocks/PayloadReplaceRulesEditor.tsx': [3, 'Inline editor controls'],
  'pages/configPanel/GeneralServiceCards.tsx': [1, 'config-github-token-toggle'],
  'pages/ranking/RankingIntervalEditor.tsx': [5, 'ranking-interval-preset-chip, ranking-interval-step-btn, ranking-interval-unit-btn, ranking-interval-tick'],
  'pages/ranking/RankingMark.tsx': [1, 'ranking-attribution'],
  'pages/ranking/RankingPage.tsx': [3, 'ranking-schedule-pill-trigger, ranking-board-pill, ranking-formula-btn'],
};
const removed = [
  'auth-list-action', 'auth-toolbar-quiet', 'oauth-toolbar-quiet', 'usage-page-nav-btn', 'usage-events-export-btn', 'home-runtime-refresh', 'core-health-row-check',
  'quiet-button', 'text-button', 'simple-mode-highlight-button', 'codex-session-dialog-close', 'plugin-search-clear-button',
];
const exceptions: Record<string, string[]> = {
  'Native window caption controls use OS-sized chrome': ['window-controls', 'window-close'],
  'Tabs and SegmentedControl choices (1.3)': [
    'tabs-control', 'segmented-control', 'routing-segmented', 'agent-subpage-tabs', 'oauth-subpage-tabs', 'config-subpage-tabs', 'usage-tabs', 'plugin-tabs', 'home-protocol-tabs', 'usage-analysis-metric',
    'thinking-effort-options', 'agent-auth-segmented', 'agent-auth-segmented-button', 'simple-mode-api-platforms', 'simple-mode-api-platform',
    'theme-selector-modes',
  ],
  'Provider filter tabs shared by the credential and quota pages': ['provider-pill'],
  'Sidebar and theme/language menus: navigation chrome with its own sidebar tokens': [
    'nav-section', 'sidebar-link', 'sidebar-contact', 'sidebar-easy-entry', 'sidebar-language-trigger', 'sidebar-language-list', 'sidebar-privacy-toggle', 'nav-plugin-toggle',
    'nav-plugin-drag', 'nav-plugin-entry', 'nav-plugin-parent', 'nav-plugin-children', 'nav-plugin-row', 'theme-selector-trigger', 'theme-selector-card', 'theme-selector-actions',
    'theme-selector-notice', 'simple-mode-lang-btn', 'simple-mode-lang-menu',
  ],
  'Dropdown triggers and options (1.4)': [
    'select-menu-trigger', 'select-menu-option', 'agent-model-trigger', 'agent-model-option', 'agent-model-editable-trigger',
    'dropdown-menu-item',
  ],
  'Clickable cards and list rows: the row itself is the control': [
    'simple-mode-choice', 'simple-mode-step-status-item', 'provider-category-panel', 'agent-list-items', 'agent-backup-columns', 'codex-catalog-models',
    'model-discovery-row', 'model-transfer-row', 'auth-model-view-row', 'thinking-model-list', 'agent-launch-directory-picker', 'agent-launch-directory-history-list',
    'config-search-result-list', 'auth-health-summary', 'agent-client-list', 'harness-provider-button', 'harness-catalog-dialog', 'codex-model-catalog',
  ],
  'Chips, badges and legend toggles': [
    'usage-trend-legend-item', 'filter-chip', 'role-select-chip', 'oauth-account-count', 'context-badge', 'context-id-badge', 'context-meta-head', 'context-add-button',
    'thinking-level-tags', 'auth-file-request-block', 'agent-usage-chip',
  ],
  'Multi-line content buttons whose height follows the content': ['agent-codex-catalog-button', 'close-choice-button'],
};
const exceptionNames = new Set(Object.values(exceptions).flat());
const banned = /^(background(-color|-image)?|border(-(top|right|bottom|left|color|style|width|radius|inline|block)[a-z-]*)?|border-radius|color|height|min-height|max-height|font-size|font-weight|box-shadow)$/;
const neutral = (property: string, value: string) => /^(min-)?height$/.test(property) && /^(auto|0|0px|100%|fit-content|max-content|inherit)$/.test(value.trim());

const walk = (dir: string, extension: RegExp): string[] => readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
  const path = join(dir, entry.name);
  return entry.isDirectory() ? (entry.name === 'mocks' ? [] : walk(path, extension)) : extension.test(entry.name) ? [path] : [];
});
const name = (path: string) => relative(root, path).split(sep).join('/');
const tokens = (text: string) => text.split(/\s+/).filter(Boolean);
const classTokens = (node: ts.Node | undefined) => {
  const found: string[] = [];
  const visit = (child: ts.Node) => {
    if (ts.isStringLiteralLike(child) || ts.isTemplateHead(child) || ts.isTemplateMiddle(child) || ts.isTemplateTail(child)) found.push(...tokens(child.text));
    ts.forEachChild(child, visit);
  };
  if (node) visit(node);
  return found;
};
const elements = (text: string, file: string) => {
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
  const found: { tag: string; classes: string[]; hasClass: boolean; spread: boolean; line: number }[] = [];
  const visit = (node: ts.Node) => {
    if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
      const attributes = node.attributes.properties;
      const className = attributes.find((item): item is ts.JsxAttribute => ts.isJsxAttribute(item) && item.name.getText(source) === 'className');
      found.push({ tag: node.tagName.getText(source), classes: classTokens(className?.initializer), hasClass: Boolean(className), spread: attributes.some(ts.isJsxSpreadAttribute), line: source.getLineAndCharacterOfPosition(node.getStart()).line + 1 });
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return found;
};

const sources = walk(root, /\.tsx$/).map(path => ({ file: name(path), elements: elements(readFileSync(path, 'utf8'), name(path)) }));
const onButtons = new Set<string>();
const elsewhere = new Set<string>();
for (const { elements: list } of sources) for (const item of list) {
  for (const token of item.classes) (item.tag === 'button' ? onButtons : elsewhere).add(token);
}
const privateButtonClasses = new Set([...onButtons].filter(token => !elsewhere.has(token) && !modifiers.has(token) && !trunk.includes(token)));

const subjectOf = (selector: string) => {
  let depth = 0;
  const flat = [...selector].map(char => {
    if (char === '(' || char === '[') depth++;
    if (char === ')' || char === ']') depth--;
    return depth > 0 && /\s/.test(char) ? '\u0000' : char;
  }).join('');
  const compounds = flat.replace(/\s*([>+~])\s*/g, ' $1 ').trim().split(/\s+/);
  return compounds[compounds.length - 1].replaceAll('\u0000', ' ');
};
const classesOf = (text: string) => [...text.matchAll(/\.(-?[_a-zA-Z][\w-]*)/g)].map(match => match[1]);
const cssViolations = (text: string, file: string, existing?: Record<string, number>) => {
  const found: string[] = [];
  postcss.parse(text, { from: file }).walkRules(rule => {
    const declarations: string[] = [];
    rule.walkDecls(declaration => { if (banned.test(declaration.prop) && !neutral(declaration.prop, declaration.value)) declarations.push(declaration.prop); });
    if (!declarations.length) return;
    for (const selector of rule.selectors) {
      if (/::?(before|after|placeholder|-webkit)/.test(subjectOf(selector))) continue;
      const subject = subjectOf(selector).replace(/:(is|not|where|has)\([^)]*\)/g, match => (match.startsWith(':is') || match.startsWith(':where') ? match : ''));
      const subjectClasses = classesOf(subject);
      const buttonLike = /(^|[^\w-])button([.:#[\s>+~]|$)/.test(` ${subject} `) || subjectClasses.some(item => trunk.includes(item) || privateButtonClasses.has(item));
      if (!buttonLike) continue;
      if (classesOf(selector).some(item => exceptionNames.has(item))) continue;
      if (subjectClasses.some(item => trunk.includes(item)) && (trunkFiles.includes(file) || file in trunkOverrides)) continue;
      if (selector === 'button' && trunkFiles.includes(file)) continue;
      if (selector.replace(/\s+/g, ' ') in allowedSelectors) continue;
      if (existing && classesOf(selector).some(item => pageControlHooks[file]?.[1].includes(item))) {
        existing[file] = (existing[file] ?? 0) + 1;
        continue;
      }
      found.push(`${file}:${rule.source?.start?.line} ${selector.replace(/\s+/g, ' ')} {${[...new Set(declarations)].join(', ')}}`);
    }
  });
  return found;
};
const jsxViolations = (file: string, list: ReturnType<typeof elements>) => list.flatMap(item => {
  if (item.tag !== 'button') return [];
  const issues: string[] = [];
  for (const token of item.classes) if (removed.includes(token)) issues.push(`${file}: removed class ${token}`);
  const styled = item.classes.some(token => trunk.includes(token) || exceptionNames.has(token));
  if (!styled && !(item.spread && !item.hasClass)) issues.push(`${file}:${item.line} <button className="${item.classes.join(' ')}"> has no shared button class`);
  return issues;
});
const unstyled = (issues: string[]) => issues.filter(issue => issue.includes('has no shared button class'));

describe('shared button controls', () => {
  it('keeps page stylesheets from restyling buttons', () => {
    const existing: Record<string, number> = {};
    const found = walk(root, /\.css$/).flatMap(path => cssViolations(readFileSync(path, 'utf8'), name(path), existing));
    expect(existing).toEqual(Object.fromEntries(Object.entries(pageControlHooks).map(([file, [count]]) => [file, count])));
    expect(found).toEqual([]);
  });
  it('requires a shared button class on every <button> and rejects retired private classes', () => {
    const checked = sources.filter(item => !['components/SegmentedControl.tsx', 'components/Tabs.tsx', 'components/Button.tsx'].includes(item.file));
    expect(checked.flatMap(item => jsxViolations(item.file, item.elements).filter(issue => !issue.includes('has no shared button class')))).toEqual([]);
    const counts = Object.fromEntries(checked.map(item => [item.file, unstyled(jsxViolations(item.file, item.elements)).length]).filter(([, count]) => count));
    expect(counts).toEqual(Object.fromEntries(Object.entries(rowButtons).map(([file, [count]]) => [file, count])));
  });
  it('detects page rules that restyle buttons', () => {
    const sample = (selector: string, declaration: string) => cssViolations(`${selector} { ${declaration} }`, 'pages/Example.css');
    expect(sample('.page .primary-button', 'background: red')).toHaveLength(1);
    expect(sample('.page > button', 'border-radius: 4px')).toHaveLength(1);
    expect(sample('.page button:hover:not(:disabled)', 'color: red')).toHaveLength(1);
    expect(sample('.page button', 'margin: 0; width: 100%; min-height: 0; height: auto; white-space: nowrap')).toEqual([]);
    expect(sample('.page .compact-button', 'min-height: 30px')).toHaveLength(1);
    expect(sample('.page-tabs button', 'color: red')).toHaveLength(1);
    expect(sample('.routing-segmented button', 'color: red')).toEqual([]);
    expect(sample('.page button > svg', 'color: red')).toEqual([]);
  });
  it('detects buttons without a shared class and retired classes', () => {
    const list = (text: string) => jsxViolations('Example.tsx', elements(text, 'Example.tsx'));
    expect(list('<button type="button" className="page-action" />')).toHaveLength(1);
    expect(list('<button type="button" />')).toHaveLength(1);
    expect(list('<button className={`${a ? "secondary-button" : "primary-button"} compact-button`} />')).toEqual([]);
    expect(list('<button className="secondary-button auth-list-action" />')).toHaveLength(1);
    expect(list('<div className="page-action" />')).toEqual([]);
  });
});
