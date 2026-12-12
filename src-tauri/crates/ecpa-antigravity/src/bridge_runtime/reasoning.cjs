'use strict';

const STANDARD = ['low', 'medium', 'high'];
const EXTENDED = [...STANDARD, 'xhigh'];
const MAXIMUM = [...EXTENDED, 'max'];

const VENDOR_EFFORTS = [
  [/^glm-5\.[34]/, ['low', 'high', 'max']],
  [/^glm-5\.2/, ['none', 'high', 'max']],
  [/^deepseek-(flash|v4)/, ['none', 'low', 'high', 'max']],
  [/^kimi-k3/, ['low', 'high', 'max']],
  [/^qwen4-max/, ['none', 'low', 'high', 'xhigh']],
  [/^qwen3\.8-/, ['none', 'low', 'medium', 'xhigh']],
  [/^doubao-seed-(2-1|evolving)/, ['minimal', ...STANDARD]],
  [/^minimax-m3\.1-flash/, MAXIMUM],
  [/^grok-4\.[67]/, EXTENDED],
  [/^grok-4\.5/, STANDARD],
  [/^gemini-4-(neon|hydrogen)/, EXTENDED],
  [/^gemini-4-(carbon|argon)/, STANDARD],
  [/^gemini-3(\.\d+)?-flash/, ['minimal', ...STANDARD]],
  [/^gemini-2\.5-flash/, ['none', ...STANDARD]],
  [/^gemini-2\.5-pro/, STANDARD],
];

function knownEfforts(model) {
  const name = String(model || '').toLowerCase().split('/').pop();
  switch (name.replace(/-\d{4}-\d{2}-\d{2}$/, '')) {
    case 'gpt-6.2-astra':
    case 'gpt-6.2-sol':
    case 'gpt-6.1-sol':
    case 'gpt-6-astra': return MAXIMUM;
    case 'gpt-6.1-terra':
    case 'gpt-6-sol':
    case 'gpt-6-luna':
    case 'gpt-5.6':
    case 'gpt-5.6-sol':
    case 'gpt-5.6-terra':
    case 'gpt-5.6-luna': return ['none', ...MAXIMUM];
    case 'gpt-5.5':
    case 'gpt-5.4':
    case 'gpt-5.2': return ['none', ...EXTENDED];
    case 'gpt-5':
    case 'gpt-5-mini':
    case 'gpt-5-nano': return ['minimal', ...STANDARD];
    case 'o3':
    case 'o3-mini':
    case 'o4-mini': return STANDARD;
    default: return VENDOR_EFFORTS.find(([pattern]) => pattern.test(name))?.[1] ?? [];
  }
}

// Explicit user override (including [] for bare model) > configured/discovered efforts > built-in model recognition.
function effortsFor(connection) {
  if (Array.isArray(connection.effortOverride)) return connection.effortOverride;
  if (Array.isArray(connection.reasoningEfforts)) return connection.reasoningEfforts;
  return knownEfforts(connection.model);
}

function reasoningVariants(connection) {
  const model = connection.model;
  const id = model.replace(/[^a-zA-Z0-9._-]+/g, '-').replace(/^-+|-+$/g, '') || 'external-model';
  const efforts = effortsFor(connection);
  return [
    { id, label: model },
    ...efforts.map(effort => ({ id: id + '-' + effort, label: model + ' · ' + effort, effort })),
  ];
}

const OPENAI_ORIGIN = 'https://api.openai.com';

function isOfficialOpenAI(connection) {
  try {
    return new URL(connection.baseUrl).origin === OPENAI_ORIGIN;
  } catch {
    return false;
  }
}

function usesResponses(connection, request, effort) {
  const mode = connection?.wireMode ?? connection?.wireApi;
  if (mode === 'responses') return true;
  if (mode === 'chat_completions') return false;
  return isOfficialOpenAI(connection) && knownEfforts(connection.model).length > 0 &&
    (effort !== undefined || request.tools?.length > 0);
}

module.exports = {
  effortsFor,
  reasoningVariants,
  usesResponses,
  usesOpenAIResponses: usesResponses,
  isOfficialOpenAI,
  knownEfforts,
};
