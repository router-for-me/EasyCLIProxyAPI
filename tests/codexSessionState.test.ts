import { describe, expect, it } from 'bun:test';
import {
  codexRepairIncomplete,
  codexSessionPageCounts,
  retainVisibleCodexSessionIds,
} from '../src/services/codexSessionState';

describe('Codex session page state', () => {
  it('only reports successful sync after both history and index verification', () => {
    const result = {
      targetProvider: 'cpa-gui', checkedFiles: 3, changedRolloutFiles: 1, sqliteRowsUpdated: 2,
      unresolvedFiles: [], mismatchedRows: 0, skippedLockedFiles: [], warnings: [],
      backupPath: null, encryptedContentWarning: null,
    };
    expect(codexRepairIncomplete(result)).toBeFalse();
    expect(codexRepairIncomplete({ ...result, mismatchedRows: null })).toBeTrue();
    expect(codexRepairIncomplete({ ...result, mismatchedRows: 1 })).toBeTrue();
    expect(codexRepairIncomplete({ ...result, unresolvedFiles: ['old.jsonl'] })).toBeTrue();
    expect(codexRepairIncomplete({ ...result, skippedLockedFiles: ['busy.jsonl'] })).toBeTrue();
    expect(codexRepairIncomplete({ ...result, warnings: ['unreadable'] })).toBeTrue();
  });

  it('counts active and archived sessions on the current page', () => {
    expect(codexSessionPageCounts([
      { archived: false },
      { archived: true },
      { archived: false },
    ])).toEqual({ active: 2, archived: 1 });
  });

  it('drops selections that are no longer on the visible page', () => {
    expect(Array.from(retainVisibleCodexSessionIds(
      new Set(['thread-a', 'thread-c']),
      [{ id: 'thread-a' }, { id: 'thread-b' }],
    ))).toEqual(['thread-a']);
  });
});
