import { StrictMode, useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { I18nProvider, useI18n } from '../../src/i18n';
import { FloatingNotice, useAppNotice } from '../../src/appNotice';
import { Dialog } from '../../src/components/Dialog';
import { SelectMenu } from '../../src/components/SelectMenu';
import { Popover } from '../../src/components/Popover';
import { DropdownMenu } from '../../src/components/DropdownMenu';
import { ConfirmationProvider, useGlobalConfirmation } from '../../src/components/ConfirmationDialog';
import { SettingsHelp } from '../../src/components/SettingsHelp';
import { WebLoginScreen } from '../../src/components/WebLoginScreen';
import { ServerPathPickerHost } from '../../src/components/ServerPathPickerModal';
import { requestServerPathPicker } from '../../src/services/rpc';
import '../../src/styles/index.css';

const params = new URLSearchParams(location.search);
const localeParam = params.get('locale') ?? 'en';
localStorage.setItem('easy-cli-proxy-api.locale', localeParam);
document.documentElement.dataset.theme = 'light';

const mode = params.get('mode') ?? 'interactive';

function InteractiveFixture() {
  const { t } = useI18n();
  const confirm = useGlobalConfirmation();
  const notice = useAppNotice();
  const [dialogOpen, setDialogOpen] = useState(false);
  const [innerSelect, setInnerSelect] = useState('beta');
  const [outerSelect, setOuterSelect] = useState('');
  const [popoverOpen, setPopoverOpen] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [menuAction, setMenuAction] = useState('');
  const [confirmResult, setConfirmResult] = useState('');
  const popoverTriggerRef = useRef<HTMLButtonElement>(null);
  const menuTriggerRef = useRef<HTMLButtonElement>(null);

  return (
    <div className="workspace" style={{ height: 320, overflowY: 'auto', padding: 24, border: '1px solid var(--color-border)' }}>
      <div style={{ minHeight: 900, display: 'flex', flexDirection: 'column', gap: 16 }}>
        <h1>Overlay Primitives Fixture</h1>

        <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'center' }}>
          <button
            type="button"
            data-testid="open-dialog"
            className="primary-button"
            onClick={() => setDialogOpen(true)}
          >
            Open Modal
          </button>

          <button
            type="button"
            data-testid="trigger-notice"
            className="secondary-button"
            onClick={() => notice.showNotice('Repeated toast message', 'success')}
          >
            Trigger Notice
          </button>

          <button
            type="button"
            data-testid="confirm-fail"
            className="secondary-button"
            onClick={async () => {
              const ok = await confirm({
                title: 'Async Confirm Fail',
                message: 'Will reject once',
                confirmText: 'Run',
                busyText: 'Running...',
                onConfirm: async () => {
                  await new Promise((r) => setTimeout(r, 80));
                  throw new Error('Remote server rejected');
                },
              });
              setConfirmResult(ok ? 'ok' : 'cancelled');
            }}
          >
            Confirm Fail
          </button>

          <button
            type="button"
            data-testid="confirm-ok"
            className="secondary-button"
            onClick={async () => {
              const ok = await confirm({
                title: 'Async Confirm Success',
                message: 'Will succeed',
                confirmText: 'Run',
                busyText: 'Running...',
                onConfirm: async () => {
                  await new Promise((r) => setTimeout(r, 100));
                },
              });
              setConfirmResult(ok ? 'ok' : 'cancelled');
            }}
          >
            Confirm OK
          </button>

          <SettingsHelp label="Sample setting">
            Sample help body
          </SettingsHelp>
        </div>

        <output data-testid="confirm-result">{confirmResult}</output>
        <output data-testid="menu-action">{menuAction}</output>
        <output data-testid="outer-select-value">{outerSelect}</output>

        <div style={{ display: 'flex', gap: 12, alignItems: 'center' }}>
          <SelectMenu
            value={outerSelect}
            placeholder="Pick a model"
            ariaLabel="Outer model picker"
            onChange={setOuterSelect}
            options={[
              { value: 'disabled-first', label: 'Unavailable First', disabled: true },
              { value: 'alpha', label: 'Alpha Model' },
              { value: 'beta', label: 'Beta Model' },
              { value: 'gamma', label: 'Gamma Model' },
              { value: 'delta', label: 'Delta Model' },
            ]}
          />
          <button type="button" id="after-select" className="secondary-button">
            After Select
          </button>
        </div>

        <div>
          <SelectMenu
            value=""
            ariaLabel="Empty picker"
            onChange={() => {}}
            options={[]}
          />
        </div>

        <FloatingNotice
          notice={notice.notice}
          revision={notice.revision}
          duration={400}
          onDismiss={notice.clearNotice}
        />

        {dialogOpen ? (
          <Dialog
            title="Nested Overlay Dialog"
            size="md"
            onClose={() => setDialogOpen(false)}
          >
            <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
              <SelectMenu
                value={innerSelect}
                ariaLabel="Inner select"
                onChange={setInnerSelect}
                options={[
                  { value: 'alpha', label: 'Inner Alpha' },
                  { value: 'beta', label: 'Inner Beta' },
                  { value: 'gamma', label: 'Inner Gamma' },
                ]}
              />

              <button
                ref={popoverTriggerRef}
                type="button"
                data-testid="inner-popover-trigger"
                className="secondary-button"
                aria-expanded={popoverOpen}
                onClick={() => setPopoverOpen((v) => !v)}
              >
                Toggle Popover
              </button>

              <Popover
                open={popoverOpen}
                onClose={() => setPopoverOpen(false)}
                anchor={popoverTriggerRef}
                ariaLabel="Inner popover panel"
                autoFocus
              >
                <div data-testid="inner-popover-body" style={{ padding: 12 }}>
                  <input data-testid="inner-popover-input" defaultValue="inside popover" />
                </div>
              </Popover>

              <div style={{ position: 'relative', alignSelf: 'flex-start' }}>
                <button
                  ref={menuTriggerRef}
                  type="button"
                  data-testid="inner-menu-trigger"
                  className="secondary-button"
                  aria-haspopup="menu"
                  aria-expanded={menuOpen}
                  onClick={() => setMenuOpen((v) => !v)}
                >
                  Toggle Menu
                </button>

                <DropdownMenu
                  open={menuOpen}
                  onClose={() => setMenuOpen(false)}
                  triggerRef={menuTriggerRef}
                  ariaLabel="Inner actions"
                  align="start"
                  items={[
                    { key: 'first', label: 'First Action', onSelect: () => setMenuAction('first') },
                    { key: 'disabled', label: 'Disabled Action', disabled: true, onSelect: () => setMenuAction('disabled') },
                    { key: 'third', label: 'Third Action', onSelect: () => setMenuAction('third') },
                  ]}
                />
              </div>
            </div>
          </Dialog>
        ) : null}

        <div data-testid="i18n-probe" style={{ display: 'none' }}>
          <span data-key="help">{t('ui.help.label')}</span>
          <span data-key="selectEmpty">{t('ui.select.empty')}</span>
          <span data-key="pathDirTitle">{t('ui.pathPicker.defaultDirTitle')}</span>
          <span data-key="webLoginSubtitle">{t('ui.webLogin.subtitle')}</span>
          <span data-key="webLoginSignIn">{t('ui.webLogin.signIn')}</span>
        </div>
      </div>
    </div>
  );
}

function LocaleFixture() {
  return (
    <div style={{ padding: 16 }}>
      <SettingsHelp label="Locale setting">Help details</SettingsHelp>
      <SelectMenu value="" ariaLabel="Locale empty select" onChange={() => {}} options={[]} />
      <button
        type="button"
        data-testid="open-path-picker"
        className="secondary-button"
        onClick={() => void requestServerPathPicker({ directory: true })}
      >
        Open Path Picker
      </button>
      <ServerPathPickerHost />
      <WebLoginScreen version="1.0.0" />
    </div>
  );
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <I18nProvider>
      <ConfirmationProvider>
        {mode === 'locale' ? <LocaleFixture /> : <InteractiveFixture />}
      </ConfirmationProvider>
    </I18nProvider>
  </StrictMode>,
);
