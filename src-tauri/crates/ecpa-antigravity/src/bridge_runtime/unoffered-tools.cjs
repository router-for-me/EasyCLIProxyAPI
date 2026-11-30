'use strict';

// Providers without native `allowed_tools` may call a tool from the stable tool list
// that was not offered on this turn. Intercept such calls locally, return an error tool
// result, and let the model continue within the same generation request.

function unavailableResult(part) {
  const { id, name } = part.functionCall;
  return {
    functionResponse: {
      id,
      name,
      response: { error: `Tool ${name} is not available at this step.` },
    },
  };
}

function screenReply(offered) {
  const said = [];
  const rejected = [];
  return {
    rejected,
    screen(chunk) {
      const candidate = chunk.candidates?.[0];
      if (!offered || !candidate) return chunk;
      const parts = candidate.content?.parts || [];
      const unoffered = parts.filter(part => part.functionCall && !offered.has(part.functionCall.name));
      const kept = parts.filter(part => !unoffered.includes(part));
      if (!unoffered.length || kept.some(part => part.functionCall)) {
        said.push(...structuredClone(kept.filter(part => !part.functionCall)));
        if (!unoffered.length) return chunk;
        return { ...chunk, candidates: [{ ...candidate, content: { ...candidate.content, parts: kept } }] };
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
