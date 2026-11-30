'use strict';

// Keeps provider reasoning signatures local while passing the standard placeholder to the host.
const { createHash } = require('node:crypto');
const fs = require('node:fs');

const PLACEHOLDER_SIGNATURE = 'skip_thought_signature_validator';
const MAX_ENTRIES = 5000;

function canonical(value) {
  if (Array.isArray(value)) return value.map(canonical);
  if (!value || typeof value !== 'object') return value;
  return Object.fromEntries(Object.keys(value).sort().map(key => [key, canonical(value[key])]));
}

function update(hash, value) {
  hash.update(JSON.stringify(canonical(value)) + '\n');
}

class SignatureStore {
  constructor(file) {
    this.file = file;
    this.entries = new Map(file && fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, 'utf8')) : []);
  }

  track({ connectionId, sessionId }, contents) {
    const hash = createHash('sha256');
    update(hash, [connectionId, sessionId]);
    const scope = hash.copy().digest('hex');
    const keyForId = id => id && `v2:id:${scope}:${id}`;
    const keyForCall = call => {
      const prefix = hash.copy();
      update(prefix, ['call', call.name, call.args ?? {}]);
      return `v2:history:${prefix.digest('hex')}`;
    };
    const addCall = call => update(hash, ['call', call.name, call.args ?? {}]);

    for (const content of contents || []) {
      for (const part of content.parts || []) {
        if (part.functionCall) {
          const call = part.functionCall;
          if (part.thoughtSignature === PLACEHOLDER_SIGNATURE) {
            const signature = sessionId && (this.entries.get(keyForId(call.id)) || this.entries.get(keyForCall(call)));
            if (signature) part.thoughtSignature = signature;
            else delete part.thoughtSignature;
          }
          addCall(call);
        } else if (part.functionResponse) {
          const { name, response, parts } = part.functionResponse;
          update(hash, ['result', name, response, parts]);
        } else if (content.role !== 'model') {
          update(hash, ['user', part]);
        }
      }
    }

    return {
      conceal: parts => {
        let changed = false;
        for (const part of parts) {
          if (!part.functionCall) continue;
          const call = part.functionCall;
          if (sessionId && part.thoughtSignature && part.thoughtSignature !== PLACEHOLDER_SIGNATURE) {
            for (const key of [keyForId(call.id), keyForCall(call)].filter(Boolean)) {
              const previous = this.entries.get(key);
              // Avoid guessing when regenerated turns produce different signatures at the same position.
              this.entries.set(key, previous === undefined || previous === part.thoughtSignature ? part.thoughtSignature : null);
            }
            changed = true;
          }
          part.thoughtSignature = PLACEHOLDER_SIGNATURE;
          addCall(call);
        }
        if (changed) this.save();
      },
    };
  }

  save() {
    while (this.entries.size > MAX_ENTRIES) this.entries.delete(this.entries.keys().next().value);
    if (!this.file) return;
    fs.writeFileSync(this.file + '.tmp', JSON.stringify([...this.entries]), { mode: 0o600 });
    fs.renameSync(this.file + '.tmp', this.file);
  }
}

module.exports = { PLACEHOLDER_SIGNATURE, SignatureStore };
