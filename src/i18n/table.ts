export type LocaleTableEntry = readonly [
  zhCN: string,
  en: string,
  ja?: string,
  ru?: string,
  ptBR?: string,
  zhTW?: string,
];

/**
 * Unpacks a compact multi-locale table `[zhCN, en, ja?, ru?, ptBR?, zhTW?]` into per-locale records.
 * Pure data helper with zero runtime dependencies on React or app services.
 */
export function unpackLocaleTable<
  T extends Record<string, LocaleTableEntry>,
  P extends string = '',
>(entries: T, prefix: P = '' as P) {
  type FullKey = `${P}${keyof T & string}`;
  const zhCN = {} as Record<FullKey, string>;
  const en = {} as Record<FullKey, string>;
  const ja = {} as Record<FullKey, string>;
  const ru = {} as Record<FullKey, string>;
  const ptBR = {} as Partial<Record<FullKey, string>>;
  const zhTW = {} as Partial<Record<FullKey, string>>;

  for (const rawKey of Object.keys(entries) as (keyof T & string)[]) {
    const fullKey = `${prefix}${rawKey}` as FullKey;
    const [zhVal, enVal, jaVal, ruVal, ptVal, twVal] = entries[rawKey];
    zhCN[fullKey] = zhVal;
    en[fullKey] = enVal;
    if (jaVal !== undefined) ja[fullKey] = jaVal;
    if (ruVal !== undefined) ru[fullKey] = ruVal;
    if (ptVal !== undefined) ptBR[fullKey] = ptVal;
    if (twVal !== undefined) zhTW[fullKey] = twVal;
  }

  return { zhCN, en, ja, ru, ptBR, zhTW };
}
