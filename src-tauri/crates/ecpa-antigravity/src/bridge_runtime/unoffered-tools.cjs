'use strict';

const { signatureFor, signatureFrom } = require('./responses-output.cjs');

function unavailableResult(part) {
  const { id, name } = part.functionCall;
  return { functionResponse: { id, name, response: { error: `Tool ${name} is not available at this step.` } } };
}

function filterOfferedParts(parts, offered) {
  const kept = [];
  let pendingPrefix = [];
  for (const part of parts) {
    if (part.functionCall && !offered.has(part.functionCall.name)) {
      const metadata = signatureFrom(part.thoughtSignature);
      if (metadata?.prefix.length) pendingPrefix.push(...metadata.prefix);
      continue;
    }
    if (part.functionCall && pendingPrefix.length) {
      const metadata = signatureFrom(part.thoughtSignature);
      if (metadata) {
        kept.push({ ...part, thoughtSignature: signatureFor(metadata.call, [...pendingPrefix, ...metadata.prefix]) });
        pendingPrefix = [];
        continue;
      }
    }
    kept.push(part);
  }
  return kept;
}

function screenReply(offered) {
  const said = [];
  const rejected = [];
  let dropped = 0;
  return {
    rejected,
    get dropped() { return dropped; },
    screen(chunk) {
      const candidate = chunk.candidates?.[0];
      if (!offered || !candidate) return chunk;
      const parts = candidate.content?.parts || [];
      const unoffered = parts.filter(part => part.functionCall && !offered.has(part.functionCall.name));
      const kept = parts.filter(part => !unoffered.includes(part));
      if (!unoffered.length || kept.some(part => part.functionCall)) {
        said.push(...structuredClone(kept.filter(part => !part.functionCall)));
        if (!unoffered.length) return chunk;
        dropped += unoffered.length;
        return { ...chunk, candidates: [{ ...candidate, content: { ...candidate.content, parts: filterOfferedParts(parts, offered) } }] };
      }
      said.push(...structuredClone(kept));
      rejected.push(...structuredClone(unoffered));
      return undefined;
    },
    continued(request) {
      return {
        ...request,
        contents: [
          ...(request.contents || []),
          { role: 'model', parts: [...said, ...rejected] },
          { role: 'user', parts: rejected.map(unavailableResult) },
        ],
      };
    },
  };
}

module.exports = { screenReply };
