import { useCallback, useEffect, useSyncExternalStore } from 'react';
import { dedupeAuthFiles } from '../services/authFiles';
import { managementApi, responseList } from '../services/managementApi';
import type { ReauthResult } from '../services/credentialReauth';
import type { AuthFile } from '../services/credentialSignIn';

export type { ReauthResult };

// Runs while the window is hidden too: an expired login matters most when nobody is looking.
const SIGN_IN_WATCH_INTERVAL_MS = 120_000;

type SignInModule = typeof import('../services/credentialSignIn');
type ReauthModule = typeof import('../services/credentialReauth');
type ReauthSnapshot = ReturnType<ReauthModule['getCredentialReauthSnapshot']>;

const EMPTY_ALERTS: readonly string[] = [];
const IDLE_REAUTH_SNAPSHOT: ReauthSnapshot = {
  pending: null,
  openFailure: null,
  completedRevision: 0,
};

let signInMod: SignInModule | null = null;
let signInPromise: Promise<SignInModule> | null = null;
const alertListeners = new Set<() => void>();
const prefListeners = new Set<() => void>();

function loadSignInModule(): Promise<SignInModule> {
  if (signInMod) return Promise.resolve(signInMod);
  return (signInPromise ??= import('../services/credentialSignIn').then((mod) => {
    signInMod = mod;
    mod.subscribeSignInAlerts(() => alertListeners.forEach((fn) => fn()));
    mod.subscribeSignInNotificationsPreference(() => prefListeners.forEach((fn) => fn()));
    alertListeners.forEach((fn) => fn());
    prefListeners.forEach((fn) => fn());
    return mod;
  }));
}

let reauthMod: ReauthModule | null = null;
let reauthPromise: Promise<ReauthModule> | null = null;
const reauthListeners = new Set<() => void>();

function loadReauthModule(): Promise<ReauthModule> {
  if (reauthMod) return Promise.resolve(reauthMod);
  return (reauthPromise ??= import('../services/credentialReauth').then((mod) => {
    reauthMod = mod;
    mod.subscribeCredentialReauth(() => reauthListeners.forEach((fn) => fn()));
    reauthListeners.forEach((fn) => fn());
    return mod;
  }));
}

const subscribeAlerts = (listener: () => void) => {
  alertListeners.add(listener);
  return () => { alertListeners.delete(listener); };
};
const getAlertsSnapshot = (): readonly string[] => signInMod ? signInMod.readSignInAlerts() : EMPTY_ALERTS;

const subscribePref = (listener: () => void) => {
  prefListeners.add(listener);
  void loadSignInModule();
  return () => { prefListeners.delete(listener); };
};
const getPrefSnapshot = (): boolean => signInMod ? signInMod.signInNotificationsEnabled() : true;
const updateSignInNotificationsPreference = (enabled: boolean) => {
  if (signInMod) {
    signInMod.setSignInNotificationsEnabled(enabled);
  } else {
    void loadSignInModule().then((mod) => mod.setSignInNotificationsEnabled(enabled));
  }
};

const subscribeReauth = (listener: () => void) => {
  reauthListeners.add(listener);
  void loadReauthModule();
  return () => { reauthListeners.delete(listener); };
};
const getReauthSnapshot = (): ReauthSnapshot =>
  reauthMod ? reauthMod.getCredentialReauthSnapshot() : IDLE_REAUTH_SNAPSHOT;

/** App-level poll of `/credentials` that feeds sign-in badges and notifications. */
export function useCredentialSignInWatch(enabled: boolean, targetRevision?: number) {
  useEffect(() => {
    if (!enabled) return undefined;
    let disposed = false;
    let timer: number | undefined;

    void loadSignInModule().then((signIn) => {
      if (disposed) return;
      const check = () => {
        const fingerprint = signIn.currentCredentialConnectionFingerprint();
        void managementApi.get('/credentials')
          .then((payload) => {
            if (disposed || signIn.currentCredentialConnectionFingerprint() !== fingerprint) return;
            signIn.observeCredentialSignIn(dedupeAuthFiles(responseList(payload, 'files')));
          })
          .catch(() => undefined);
      };
      check();
      timer = window.setInterval(check, SIGN_IN_WATCH_INTERVAL_MS);
    });

    return () => {
      disposed = true;
      if (timer !== undefined) window.clearInterval(timer);
    };
  }, [enabled, targetRevision]);
}

export const useSignInAlerts = () => useSyncExternalStore(subscribeAlerts, getAlertsSnapshot, getAlertsSnapshot);

export function useSignInNotificationsPreference() {
  const enabled = useSyncExternalStore(subscribePref, getPrefSnapshot, getPrefSnapshot);
  return [enabled, updateSignInNotificationsPreference] as const;
}

/**
 * Runs the built-in OAuth flow in place for one credential via a shared session
 * controller so switching pages does not drop polling or post-login cleanup.
 */
export function useCredentialReauth() {
  const state = useSyncExternalStore(subscribeReauth, getReauthSnapshot, getReauthSnapshot);

  const signInAgain = useCallback(
    async (file: AuthFile, currentFiles?: readonly AuthFile[]): Promise<ReauthResult> => {
      const mod = await loadReauthModule();
      return mod.startCredentialReauth(file, currentFiles);
    },
    [],
  );

  const cancel = useCallback(() => {
    reauthMod?.cancelCredentialReauth();
  }, []);

  return {
    pending: state.pending,
    openFailure: state.openFailure,
    completedRevision: state.completedRevision,
    signInAgain,
    cancel,
  };
}
