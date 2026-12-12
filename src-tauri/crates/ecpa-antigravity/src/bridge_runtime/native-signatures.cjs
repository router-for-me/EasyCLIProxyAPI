'use strict';

const { createHash } = require('node:crypto');
const fs = require('node:fs');
const { orderedJsonValue } = require('./canonical-json.cjs');

const PLACEHOLDER_SIGNATURE = 'skip_thought_signature_validator';
const PROTOJSON_PLACEHOLDER = Buffer.from(PLACEHOLDER_SIGNATURE, 'base64url').toString('base64');
const MAX_SIGNATURES = 5000;

function update(hash, value) {
  hash.update(JSON.stringify(orderedJsonValue(value)) + '\n');
}

function isPlaceholder(signature) {
  return signature === PLACEHOLDER_SIGNATURE || signature === PROTOJSON_PLACEHOLDER;
}

class SignatureStore {
  constructor(file) {
    this.file = file;
    this.entries = new Map(this.read());
  }

  read() {
    try {
      return this.file && fs.existsSync(this.file) ? JSON.parse(fs.readFileSync(this.file, 'utf8')) : [];
    } catch {
      return [];
    }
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
          if (isPlaceholder(part.thoughtSignature) || (sessionId && !part.thoughtSignature)) {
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

    const conceal = parts => {
      let changed = false;
      for (const part of parts) {
        if (!part.functionCall) continue;
        const call = part.functionCall;
        if (sessionId && part.thoughtSignature && !isPlaceholder(part.thoughtSignature)) {
          for (const key of [keyForId(call.id), keyForCall(call)].filter(Boolean)) {
            const previous = this.entries.get(key);
            const next = previous === undefined || previous === part.thoughtSignature ? part.thoughtSignature : null;
            this.entries.delete(key);
            this.entries.set(key, next);
            changed = true;
          }
        }
        part.thoughtSignature = PLACEHOLDER_SIGNATURE;
        addCall(call);
      }
      if (!changed) return;
      while (this.entries.size > MAX_SIGNATURES) this.entries.delete(this.entries.keys().next().value);
      this.save();
    };
    return { conceal };
  }

  save() {
    if (!this.file) return;
    const temporary = `${this.file}.${process.pid}.tmp`;
    try {
      fs.writeFileSync(temporary, JSON.stringify([...this.entries]), { mode: 0o600 });
      fs.renameSync(temporary, this.file);
    } catch (error) {
      console.error('[ecpa-antigravity] 无法保存模型签名状态：', error.message);
    }
  }
}

module.exports = { PLACEHOLDER_SIGNATURE, SignatureStore };
