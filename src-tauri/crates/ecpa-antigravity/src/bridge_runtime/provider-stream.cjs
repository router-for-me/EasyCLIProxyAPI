'use strict';

const { MAX_BODY } = require('./http-body.cjs');

const SSE_FIELDS = ['data', 'event', 'id', 'retry'];

function responseFormat(start, done, declaresSse) {
  if (!start) return undefined;
  if (start[0] === '{' || start[0] === '[') return 'JSON';
  if (start[0] === '<') throw new Error('模型服务返回了网页，未收到模型回复（format=HTML）。');
  if (declaresSse || start[0] === ':' || /^(?:data|event|id|retry)[:\r\n]/.test(start)) return 'SSE';
  if (SSE_FIELDS.some(field => field.startsWith(start))) return done ? 'SSE' : undefined;
  throw new Error('模型服务返回了无法识别的回复格式（format=unknown）。');
}

function sseFrame(block) {
  const data = [];
  let event;
  for (const line of block.split(/\r\n|\r|\n/)) {
    if (line.startsWith('data:')) data.push(line.slice(5).replace(/^ /, ''));
    else if (line.startsWith('event:')) event = line.slice(6).replace(/^ /, '');
  }
  if (!data.length) return undefined;
  const frame = { format: 'SSE', data: data.join('\n') };
  if (event) frame.event = event;
  return frame;
}

async function* readFrames(body, { format, declaresSse, signal } = {}) {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let buffer = '';
  let partialField = '';
  let bytes = 0;
  let ended = false;
  try {
    for (;;) {
      let read;
      try {
        read = await reader.read();
      } catch (error) {
        signal?.throwIfAborted();
        throw error;
      }
      const { value, done } = read;
      ended = done;
      const chunk = decoder.decode(value, { stream: !done });
      buffer += chunk;
      if (format !== 'SSE') {
        bytes += value?.byteLength ?? 0;
        if (!format) {
          const start = partialField ? partialField + chunk : chunk.trimStart();
          format = responseFormat(start, done, declaresSse);
          if (!format) partialField = start;
        }
        if (format !== 'SSE' && bytes > MAX_BODY) {
          throw new Error(`The model response exceeded the proxy size limit (format=${format ?? 'unknown'})`);
        }
      }
      if (format === 'SSE') {
        let boundary;
        while ((boundary = /\r\n\r\n|\r\n\n|\n\r\n|\n\n|\r\r/.exec(buffer))) {
          const frame = sseFrame(buffer.slice(0, boundary.index));
          buffer = buffer.slice(boundary.index + boundary[0].length);
          if (frame) yield frame;
        }
        if (done && buffer) {
          const frame = sseFrame(buffer);
          if (frame) yield frame;
        }
      } else if (done && format === 'JSON') {
        yield { format, data: buffer };
      } else if (done) {
        throw new Error('模型服务返回了空回复（format=empty · end=EOF）。');
      }
      if (done) return;
    }
  } finally {
    try {
      if (!ended) await reader.cancel().catch(() => {});
    } finally {
      reader.releaseLock();
    }
  }
}

async function* sseData(body) {
  for await (const frame of readFrames(body, { format: 'SSE' })) yield frame.data;
}

function responseFrames(response, { signal } = {}) {
  const contentType = response.headers.get('content-type')?.split(';', 1)[0].trim().toLowerCase();
  return readFrames(response.body, { declaresSse: contentType === 'text/event-stream', signal });
}

module.exports = { sseData, responseFrames };
