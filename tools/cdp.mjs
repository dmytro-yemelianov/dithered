// Minimal headless-Chrome driver over the DevTools protocol (no npm deps; Node >= 22 global WebSocket).
//
//   const { result, session } = await runPage({ url, width, height, angle, timeoutMs, onDone })
// Opens `url`, waits until document.title is 'done' or 'error', returns window.__result.
// `touch` emulates a phone's touch screen (always at pixel ratio 1: with another one Chrome
// reports the wrong canvas size to the page).
// `onDone(session)` runs before Chrome closes (e.g. to take a screenshot).
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

export const CHROME = process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';

export function arg(name, dflt) {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : dflt;
}

export async function runPage({ url, width = 800, height = 600, angle = 'metal', timeoutMs = 60000, onDone, touch = false }) {
  const angleFlags = angle === 'swiftshader'
    ? ['--use-gl=angle', '--use-angle=swiftshader', '--enable-unsafe-swiftshader']
    : ['--use-angle=metal'];
  const profile = mkdtempSync(join(tmpdir(), 'dither-chrome-'));
  const chrome = spawn(CHROME, [
    '--headless=new', ...angleFlags, '--remote-debugging-port=0', `--user-data-dir=${profile}`,
    '--no-first-run', '--no-default-browser-check', 'about:blank',
  ], { stdio: ['ignore', 'ignore', 'pipe'] });

  let ws;
  try {
    const wsUrl = await new Promise((resolve, reject) => {
      let buf = '';
      const t = setTimeout(() => reject(new Error('Chrome did not start')), 20000);
      chrome.stderr.on('data', (d) => {
        buf += d;
        const m = buf.match(/DevTools listening on (ws:\/\/\S+)/);
        if (m) { clearTimeout(t); resolve(m[1]); }
      });
    });
    ws = new WebSocket(wsUrl);
    await new Promise((r) => ws.addEventListener('open', r, { once: true }));
    let nextId = 1;
    const pending = new Map();
    const logs = [];
    ws.addEventListener('message', (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id && pending.has(msg.id)) {
        const { resolve, reject } = pending.get(msg.id);
        pending.delete(msg.id);
        msg.error ? reject(new Error(JSON.stringify(msg.error))) : resolve(msg.result);
      } else if (msg.method === 'Runtime.consoleAPICalled') {
        logs.push(msg.params.args.map((a) => a.value ?? a.description).join(' '));
      }
    });
    const send = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
      const id = nextId++;
      pending.set(id, { resolve, reject });
      ws.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
    });

    const { targetId } = await send('Target.createTarget', { url: 'about:blank' });
    const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
    const session = (m, p) => send(m, p, sessionId);
    await session('Page.enable');
    await session('Runtime.enable');
    await session('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: touch });
    if (touch) await session('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
    await session('Page.navigate', { url });
    const deadline = Date.now() + timeoutMs;
    let title = '';
    while (Date.now() < deadline) {
      title = (await session('Runtime.evaluate', { expression: 'document.title', returnByValue: true })).result.value;
      if (title === 'done' || title === 'error') break;
      await new Promise((r) => setTimeout(r, 100));
    }
    const result = (await session('Runtime.evaluate', { expression: 'window.__result', returnByValue: true })).result.value;
    if (title !== 'done' && title !== 'error') {
      throw new Error(`timed out after ${timeoutMs} ms (title=${title}); console: ${logs.slice(-5).join(' | ')}`);
    }
    if (onDone) await onDone(session, result);
    return { result, title, logs };
  } finally {
    try { ws && ws.close(); } catch {}
    chrome.kill();
    await new Promise((r) => setTimeout(r, 300));
    rmSync(profile, { recursive: true, force: true });
  }
}
