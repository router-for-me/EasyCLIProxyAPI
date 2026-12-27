import { expect, test } from 'bun:test';
import { maskCredentialFileName, maskEmail, maskIdentifier, maskSensitiveText } from '../src/services/privacyMask';
import { authFileIdentities } from '../src/services/authFiles';

test('masks emails while keeping enough shape to tell accounts apart', () => {
  expect(maskEmail('alice.smith@example.com')).toBe('al***@e***.com');
  expect(maskEmail('bob@corp.example.co')).toBe('b***@c***.co');
});

test('masks opaque identifiers without revealing their middle', () => {
  expect(maskIdentifier('my-gcp-project-123456')).toBe('my***56');
  expect(maskIdentifier('proj-12')).toBe('p***2');
  expect(maskIdentifier('abcd')).toBe('***');
  expect(maskIdentifier('svc@my-project.iam.gserviceaccount.com')).toBe('s***@m***.com');
  expect(maskIdentifier('')).toBe('');
});

test('masks provider filename accounts even if the credential list omits account_id', () => {
  const ids = authFileIdentities({ email: 'alice.ab.smith@example.com', provider: 'codex', name: 'codex-ab.json' });
  expect(maskCredentialFileName('codex-ab.json', 'codex', ids)).toBe('codex-***.json');
  expect(maskCredentialFileName('Codex-💡crew.JSON', 'codex', [])).toBe('Codex-💡***w.JSON');
  expect(maskCredentialFileName('codex-alice_example_com.json', 'codex', ['alice@example.com'])).toBe('codex-al***@e***.com.json');
  expect(maskCredentialFileName('team.json', 'codex', ids)).toBe('team.json');
  expect(maskSensitiveText('team ab', ids)).toBe('team ab');
});

test('handles leading or trailing @ identifiers without infinite recursion', () => {
  expect(maskIdentifier('@alice')).toBe('@***e');
  expect(maskIdentifier('@org-team-account')).toBe('@o***nt');
  expect(maskIdentifier('@')).toBe('***');
  expect(maskEmail('@alice')).toBe('@***e');
  expect(maskEmail('alice@')).toBe('a***@');
  expect(maskSensitiveText('Logged in as @alice-dev', ['@alice-dev'])).toBe('Logged in as @***v');
});

test('masks short known identities in labels and credential filenames without matching parts of words', () => {
  for (const id of ['@', '@a', 'a@', 'ab', '小', '💡']) {
    expect(maskSensitiveText(id, [id])).toBe('***');
    expect(maskSensitiveText(`codex-${id}.json`, [id])).toBe('codex-***.json');
  }
  expect(maskSensitiveText('Logged in as @A', ['@a'])).toBe('Logged in as ***');
  expect(maskSensitiveText('label @alice alice@corp.com', ['ab', '@a', 'a@', '@'])).toBe('label @alice al***@c***.com');
  expect(maskSensitiveText('alice@corp.io', ['io'])).toBe('al***@c***.io');
  expect(maskSensitiveText('alice@host-ab.com', ['ab'])).toBe('al***@h***.com');
  expect(maskSensitiveText('a@corp.com', ['a'])).toBe('a***@c***.com');
  expect(maskSensitiveText('codex-@alice.json', ['@a', '@alice'])).toBe('codex-@***e.json');
  expect(maskSensitiveText('file-name_tag', ['@', '', '  '])).toBe('file-name_tag');
});

test('keeps visible characters whole when masking emoji and combined characters', () => {
  expect(maskIdentifier('@abc💡')).toBe('@***💡');
  expect(maskIdentifier('💡test')).toBe('💡***t');
  expect(maskIdentifier('abc💡')).toBe('***');
  expect(maskIdentifier('abcde👩‍💻')).toBe('a***👩‍💻');
  expect(maskIdentifier('abcdé')).toBe('a***é');
  expect(maskSensitiveText('codex-@abc💡.json', ['@abc💡'])).toBe('codex-@***💡.json');
  expect(maskEmail('💡abc@💡host.org')).toBe('💡***@💡***.org');
});

test('masks every email in free text, including backend errors', () => {
  expect(maskSensitiveText('token for alice@example.com and bob@test.io expired'))
    .toBe('token for al***@e***.com and b***@t***.io expired');
  expect(maskSensitiveText('Codex · 3f9a2c')).toBe('Codex · 3f9a2c');
  expect(maskSensitiveText('')).toBe('');
});

test('masks proxy URL credentials', () => {
  expect(maskSensitiveText('socks5://example:example@127.0.0.1:1080')).toBe('socks5://***@127.0.0.1:1080');
  expect(maskSensitiveText('http://proxy.local:8080')).toBe('http://proxy.local:8080');
});

test('masks known identities inside credential file names, including sanitized forms', () => {
  const identities = ['alice@example.com', 'my-gcp-project-123456'];
  expect(maskSensitiveText('codex-alice@example.com-plus.json', identities))
    .toBe('codex-al***@e***.com-plus.json');
  expect(maskSensitiveText('antigravity-alice_example_com.json', identities))
    .toBe('antigravity-al***@e***.com.json');
  expect(maskSensitiveText('alice@example.com-my-gcp-project-123456.json', identities))
    .toBe('al***@e***.com-my***56.json');
  // Without the record's identity, the generic pattern still hides the address.
  expect(maskSensitiveText('codex-alice@example.com.json')).not.toContain('alice');
});

test('masks longer overlapping identities before shorter prefixes', () => {
  expect(
    maskSensitiveText('antigravity-alice_example_com.json', ['alice', 'alice@example.com']),
  ).toBe('antigravity-al***@e***.com.json');
  expect(
    maskSensitiveText('codex-alice@example.com.json', ['alice', 'alice@example.com']),
  ).toBe('codex-al***@e***.com.json');
});

test('masks identities whose lowercase form expands into multiple characters', () => {
  expect(maskSensitiveText('İstanbulProject', ['İstanbulProject'])).toBe('İs***ct');
});

test('does not interpret $ replacement sequences inside masked identities', () => {
  expect(maskSensitiveText('Account: $&dev@example.com', ['$&dev@example.com']))
    .toBe('Account: $&***@e***.com');
  expect(maskSensitiveText('id=$$project-9999', ['$$project-9999']))
    .toBe('id=$$***99');
});

test('collects the account identifiers of a credential record', () => {
  expect(authFileIdentities({ name: 'x.json', email: ' alice@example.com ', project_id: 'proj-1', label: 'Work' }))
    .toEqual(['alice@example.com', 'proj-1']);
  expect(authFileIdentities({ name: 'x.json' })).toEqual([]);
});

test('protects whole addresses and proxy credentials before matching embedded identifiers', () => {
  for (const id of ['ab', 'smith', 'example']) {
    expect(maskSensitiveText('alice.ab.smith@example.com', [id])).toBe('al***@e***.com');
  }
  expect(maskSensitiveText('alice.a@b.example.com', ['a@b'])).toBe('al***@b***.com');
  expect(maskSensitiveText('alice.a@b.example.com', ['a@b.example.com'])).toBe('al***@b***.com');
  expect(maskSensitiveText('https://user:example!@[::1]:8080', ['@'])).toBe('https://***@[::1]:8080');
  expect(maskSensitiveText('socks5://alice@example.com:secret@localhost:9090', ['alice'])).toBe('socks5://***@localhost:9090');
  expect(maskSensitiveText('http://proxy.local/path?contact=alice@example.com')).toBe('http://proxy.local/path?contact=al***@e***.com');
});

test('treats account-like labels as identities without hiding ordinary labels', () => {
  const ids = authFileIdentities({ label: '@abc💡', account_id: 'x' });
  expect(maskSensitiveText('Contact @abc💡', ids)).toBe('Contact @***💡');
  expect(maskSensitiveText('alice@corp.com', ['@corp', 'alice@'])).toBe('al***@c***.com');
  expect(authFileIdentities({ label: 'Work group' })).toEqual([]);
});
