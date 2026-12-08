import { describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import postcss from 'postcss';

const srcRoot = join(import.meta.dir, '..', 'src');

function parseCss(relPath: string) {
  return postcss.parse(readFileSync(join(srcRoot, relPath), 'utf8'), { from: relPath });
}

function lastUnscopedDeclLine(root: postcss.Root, selector: string, prop: string) {
  let lastLine = -1;
  let lastValue = '';
  root.walkRules((rule) => {
    if (rule.parent?.type === 'atrule' && (rule.parent.name === 'media' || rule.parent.name === 'container')) return;
    if (!rule.selectors.map((s) => s.trim()).includes(selector)) return;
    rule.walkDecls(prop, (decl) => {
      const line = decl.source?.start?.line ?? 0;
      if (line >= lastLine) {
        lastLine = line;
        lastValue = decl.value;
      }
    });
  });
  return { line: lastLine, value: lastValue };
}

describe('CSS cascade order regressions', () => {
  it('keeps .usage-records-page flex column rule after .management-page grid rule', () => {
    const styles = parseCss('styles.css');
    const managementDisplay = lastUnscopedDeclLine(styles, '.management-page', 'display');
    const usageDisplay = lastUnscopedDeclLine(styles, '.usage-records-page', 'display');
    const usageDirection = lastUnscopedDeclLine(styles, '.usage-records-page', 'flex-direction');

    expect(managementDisplay.value).toBe('grid');
    expect(usageDisplay.value).toBe('flex');
    expect(usageDirection.value).toBe('column');
    expect(usageDisplay.line).toBeGreaterThan(managementDisplay.line);
  });

  it('keeps page/dialog flex overrides after base grid rules in lazy stylesheets', () => {
    const versions = parseCss('styles/versions-page.css');
    expect(lastUnscopedDeclLine(versions, '.version-management-page', 'display').value).toBe('flex');
    expect(lastUnscopedDeclLine(versions, '.version-management-page', 'flex-direction').value).toBe('column');

    const thinking = parseCss('styles/thinking-aliases.css');
    expect(lastUnscopedDeclLine(thinking, '.thinking-alias-editor-panel', 'display').value).toBe('flex');
    expect(lastUnscopedDeclLine(thinking, '.thinking-alias-editor-panel', 'flex-direction').value).toBe('column');

    const usagePage = parseCss('styles/usage-page.css');
    expect(lastUnscopedDeclLine(usagePage, '.usage-column-dialog', 'display').value).toBe('flex');
    expect(lastUnscopedDeclLine(usagePage, '.usage-column-dialog', 'flex-direction').value).toBe('column');
  });

  it('prevents lazy page CSS from overriding ui-refinements stat card and agent tab styles', () => {
    const usagePage = parseCss('styles/usage-page.css');
    for (const prop of ['border', 'border-radius', 'padding', 'justify-content', 'gap', 'background']) {
      expect(lastUnscopedDeclLine(usagePage, '.usage-stat-card', prop).line).toBe(-1);
    }
    expect(lastUnscopedDeclLine(usagePage, '.usage-stat-card:hover', 'transform').line).toBe(-1);

    const agentsPage = parseCss('styles/agents-page.css');
    expect(lastUnscopedDeclLine(agentsPage, '.agent-subpage-tabs', 'border').line).toBe(-1);
    expect(lastUnscopedDeclLine(agentsPage, '.agent-subpage-tabs button.active', 'background').line).toBe(-1);

    const oauthPage = parseCss('styles/oauth-page.css');
    expect(lastUnscopedDeclLine(oauthPage, '.oauth-management-page', 'gap').line).toBe(-1);
  });
});
