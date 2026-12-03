import { afterEach, describe, expect, test } from 'bun:test';
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { copyTextToClipboard } from '../src/services/clipboard';

const originalNavigator = globalThis.navigator;
const originalWindow = globalThis.window;
const originalDocument = globalThis.document;
const originalHTMLElement = globalThis.HTMLElement;

afterEach(() => {
  Object.defineProperty(globalThis, 'navigator', { value: originalNavigator, configurable: true, writable: true });
  Object.defineProperty(globalThis, 'window', { value: originalWindow, configurable: true, writable: true });
  Object.defineProperty(globalThis, 'document', { value: originalDocument, configurable: true, writable: true });
  Object.defineProperty(globalThis, 'HTMLElement', { value: originalHTMLElement, configurable: true, writable: true });
});

function installMockDom(options: {
  execResult?: boolean;
  insideDialog?: boolean;
} = {}) {
  class FakeHTMLElement {
    isConnected = true;
    focusCalls: unknown[] = [];
    focus(arg?: unknown) {
      this.focusCalls.push(arg);
    }
    closest(selector: string) {
      if (selector === 'dialog[open]' && options.insideDialog) {
        return dialog;
      }
      return null;
    }
  }

  const bodyChildren: unknown[] = [];
  const dialogChildren: unknown[] = [];
  const body = {
    appendChild(node: unknown) { bodyChildren.push(node); return node; },
    removeChild(node: unknown) {
      const idx = bodyChildren.indexOf(node);
      if (idx >= 0) bodyChildren.splice(idx, 1);
      return node;
    },
  };
  const dialog = {
    appendChild(node: unknown) { dialogChildren.push(node); return node; },
    removeChild(node: unknown) {
      const idx = dialogChildren.indexOf(node);
      if (idx >= 0) dialogChildren.splice(idx, 1);
      return node;
    },
  };
  const activeButton = new FakeHTMLElement();
  let createdTextarea: {
    value: string;
    selected: boolean;
    selectionRange: [number, number] | null;
    focused: boolean;
    attrs: Record<string, string>;
    style: Record<string, string>;
    setAttribute: (k: string, v: string) => void;
    focus: () => void;
    select: () => void;
    setSelectionRange: (start: number, end: number) => void;
  } | null = null;
  const execCalls: string[] = [];

  Object.defineProperty(globalThis, 'HTMLElement', { value: FakeHTMLElement, configurable: true, writable: true });
  Object.defineProperty(globalThis, 'document', {
    value: {
      body,
      activeElement: activeButton,
      createElement(tag: string) {
        if (tag !== 'textarea') throw new Error(`unexpected tag: ${tag}`);
        createdTextarea = {
          value: '',
          selected: false,
          selectionRange: null,
          focused: false,
          attrs: {},
          style: {},
          setAttribute(k: string, v: string) { this.attrs[k] = v; },
          focus() { this.focused = true; },
          select() { this.selected = true; },
          setSelectionRange(start: number, end: number) { this.selectionRange = [start, end]; },
        };
        return createdTextarea;
      },
      execCommand(cmd: string) {
        execCalls.push(cmd);
        return options.execResult ?? true;
      },
    },
    configurable: true,
    writable: true,
  });

  return {
    bodyChildren,
    dialogChildren,
    activeButton,
    execCalls,
    getTextarea: () => createdTextarea,
  };
}

describe('copyTextToClipboard', () => {
  test('uses navigator.clipboard.writeText in secure contexts', async () => {
    const written: string[] = [];
    Object.defineProperty(globalThis, 'window', { value: { isSecureContext: true }, configurable: true, writable: true });
    Object.defineProperty(globalThis, 'navigator', {
      value: { clipboard: { writeText: async (text: string) => { written.push(text); } } },
      configurable: true,
      writable: true,
    });
    const dom = installMockDom();

    await copyTextToClipboard('http://127.0.0.1:8317/v1');

    expect(written).toEqual(['http://127.0.0.1:8317/v1']);
    expect(dom.execCalls).toEqual([]);
  });

  test('falls back to textarea execCommand on non-HTTPS LAN origins where clipboard API is unavailable', async () => {
    Object.defineProperty(globalThis, 'window', { value: { isSecureContext: false }, configurable: true, writable: true });
    Object.defineProperty(globalThis, 'navigator', { value: {}, configurable: true, writable: true });
    const dom = installMockDom();

    await copyTextToClipboard('sk-test-123');

    expect(dom.execCalls).toEqual(['copy']);
    expect(dom.getTextarea()?.value).toBe('sk-test-123');
    expect(dom.getTextarea()?.selected).toBe(true);
    expect(dom.getTextarea()?.selectionRange).toEqual([0, 'sk-test-123'.length]);
    expect(dom.bodyChildren).toEqual([]);
    expect(dom.activeButton.focusCalls.length).toBe(1);
  });

  test('falls back to execCommand when async clipboard writeText rejects', async () => {
    Object.defineProperty(globalThis, 'window', { value: { isSecureContext: true }, configurable: true, writable: true });
    Object.defineProperty(globalThis, 'navigator', {
      value: { clipboard: { writeText: async () => { throw new Error('NotAllowedError'); } } },
      configurable: true,
      writable: true,
    });
    const dom = installMockDom();

    await copyTextToClipboard('fallback-value');

    expect(dom.execCalls).toEqual(['copy']);
    expect(dom.getTextarea()?.value).toBe('fallback-value');
    expect(dom.bodyChildren).toEqual([]);
  });

  test('mounts temporary textarea inside an open dialog and cleans up on failure', async () => {
    Object.defineProperty(globalThis, 'window', { value: { isSecureContext: false }, configurable: true, writable: true });
    Object.defineProperty(globalThis, 'navigator', { value: {}, configurable: true, writable: true });
    const dom = installMockDom({ insideDialog: true, execResult: false });

    await expect(copyTextToClipboard('in-dialog')).rejects.toThrow('Copy command returned false');
    expect(dom.dialogChildren).toEqual([]);
    expect(dom.bodyChildren).toEqual([]);
    expect(dom.activeButton.focusCalls.length).toBe(1);
  });

  test('all source files route clipboard writes through src/services/clipboard.ts', () => {
    const srcRoot = join(import.meta.dir, '..', 'src');
    const walk = (dir: string): string[] =>
      readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
        const full = join(dir, entry.name);
        if (entry.isDirectory()) return walk(full);
        return /\.tsx?$/.test(entry.name) ? [full] : [];
      });
    const directCalls: string[] = [];
    for (const file of walk(srcRoot)) {
      const rel = relative(srcRoot, file).replaceAll('\\', '/');
      if (rel === 'services/clipboard.ts') continue;
      const content = readFileSync(file, 'utf8');
      if (content.includes('navigator.clipboard') && content.includes('writeText')) {
        directCalls.push(rel);
      }
    }
    expect(directCalls).toEqual([]);
  });
});
