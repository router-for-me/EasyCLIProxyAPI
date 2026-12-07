const DEEPSEEK_CONFLICT_FLAGS = new Set([
  '--profile', '--patch', '--host', '--port', '--trusted-host', '--no-open', '--open',
]);

export const hasDeepSeekArgumentConflict = (arguments_: string[]) =>
  arguments_.some((argument) => DEEPSEEK_CONFLICT_FLAGS.has(argument.split('=')[0]));

export function parseAgentLaunchArguments(source: string): string[] | null {
  if (/[\x00-\x08\x0a-\x1f\x7f]/.test(source)) return null;
  const result: string[] = [];
  let value = '', started = false, quote = '';
  for (let i = 0; i < source.length; i += 1) {
    const ch = source[i];
    if (ch === '\0') return null;
    if (quote === "'") {
      if (ch === "'") quote = ''; else value += ch;
    } else if (ch === '\\') {
      const next = source[i + 1];
      if (next === undefined) return null;
      started = true;
      if (quote === '"' && !'$`"\\\n'.includes(next)) value += ch;
      else { i += 1; if (next !== '\n') value += next; }
    } else if (quote === '"') {
      if (ch === '"') quote = ''; else value += ch;
    } else if (ch === '"' || ch === "'") {
      quote = ch; started = true;
    } else if (' \t\n'.includes(ch)) {
      if (started) { result.push(value); value = ''; started = false; }
    } else if (ch === '#' && !started) {
      while (i < source.length && source[i] !== '\n') i += 1;
    } else {
      value += ch; started = true;
    }
  }
  if (quote) return null;
  if (started) result.push(value);
  return result;
}
