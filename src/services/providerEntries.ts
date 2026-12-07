import { isRecord, readString } from './managementApi';
import { cleanProviderGroup, deepEqual, providerGroupIdentity } from './providerGroups';

type ProviderRecord = Record<string, unknown>;
export type ProviderEntrySource = { groups: ProviderRecord[]; groupIndex: number; keyIndex?: number; group: ProviderRecord };
export type ProviderEntry = { record: ProviderRecord; source: ProviderEntrySource };

const own = (record: ProviderRecord, field: string) => Object.prototype.hasOwnProperty.call(record, field);
const cleanGroups = (groups: ProviderRecord[]) => structuredClone(groups.map(cleanProviderGroup));
const staleEntry = () => new Error('Provider configuration changed or the selected entry is ambiguous. Refresh and try again.');

export function providerEntries(section: string, groups: ProviderRecord[]): ProviderEntry[] {
  const snapshot = structuredClone(groups);
  return snapshot.flatMap((group, groupIndex) => {
    if (section === 'openai-compatibility') {
      return [{ record: structuredClone(group), source: { groups: snapshot, groupIndex, group } }];
    }
    const { name: _name, keys: _keys, ...shared } = group;
    return (Array.isArray(group.keys) ? group.keys : []).flatMap((key, keyIndex) => {
      if (!isRecord(key)) return [];
      const overrides = Object.fromEntries(Object.entries(key).filter(([, v]) => v !== null));
      return [{ record: structuredClone({ ...shared, ...overrides }), source: { groups: snapshot, groupIndex, keyIndex, group } }];
    });
  });
}

export function locateProviderEntry(groups: ProviderRecord[], source: ProviderEntrySource): { groupIndex: number; keyIndex?: number } {
  const identity = providerGroupIdentity(source.group);
  const snapshotGroup = source.groups[source.groupIndex];
  if (!snapshotGroup || providerGroupIdentity(snapshotGroup) !== identity) throw staleEntry();
  const snapshot = source.groups.map(providerGroupIdentity);
  const current = groups.map(providerGroupIdentity);
  let groupIndex: number;
  if (deepEqual(snapshot, current)) {
    groupIndex = source.groupIndex;
  } else {
    const oldMatches = snapshot.filter((item) => item === identity);
    const matches = current.flatMap((item, i) => (item === identity ? [i] : []));
    if (oldMatches.length !== 1 || matches.length !== 1) throw staleEntry();
    groupIndex = matches[0];
  }
  if (source.keyIndex === undefined) return { groupIndex };
  const keys = groups[groupIndex].keys;
  if (!Number.isInteger(source.keyIndex) || !Array.isArray(keys) || !isRecord(keys[source.keyIndex])) throw staleEntry();
  return { groupIndex, keyIndex: source.keyIndex };
}

const namesIn = (groups: ProviderRecord[]) => new Set(groups.map((g) => readString(g, 'name')));
const fragmentName = (group: ProviderRecord, names: Set<string>) => {
  const base = readString(group, 'name').trim() || 'provider';
  let suffix = 2;
  let name = base;
  while (names.has(name)) name = `${base}-${suffix++}`;
  names.add(name);
  return name;
};

export function appendProviderEntry(groups: ProviderRecord[], section: string, record: ProviderRecord): ProviderRecord[] {
  const next = cleanGroups(groups);
  if (section === 'openai-compatibility') return [...next, structuredClone(cleanProviderGroup(record))];
  const family = section.replace(/-api-key$/, '');
  const names = namesIn(next);
  let suffix = 1;
  while (names.has(`${family}-${suffix}`)) suffix++;
  const key = structuredClone(cleanProviderGroup(record));
  const group: ProviderRecord = { name: `${family}-${suffix}` };
  if (own(key, 'base-url')) group['base-url'] = key['base-url'];
  delete key['base-url'];
  group.keys = [key];
  return [...next, group];
}

const EMPTY_OVERRIDES: Record<string, () => unknown> = {
  headers: () => ({}),
  models: () => [],
  'excluded-models': () => [],
  'request-scoped-errors': () => [],
  prefix: () => '',
  'proxy-url': () => '',
  priority: () => 0,
  'request-retry': () => -1,
};

export function updateProviderEntry(
  groups: ProviderRecord[], source: ProviderEntrySource, before: ProviderRecord, after: ProviderRecord,
): ProviderRecord[] {
  const { groupIndex, keyIndex } = locateProviderEntry(groups, source);
  const next = cleanGroups(groups);
  const group = next[groupIndex];
  const previous = cleanProviderGroup(before);
  const updated = cleanProviderGroup(after);
  const fields = [...new Set([...Object.keys(previous), ...Object.keys(updated)])].filter(
    (f) => own(previous, f) !== own(updated, f) || !deepEqual(previous[f], updated[f]),
  );
  if (keyIndex === undefined) {
    for (const f of fields) {
      if (own(updated, f)) group[f] = structuredClone(updated[f]);
      else delete group[f];
    }
    return next;
  }
  const keys = group.keys as ProviderRecord[];
  const key = keys[keyIndex];
  for (const f of fields) {
    if (f === 'base-url') continue;
    if (own(updated, f)) key[f] = structuredClone(updated[f]);
    else {
      const empty = group[f] == null ? undefined : EMPTY_OVERRIDES[f]?.();
      if (empty !== undefined) key[f] = empty;
      else delete key[f];
    }
  }
  if (fields.includes('base-url')) {
    let dest = group;
    if (keys.length > 1) {
      dest = { ...structuredClone(group), name: fragmentName(group, namesIn(next)), keys: [key] };
      keys.splice(keyIndex, 1);
      next.splice(groupIndex + 1, 0, dest);
    }
    if (own(updated, 'base-url')) dest['base-url'] = structuredClone(updated['base-url']);
    else delete dest['base-url'];
  }
  return next;
}

export function removeProviderEntry(groups: ProviderRecord[], source: ProviderEntrySource): ProviderRecord[] {
  const { groupIndex, keyIndex } = locateProviderEntry(groups, source);
  const next = cleanGroups(groups);
  if (keyIndex === undefined) next.splice(groupIndex, 1);
  else {
    const keys = next[groupIndex].keys as ProviderRecord[];
    keys.splice(keyIndex, 1);
    if (!keys.length) next.splice(groupIndex, 1);
  }
  return next;
}

function moveInSlots<T>(items: T[], from: number, to: number, visibleIndexes?: number[]): void {
  const slots = visibleIndexes ? [...visibleIndexes].sort((a, b) => a - b) : items.map((_, i) => i);
  if (slots.some((i) => i < 0 || i >= items.length) || new Set(slots).size !== slots.length) throw staleEntry();
  const fromSlot = slots.indexOf(from);
  const toSlot = slots.indexOf(to);
  if (fromSlot < 0 || toSlot < 0) throw staleEntry();
  const values = slots.map((i) => items[i]);
  const [moved] = values.splice(fromSlot, 1);
  values.splice(toSlot, 0, moved);
  slots.forEach((index, pos) => { items[index] = values[pos]; });
}

export function reorderProviderEntries(
  groups: ProviderRecord[], section: string, source: ProviderEntrySource, target: ProviderEntrySource,
  visibleSources?: ProviderEntrySource[],
): ProviderRecord[] {
  const from = locateProviderEntry(groups, source);
  const to = locateProviderEntry(groups, target);
  const visible = visibleSources?.map((e) => locateProviderEntry(groups, e));
  const next = cleanGroups(groups);
  if (section === 'openai-compatibility') {
    if (from.keyIndex !== undefined || to.keyIndex !== undefined || visible?.some((e) => e.keyIndex !== undefined)) throw staleEntry();
    moveInSlots(next, from.groupIndex, to.groupIndex, visible?.map((e) => e.groupIndex));
    return next;
  }
  if (from.keyIndex === undefined || to.keyIndex === undefined || visible?.some((e) => e.keyIndex === undefined)) throw staleEntry();
  const items = next.flatMap((group, groupIndex) => {
    const keys = Array.isArray(group.keys) ? group.keys : [];
    return keys.length ? keys.map((_, keyIndex) => ({ groupIndex, keyIndex })) : [{ groupIndex, keyIndex: undefined as number | undefined }];
  });
  const indexMap = new Map(items.map((it, idx) => [`${it.groupIndex}:${it.keyIndex ?? ''}`, idx]));
  const posOf = (e: { groupIndex: number; keyIndex?: number }) => indexMap.get(`${e.groupIndex}:${e.keyIndex ?? ''}`) ?? -1;
  const fromIndex = posOf(from);
  const toIndex = posOf(to);
  if (fromIndex < 0 || toIndex < 0) throw staleEntry();
  moveInSlots(items, fromIndex, toIndex, visible?.map(posOf));
  if (fromIndex === toIndex) return next;
  const names = namesIn(next);
  const emitted = new Set<number>();
  const result: ProviderRecord[] = [];
  let prevGroup = -1;
  for (const item of items) {
    const orig = next[item.groupIndex];
    if (item.keyIndex === undefined) { result.push(orig); prevGroup = -1; continue; }
    if (prevGroup !== item.groupIndex) {
      const frag: ProviderRecord = { ...structuredClone(orig), keys: [] as ProviderRecord[] };
      if (emitted.has(item.groupIndex)) frag.name = fragmentName(orig, names);
      result.push(frag);
      emitted.add(item.groupIndex);
    }
    (result[result.length - 1].keys as ProviderRecord[]).push((orig.keys as ProviderRecord[])[item.keyIndex]);
    prevGroup = item.groupIndex;
  }
  return result;
}
