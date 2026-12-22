import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { setTimeout as delay } from 'node:timers/promises';

const token = (await readFile('.dev.vars', 'utf8')).match(/^ACCESS_TOKEN=(.+)$/m)?.[1].trim();
const url = 'http://localhost:8788/local/investigations';
const expected = '7b192315b286a444a0cc6407ca28cdee04af0f5d';
const headers = { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' };

assert.equal((await fetch(url, { method: 'POST', body: '{}' })).status, 401);
assert.equal((await fetch(url, { method: 'POST', headers, body: '{}' })).status, 400);
const response = await fetch(url, {
  method: 'POST', headers,
  body: JSON.stringify({
    url: 'https://github.com/markedjs/marked',
    good: '244941a19225303f94aa60cb728373dc56e1dadf',
    bad: '9657f0bd4104c93e8a8cb8e54a4cc36615bf68a3',
    script: await readFile('scripts/marked-regression.sh', 'utf8'),
  }),
});
assert.equal(response.status, 202);
const { id } = await response.json();
for (let attempt = 0; attempt < 100; attempt++) {
  await delay(750);
  const poll = await fetch(`${url}/${id}`, { headers });
  assert.equal(poll.status, 200);
  const job = await poll.json();
  if (!job.report) continue;
  assert.equal(job.state, 'found', job.stage);
  assert.equal(job.commit, expected);
  assert.deepEqual(job.tests.map(test => test.status), ['passed', 'failed', 'failed']);
  assert.ok(job.report.includes(expected));
  console.log(`OK: Marked #4045 · primer commit defectuoso ${expected}`);
  process.exit(0);
}
throw new Error('La investigación no terminó dentro del plazo de la prueba.');
