/// <reference lib="es2022.intl" />

const MASK = '***';
const EMAIL_PATTERN = /[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}/g;
const URL_USERINFO_PATTERN = /([A-Za-z][A-Za-z0-9+.-]*:\/\/)[^\s/?#]+@/g;
const segmenter = typeof Intl.Segmenter === 'function' ? new Intl.Segmenter() : undefined;
const characters = (value: string) => segmenter && /[^\x00-\x7f]/.test(value)
  ? Array.from(segmenter.segment(value), ({ segment }) => segment)
  : Array.from(value);
const escapeRegExp = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

function maskOpaqueIdentifier(value: string): string {
  const text = value.trim();
  if (!text) return value;
  const chars = characters(text);
  if (chars.length <= 4) return MASK;
  const visible = chars.length > 10 ? 2 : 1;
  return `${chars.slice(0, visible).join('')}${MASK}${chars.slice(-visible).join('')}`;
}

export function maskEmail(email: string): string {
  const text = email.trim();
  const at = text.lastIndexOf('@');
  if (at <= 0 || at === text.length - 1) return maskOpaqueIdentifier(email);
  const local = characters(text.slice(0, at));
  const domain = text.slice(at + 1);
  const dot = domain.lastIndexOf('.');
  const host = characters(dot > 0 ? domain.slice(0, dot) : domain);
  const suffix = dot > 0 ? domain.slice(dot) : '';
  return `${local.slice(0, local.length > 4 ? 2 : 1).join('')}${MASK}@${host[0] ?? ''}${MASK}${suffix}`;
}

export function maskIdentifier(value: string): string {
  const text = value.trim();
  if (!text) return value;
  const at = text.lastIndexOf('@');
  if (at > 0 && at < text.length - 1) return maskEmail(text);
  return maskOpaqueIdentifier(value);
}

// The credential list can omit an account ID that is still part of the filename.
// Only infer an identifier for display, never for matching text in other fields.
export function maskCredentialFileName(name: string, provider: string, identities: readonly string[]): string {
  const masked = maskSensitiveText(name, identities);
  const prefix = provider.trim().toLowerCase();
  if (masked !== name || !prefix || !name.toLowerCase().startsWith(prefix + '-') || !/\.json$/i.test(name)) return masked;
  const account = name.slice(prefix.length + 1, -5);
  return name.slice(0, prefix.length + 1) + maskIdentifier(account) + name.slice(-5);
}

const identityVariants = (identity: string) => {
  const value = identity.trim();
  if (!value) return [];
  if (value.length < 3) return [value];
  const variants = new Set([value]);
  if (value.includes('@')) {
    variants.add(value.replace(/[@.]/g, '_'));
    variants.add(value.replace(/[@.]/g, '-'));
    variants.add(value.replace('@', '_'));
  }
  return [...variants].sort((a, b) => b.length - a.length);
};

export function maskSensitiveText(text: string, identities: readonly string[] = []): string {
  if (!text) return text;
  const entries: { variant: string; replacement: string }[] = [];
  for (const identity of identities) {
    const replacement = maskIdentifier(identity);
    for (const variant of identityVariants(identity)) {
      entries.push({ variant, replacement });
    }
  }
  // Hide userinfo before a known identity can split a URL at its @ sign.
  let masked = text.replace(URL_USERINFO_PATTERN, (_, scheme: string) => scheme + MASK + '@');
  if (entries.length > 0) {
    entries.sort((a, b) => b.variant.length - a.variant.length);
    const replacements = new Map<string, string>();
    const variants = new Set<string>();
    for (const { variant, replacement } of entries) {
      // Keep original spellings for the regex: lowercasing can expand characters like İ.
      variants.add(variant);
      const key = variant.toLowerCase();
      if (!replacements.has(key)) replacements.set(key, replacement);
    }
    const pattern = new RegExp([...variants].map(escapeRegExp).join('|'), 'giu');
    // Leave parts of a larger email intact until the complete address is masked.
    const addresses = [...masked.matchAll(EMAIL_PATTERN)];
    let addressIndex = 0;
    masked = masked.replace(pattern, (match, offset: number) => {
      while (addressIndex < addresses.length && addresses[addressIndex].index + addresses[addressIndex][0].length <= offset) {
        addressIndex++;
      }
      const address = addresses[addressIndex];
      if (address && address.index < offset + match.length) {
        const prefix = masked.slice(address.index, offset);
        const suffix = masked.slice(offset + match.length, address.index + address[0].length);
        // A complete identity can be embedded in a credential filename. Other
        // partial matches must leave the full email for the final pass.
        if (!match.includes('@') || match.endsWith('@')
          || (prefix && !prefix.endsWith('-'))
          || (suffix && !suffix.startsWith('-') && !/^\.json$/i.test(suffix))) return match;
        addressIndex++;
      }
      if (match.length < 3) {
        const before = masked.slice(0, offset);
        const after = masked.slice(offset + match.length);
        if (match === '@' && before.endsWith('://***')) return match;
        // Match whole short identifiers without breaking the email masking pass below.
        if (/[\p{L}\p{M}\p{N}@]$/u.test(before) || /^[\p{L}\p{M}\p{N}@]/u.test(after)) return match;
        if (!match.includes('@') && /@[\w.-]*$/.test(before)) return match;
      }
      return replacements.get(match.toLowerCase()) ?? MASK;
    });
  }
  return masked.replace(EMAIL_PATTERN, maskEmail);
}
