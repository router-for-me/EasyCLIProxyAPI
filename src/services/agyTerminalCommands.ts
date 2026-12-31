export type AgyShell = 'powershell' | 'unix';

export function agyTerminalCommands(shell: AgyShell, apiKey: string, baseUrl: string, directory?: string): string {
  if (!apiKey || !baseUrl || [apiKey, baseUrl, directory].some(value => value && /[\x00-\x1f\x7f\u2028\u2029]/.test(value))) return '';
  const windows = shell === 'powershell';
  // PowerShell also recognizes typographic single quotes as delimiters.
  const quote = (value: string) => windows
    ? `'${value.replace(/['\u2018-\u201b]/g, "$&$&")}'`
    : `'${value.replace(/'/g, "'\\''")}'`;
  const settings = directory
    ? quote(`${directory.replace(windows ? /[\\/]+$/ : /\/+$/, '')}/cpa-settings.json`)
    : '"$HOME/.gemini/antigravity-cli/cpa-settings.json"';
  const assign = (name: string, value: string) => windows
    ? `$env:${name} = ${quote(value)}`
    : `export ${name}=${quote(value)}`;
  return [
    assign('GEMINI_API_KEY', apiKey),
    assign('GOOGLE_GEMINI_BASE_URL', baseUrl),
    `agy --no-server --app_data_dir=antigravity-cli-cpa --settings ${settings}`,
  ].join('\n');
}
