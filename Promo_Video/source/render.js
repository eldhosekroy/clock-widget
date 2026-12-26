// Renders reel.html to an MP4 with Microsoft Edge's own encoder. No downloads needed.
//   node render.js render                     -> ../Clock_Widget_Instagram_Reel.mp4
//   node render.js stills 0.5,2,6 [cols] [scale] [file name]   -> a sheet of still frames in the work folder
//   node render.js verify 1,6,10              -> compares the finished video with the original drawing
//   node render.js times                      -> lists when each phrase is spoken in the video
const http = require('http'), fs = require('fs'), path = require('path'), os = require('os'), { spawn } = require('child_process');
const [job = 'render', times = '', cols = '6', scale = '0.3', name = 'stills.png'] = process.argv.slice(2);
const OUT = path.join(__dirname, '..', 'Clock_Widget_Instagram_Reel.mp4');
const FILES = { '/': 'reel.html', '/voice': 'Voice.mp3', '/inter.ttf': '../../fonts/Inter-SemiBold.ttf' };
const WORK = process.env.PROMO_WORK || fs.mkdtempSync(path.join(os.tmpdir(), 'promo-'));
const parts = {};

// ---------- a small MP4 writer ----------
const u8 = (...v) => Buffer.from(v), u16 = v => { const b = Buffer.alloc(2); b.writeUInt16BE(v); return b; }, u32 = v => { const b = Buffer.alloc(4); b.writeUInt32BE(v); return b; };
const box = (type, ...c) => { const b = Buffer.concat(c); return Buffer.concat([u32(b.length + 8), Buffer.from(type), b]); };
const full = (type, flags, ...c) => box(type, u32(flags), ...c);
const MATRIX = Buffer.concat([0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000].map(u32));
function mux(meta, video, audio) {
  meta.video.forEach((f, i) => { if (i && f[2] <= meta.video[i - 1][2]) throw new Error('Frames are out of order'); });
  const SR = 48000, VT = 60000, step = VT / meta.fps, nv = meta.video.length, na = meta.audio.length;
  const vdur = nv * step, adur = na * 1024, ms = Math.round(nv / meta.fps * 1000);
  // Each chunk holds one second of a track, picture then sound, so players can stream it.
  const chunks = { v: [], a: [] }, order = []; let vi = 0, ai = 0, vp = 0, ap = 0;
  while (vi < nv || ai < na) {
    const until = (chunks.v.length + 1);
    let n = 0, size = 0; while (vi < nv && n < meta.fps) { size += meta.video[vi++][0]; n++; }
    if (n) { chunks.v.push({ n }); order.push([chunks.v.at(-1), video.subarray(vp, vp + size)]); vp += size; }
    n = 0; size = 0; while (ai < na && (ai * 1024 < until * SR || vi >= nv)) { size += meta.audio[ai++][0]; n++; }
    if (n) { chunks.a.push({ n }); order.push([chunks.a.at(-1), audio.subarray(ap, ap + size)]); ap += size; }
  }
  const stsc = list => { const e = []; list.forEach((c, i) => { if (!i || c.n !== list[i - 1].n) e.push(Buffer.concat([u32(i + 1), u32(c.n), u32(1)])); }); return full('stsc', 0, u32(e.length), ...e); };
  const table = (entry, count, delta, sizes, list, sync) => box('stbl', full('stsd', 0, u32(1), entry), full('stts', 0, u32(1), u32(count), u32(delta)),
    ...(sync ? [full('stss', 0, u32(sync.length), ...sync.map(u32))] : []), stsc(list), full('stsz', 0, u32(0), u32(count), ...sizes.map(u32)), full('stco', 0, u32(list.length), ...list.map(c => u32(c.at || 0))));
  const lang = u16(0x55c4), dinf = box('dinf', full('dref', 0, u32(1), full('url ', 1)));
  const avc1 = box('avc1', Buffer.alloc(6), u16(1), Buffer.alloc(16), u16(meta.width), u16(meta.height), u32(0x480000), u32(0x480000), u32(0), u16(1), Buffer.alloc(32), u16(24), u16(0xffff),
    box('avcC', Buffer.from(meta.avcC, 'base64')), box('pasp', u32(1), u32(1)));
  const asc = Buffer.from(meta.asc, 'base64'), desc = (tag, b) => Buffer.concat([u8(tag, b.length), b]);
  const esds = full('esds', 0, desc(3, Buffer.concat([u16(2), u8(0), desc(4, Buffer.concat([u8(0x40, 0x15, 0, 0, 0), u32(192000), u32(192000), desc(5, asc)])), desc(6, u8(2))])));
  const mp4a = box('mp4a', Buffer.alloc(6), u16(1), Buffer.alloc(8), u16(2), u16(16), u32(0), u32(SR * 65536), esds);
  const track = (id, w, h, vol, scale, dur, handler, hname, head, stbl) => box('trak',
    full('tkhd', 3, u32(0), u32(0), u32(id), u32(0), u32(ms), Buffer.alloc(8), u16(0), u16(0), u16(vol), u16(0), MATRIX, u32(w * 65536), u32(h * 65536)),
    box('mdia', full('mdhd', 0, u32(0), u32(0), u32(scale), u32(dur), lang, u16(0)), full('hdlr', 0, u32(0), Buffer.from(handler), Buffer.alloc(12), Buffer.from(hname + '\0')), box('minf', head, dinf, stbl)));
  const sync = meta.video.map((f, i) => f[1] ? i + 1 : 0).filter(Boolean);
  const moov = () => box('moov', full('mvhd', 0, u32(0), u32(0), u32(1000), u32(ms), u32(0x10000), u16(0x100), Buffer.alloc(10), MATRIX, Buffer.alloc(24), u32(3)),
    track(1, meta.width, meta.height, 0, VT, vdur, 'vide', 'Video', full('vmhd', 1, Buffer.alloc(8)), table(avc1, nv, step, meta.video.map(f => f[0]), chunks.v, sync)),
    track(2, 0, 0, 0x100, SR, adur, 'soun', 'Sound', full('smhd', 0, Buffer.alloc(4)), table(mp4a, na, 1024, meta.audio.map(f => f[0]), chunks.a)));
  const ftyp = box('ftyp', Buffer.from('isom'), u32(512), Buffer.from('isomiso2avc1mp41'));
  let at = ftyp.length + moov().length + 8;
  for (const [c, data] of order) { c.at = at; at += data.length; }
  return Buffer.concat([ftyp, moov(), box('mdat', ...order.map(o => o[1]))]);
}

// ---------- local page server ----------
let browser, finished = false;
function finish(code) {
  if (finished) return; finished = true;
  if (browser) browser.kill();
  server.close(); setTimeout(() => process.exit(code), 300);
}
const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://localhost'), body = [];
  if (req.method === 'GET') {
    const file = url.pathname === '/out.mp4' ? OUT : FILES[url.pathname] && path.join(__dirname, FILES[url.pathname]);
    if (!file || !fs.existsSync(file)) { res.writeHead(404); return res.end(); }
    const size = fs.statSync(file).size, type = file.endsWith('.mp4') ? 'video/mp4' : 'text/html; charset=utf-8', r = /bytes=(\d+)-(\d*)/.exec(req.headers.range || '');
    if (r) {
      const a = +r[1], b = r[2] ? +r[2] : size - 1;
      res.writeHead(206, { 'Content-Type': type, 'Accept-Ranges': 'bytes', 'Content-Range': `bytes ${a}-${b}/${size}`, 'Content-Length': b - a + 1 });
      return fs.createReadStream(file, { start: a, end: b }).pipe(res);
    }
    res.writeHead(200, { 'Content-Type': type, 'Accept-Ranges': 'bytes', 'Content-Length': size });
    return fs.createReadStream(file).pipe(res);
  }
  req.on('data', d => body.push(d)).on('end', () => {
    const data = Buffer.concat(body);
    try {
      if (url.pathname === '/log') console.log(data.toString());
      if (url.pathname === '/part') parts[url.searchParams.get('name')] = data;
      if (url.pathname === '/file') { const f = path.join(WORK, path.basename(url.searchParams.get('name'))); fs.writeFileSync(f, data); console.log('saved', f); }
      if (url.pathname === '/mux') {
        const meta = JSON.parse(data), mp4 = mux(meta, parts.video, parts.audio); fs.writeFileSync(OUT, mp4);
        console.log(`video: ${meta.codec} (${meta.mode}), ${meta.video.length} frames, ${(parts.video.length * 8 / (meta.video.length / meta.fps) / 1e6).toFixed(1)} Mbit/s; file ${(mp4.length / 1e6).toFixed(1)} MB; sound: ${JSON.stringify(meta.sound)}`);
      }
      res.end('ok');
      if (url.pathname === '/done') { const t = data.toString(); console.log(t); finish(t === 'ok' ? 0 : 1); }
    } catch (e) { console.log('ERROR', e.stack); res.writeHead(500); res.end(); finish(1); }
  });
});
server.listen(0, '127.0.0.1', () => {
  const edge = [process.env['ProgramFiles(x86)'], process.env.ProgramFiles].map(p => path.join(p, 'Microsoft/Edge/Application/msedge.exe')).find(fs.existsSync);
  const q = new URLSearchParams({ job, t: times, cols, scale, name });
  browser = spawn(edge, ['--headless=new', `--user-data-dir=${path.join(WORK, 'browser-' + process.pid)}`, '--no-first-run', '--disable-extensions', '--disable-background-timer-throttling', '--force-color-profile=srgb', '--enable-unsafe-swiftshader', '--autoplay-policy=no-user-gesture-required', `http://localhost:${server.address().port}/?${q}`], { stdio: 'ignore' });
});
setTimeout(() => { console.log('ERROR timed out'); finish(1); }, 9 * 60 * 1000);
