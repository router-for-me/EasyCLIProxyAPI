type SemanticVersion = { core: [string, string, string]; prerelease: string[] | null };
const SEMVER_RE = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;

function parseSemanticVersion(version: string | null | undefined): SemanticVersion | null {
  const m = SEMVER_RE.exec((version ?? '').trim().replace(/^v/i, ''));
  return m ? { core: [m[1], m[2], m[3]], prerelease: m[4] ? m[4].split('.') : null } : null;
}

const compareNumeric = (a: string, b: string) =>
  a.length !== b.length ? (a.length > b.length ? 1 : -1) : a === b ? 0 : a > b ? 1 : -1;

export function compareSemanticVersions(leftVersion: string | null | undefined, rightVersion: string | null | undefined): number | null {
  const left = parseSemanticVersion(leftVersion);
  const right = parseSemanticVersion(rightVersion);
  if (!left || !right) return null;
  for (let i = 0; i < 3; i += 1) {
    const diff = compareNumeric(left.core[i], right.core[i]);
    if (diff !== 0) return diff;
  }
  if (left.prerelease === null) return right.prerelease === null ? 0 : 1;
  if (right.prerelease === null) return -1;
  const count = Math.max(left.prerelease.length, right.prerelease.length);
  for (let i = 0; i < count; i += 1) {
    const a = left.prerelease[i];
    const b = right.prerelease[i];
    if (a === undefined) return -1;
    if (b === undefined) return 1;
    if (a === b) continue;
    const aNum = /^\d+$/.test(a);
    const bNum = /^\d+$/.test(b);
    if (aNum && bNum) return compareNumeric(a, b);
    return aNum ? -1 : bNum ? 1 : a > b ? 1 : -1;
  }
  return 0;
}
