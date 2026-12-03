import { describe, expect, it } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { ProviderPillStrip } from '../src/components/ProviderPillStrip';
import { buildProviderPills, providerPillKey, providerPillLabel } from '../src/services/providerPills';

describe('provider filter tabs', () => {
  it('keeps one tab per plugin instead of a single plugin bucket', () => {
    const groups = buildProviderPills([
      { name: 'codex.json', provider: 'codex' },
      { name: 'aws-1.json', provider: 'aws-quickwork' },
      { name: 'aws-2.json', provider: 'aws-quickwork' },
      { name: 'doubao.json', type: 'doubao' },
      { name: 'step2api.json', provider: 'step2api' },
    ]);
    expect(groups.map((group) => [group.key, group.label, group.count])).toEqual([
      ['aws-quickwork', 'Aws-quickwork', 2],
      ['codex', 'Codex', 1],
      ['doubao', 'Doubao', 1],
      ['step2api', 'Step2api', 1],
    ]);
  });

  it('falls back to the credential type when the provider field is missing', () => {
    expect(providerPillKey({ name: 'doubao.json', type: 'doubao' })).toBe('doubao');
    expect(providerPillKey({ name: 'openai.json', type: 'openai' })).toBe('codex');
    expect(providerPillLabel('antigravity')).toBe('Antigravity');
    expect(providerPillLabel('step-plan-oauth')).toBe('Step-plan-oauth');
  });

  it('marks the selected tab and keeps every credential count visible', () => {
    const html = renderToStaticMarkup(
      <ProviderPillStrip
        items={[{ key: 'codex', label: 'Codex', count: 2 }, { key: 'zcode', label: 'Zcode', count: 1 }]}
        value="codex"
        onChange={() => {}}
        allLabel="All"
        allCount={5}
        ariaLabel="Filter by provider"
      />,
    );
    expect(html).toContain('role="group"');
    expect(html).toContain('aria-label="Filter by provider"');
    expect(html.match(/aria-pressed="true"/g)).toHaveLength(1);
    expect(html).toContain('All');
    expect(html).toContain('Codex');
    expect(html).toContain('Zcode');
    expect(html.match(/provider-pill-count/g)?.length).toBe(3);
  });
});
