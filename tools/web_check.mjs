// Drive the web build in headless Chrome: runs command steps through window.dithergl.call,
// writes PNG results of `screenshot` steps and a page screenshot (canvas + egui UI).
//   python3 -m http.server 8766 --bind 127.0.0.1 --directory web &
//   node tools/web_check.mjs --out DIR [--steps steps.json] [--size 1024x768] [--angle metal|swiftshader]
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { arg, runPage } from './cdp.mjs';

const out = arg('out', '.');
const [width, height] = arg('size', '1024x768').split('x').map(Number);
const steps = arg('steps') ? JSON.parse(readFileSync(arg('steps'), 'utf8')) : [
  { wait: 1500 }, { call: 'get_state' },
  { call: 'screenshot', params: { region: 'pixels' } },
];
mkdirSync(out, { recursive: true });
const url = `http://127.0.0.1:${arg('port', '8766')}/check.html?steps=${encodeURIComponent(JSON.stringify(steps))}`;
const { result, title } = await runPage({
  url, width, height, angle: arg('angle', 'metal'), timeoutMs: 90000,
  onDone: async (session) => {
    const shot = await session('Page.captureScreenshot', { format: 'png' });
    writeFileSync(join(out, 'page.png'), Buffer.from(shot.data, 'base64'));
  },
});
let n = 0;
for (const s of (result && result.steps) || []) {
  const r = s.result;
  if (r && r.mime === 'image/png' && r.data) {
    const f = join(out, `shot${n++}.png`);
    writeFileSync(f, Buffer.from(r.data, 'base64'));
    s.result = { saved: f, width: r.width, height: r.height };
  }
}
writeFileSync(join(out, 'result.json'), JSON.stringify({ title, ...result }, null, 1));
console.log(JSON.stringify({ title, ...result }, null, 1).slice(0, 4000));
if (title !== 'done') process.exitCode = 1;
