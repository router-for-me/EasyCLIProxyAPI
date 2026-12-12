'use strict';

const MAX_BODY = 64 * 1024 * 1024;
const MAX_REQUEST_BODY = 256 * 1024 * 1024;

function bodyTooLargeError() {
  return Object.assign(new Error('Request body exceeds the proxy limit'), { code: 'BODY_TOO_LARGE' });
}

async function readBody(request, limit = MAX_BODY) {
  const inbound = Boolean(request.method);
  if (inbound && Number(request.headers['content-length']) > limit) throw bodyTooLargeError();

  const chunks = [];
  let size = 0;
  const stream = inbound ? request.iterator({ destroyOnReturn: false }) : request;
  for await (const chunk of stream) {
    size += chunk.length;
    if (size > limit) throw bodyTooLargeError();
    chunks.push(chunk);
  }
  return Buffer.concat(chunks, size);
}

module.exports = { bodyTooLargeError, readBody, MAX_BODY, MAX_REQUEST_BODY };
