import { describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import postcss from 'postcss';

const srcRoot = join(import.meta.dir, '..', 'src');

function parseCss(relPath: string) {
  return postcss.parse(readFileSync(join(srcRoot, relPath), 'utf8'), { from: relPath });
}

function declValues(root: postcss.Root, selector: string, prop: string) {
  const values: string[] = [];
  root.walkRules((rule) => {
    if (!rule.selectors.map((s) => s.trim()).includes(selector)) return;
    rule.walkDecls(prop, (decl) => values.push(decl.value.trim()));
  });
  return values;
}

describe('horizontal tab bar layout and scroll regressions', () => {
  it('locks overflow-y to hidden and avoids negative active-tab margin on shared tab controls', () => {
    const subpageNav = parseCss('styles/subpage-navigation.css');
    expect(declValues(subpageNav, '.tabs-control.secondary-page-tabs', 'overflow-y')).toContain('hidden');
    expect(declValues(subpageNav, ".tabs-control[data-variant='segmented']", 'overflow-y')).toContain('hidden');
    expect(declValues(subpageNav, '.tabs-control.secondary-page-tabs > button.active', 'margin-bottom')).toEqual([]);

    const refinements = parseCss('styles/ui-refinements.css');
    expect(declValues(refinements, '.agent-subpage-tabs', 'overflow-y')).toContain('hidden');
    expect(declValues(refinements, '.agent-subpage-tabs button.active', 'margin-bottom')).toEqual([]);

    const responsiveUsage = parseCss('styles/responsive-shell-usage.css');
    expect(declValues(responsiveUsage, '.usage-tabs', 'overflow-y')).toContain('hidden');

    const accountShell = parseCss('pages/accountSwitch/shell.css');
    expect(declValues(accountShell, '.as-platform-pills', 'overflow-y')).toContain('hidden');

    const authDrawer = parseCss('components/AuthFileDetailDrawer.css');
    expect(declValues(authDrawer, '.auth-drawer-tabs', 'overflow-y')).toContain('hidden');

    const ranking = parseCss('pages/ranking/RankingPage.css');
    expect(declValues(ranking, '.ranking-period-tabs.segmented-control', 'overflow-y')).toContain('hidden');
  });

  it('keeps tabbed page headers single-row by default and structures wrapped headers cleanly', () => {
    const header = parseCss('components/PageHeader.css');
    expect(declValues(header, '.ui-page-header--tabs', 'flex-wrap')).toContain('nowrap');
    expect(declValues(header, ".ui-page-header--tabs[data-wrapped='true']", 'flex-wrap')).toContain('wrap');
    expect(declValues(header, ".ui-page-header--tabs[data-wrapped='true'] > .ui-page-header-nav", 'border-bottom')).toContain('1px solid var(--border-secondary)');
    expect(declValues(header, '.ui-page-header--tabs .tabs-control.secondary-page-tabs', 'box-shadow')).toContain('none');
  });
});
