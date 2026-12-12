'use strict';

const HIDDEN = '[已隐去]';
const REQUEST_ID_HEADERS = ['x-request-id', 'request-id', 'x-goog-request-id', 'x-ms-request-id', 'x-amzn-requestid'];
const SYSTEM_ERROR_CODE = /^[A-Z][A-Z0-9_]{1,63}$/;
const SECRET = /(\b(?:proxy[-_ ]?authorization|authorization|(?:(?:x[-_])?(?:goog[-_]|openai[-_]|anthropic[-_])?)api[-_ ]?key(?: provided)?|(?:access|refresh|id|oauth|bearer)[-_ ]?token|client[-_ ]?secret|password)\b["']?[ \t]*(?:[:=][ \t]*|\bis[ \t]+))(?:(?:Bearer|Basic)[ \t]+)?(?:"[^"\r\n]*"|'[^'\r\n]*'|\[已隐去\]|[^\s,;)\]}>]+)/gi;
const TOKEN = /\b(?:sk-[\w-]{8,}|(?:gsk_|sess-|xai-)[\w-]{8,}|ya29\.[\w.-]{8,}|AIza[\w-]{25,}|1\/\/[\w-]{8,}|eyJ[\w-]{8,}\.[\w-]{8,}\.[\w-]{8,})/g;
const DATA_URL = /\b(data:[^\s<>"'()[\]{},;]*(?:;[^\s<>"'()[\]{},;]+)*,)(?!\[已隐去\])[^\s<>"'()[\]{}]+/gi;

class ModelProviderError extends Error {}

function redactUrl(value) {
  try {
    const url = new URL(value);
    return url.origin + url.pathname;
  } catch {
    return '[已隐去网址]';
  }
}

function redactErrorText(value) {
  return String(value ?? '').trim()
    .replace(DATA_URL, '$1' + HIDDEN)
    .replace(/https?:\/\/(?:\[[\da-f:.]+\]|[^\s<>"'()[\]{}])+/gi, redactUrl)
    .replace(/(\b(?:cookie|set-cookie)\b["']?[ \t]*[:=][ \t]*)[^\n]*/gi, '$1' + HIDDEN)
    .replace(SECRET, '$1' + HIDDEN)
    .replace(/\b(?:Bearer[ \t]+[A-Za-z0-9._~+/=-]{8,}|Basic[ \t]+[A-Za-z0-9+/=]{12,})/gi, HIDDEN)
    .replace(TOKEN, HIDDEN)
    .replace(/\b[\w.%+-]+@[\w.-]+\.[a-z]{2,}\b/gi, HIDDEN);
}

function emptyModelOutputError() {
  return Object.assign(new Error('The model returned no text or tool calls'), { code: 'MODEL_OUTPUT_EMPTY' });
}

function errorText(value, apiKey) {
  if (typeof value !== 'string') return '';
  const text = apiKey ? value.replaceAll(apiKey, HIDDEN) : value;
  return redactErrorText(text).slice(0, 500);
}

function identifier(value, apiKey) {
  if (Number.isSafeInteger(value)) return String(value);
  if (typeof value !== 'string' || !/^[a-z\d_.:[\]-]{1,128}$/i.test(value) || (apiKey && value.includes(apiKey))) return '';
  return errorText(value, apiKey);
}

function systemCode(value, apiKey) {
  return typeof value === 'string' && SYSTEM_ERROR_CODE.test(value) ? identifier(value, apiKey) : '';
}

function modelFailureMessage(error, apiKey) {
  if (error instanceof ModelProviderError) return error.message;
  const message = errorText(error?.message, apiKey) || '模型请求失败。';
  const cause = error?.cause;
  const parts = [systemCode(error?.code, apiKey), identifier(cause?.code, apiKey), errorText(cause?.message, apiKey)];
  return [message, ...new Set(parts.filter(part => part && !message.includes(part)))].join(' · ');
}

function upstreamProblem(body) {
  let problem = body;
  for (let i = 0; i < 4; i++) {
    const nested = problem?.error ?? problem?.detail ?? problem?.response?.error;
    if (!nested) break;
    problem = nested;
  }
  return problem;
}

function withProviderDetails(error, response, body, apiKey, diagnostics = []) {
  if (error instanceof ModelProviderError) return error;
  const message = modelFailureMessage(error, apiKey);
  const problem = body && typeof body === 'object' ? upstreamProblem(body) : undefined;
  const requestId = [
    ...REQUEST_ID_HEADERS.map(name => response.headers.get(name)),
    body?.request_id, body?.requestId, body?.response?.request_id, body?.response?.requestId,
    problem?.request_id, problem?.requestId,
  ].map(value => identifier(value, apiKey)).find(Boolean);
  const code = identifier(typeof problem === 'string' ? problem : problem?.code, apiKey);
  const fields = [
    ['code', code],
    ['type', identifier(problem?.type, apiKey)],
    ['param', identifier(problem?.param, apiKey)],
    ['request_id', requestId],
  ];
  const description = errorText(typeof problem === 'string' && !code ? problem : problem?.message, apiKey);
  const status = response.status && `HTTP ${response.status}`;
  const extras = status && !message.includes(status) ? [status] : [];
  extras.push(...diagnostics);
  for (const [label, value] of fields) {
    if (value) extras.push(`${label}=${value}`);
  }
  if (description && !message.includes(description)) extras.push(description);
  return Object.assign(new ModelProviderError([message, ...extras].join(' · ')), {
    code: error.code,
    ...(error.cause && { cause: error.cause }),
    ...(error.transientStream === true && { transientStream: true }),
    ...(error.transientStreamFailure === true && { transientStreamFailure: true }),
    ...(error.downstreamFailure === true && { downstreamFailure: true }),
  });
}

module.exports = { emptyModelOutputError, modelFailureMessage, redactErrorText, upstreamProblem, withProviderDetails };
