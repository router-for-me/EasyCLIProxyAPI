import { RE2JS } from 're2js';

export type SensitivePattern = { pattern: string; replacement: string };

export function validSensitivePattern(pattern: unknown): boolean {
  if (typeof pattern !== 'string' || !pattern.trim()) return false;
  try {
    // Go allows repeated capture names and ASCII properties. Use a syntax-only
    // copy for the checker, preserving the original pattern and its references.
    let capture = 0;
    const check = pattern.replace(/\\Q[\s\S]*?(?:\\E|$)|\\[pP]\{\^?ASCII\}|\\[\s\S]|\(\?P?<\w+>/g, token => {
      if (token.startsWith('(')) return '(?P<group' + (++capture) + '>';
      if (/^\\[pP]\{/.test(token)) return token.replace('ASCII', 'Latin');
      return token;
    });
    RE2JS.compile(check);
    return true;
  } catch {
    return false;
  }
}

export function invalidSensitiveRule(rules: unknown): number | null {
  if (rules == null) return null;
  if (!Array.isArray(rules)) return 1;
  const index = rules.findIndex(rule => {
    const pattern = rule instanceof Map ? rule.get('pattern') : rule?.pattern;
    const replacement = rule instanceof Map ? rule.get('replacement') : rule?.replacement;
    return !validSensitivePattern(pattern) || (replacement !== undefined && typeof replacement !== 'string');
  });
  return index === -1 ? null : index + 1;
}
