import { describe, expect, it } from 'bun:test';
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import ts from 'typescript';

const srcRoot = join(import.meta.dir, '..', 'src');

const SYNC_ARRAY_CALLBACK_METHODS = new Set([
  'every',
  'filter',
  'find',
  'findIndex',
  'findLast',
  'findLastIndex',
  'flatMap',
  'forEach',
  'map',
  'reduce',
  'reduceRight',
  'some',
  'sort',
]);

function walkSourceFiles(dir: string): string[] {
  const files: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const fullPath = join(dir, entry.name);
    if (entry.isDirectory()) {
      files.push(...walkSourceFiles(fullPath));
    } else if (/\.(ts|tsx)$/.test(entry.name)) {
      files.push(fullPath);
    }
  }
  return files;
}

function isSyncArrayCallback(fn: ts.FunctionLikeDeclarationBase): boolean {
  const parent = fn.parent;
  if (!parent || !ts.isCallExpression(parent)) return false;
  if (!ts.isPropertyAccessExpression(parent.expression)) return false;
  return SYNC_ARRAY_CALLBACK_METHODS.has(parent.expression.name.text);
}

function findDeferredCurrentTargetAccesses(filePath: string, code: string): string[] {
  const sf = ts.createSourceFile(
    filePath,
    code,
    ts.ScriptTarget.Latest,
    true,
    filePath.endsWith('.tsx') ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
  );
  const violations: string[] = [];
  const relPath = relative(srcRoot, filePath).replaceAll('\\', '/');

  function visit(node: ts.Node, fnStack: ts.FunctionLikeDeclarationBase[]) {
    const isFn =
      ts.isArrowFunction(node) ||
      ts.isFunctionExpression(node) ||
      ts.isFunctionDeclaration(node) ||
      ts.isMethodDeclaration(node);
    const nextStack = isFn ? [...fnStack, node] : fnStack;

    if (
      ts.isPropertyAccessExpression(node) &&
      node.name.text === 'currentTarget' &&
      ts.isIdentifier(node.expression)
    ) {
      const paramName = node.expression.text;
      let ownerIdx = -1;
      for (let i = nextStack.length - 1; i >= 0; i--) {
        const fn = nextStack[i];
        if (fn.parameters.some((p) => ts.isIdentifier(p.name) && p.name.text === paramName)) {
          ownerIdx = i;
          break;
        }
      }
      if (ownerIdx >= 0 && ownerIdx < nextStack.length - 1) {
        const nestedFns = nextStack.slice(ownerIdx + 1);
        const hasDeferredBoundary = nestedFns.some((fn) => !isSyncArrayCallback(fn));
        if (hasDeferredBoundary) {
          const { line } = sf.getLineAndCharacterOfPosition(node.getStart(sf));
          const snippet = code.split(/\r?\n/)[line]?.trim() ?? '';
          violations.push(`${relPath}:${line + 1} -> ${snippet}`);
        }
      }
    }

    ts.forEachChild(node, (child) => visit(child, nextStack));
  }

  visit(sf, []);
  return violations;
}

describe('DOM event currentTarget safety', () => {
  it('flags deferred currentTarget reads and allows eagerly captured values', () => {
    const broken = `
      const Comp = () => <input onChange={(e) => updateModels((ms) => ms.map((m) => ({ ...m, name: e.currentTarget.value })))} />;
    `;
    const safe = `
      const Comp = () => <input onChange={(e) => { const name = e.currentTarget.value; updateModels((ms) => ms.map((m) => ({ ...m, name }))); }} />;
    `;
    expect(findDeferredCurrentTargetAccesses(join(srcRoot, 'sample.tsx'), broken)).toHaveLength(1);
    expect(findDeferredCurrentTargetAccesses(join(srcRoot, 'sample.tsx'), safe)).toEqual([]);
  });

  it('never reads event.currentTarget inside deferred callbacks such as React state updaters', () => {
    const violations: string[] = [];
    for (const file of walkSourceFiles(srcRoot)) {
      const code = readFileSync(file, 'utf8');
      if (!code.includes('currentTarget')) continue;
      violations.push(...findDeferredCurrentTargetAccesses(file, code));
    }
    expect(violations).toEqual([]);
  });
});
