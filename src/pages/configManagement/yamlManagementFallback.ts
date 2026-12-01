import { isMap, parseDocument, type Document } from 'yaml';

export type ManagementYamlSection = 'management' | 'remote-management';

export type ManagementFallbackState = {
  valid: boolean;
  section: ManagementYamlSection;
  allowRemote: boolean;
  secretKey: string;
  isHashedSecretKey: boolean;
};

const HASHED_SECRET_PREFIXES = [
  '$2a$',
  '$2b$',
  '$2y$',
  '$argon2',
  '$scrypt$',
  'bcrypt:',
  'argon2:',
  'argon2id:',
  'sha256:',
  'sha512:',
] as const;

const MANAGEMENT_SECRET_PREFIX = 'webui-';
const MANAGEMENT_SECRET_RANDOM_BYTES = 24;

export function isHashedManagementSecretKey(secretKey: string): boolean {
  const value = secretKey.trim();
  return HASHED_SECRET_PREFIXES.some((prefix) => value.startsWith(prefix));
}

export function generateManagementSecretKey(): string {
  const bytes = new Uint8Array(MANAGEMENT_SECRET_RANDOM_BYTES);
  globalThis.crypto.getRandomValues(bytes);
  const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
  return `${MANAGEMENT_SECRET_PREFIX}${hex}`;
}

export function detectManagementYamlSection(doc: Document): ManagementYamlSection {
  const version = doc.get('config-version');
  if (version === 8 || version === '8' || (typeof version === 'number' && version >= 8)) {
    return 'management';
  }
  if (isMap(doc.get('management', true))) return 'management';
  if (isMap(doc.get('remote-management', true))) return 'remote-management';
  return 'management';
}

function readSectionField(
  doc: Document,
  primary: ManagementYamlSection,
  key: 'allow-remote' | 'secret-key',
): unknown {
  const fallback: ManagementYamlSection = primary === 'management' ? 'remote-management' : 'management';
  const primaryValue = doc.getIn([primary, key]);
  return primaryValue !== undefined ? primaryValue : doc.getIn([fallback, key]);
}

export function readManagementFallbackState(yamlText: string): ManagementFallbackState {
  const doc = parseDocument(yamlText);
  if (doc.errors.length > 0 || (doc.contents !== null && !isMap(doc.contents))) {
    return {
      valid: false,
      section: 'management',
      allowRemote: false,
      secretKey: '',
      isHashedSecretKey: false,
    };
  }
  const section = detectManagementYamlSection(doc);
  const rawAllowRemote = readSectionField(doc, section, 'allow-remote');
  const rawSecretKey = readSectionField(doc, section, 'secret-key');
  const secretKey = typeof rawSecretKey === 'string' ? rawSecretKey : '';
  return {
    valid: true,
    section,
    allowRemote: rawAllowRemote === true,
    secretKey,
    isHashedSecretKey: isHashedManagementSecretKey(secretKey),
  };
}

export function patchYamlManagementFallback(
  yamlText: string,
  patch: { allowRemote?: boolean; secretKey?: string },
): string {
  const doc = parseDocument(yamlText.trim() ? yamlText : '{}\n');
  if (doc.errors.length > 0 || (doc.contents !== null && !isMap(doc.contents))) {
    throw new Error('Invalid YAML');
  }
  const section = detectManagementYamlSection(doc);
  if (!isMap(doc.get(section, true))) {
    doc.set(section, doc.createNode({}));
  }
  if (patch.allowRemote !== undefined) {
    doc.setIn([section, 'allow-remote'], patch.allowRemote);
  }
  if (patch.secretKey !== undefined) {
    doc.setIn([section, 'secret-key'], patch.secretKey);
  }
  return doc.toString();
}
