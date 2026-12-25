// Uses the web build like a phone or tablet would: real touch events in headless Chrome.
//   web/build.sh && python3 -m http.server 8766 --bind 127.0.0.1 --directory web &
//   node tools/touch_check.mjs --out DIR [--size 402x700]
// Fails when a gesture does not do what it should; writes screenshots to DIR.
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { arg, runPage } from './cdp.mjs';

const out = arg('out', '.');
const [width, height] = arg('size', '402x700').split('x').map(Number);
mkdirSync(out, { recursive: true });
const pause = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = 0;
const check = (name, ok, detail) => {
  if (!ok) failed += 1;
  console.log(`${ok ? 'ok    ' : 'FAILED'} ${name}: ${detail}`);
};

const steps = encodeURIComponent(JSON.stringify([{ wait: 500 }]));
await runPage({
  url: `http://127.0.0.1:${arg('port', '8766')}/check.html?steps=${steps}`,
  width, height, touch: true, timeoutMs: 40000,
  onDone: async (session) => {
    const evaluate = async (expression) => {
      const r = await session('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
      if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails));
      return r.result.value;
    };
    const view = async () => (await evaluate("dithergl.call('view_state')")).view;
    // A call runs in the next frame; the second one starts after that frame was drawn.
    const frame = async () => { await view(); await view(); };
    const touch = async (type, ...points) => {
      await session('Input.dispatchTouchEvent', { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
      await frame(); // so that every event gets its own frame, however slow the machine is
    };
    const tap = async (p) => { await touch('touchStart', p); await touch('touchEnd'); await frame(); };
    // Height or width the page has for the picture, from the size of a screenshot of the canvas.
    const room = async () => { const r = await evaluate("dithergl.call('screenshot', {region: 'canvas'}).then(({width, height}) => ({width, height}))"); return r.width * r.height; };
    const shot = async (name) => {
      const { data } = await session('Page.captureScreenshot', { format: 'png' });
      writeFileSync(join(out, `${name}.png`), Buffer.from(data, 'base64'));
    };
    const reset = async () => { await evaluate("dithergl.call('reset_view')"); await pause(100); };
    const near = (a, b, tolerance) => Math.abs(a - b) <= tolerance;
    const mid = [width * 0.6, height * 0.4];
    const at = (dx, dy) => [mid[0] + dx, mid[1] + dy];
    await shot('start');

    let v = await view();
    check('canvas follows the orientation', (v.pixel_height > v.pixel_width) === (height > width), `${v.pixel_width}x${v.pixel_height}`);

    await touch('touchStart', at(0, 0));
    for (let i = 1; i <= 5; i++) await touch('touchMove', at(8 * i, 6 * i));
    await touch('touchEnd');
    v = await view();
    check('one finger moves the picture', v.target_pan[0] < -0.02 && v.target_pan[1] > 0.02 && v.target_zoom === 1, JSON.stringify(v.target_pan));

    await reset();
    await touch('touchStart', at(-30, 0));
    await touch('touchStart', at(-30, 0), at(30, 0));
    for (let i = 1; i <= 6; i++) await touch('touchMove', at(-30 - 5 * i, 0), at(30 + 5 * i, 0));
    await touch('touchEnd', at(-60, 0));
    v = await view();
    check('two fingers magnify', near(v.target_zoom, 0.5, 0.06), `zoom ${v.target_zoom}`);
    const zoomed = v.target_pan;
    await touch('touchMove', at(-100, 0));
    await touch('touchEnd');
    v = await view();
    check('lifting one finger does not make it jump', near(v.target_pan[0], zoomed[0], 1e-6), JSON.stringify(v.target_pan));
    await pause(600);
    await shot('zoomed');

    await reset();
    const tab = height > width ? [40, height - 24] : [60, 70]; // the first tab, Presets
    const free = await room();
    await tap(tab);
    await pause(200);
    await shot('sheet');
    if (height > width) check('a tab opens its panel', (await room()) < free * 0.8, `canvas ${await room()} of ${free}`);
    // A drag on the open sheet scrolls it and leaves the picture alone.
    const sheet = height > width ? [width / 2, height - 160] : [width - 150, height / 2];
    await touch('touchStart', sheet);
    for (let i = 1; i <= 5; i++) await touch('touchMove', [sheet[0], sheet[1] - 14 * i]);
    await touch('touchEnd');
    v = await view();
    check('dragging a panel leaves the picture alone', v.target_pan[0] === 0 && v.target_pan[1] === 0, JSON.stringify(v.target_pan));
    await pause(300);
    await shot('sheet-scrolled');
    await tap(tab);

    await evaluate("dithergl.call('set_ui_visible', {visible: false})");
    await pause(200);
    await tap(mid);
    check('a tap brings the interface back', (await view()).ui_visible === true, 'ui_visible');
  },
});
if (failed) process.exitCode = 1;
