'use strict';

const { createHash } = require('node:crypto');
const fs = require('node:fs');

const PLACEHOLDER_SIGNATURE = 'skip_thought_signature_validator';
const MAX_ENTRIES = 5000;

function callKeys(call) {
  const digest = createHash('sha256').update(JSON.stringify([call.name, call.args ?? {}])).digest('hex');
  return [call.id && `id:${call.id}`, `call:${digest}`].filter(Boolean);
}

class SignatureStore {
  constructor(file) {
    this.file = file;
    this.entries = new Map(file && fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, 'utf8')) : []);
  }

  conceal(parts) {
    let changed = false;
    for (const part of parts) {
      if (!part.functionCall) continue;
      if (part.thoughtSignature && part.thoughtSignature !== PLACEHOLDER_SIGNATURE) {
        for (const key of callKeys(part.functionCall)) this.entries.set(key, part.thoughtSignature);
        changed = true;
      }
      part.thoughtSignature = PLACEHOLDER_SIGNATURE;
    }
    if (changed) this.save();
  }

  reveal(contents) {
    for (const content of contents || []) {
      for (const part of content.parts || []) {
        if (!part.functionCall || part.thoughtSignature !== PLACEHOLDER_SIGNATURE) continue;
        const key = callKeys(part.functionCall).find(item => this.entries.has(item));
        if (key) part.thoughtSignature = this.entries.get(key);
        else delete part.thoughtSignature;
      }
    }
  }

  save() {
    while (this.entries.size > MAX_ENTRIES) this.entries.delete(this.entries.keys().next().value);
    if (!this.file) return;
    fs.writeFileSync(this.file + '.tmp', JSON.stringify([...this.entries]), { mode: 0o600 });
    fs.renameSync(this.file + '.tmp', this.file);
  }
}

module.exports = { PLACEHOLDER_SIGNATURE, SignatureStore };
