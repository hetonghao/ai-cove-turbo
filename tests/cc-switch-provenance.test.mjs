import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { verify, source } from '../scripts/check-cc-switch.mjs';

test('rejects_altered_source and an incomplete attribution', async () => {
  const license = await readFile('third_party/cc-switch/LICENSE');
  assert.equal(verify('LICENSE', license), true);
  assert.throws(() => verify('LICENSE', Buffer.concat([license, Buffer.from('edited')])));
  assert.equal(source.commit.length, 40);
  assert.ok((await readFile('THIRD_PARTY_NOTICES.md','utf8')).includes(license.toString().trim()));
});
