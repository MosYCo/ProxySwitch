import test from 'node:test'
import assert from 'node:assert/strict'
import { githubRepository, mergeMethod, assertChecks, assertMergeReady } from '../scripts/github-release.mjs'

const head = 'a'.repeat(40), base = 'b'.repeat(40), repository = 'example/ProxySwitch'
const ui = 'UI components and interactions', placeholder = 'Check (${{ matrix.id }})'
const prJobs = ['plan', ui, 'Check (windows-x64)', 'Check (linux-x64)', 'Check (macos-arm64)', 'Checks passed']
const job = (name, conclusion = 'success') => ({ name, status: 'completed', conclusion })
function ready() {
  return {
    pr: { number: 12, state: 'open', draft: false, head: { ref: 'develop', sha: head, repo: { full_name: repository } }, base: { ref: 'master', sha: base }, mergeable: true, mergeable_state: 'clean' },
    run: { event: 'pull_request', head_sha: head, pull_requests: [{ number: 12 }], status: 'completed', conclusion: 'success' },
    jobs: prJobs.map(name => job(name)),
    statuses: { statuses: [], state: 'pending' }, reviews: [],
    threads: { pageInfo: { hasNextPage: false }, nodes: [] }, target: { commit: { sha: base } },
  }
}
const check = snapshot => assertMergeReady(snapshot, { head, base, repository })

test('release tooling uses GitHub remotes without embedded credentials and preserves branch merge policies', () => {
  assert.equal(githubRepository('https://github.com/example/ProxySwitch.git'), repository)
  assert.equal(githubRepository('git@github.com:example/ProxySwitch.git'), repository)
  for (const remote of ['https://gitlab.example.com/example/ProxySwitch.git', 'https://user:secret@github.com/example/ProxySwitch.git', 'https://github.com/example/ProxySwitch/tree/master']) assert.throws(() => githubRepository(remote))
  assert.equal(mergeMethod(ready().pr), 'merge')
  assert.equal(mergeMethod({ head: { ref: 'codex/prepare-0.2.2' }, base: { ref: 'develop' } }), 'squash')
  assert.throws(() => mergeMethod({ head: { ref: 'codex/something' }, base: { ref: 'master' } }))
})

function documentationPr() {
  const data = ready()
  data.files = ['docs/preview.html', 'src/README.md', 'LICENSE'].map(filename => ({ filename }))
  data.pr.changed_files = data.files.length
  data.jobs = [job('plan'), job(ui, 'skipped'), job(placeholder, 'skipped'), job('Checks passed')]
  return data
}

test('a verified documentation PR can have a skipped literal matrix placeholder or no matrix expansion', () => {
  const docs = documentationPr()
  assert.doesNotThrow(() => check(docs))
  docs.jobs = docs.jobs.filter(item => item.name !== placeholder)
  assert.doesNotThrow(() => check(docs))
})

test('skipped jobs are not evidence that a PR changes only documentation', () => {
  for (const mutate of [
    data => { delete data.files },
    data => { delete data.pr.changed_files },
    data => { data.run.event = 'push' },
    data => { data.files = []; data.pr.changed_files = 0 },
    data => { data.files.pop() },
    data => { data.run.pull_requests[0].number++ },
    data => { data.run.head_sha = 'c'.repeat(40) },
    data => { data.files[1] = data.files[0] },
    data => { data.files[0].previous_filename = 'src/app.ts' },
    data => { data.files[0].filename = 'src/main.ts' },
    data => { data.files[0].filename = 'docs-other/config.json' },
    data => { data.files[0].filename = 'src/LICENSE' },
    data => { data.files[0].filename = 'README.md.js' },
  ]) {
    const data = documentationPr()
    mutate(data)
    assert.throws(() => check(data), String(mutate))
    data.jobs = data.jobs.filter(item => item.name !== placeholder)
    assert.throws(() => check(data), String(mutate))
  }
})

test('renamed files need a complete original path and the run source must match the PR', () => {
  const renamed = documentationPr()
  renamed.files[0] = { filename: 'docs/preview.html', previous_filename: 'src/preview.html' }
  assert.throws(() => check(renamed), 'a declared source path is checked even without a status')
  renamed.files[0] = { status: 'renamed', filename: 'docs/preview.html' }
  assert.throws(() => check(renamed))
  renamed.files[0].previous_filename = ''
  assert.throws(() => check(renamed))
  renamed.files[0].previous_filename = 'src/preview.html'
  assert.throws(() => check(renamed))
  renamed.files[0].previous_filename = 'docs/old-preview.html'
  assert.doesNotThrow(() => check(renamed))
  renamed.files[0].status = undefined
  assert.doesNotThrow(() => check(renamed), 'a complete declared source path remains documentation')

  const fallback = documentationPr()
  fallback.run.pull_requests = []
  fallback.run.head_branch = fallback.pr.head.ref
  fallback.run.repository = { full_name: repository }
  assert.doesNotThrow(() => check(fallback))
  fallback.run.head_repository = { full_name: 'stranger/ProxySwitch' }
  assert.throws(() => check(fallback), 'fallback must reject a contradictory head repository')
  fallback.run.head_repository = { full_name: repository }
  assert.doesNotThrow(() => check(fallback))

  const associated = documentationPr()
  associated.run.head_repository = { full_name: 'stranger/ProxySwitch' }
  assert.throws(() => check(associated), 'an associated run from another repository is not evidence')
})

test('documentation skips require completed jobs, a successful plan and gate, and no failed or expanded matrix', () => {
  const docs = documentationPr()
  for (const item of docs.jobs) {
    for (const patch of [{ status: 'in_progress' }, { conclusion: 'failure' }, { conclusion: 'cancelled' }]) {
      const data = documentationPr()
      Object.assign(data.jobs.find(candidate => candidate.name === item.name), patch)
      assert.throws(() => check(data), `${item.name}: ${JSON.stringify(patch)}`)
    }
  }
  for (const name of ['plan', ui, 'Checks passed']) {
    assert.throws(() => check({ ...docs, jobs: docs.jobs.filter(item => item.name !== name) }), name)
  }
  for (const extra of [job('Check (linux-x64)', 'skipped'), job('Check (windows-x64)', 'failure')]) {
    assert.throws(() => check({ ...docs, jobs: [...docs.jobs, extra] }))
  }
})

test('a push or release tag cannot use the documentation shortcut even if UI is skipped and the matrix is absent', () => {
  const { jobs } = documentationPr()
  for (const head_branch of ['master', 'develop', 'v1.2.3']) {
    const run = { event: 'push', head_branch, status: 'completed', conclusion: 'success' }
    assert.throws(() => assertChecks(run, jobs.filter(item => item.name !== placeholder)), head_branch)
    assert.throws(() => assertChecks(run, jobs), head_branch)
  }
})

test('normal PRs require three targets and UI; pushes and tags also require Intel macOS', () => {
  for (const [event, head_branch] of [['pull_request', 'develop'], ['push', 'master'], ['push', 'v1.2.3']]) {
    const run = { event, head_branch, status: 'completed', conclusion: 'success' }
    const required = event === 'pull_request' ? prJobs : [...prJobs, 'Check (macos-x64)']
    const jobs = required.map(name => job(name))
    assert.doesNotThrow(() => assertChecks(run, jobs))
    assert.throws(() => assertChecks({ ...run, status: 'in_progress' }, jobs))
    assert.throws(() => assertChecks({ ...run, conclusion: 'failure' }, jobs))
    for (const name of required) {
      const others = jobs.filter(item => item.name !== name)
      assert.throws(() => assertChecks(run, others), `${head_branch}: missing ${name}`)
      for (const invalid of [job(name, 'skipped'), job(name, 'failure'), job(name, 'cancelled'), { ...job(name), status: 'in_progress' }]) {
        assert.throws(() => assertChecks(run, [...others, invalid]), `${head_branch}: ${JSON.stringify(invalid)}`)
      }
    }
  }
})

test('protected release merge refuses stale reviews, changed branches, incomplete CI and unresolved discussions', () => {
  assert.doesNotThrow(() => check(ready()))
  const mutations = [
    data => { data.pr.head.sha = 'c'.repeat(40) },
    data => { data.pr.base.sha = 'c'.repeat(40) },
    data => { data.target.commit.sha = 'c'.repeat(40) },
    data => { data.pr.head.repo.full_name = 'stranger/ProxySwitch' },
    data => { data.pr.draft = true },
    data => { data.pr.state = 'closed' },
    data => { data.pr.mergeable_state = 'behind' },
    data => { data.run.conclusion = 'failure' },
    data => { data.jobs.pop() },
    data => { data.jobs[0].conclusion = 'skipped' },
    data => { data.statuses = { statuses: [{}], state: 'failure' } },
    data => { data.threads.nodes.push({ isResolved: false }) },
    data => { data.threads.pageInfo.hasNextPage = true },
    data => { data.reviews.push({ user: { login: 'reviewer' }, state: 'CHANGES_REQUESTED' }) },
  ]
  for (const mutate of mutations) { const data = ready(); mutate(data); assert.throws(() => check(data)) }
  const resolved = ready()
  resolved.reviews = [{ user: { login: 'reviewer' }, state: 'CHANGES_REQUESTED' }, { user: { login: 'reviewer' }, state: 'APPROVED' }]
  assert.doesNotThrow(() => check(resolved))
  assert.throws(() => assertChecks(undefined, []))
})
