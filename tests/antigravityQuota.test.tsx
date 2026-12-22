import { describe, expect, it } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nProvider } from '../src/i18n';
import { QuotaCard } from '../src/pages/QuotaPage';
import { quotaRowsFor } from '../src/services/quotaService';
import { antigravityDescription } from '../src/services/antigravityQuotaLabels';

describe('Antigravity current quota response', () => {
  const rowsFor = (weekly: number) => quotaRowsFor('antigravity', { groups: [{
    displayName: 'Gemini Models',
    description: 'Models within this group: Gemini Flash, Gemini Pro',
    buckets: [
      { displayName: 'Weekly Limit Remaining', remainingFraction: weekly },
      { displayName: 'Five Hour Limit Remaining', remainingFraction: 1, resetTime: '2030-01-01T00:00:00Z' },
    ],
  }] });

  it('recognizes new labels without window fields and summarizes the Gemini group', () => {
    const rows = rowsFor(0.4);
    expect(rows.map(row => row.label)).toEqual(['Gemini models · 5-hour limit', 'Gemini models · Weekly limit']);
    expect(rows[0].quotaAvailable).toBe(true);
    expect(rows[0].resetAtMs).toBe(Date.parse('2030-01-01T00:00:00Z'));
    expect(rows[0].groupDescription).toBe('Gemini models');
    expect(rows[0].detail).toBe('Gemini models');
    expect(antigravityDescription('Gemini Models', 'Models within this group: gemini argon')).toBe('Gemini models');
    expect(antigravityDescription('Claude and GPT Models', 'Models within this group: Claude 4.5, GPT-5')).toBe('Models within this group: Claude 4.5, GPT-5');
    expect(antigravityDescription('Claude and GPT Models', 'Models within this group: Claude 4.5')).toBe('Models within this group: Claude 4.5');
    expect(antigravityDescription('Unknown models', 'Custom description')).toBe('Custom description');
  });

  it('shows Workspace group descriptions without placeholder percentages or missing-quota hints', () => {
    const rows = quotaRowsFor('antigravity', { groups: [
      { displayName: 'Gemini Models', description: 'Contact your administrator for usage details.' },
      { display_name: 'Third-Party Models', description: 'Not included in base quota.', buckets: [] },
    ] });
    const html = renderToStaticMarkup(
      <I18nProvider><QuotaCard file={{ name: 'teams.json', provider: 'antigravity' }}
        quota={{ status: 'success', plan: 'Gemini Teams Standard', rows }} onRefresh={() => {}} /></I18nProvider>,
    );
    expect(html).toContain('Gemini Teams Standard');
    expect(html).toContain('Gemini models');
    expect(html).toContain('>Contact your administrator for usage details.<');
    expect(html).toContain('Third-Party Models');
    expect(html).toContain('>Not included in base quota.<');
    expect(html).not.toContain('Quota not reported yet');
    expect(html).not.toContain('quota-window-status');
    expect(html).not.toContain('progressbar');
  });

  it('keeps descriptions alongside numeric windows and rejects empty or malformed groups', () => {
    const rows = quotaRowsFor('antigravity', { groups: [
      { displayName: 'Gemini Models', buckets: [{ window: 'weekly', remainingFraction: 0 }] },
      { displayName: 'Third-Party Models', description: 'Contact your administrator for access.' },
      { displayName: 'Empty', description: '   ', buckets: [] },
      { displayName: 'Invalid', description: 'Incomplete data', buckets: [{}] },
      { displayName: 'Invalid', description: {}, buckets: [] },
    ] });
    expect(rows).toHaveLength(2);
    expect(rows[0]).toMatchObject({ remainingPercent: 0, windowLabel: 'Weekly limit' });
    expect(rows[1]).toMatchObject({ remainingPercent: null, detail: 'Contact your administrator for access.' });
  });

  it('does not claim availability when the weekly quota is exhausted', () => {
    const rows = rowsFor(0);
    expect(rows[0].remainingPercent).toBe(100);
    expect(rows[0].quotaAvailable).toBe(false);
    const render = (weekly: number) => renderToStaticMarkup(
      <I18nProvider><QuotaCard file={{ name: 'test.json', provider: 'antigravity' }}
        quota={{ status: 'success', rows: rowsFor(weekly) }} onRefresh={() => {}} onReset={() => {}} /></I18nProvider>,
    );
    expect(render(0)).not.toContain('Quota available');
    expect(render(0)).toContain('100% remaining');
    expect(render(0.4)).toContain('Quota available');
  });
});
