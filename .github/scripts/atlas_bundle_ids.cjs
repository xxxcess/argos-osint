'use strict'

// Run only after prepublish. Never guess a previous attempt from an artifact list.
function select(rows, env) {
  const { GITHUB_RUN_ID: run, GITHUB_RUN_ATTEMPT: current, FLEETWORKS_HEAD: head,
    ATLAS_PROVIDER: provider, ATLAS_RECEIPTS: raw } = env
  const positive = x => typeof x === 'string' && /^[1-9][0-9]*$/.test(x)
  const valid = x => { if (!x) throw Error('Invalid or ambiguous Atlas bundle provenance') }
  valid(positive(run) && positive(current) && /^[0-9a-f]{40}$/.test(head))
  valid(head === env.GITHUB_SHA && provider && ['github', 'depot'].includes(provider))
  // Depot retains the existing same-attempt constraint.
  const receipt = provider === 'github' ? JSON.parse(raw) : null
  if (provider === 'github') {
    valid(receipt && receipt.head === head && receipt.run === run &&
      positive(receipt.attempt) && Number(receipt.attempt) <= Number(current))
    valid(Object.keys(receipt.bundles).sort().join(',') === 'amd64,arm64')
  }
  const attempt = receipt ? receipt.attempt : current
  const ids = ['amd64', 'arm64'].map(arch => {
    const name = ['Fleetworks-Atlas-BERT-Worker-Bundle-Linux', arch, head, run, attempt].join('-')
    const matches = rows.filter(a => a.name === name)
    valid(matches.length === 1)
    const a = matches[0]
    valid(a.expired === false && Number.isSafeInteger(a.id) && a.id > 0 &&
      String(a.workflow_run.id) === run && a.workflow_run.head_sha === head &&
      /^sha256:[a-f0-9]{64}$/.test(a.digest))
    if (receipt) {
      const proof = receipt.bundles[arch]
      valid(proof.id === String(a.id) && 'sha256:' + proof.digest === a.digest)
    }
    return a.id
  })
  valid(ids[0] !== ids[1])
  return ids.join(',')
}
module.exports = select

if (require.main === module) {
  const { GITHUB_REPOSITORY: repo, GITHUB_RUN_ID: run, GITHUB_OUTPUT: out } = process.env
  const pages = JSON.parse(require('node:child_process').execFileSync('gh', [
    'api', '--paginate', '--slurp', 'repos/' + repo + '/actions/runs/' + run + '/artifacts?per_page=100'
  ], { encoding: 'utf8', timeout: 60000, maxBuffer: 8 * 1024 * 1024 }))
  const ids = select(pages.flatMap(page => page.artifacts), process.env)
  require('node:fs').appendFileSync(out, 'ids=' + ids + '\n')
}
