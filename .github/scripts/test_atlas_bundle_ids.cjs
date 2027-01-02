'use strict'
const assert = require('node:assert/strict')
const select = require('./atlas_bundle_ids.cjs')
const head = 'a'.repeat(40)
const rows = ['amd64', 'arm64'].map((arch, i) => ({
  name: 'Fleetworks-Atlas-BERT-Worker-Bundle-Linux-' + arch + '-' + head + '-42-1',
  expired: false, workflow_run: { id: 42, head_sha: head },
  id: 10 + i, digest: 'sha256:' + String(i).repeat(64)
}))
const proof = { head, run: '42', attempt: '1', bundles: {
  amd64: { id: '10', digest: '0'.repeat(64) },
  arm64: { id: '11', digest: '1'.repeat(64) }
} }
const env = { GITHUB_SHA: head, FLEETWORKS_HEAD: head, GITHUB_RUN_ID: '42',
  GITHUB_RUN_ATTEMPT: '6', ATLAS_PROVIDER: 'github', ATLAS_RECEIPTS: JSON.stringify(proof) }
assert.equal(select(rows, env), '10,11')
assert.equal(select(rows, { ...env, ATLAS_PROVIDER: 'depot', GITHUB_RUN_ATTEMPT: '1' }), '10,11')
assert.throws(() => select(rows, { ...env, ATLAS_PROVIDER: 'depot' }))
assert.throws(() => select(rows, { ...env, ATLAS_RECEIPTS: '' }))
assert.throws(() => select(rows, { ...env, GITHUB_SHA: 'b'.repeat(40) }))
assert.throws(() => select(rows, { ...env, ATLAS_RECEIPTS: JSON.stringify({ ...proof, attempt: '7' }) }))
assert.throws(() => select(rows.slice(0, 1), env))
assert.throws(() => select(rows.concat(rows[0]), env))
for (const invalid of [
  { expired: true }, { id: 999 }, { name: rows[1].name }, { digest: rows[1].digest },
  { workflow_run: { id: 43, head_sha: head } }, { workflow_run: { id: 42, head_sha: 'b'.repeat(40) } }
]) {
  assert.throws(() => select([{ ...rows[0], ...invalid }, rows[1]], env))
}
