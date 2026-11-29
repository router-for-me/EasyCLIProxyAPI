import { afterEach, describe, expect, it, spyOn } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nProvider } from '../src/i18n';
import { QuotaCard } from '../src/pages/QuotaPage';
import { normalizeOAuthProvider } from '../src/services/authFiles';
import { parseCopilotQuotaPayload } from '../src/services/copilotQuota';
import { managementApi } from '../src/services/managementApi';
import { pluginsApi } from '../src/services/plugins';
import { pruneQuotaCache, updateQuotaCache } from '../src/services/quotaCache';
import {
  loadQuota,
  providerForFile,
  quotaProviderForFile,
  quotaRowsFor,
} from '../src/services/quotaService';

const file = { name: 'copilot-test.json', provider: 'copilot', type: 'copilot', auth_index: 'test-index' };
const credential = JSON.stringify({
  type: 'copilot',
  refresh_token: 'test-oauth',
  access_token: 'test-inference',
});
const snapshot = {
  quota_remaining: 1150.9,
  remaining: 1150,
  entitlement: 20000,
  percent_remaining: 5.7,
};
const payload = (premium: unknown) => ({
  login: 'fixture-account',
  quota_snapshots: { premium_interactions: premium },
});

let get: ReturnType<typeof spyOn> | undefined;
let post: ReturnType<typeof spyOn> | undefined;
let list: ReturnType<typeof spyOn> | undefined;

afterEach(() => {
  get?.mockRestore();
  post?.mockRestore();
  list?.mockRestore();
  updateQuotaCache({});
});

describe('GitHub Copilot OAuth & Quota', () => {
  it('recognizes Copilot provider aliases across auth and quota helpers', () => {
    for (const provider of ['copilot', 'Copilot', 'github-copilot', 'github_copilot']) {
      expect(normalizeOAuthProvider(provider)).toBe('copilot');
      expect(providerForFile({ provider })).toBe('copilot');
      expect(providerForFile({ type: provider })).toBe('copilot');
      expect(quotaProviderForFile({ provider })).toBe('copilot');
    }
  });

  it('downloads the selected credential and passes only its GitHub token to the fixed quota endpoint', async () => {
    get = spyOn(managementApi, 'get').mockResolvedValue(credential);
    post = spyOn(managementApi, 'post').mockResolvedValue({
      status_code: 200,
      body: payload(snapshot),
    });

    const result = await loadQuota(file);
    expect(get.mock.calls).toEqual([['/credentials/download', { name: file.name }]]);
    expect(post.mock.calls).toEqual([['/requests/api-call', {
      authIndex: 'test-index',
      method: 'GET',
      url: 'https://api.github.com/copilot_internal/user',
      header: {
        Authorization: 'Bearer test-oauth',
        'User-Agent': 'copilot/1.0.114',
        Accept: 'application/json',
      },
    }]]);
    expect(result).toMatchObject({
      status: 'success',
      rows: [{
        label: 'Monthly quota',
        remainingPercent: 5.7,
        detail: '1150.9 / 20000',
        preserveDetail: true,
      }],
    });
    expect(result.fetchedAt).toBeGreaterThan(0);
    expect(JSON.stringify(result)).not.toContain('test-oauth');
    expect(JSON.stringify(result)).not.toContain('test-inference');
  });

  it('zero is valid but missing, unlimited, and invalid windows are not exhausted quotas', () => {
    expect(
      parseCopilotQuotaPayload(payload({ ...snapshot, quota_remaining: 0, percent_remaining: 0 }))?.remaining,
    ).toBe(0);
    for (const premium of [
      undefined,
      {},
      { ...snapshot, unlimited: true },
      { ...snapshot, percent_remaining: null },
      ...[' ', false, 'NaN', -1, 101].map((percent_remaining) => ({ percent_remaining })),
    ]) {
      expect(parseCopilotQuotaPayload(payload(premium))).toBeNull();
    }
  });

  it('renders reported percentages independently of has_quota and preserves explicit ratio counts', () => {
    const render = (premium: unknown) => {
      const rows = quotaRowsFor('copilot', payload(premium));
      return renderToStaticMarkup(
        <I18nProvider>
          <QuotaCard
            file={file}
            quota={{ status: 'success', rows }}
            onRefresh={() => {}}
          />
        </I18nProvider>,
      );
    };

    for (const counts of [
      {},
      { entitlement: '100' },
      { quota_remaining: null },
      { quota_remaining: '0', entitlement: '0' },
    ]) {
      const html = render({ percent_remaining: ' 0 ', has_quota: false, ...counts });
      expect(html).toContain('aria-valuenow="0"');
      expect(html).not.toContain(' / ');
    }

    const withCounts = render({ percent_remaining: '0.5', entitlement: '100', quota_remaining: '0' });
    expect(withCounts).toContain('aria-valuenow="0.5"');
    expect(withCounts).toContain('0 / 100');
    expect(withCounts).not.toContain('is-redundant-ratio');
  });

  it('never forwards credentials when token is missing, malformed, runtime-only, disabled, or cache changed', async () => {
    get = spyOn(managementApi, 'get');
    post = spyOn(managementApi, 'post');

    for (const raw of [
      '{"type":"copilot","access_token":"test-inference"}',
      '{"type":"other","refresh_token":"test-oauth"}',
      '{"type":"copilot","refresh_token":"bad token"}',
    ]) {
      get.mockResolvedValue(raw);
      expect((await loadQuota(file)).status).toBe('error');
    }

    updateQuotaCache({ stale: { status: 'idle', rows: [] } });
    get.mockImplementation(async () => {
      pruneQuotaCache(new Set());
      return credential;
    });
    expect((await loadQuota(file)).status).toBe('error');

    get.mockClear();
    for (const extra of [{ runtime_only: true }, { runtimeOnly: 'true' }, { disabled: true }, { name: '' }, { auth_index: '' }]) {
      expect((await loadQuota({ ...file, ...extra })).status).toBe('error');
    }
    expect(get).not.toHaveBeenCalled();
    expect(post).not.toHaveBeenCalled();
  });

  it('transport and HTTP errors expose neither the token nor upstream response details', async () => {
    get = spyOn(managementApi, 'get').mockResolvedValue(credential);
    post = spyOn(managementApi, 'post').mockResolvedValue({ status_code: 401, body: credential });

    const httpError = await loadQuota(file);
    expect(httpError).toMatchObject({
      status: 'error',
      errorStatus: 401,
      error: 'Quota unavailable. Check the Copilot credential and try again.',
    });
    expect(JSON.stringify(httpError)).not.toContain('test-oauth');
    expect(JSON.stringify(httpError)).not.toContain('test-inference');

    post.mockRejectedValue(new Error(credential));
    const transportError = await loadQuota(file);
    expect(transportError).toMatchObject({
      status: 'error',
      error: 'Quota unavailable. Check the Copilot credential and try again.',
    });
    expect(JSON.stringify(transportError)).not.toContain('test-oauth');
  });

  it('honors an explicit host-selected quota plugin route for Copilot even on plugin failure', async () => {
    const routedFile = {
      name: 'copilot-plugin.json',
      type: 'copilot',
      auth_index: '7',
      supports_quota: true,
      quota_provider: 'copilot',
      quota_plugin_id: 'selected',
    };
    expect(quotaProviderForFile(routedFile)).toBe('plugin');

    list = spyOn(pluginsApi, 'list');
    get = spyOn(managementApi, 'get').mockRejectedValue(new Error('unexpected download'));
    post = spyOn(managementApi, 'post').mockRejectedValue(new Error('plugin unavailable'));

    const result = await loadQuota(routedFile);
    expect(result).toMatchObject({ status: 'error', error: 'plugin unavailable' });
    expect(post.mock.calls).toEqual([['/plugins/selected/quota', { auth_index: '7' }]]);
    expect(list).not.toHaveBeenCalled();
    expect(get).not.toHaveBeenCalled();
  });
});
