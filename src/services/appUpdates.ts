import { invoke } from './platform';
import type { AppLocale } from '../i18n/index';

export type AppUpdateInfo = {
  currentVersion: string;
  latestVersion: string;
  updateAvailable: boolean;
  releaseUrl: string;
  releaseNotes: Partial<Record<AppLocale, string>> | null;
  skippedReleaseNotes?: { version: string; releaseNotes: Partial<Record<AppLocale, string>> }[];
  publishedAt: string;
  autoUpdateSupported: boolean;
  preserveCoreSupported?: boolean;
  downloadUrl: string | null;
  downloadFileName: string | null;
  downloadSizeBytes: number | null;
  unsupportedReason: string | null;
  directoryIssue?: {
    kind: 'readOnly' | 'permissionDenied';
    path: string;
    platform: string;
  };
};

export type AppUpdateTask = {
  running: boolean;
  preserveCore?: boolean;
  cancellable: boolean;
  phase: AppUpdatePhase;
  targetVersion: string | null;
  downloadedBytes: number;
  totalBytes: number | null;
  percent: number | null;
  message: string | null;
};

export type AppUpdatePhase =
  | 'idle'
  | 'checking'
  | 'available'
  | 'downloading'
  | 'verifying'
  | 'staging'
  | 'waitingForExit'
  | 'restarting'
  | 'completed'
  | 'cancelled'
  | 'failed';

export const checkAppUpdate = (): Promise<AppUpdateInfo> =>
  invoke<AppUpdateInfo>('check_app_update');

export const getAppUpdateTask = (): Promise<AppUpdateTask> =>
  invoke<AppUpdateTask>('get_app_update_task');

export const startAppUpdate = (preserveCore: boolean, expectedVersion: string): Promise<AppUpdateTask | null> =>
  invoke<AppUpdateTask | null>('start_app_update', { preserveCore, expectedVersion });

export const cancelAppUpdate = (): Promise<void> =>
  invoke<void>('cancel_app_update');
