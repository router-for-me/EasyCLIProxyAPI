import { describe, expect, it } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { CredentialCardActions, type CredentialCardActionsProps } from '../src/components/CredentialCardActions';
import { I18nProvider } from '../src/i18n';
const noop = () => {};
const base: CredentialCardActionsProps = {
  identity: 'test account', disabled: false, busy: false, resettingCooldown: false,
  oauth: true, runtimeOnly: false, hasProvider: true, canRefresh: true, refreshing: false,
  expanded: false, detailsId: 'test-details', onRefresh: noop, onSettings: noop,
  onModels: noop, onDelete: noop, onToggle: noop, onDetails: noop,
};
const render = (props: Partial<CredentialCardActionsProps> = {}) => renderToStaticMarkup(<I18nProvider><CredentialCardActions {...base} {...props} /></I18nProvider>);
describe('credential card actions', () => {
  it('exposes refresh, settings, unified models, details, and delete directly without a more menu', () => {
    const html = render();
    expect(html.match(/<button/g)).toHaveLength(5);
    expect(html).toContain('aria-label="Refresh Quota"');
    expect(html).not.toContain('aria-haspopup="menu"');
    expect(html).not.toContain('More');
    expect(html).not.toContain('Copy File Name');
    expect(html).not.toContain('Exclude Models');
    expect(html).toMatch(/auth-list-icon-actions.*auth-action-settings.*auth-action-models.*auth-list-details-button.*auth-action-delete.*auth-list-main-actions.*role="switch"/);
    expect(html.split('auth-list-main-actions')[1]).not.toContain('<button');
    expect(html).toContain('Models');
    expect(html).toContain('Delete');
    expect(html).toContain('role="switch"');
    expect(html).toContain('aria-label="Disable test account"');
    expect(html).toContain('aria-controls="test-details"');
  });
  it('preserves refresh, settings, delete and toggle guards and loading feedback', () => {
    for (const props of [{ busy: true }, { oauth: false, canRefresh: false }, { resettingCooldown: true, disabled: true }]) {
      const html = render(props);
      expect(html).toMatch(/<input[^>]*disabled=""/);
      expect(html).toMatch(/<button[^>]*auth-action-settings[^>]*disabled=""/);
    }
    expect(render({ runtimeOnly: true })).toMatch(/<button[^>]*auth-action-delete[^>]*disabled=""/);
    expect(render({ refreshing: true })).toContain('spin');
    expect(render({ disabled: true })).toContain('aria-label="Enable test account"');
    expect(render({ expanded: true })).toContain('aria-expanded="true" aria-controls="test-details"');
  });
});
