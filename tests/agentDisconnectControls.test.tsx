import { describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nProvider, supportedLocales, translate } from '../src/i18n';
import { AgentConfigManagementPanel, AgentConnectBlockNotice } from '../src/pages/AgentControls';

const rootDir = join(import.meta.dir, '..');

describe('agent disconnect controls and UI polish', () => {
  it('renders AgentConnectBlockNotice as a boxed warning with compact buttons', () => {
    const html = renderToStaticMarkup(
      <I18nProvider>
        <AgentConnectBlockNotice
          reason="noModels"
          models={[]}
          onRefreshModels={() => {}}
          onNavigateToSource={() => {}}
        />
      </I18nProvider>,
    );
    expect(html).toContain('notice-box');
    expect(html).not.toContain('notice-text');
    expect(html).toContain('secondary-button compact-button');
    expect(html).not.toContain('link-button');

    const withModelsHtml = renderToStaticMarkup(
      <I18nProvider>
        <AgentConnectBlockNotice
          reason="modelSelectionGone"
          models={['OAuth/gpt-6.1-sol', 'OAuth/gpt-6-astra', 'OAuth/gpt-6-sol', 'OAuth/gpt-6-luna', 'OAuth/gpt-5.6-sol', 'OAuth/gpt-5.4']}
          onRefreshModels={() => {}}
        />
      </I18nProvider>,
    );
    expect(withModelsHtml).toContain('agent-connect-block-model-count');
    expect(withModelsHtml).toContain('agent-connect-block-model-chip');
    expect(withModelsHtml).toContain('OAuth/gpt-6.1-sol');
    expect(withModelsHtml).toContain('agent-connect-block-model-more');
    expect(withModelsHtml).not.toContain('OAuth/gpt-5.4');
  });

  it('shows an explicit disconnect action in configuration management for Codex and non-Codex clients', () => {
    const noop = () => {};
    const codexHtml = renderToStaticMarkup(
      <I18nProvider>
        <AgentConfigManagementPanel
          pi={false}
          codex
          busyAction={null}
          canTemplate
          canUpdatePi={false}
          canUninstallPi={false}
          pluginInstalled={false}
          pluginVersion={null}
          updateLabel=""
          executablePath=""
          onChooseExecutablePath={noop}
          onClearExecutablePath={noop}
          dualTargets
          desktopExecutablePath=""
          onChooseDesktopExecutablePath={noop}
          onClearDesktopExecutablePath={noop}
          onBackup={noop}
          onRestore={noop}
          onTemplate={noop}
          onClear={noop}
          onUpdatePi={noop}
          onUninstallPi={noop}
          canClearIntegration
          onClearIntegration={noop}
          canDisconnect
          onDisconnect={noop}
          client="codex"
          configDirectory=""
          onSaveConfigDirectory={noop}
          onChooseConfigDirectory={noop}
        />
      </I18nProvider>,
    );
    expect(codexHtml).toContain('agent-management-disconnect');
    expect(codexHtml).toContain('agent-management-clear-integration');

    const claudeHtml = renderToStaticMarkup(
      <I18nProvider>
        <AgentConfigManagementPanel
          pi={false}
          codex={false}
          busyAction={null}
          canTemplate
          canUpdatePi={false}
          canUninstallPi={false}
          pluginInstalled={false}
          pluginVersion={null}
          updateLabel=""
          executablePath=""
          onChooseExecutablePath={noop}
          onClearExecutablePath={noop}
          dualTargets={false}
          desktopExecutablePath=""
          onChooseDesktopExecutablePath={noop}
          onClearDesktopExecutablePath={noop}
          onBackup={noop}
          onRestore={noop}
          onTemplate={noop}
          onClear={noop}
          onUpdatePi={noop}
          onUninstallPi={noop}
          canClearIntegration
          onClearIntegration={noop}
          client="claude-code"
          configDirectory=""
          onSaveConfigDirectory={noop}
          onChooseConfigDirectory={noop}
        />
      </I18nProvider>,
    );
    expect(claudeHtml).not.toContain('agent-management-disconnect');
    expect(claudeHtml).toContain(translate('en', 'agents.clearIntegration.button'));
  });

  it('localizes disconnect and connection-status copy across every locale', () => {
    const keys = [
      'agents.connectionStatus',
      'agents.connectionState.connected',
      'agents.connectionState.needsRepair',
      'agents.connectionState.disconnected',
      'agents.connectionState.invalid',
      'agents.modify.close',
      'agents.modify.closed',
      'agents.modify.alreadyDisconnected',
      'agents.clearIntegration.title',
      'agents.clearIntegration.button',
      'agents.clearIntegration.description',
      'agents.clearIntegration.confirm',
      'agents.clearIntegration.success',
    ] as const;

    for (const locale of supportedLocales) {
      for (const key of keys) {
        const value = translate(locale, key, { name: 'Codex' });
        expect(value).not.toBe(key);
        expect(value.trim().length).toBeGreaterThan(0);
      }
    }

    expect(translate('zh-CN', 'agents.modify.close')).toBe('取消接入');
    expect(translate('zh-TW', 'agents.modify.close')).toBe('取消接入');
    expect(translate('zh-CN', 'agents.clearIntegration.button')).toBe('取消接入');
    expect(translate('zh-CN', 'agents.connectionState.needsRepair')).toBe('配置需修复');
  });

  it('restores the green installed indicator and removes the phantom save-bar spacer', () => {
    const stylesCss = readFileSync(join(rootDir, 'src/styles.css'), 'utf8');
    const featureCss = readFileSync(join(rootDir, 'src/styles/feature-pages.css'), 'utf8');
    const agentsCss = readFileSync(join(rootDir, 'src/styles/agents-page.css'), 'utf8');
    const agentsTsx = readFileSync(join(rootDir, 'src/pages/AgentsPage.tsx'), 'utf8');

    expect(stylesCss).toMatch(/\.agent-installed-indicator\s*\{[^}]*background:\s*var\(--color-success\)/);
    expect(featureCss).not.toContain('.agent-connect-block-slot');
    expect(agentsTsx).not.toContain('agent-connect-block-slot');
    expect(agentsTsx).not.toContain("selected !== 'codex' && connectionState === 'needs-update'");
    expect(agentsCss).toMatch(/\.agent-connect-block\s*\{[^}]*flex:\s*none;/);
    expect(agentsCss).toMatch(/\.agent-config-scroll-region\s*\{[^}]*flex:\s*1\s+1\s+0;/);
  });
});
