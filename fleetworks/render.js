// node render.js stills [t]  |  node render.js video <sceneIndex>
const { chromium } = require('playwright'), path = require('path'), fs = require('fs'), { spawn } = require('child_process');
const [mode = 'stills', arg] = process.argv.slice(2);
const url = 'file://' + path.join(__dirname, 'src/index.html') + '?capture';
(async () => {
  fs.mkdirSync('output', { recursive: true });
  const b = await chromium.launch({ args: ['--allow-file-access-from-files'] });
  const page = await b.newPage({ viewport: { width: 1920, height: 1080 }, deviceScaleFactor: mode === 'stills' ? 2 : 1 });
  page.on('pageerror', e => { console.error(e.message); process.exit(1); });
  await page.goto(url);
  await page.evaluate(async () => { render(0, 0); await Promise.all([...document.fonts].map(f => f.load())); await document.fonts.ready; });
  const names = await page.evaluate(() => SCENES.map(s => s.slug));
  const shot = async (i, t, type) => { await page.evaluate(([i, t]) => new Promise(r => { render(i, t); requestAnimationFrame(() => r()); }), [i, t]); return page.screenshot(type); };
  if (mode === 'stills') {
    for (let i = 0; i < names.length; i++) fs.writeFileSync(`output/${names[i]}-4k.png`, await shot(i, arg ? +arg : 0.77, { type: 'png' }));
  } else {
    const i = +arg, fps = 30, frames = 240;
    const ff = spawn(require('ffmpeg-static'), ['-y', '-loglevel', 'error', '-f', 'image2pipe', '-framerate', String(fps), '-i', '-', '-c:v', 'libx264', '-crf', '20', '-preset', 'medium', '-pix_fmt', 'yuv420p', '-movflags', '+faststart', `output/${names[i]}.mp4`], { stdio: ['pipe', 'inherit', 'inherit'] });
    for (let n = 0; n < frames; n++) if (!ff.stdin.write(await shot(i, n / frames, { type: 'jpeg', quality: 95 }))) await new Promise(r => ff.stdin.once('drain', r));
    ff.stdin.end(); await new Promise(r => ff.on('close', r));
  }
  await b.close();
})();
