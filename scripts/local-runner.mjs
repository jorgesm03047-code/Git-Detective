import { createServer, request as proxyRequest } from 'node:http';
import { spawn } from 'node:child_process';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { timingSafeEqual } from 'node:crypto';

const port = 8788;
const image = 'node:24-bookworm-slim';
const jobs = new Map();
const localToken = (await readFile('.dev.vars', 'utf8')).match(/^ACCESS_TOKEN=(.+)$/m)?.[1].trim();
if (!localToken || localToken.length < 24) throw new Error('Define ACCESS_TOKEN en .dev.vars.');
const shaPattern = /^[0-9a-f]{40}$/i;
const gitEnv = { PATH: process.env.PATH, LANG: 'C', GIT_CONFIG_NOSYSTEM: '1',
  GIT_CONFIG_GLOBAL: '/dev/null', GIT_TERMINAL_PROMPT: '0', GIT_ALLOW_PROTOCOL: 'https' };

function command(program, args, { cwd, input, env, timeout = 20_000, limit = 1024 * 1024 } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(program, args, { cwd, env, stdio: ['pipe', 'pipe', 'pipe'] });
    let size = 0;
    let stopped = false;
    const stdout = [];
    const stderr = [];
    const stop = () => { stopped = true; child.kill('SIGKILL'); };
    const timer = setTimeout(stop, timeout);
    const collect = target => chunk => {
      size += chunk.length;
      if (size > limit) stop();
      else target.push(chunk);
    };
    child.stdout.on('data', collect(stdout));
    child.stderr.on('data', collect(stderr));
    child.stdin.on('error', () => {});
    child.on('error', reject);
    child.on('close', code => {
      clearTimeout(timer);
      if (stopped) reject(new Error('La operación superó el límite de tiempo o salida.'));
      else resolve({ code, output: Buffer.concat(stdout), error: Buffer.concat(stderr).toString('utf8') });
    });
    child.stdin.end(input);
  });
}

async function git(directory, args, options) {
  const result = await command('git', ['-c', 'http.followRedirects=false', '-c', 'core.hooksPath=/dev/null', ...args],
    { cwd: directory, env: gitEnv, ...options });
  if (result.code !== 0 && !options?.allowFailure) throw new Error('Git no pudo leer el repositorio o la revisión indicada.');
  return result;
}

async function runTest(directory, sha, script) {
  const archive = await git(directory, ['archive', '--format=tar', sha], { limit: 32 * 1024 * 1024 });
  const name = `detective-${randomUUID()}`;
  try {
    const result = await command('docker', [
      'run', '--pull=never', '--rm', '--name', name, '-i', '--network=none', '--read-only',
      '--user=1000:1000', '--cap-drop=ALL', '--security-opt=no-new-privileges', '--pids-limit=64',
      '--memory=384m', '--memory-swap=384m', '--cpus=1', '--ulimit=nofile=256:256',
      '--tmpfs=/task:rw,nosuid,nodev,size=96m,uid=1000,gid=1000',
      '--tmpfs=/tmp:rw,nosuid,nodev,size=24m,uid=1000,gid=1000',
      '--workdir=/task', '--env=HOME=/tmp', image, 'sh', '-c',
      'tar -xf - || exit 125; exec sh -c "$1"', 'detective', script,
    ], { input: archive.output, timeout: 30_000, limit: 128 * 1024 });
    const status = result.code === 0 ? 'passed' : result.code === 1 ? 'failed' : 'skipped';
    return { sha, status, output: (result.output.toString('utf8') + result.error).slice(-2000) };
  } catch (error) {
    return { sha, status: 'skipped', output: error.message };
  } finally {
    await command('docker', ['rm', '-f', name], { timeout: 5_000 }).catch(() => {});
  }
}

async function automatic(job, input) {
  let directory;
  try {
    job.stage = 'Preparando el entorno de ejecución';
    const check = await command('docker', ['image', 'inspect', image]).catch(() => null);
    if (!check || check.code !== 0) throw new Error(`Inicia Docker y ejecuta docker pull ${image} antes de investigar.`);
    directory = await mkdtemp(join(tmpdir(), 'git-detective-'));
    job.stage = 'Descargando el rango de GitHub';
    const response = await fetch(`https://api.github.com/repos/${input.slug}`, {
      redirect: 'error', signal: AbortSignal.timeout(10_000), headers: { 'User-Agent': 'Git-Detective' },
    });
    if (!response.ok) throw new Error('GitHub no pudo verificar el repositorio público.');
    const metadata = await response.json();
    if (metadata.private || metadata.visibility !== 'public' || metadata.size > 30_000)
      throw new Error('Esta versión local admite repositorios públicos de hasta 30 MB en GitHub.');
    await git(directory, ['init', '--bare']);
    await git(directory, ['fetch', '--no-tags', '--depth=256', '--no-auto-maintenance',
      `https://github.com/${input.slug}.git`, `${input.bad}:refs/heads/input`], { timeout: 60_000 });
    const ancestry = await git(directory, ['merge-base', '--is-ancestor', input.good, input.bad], { allowFailure: true });
    if (ancestry.code !== 0) throw new Error('El commit bueno debe ser ancestro del malo y estar en la ventana descargada.');
    const log = await git(directory, ['rev-list', '--parents', input.bad, '--not', input.good]);
    const graph = new Map(log.output.toString().trim().split('\n').filter(Boolean).map(line => {
      const [sha, ...parents] = line.split(' ');
      return [sha, parents];
    }));
    if (!graph.size || graph.size > 255) throw new Error('El rango debe contener entre 1 y 255 revisiones.');
    const shallow = await readFile(join(directory, 'shallow'), 'utf8').catch(error => {
      if (error.code !== 'ENOENT') throw error;
      return '';
    });
    if (shallow.trim().split('\n').some(sha => graph.has(sha)))
      throw new Error('El rango cruza el límite de historial descargado.');
    const test = async sha => {
      job.stage = `Probando ${sha.slice(0, 8)}`;
      const result = await runTest(directory, sha, input.script);
      job.tests.push(result);
      return result.status;
    };
    if (await test(input.good) !== 'passed') throw new Error('La prueba debe pasar en el commit bueno.');
    if (await test(input.bad) !== 'failed') throw new Error('La prueba debe devolver 1 en el commit malo.');
    let candidates = new Set(graph.keys());
    let bad = input.bad;
    const skipped = new Set();
    const ancestors = start => {
      const reachable = new Set();
      const pending = [start];
      while (pending.length) {
        const sha = pending.pop();
        if (graph.has(sha) && !reachable.has(sha)) {
          reachable.add(sha);
          pending.push(...graph.get(sha));
        }
      }
      return reachable;
    };
    while (candidates.size > 1 && job.tests.length < 20) {
      let next;
      let best = -1;
      for (const sha of candidates) {
        if (sha === bad || skipped.has(sha)) continue;
        const before = candidates.intersection(ancestors(sha)).size;
        const balance = Math.min(before, candidates.size - before);
        if (balance > best) { best = balance; next = sha; }
      }
      if (!next) break;
      const status = await test(next);
      const reachable = ancestors(next);
      if (status === 'passed') candidates = candidates.difference(reachable);
      else if (status === 'failed') { candidates = candidates.intersection(reachable); bad = next; }
      else skipped.add(next);
    }
    if (candidates.size === 1) {
      job.commit = bad;
      const details = await git(directory, ['show', '--no-ext-diff', '--format=%s', '--stat', bad], { allowFailure: true });
      job.change = details.code === 0 ? details.output.toString().slice(0, 4000) : '';
      job.url = `https://github.com/${input.slug}/commit/${bad}`;
      job.stage = 'Primer commit defectuoso identificado';
      job.state = 'found';
    } else {
      job.candidates = [...candidates];
      job.state = 'ambiguous';
      job.stage = 'Varias revisiones explican el fallo';
    }
  } catch (error) {
    job.state = 'error';
    job.stage = error.message;
  } finally {
    if (directory) await rm(directory, { recursive: true, force: true }).catch(() => {});
    const block = value => `<pre>\n${(value || '').replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;')}\n</pre>`;
    job.report = [
      '# Investigación automática', `Repositorio: https://github.com/${input.slug}`,
      `Resultado: ${job.stage}`, `Bueno: \`${input.good}\`\n\nMalo: \`${input.bad}\``,
      job.url ? `[Primer commit defectuoso](${job.url})\n\n${block(job.change)}` : '',
      job.candidates?.length ? `Revisiones posibles: ${job.candidates.join(', ')}` : '',
      '## Prueba', block(input.script), '## Revisiones probadas',
      ...job.tests.map(test => `### ${test.sha} · ${{passed:'Pasa', failed:'Falla', skipped:'Indeterminada'}[test.status]}\n\n${block(test.output)}`),
    ].filter(Boolean).join('\n\n');
  }
}

function json(res, status, body) {
  res.writeHead(status, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
  res.end(JSON.stringify(body));
}

function authorized(req) {
  const supplied = Buffer.from(req.headers.authorization || '');
  const expected = Buffer.from(`Bearer ${localToken}`);
  return supplied.length === expected.length && timingSafeEqual(supplied, expected);
}

createServer(async (req, res) => {
  if (![`localhost:${port}`, `127.0.0.1:${port}`].includes(req.headers.host))
    return json(res, 403, { message: 'Host local requerido.' });
  const path = req.url;
  if (!path.startsWith('/local/')) {
    const headers = { ...req.headers, host: 'localhost:8787' };
    const upstream = proxyRequest({ hostname: 'localhost', port: 8787, path, method: req.method, headers }, response => {
      res.writeHead(response.statusCode, response.headers);
      response.pipe(res);
    });
    upstream.on('error', () => {
      if (!res.headersSent) json(res, 503, { message: 'Inicia Wrangler en el puerto 8787.' });
      else res.destroy();
    });
    req.pipe(upstream);
    return;
  }
  if (!authorized(req)) return json(res, 401, { message: 'Introduce el token de acceso local.' });
  if (req.method === 'GET' && path.startsWith('/local/investigations/')) {
    const job = jobs.get(path.split('/').at(-1));
    return job ? json(res, 200, job) : json(res, 404, { message: 'Investigación no encontrada.' });
  }
  if (req.method !== 'POST' || path !== '/local/investigations') return json(res, 404, { message: 'Ruta desconocida.' });
  try {
    let body = '';
    for await (const chunk of req) {
      body += chunk;
      if (Buffer.byteLength(body) > 12_000) { json(res, 413, { message: 'Prueba demasiado larga.' }); return; }
    }
    const { url, good, bad, script } = JSON.parse(body);
    const slug = typeof url === 'string' && /^https:\/\/github\.com\/([a-z0-9-]{1,39}\/[a-z0-9._-]{1,100})\/?$/i.exec(url.trim())?.[1];
    if (!slug || /\/(\.|\.\.)$/.test(slug) || typeof good !== 'string' || typeof bad !== 'string'
      || !shaPattern.test(good) || !shaPattern.test(bad) || good.toLowerCase() === bad.toLowerCase()
      || typeof script !== 'string' || !script.trim() || script.length > 8000)
      return json(res, 400, { message: 'Usa una URL pública, dos hashes completos distintos y una prueba de shell.' });
    if ([...jobs.values()].some(job => job.state === 'running'))
      return json(res, 409, { message: 'Ya hay una investigación en curso.' });
    if (jobs.size >= 12) jobs.delete(jobs.keys().next().value);
    const id = randomUUID();
    const job = { id, state: 'running', stage: 'En cola', tests: [] };
    jobs.set(id, job);
    json(res, 202, job);
    void automatic(job, { slug: slug.replace(/\.git$/i, ''), good: good.toLowerCase(), bad: bad.toLowerCase(), script });
  } catch {
    json(res, 400, { message: 'La solicitud no tiene el formato esperado.' });
  }
}).listen(port, '127.0.0.1', () => console.log(`Git Detective · http://localhost:${port}`));
