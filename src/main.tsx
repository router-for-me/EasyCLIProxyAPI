import './styles/layers.css';
import { lazy, StrictMode, Suspense, useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import {
  getWebAuthSnapshot,
  hasBackend,
  initializeRuntimeTransport,
  isWebUi,
  useWebAuthStatus,
} from './services/platform';
import { getCpaConnection, type CpaConnection } from './services/remoteCpa';
import { AppErrorBoundary } from './AppErrorBoundary';
import App from './App';
import { detectInitialLocale, ensureLocaleLoaded, I18nProvider } from './i18n';
import { initializeTheme, initializeThemePreferences, reloadCustomThemes } from './theme';
import { initializeUsagePreferences } from './services/usagePreferences';
import { initializePrivacyMode } from './privacy';
import './styles/index.css';
import { initializeWindowActivity } from './services/windowActivity';

const WebLoginScreen = lazy(() =>
  import('./components/WebLoginScreen').then((m) => ({ default: m.WebLoginScreen })),
);

type ReadyPayload = {
  connection: CpaConnection | undefined;
  browserMockEnabled: boolean;
};

async function loadAuthenticatedAppState(browserMockEnabled: boolean): Promise<ReadyPayload> {
  const [connection] = await Promise.all([
    getCpaConnection().catch(() => undefined),
    initializeWindowActivity(),
    initializeUsagePreferences(),
    initializeThemePreferences().then(() => initializeTheme()),
    initializePrivacyMode(),
  ]);
  return { connection, browserMockEnabled };
}

function WebAuthGate({
  initialReady,
  browserMockEnabled,
}: {
  initialReady: ReadyPayload | null;
  browserMockEnabled: boolean;
}) {
  const auth = useWebAuthStatus();
  const [ready, setReady] = useState<ReadyPayload | null>(initialReady);
  const [loading, setLoading] = useState(false);

  const needsWebLogin = (isWebUi() || auth.mode === 'webui') && !auth.authenticated;

  useEffect(() => {
    if (needsWebLogin) {
      setReady(null);
      return;
    }
    if (ready !== null) return;
    let cancelled = false;
    setLoading(true);
    void loadAuthenticatedAppState(browserMockEnabled)
      .then((payload) => {
        if (!cancelled) setReady(payload);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [needsWebLogin, ready, browserMockEnabled]);

  if (needsWebLogin) {
    return (
      <I18nProvider syncNativeLocale={false}>
        <AppErrorBoundary>
          <Suspense fallback={null}>
            <WebLoginScreen version={auth.version} />
          </Suspense>
        </AppErrorBoundary>
      </I18nProvider>
    );
  }

  if (!ready || loading) {
    return null;
  }

  return (
    <I18nProvider syncNativeLocale={ready.connection?.remoteActive === false}>
      <AppErrorBoundary>
        <App initialConnection={ready.connection} browserMockEnabled={ready.browserMockEnabled} />
      </AppErrorBoundary>
    </I18nProvider>
  );
}

async function bootstrap() {
  const localeReady = ensureLocaleLoaded(detectInitialLocale());
  let auth = await initializeRuntimeTransport();
  let browserMockEnabled = false;
  if (import.meta.env.DEV && !hasBackend()) {
    const { installBrowserMock } = await import('./mocks/browserMock');
    browserMockEnabled = installBrowserMock() !== null;
    auth = getWebAuthSnapshot();
    void reloadCustomThemes();
  }

  const needsLogin = (isWebUi() || auth.mode === 'webui') && !auth.authenticated;
  const [initialReady] = await Promise.all([
    needsLogin ? Promise.resolve(null) : loadAuthenticatedAppState(browserMockEnabled),
    localeReady,
  ]);

  if (initialReady === null) {
    initializeTheme();
  }

  createRoot(document.getElementById('root')!).render(
    <StrictMode>
      <WebAuthGate initialReady={initialReady} browserMockEnabled={browserMockEnabled} />
    </StrictMode>,
  );
}

void bootstrap();
