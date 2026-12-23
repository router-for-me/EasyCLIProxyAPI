const MASK = '***';
const EMAIL_PATTERN = /[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}/g;
const URL_USERINFO_PATTERN = /([A-Za-z][A-Za-z0-9+.-]*:\/\/)[^\s/@]+@/g;
const keepPrefix = (value: string, visible: number) => value.slice(0, Math.min(visible, value.length));
const escapeRegExp = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

function maskOpaqueIdentifier(value: string): string {
  const text = value.trim();
  if (!text) return value;
  if (text.length <= 4) return MASK;
  const visible = text.length > 10 ? 2 : 1;
  return `${text.slice(0, visible)}${MASK}${text.slice(-visible)}`;
}

export function maskEmail(email: string): string {
  const text = email.trim();
  const at = text.lastIndexOf('@');
  if (at <= 0 || at === text.length - 1) return maskOpaqueIdentifier(email);
  const local = text.slice(0, at);
  const domain = text.slice(at + 1);
  const dot = domain.lastIndexOf('.');
  const host = dot > 0 ? domain.slice(0, dot) : domain;
  const suffix = dot > 0 ? domain.slice(dot) : '';
  return `${keepPrefix(local, local.length > 4 ? 2 : 1)}${MASK}@${keepPrefix(host, 1)}${MASK}${suffix}`;
}

export function maskIdentifier(value: string): string {
  const text = value.trim();
  if (!text) return value;
  const at = text.lastIndexOf('@');
  if (at > 0 && at < text.length - 1) return maskEmail(text);
  return maskOpaqueIdentifier(value);
}

const identityVariants = (identity: string) => {
  const value = identity.trim();
  if (value.length < 3) return [];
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
  let masked = text;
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
    const pattern = new RegExp([...variants].map(escapeRegExp).join('|'), 'gi');
    masked = masked.replace(pattern, (match) => replacements.get(match.toLowerCase()) ?? MASK);
  }
  return masked.replace(URL_USERINFO_PATTERN, `$1${MASK}@`).replace(EMAIL_PATTERN, maskEmail);
}
