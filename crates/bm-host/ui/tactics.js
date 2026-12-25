'use strict';
// 戰術庫：五個項目的戰術、怎麼打得穩、依據，和俯視球場的動畫。
// 比 app.js 早載入：這裡最外層只有定義，用到 app.js 的東西（h、api、COLORS…）都在函式裡。

const TAC = { data: null };
const TAC_LEVEL = { 1: '基礎', 2: '進階', 3: '高手' };
const TAC_STAGE = [
  ['now', '現在就能練穩', '基礎的從這裡開始；條件已經夠的進階戰術也在這裡。'],
  ['next', '差一點', '缺條件，或還沒量到。補上就能用。'],
  ['beyond', '超過目前能力', '先知道有這個選項、差在哪；練習時試，比賽先不要靠它。'],
];
const TAC_GRADE = { data: '職業逐拍資料', literature: '文獻或教材', coaching: '教練共識（沒有找到數字）' };

async function tacData() {
  if (!TAC.data) TAC.data = await api('tactics');
  return TAC.data;
}

function tacHref(disc, id, project) {
  return '#/tactics/' + disc + (id ? '/' + id : '') + (project ? '?p=' + encodeURIComponent(project) : '');
}

// ── 球場位置 ─────────────────────────────────
// 代號是「從那個人自己看」：第一個字是深度（n 貼網、f 前場、m 中場、r 後場），第二個字是 f 正手側、c 中間、b 反手側。
// 前面加 o ＝對手。所以 orb 是對手的反手後場。
const TAC_SPOT = {
  nf: [2.2, 0.7], nc: [0, 0.7], nb: [-2.2, 0.7], ff: [2.2, 1.6], fc: [0, 1.7], fb: [-2.2, 1.6],
  mf: [2.0, 3.6], mc: [0, 3.6], mb: [-2.0, 3.6], rf: [2.2, 5.9], rc: [0, 5.9], rb: [-2.2, 5.9],
  df: [1.45, 3.8], db: [-1.45, 3.8], hf: [2.7, 3.3], hb: [-2.7, 3.3],
  base: [0, 3.5], front: [0, 2.3], back: [0, 5.0],
  sv: [0.4, 2.3], sr: [0.55, 3.0], st: [0.3, 2.25], sw: [2.3, 2.3], sl: [0.55, 5.7],
};
function tacSpot(code, oppLeft) {
  const opp = code[0] === 'o';
  const [x, d] = TAC_SPOT[opp ? code.slice(1) : code];
  return opp ? [oppLeft ? x : -x, d] : [x, -d];
}

// 飛行時間（秒，放慢過，看得清楚誰往哪裡動）與線的樣式：往下打＝實線、往上打＝長虛線、輕放＝點線
const TAC_FLY = { smash: 0.75, drive: 0.85, push: 0.95, net: 1.15, drop: 1.25, clear: 1.7, lift: 1.6, serve_s: 1.1, serve_l: 1.6 };
const TAC_LINE = { smash: 'down', drive: 'down', push: 'down', clear: 'up', lift: 'up', serve_l: 'up', net: 'soft', drop: 'soft', serve_s: 'soft' };
const TAC_LEAD = 0.7, TAC_TAIL = 1.6;

// 把一個戰術排成時間表：每一拍的擊球時刻、球的起點落點、每個人在每個時刻該在哪裡
function tacTimeline(play) {
  const at = {}, keys = {};
  for (const [p, s] of Object.entries(play.start)) { at[p] = tacSpot(s, play.opp_left); keys[p] = [[0, at[p]]]; }
  const shots = [];
  let t = TAC_LEAD;
  play.shots.forEach((s, i) => {
    const from = at[s.by].slice(), to = tacSpot(s.to, play.opp_left), end = t + TAC_FLY[s.kind];
    shots.push({ t, end, from, to, by: s.by, ours: s.by === 'A' || s.by === 'B', line: TAC_LINE[s.kind], say: s.say_zh });
    const next = play.shots[i + 1];
    const target = {};
    for (const [p, spot] of Object.entries(s.move || {})) target[p] = tacSpot(spot, play.opp_left);
    if (next) target[next.by] = [to[0], to[1] + Math.sign(to[1]) * 0.45]; // 下一拍的人一定要到球那裡，站在球後面一點
    for (const p of Object.keys(at)) {
      keys[p].push([t, at[p].slice()]);
      if (target[p]) { at[p] = target[p]; keys[p].push([end, at[p].slice()]); }
    }
    t = end;
  });
  return { shots, keys, total: t + TAC_TAIL };
}
const tacEase = u => u * u * (3 - 2 * u);
function tacWhere(ks, t) {
  let a = ks[0];
  for (const k of ks) {
    if (k[0] <= t) { a = k; continue; }
    const u = tacEase((t - a[0]) / Math.max(1e-6, k[0] - a[0]));
    return [a[1][0] + (k[1][0] - a[1][0]) * u, a[1][1] + (k[1][1] - a[1][1]) * u];
  }
  return a[1];
}
function tacStep(tl, t) {
  let i = 0;
  tl.shots.forEach((s, k) => { if (t >= s.t) i = k; });
  return i;
}

// 在 (x0, y0, w, hh) 的框裡畫球場、已經打過的球路、人和球
function tacDraw(ctx, tac, tl, t, x0, y0, w, hh) {
  const s = Math.min(w / (2 * HW + 1.0), hh / (2 * HL + 1.0));
  const map = ([x, y]) => [x0 + w / 2 + x * s, y0 + hh / 2 - y * s];
  const doubles = 'B' in tac.play.start;
  ctx.fillStyle = SURFACE.deep;
  ctx.fillRect(x0, y0, w, hh);
  const a = map([-HW, HL]), b = map([HW, -HL]);
  ctx.fillStyle = SURFACE.court;
  ctx.fillRect(a[0], a[1], b[0] - a[0], b[1] - a[1]);
  if (!doubles) { // 單打：雙打邊線外的長條不是界內
    ctx.fillStyle = 'rgba(39,52,46,0.35)';
    const l = map([-SW, HL]), r = map([SW, HL]);
    ctx.fillRect(a[0], a[1], l[0] - a[0], b[1] - a[1]);
    ctx.fillRect(r[0], a[1], b[0] - r[0], b[1] - a[1]);
  }
  ctx.strokeStyle = 'rgba(244,250,247,0.55)';
  ctx.lineWidth = Math.max(1, s * 0.04);
  for (const [p, q] of COURT_SEGS) { const P = map(p), Q = map(q); ctx.beginPath(); ctx.moveTo(P[0], P[1]); ctx.lineTo(Q[0], Q[1]); ctx.stroke(); }
  ctx.strokeStyle = COLORS.line;
  ctx.lineWidth = Math.max(2, s * 0.09);
  const n1 = map([-HW, 0]), n2 = map([HW, 0]);
  ctx.beginPath(); ctx.moveTo(n1[0], n1[1]); ctx.lineTo(n2[0], n2[1]); ctx.stroke();
  const font = px => `700 ${px}px system-ui, "PingFang TC", "Microsoft JhengHei", "Noto Sans CJK TC", sans-serif`;
  const cur = tacStep(tl, t);
  // 球路：越早的越淡；落點標第幾拍
  tl.shots.forEach((sh, i) => {
    if (t < sh.t) return;
    const u = Math.min(1, (t - sh.t) / (sh.end - sh.t));
    const P = map(sh.from), Q = map([sh.from[0] + (sh.to[0] - sh.from[0]) * u, sh.from[1] + (sh.to[1] - sh.from[1]) * u]);
    ctx.globalAlpha = i === cur ? 0.95 : Math.max(0.22, 0.6 - 0.16 * (cur - i));
    ctx.strokeStyle = sh.ours ? COLORS.me : COLORS.other;
    ctx.lineWidth = s * (sh.line === 'down' ? 0.1 : 0.06);
    ctx.lineCap = 'round';
    ctx.setLineDash(sh.line === 'up' ? [s * 0.42, s * 0.3] : sh.line === 'soft' ? [s * 0.02, s * 0.2] : []);
    ctx.beginPath(); ctx.moveTo(P[0], P[1]); ctx.lineTo(Q[0], Q[1]); ctx.stroke();
    ctx.setLineDash([]);
    if (u >= 1 && i === tl.shots.length - 1) { // 最後一拍的落點
      ctx.beginPath(); ctx.arc(Q[0], Q[1], s * 0.42, 0, Math.PI * 2); ctx.lineWidth = s * 0.06; ctx.stroke();
    }
  });
  ctx.globalAlpha = 1;
  // 人：我＝黃、搭檔＝淺藍、對手＝白；圈裡寫是誰
  const names = Object.assign({ A: '我', B: '搭', X: doubles ? '1' : '對', Y: '2' }, tac.play.labels || {});
  for (const p of Object.keys(tac.play.start)) {
    const q = map(tacWhere(tl.keys[p], t));
    const who = names[p].replace(/^對(?=.)/, '');
    const hit = tl.shots.some(sh => sh.by === p && Math.abs(t - sh.t) < 0.14);
    ctx.beginPath(); ctx.arc(q[0], q[1], s * (hit ? 0.47 : 0.4), 0, Math.PI * 2);
    ctx.fillStyle = p === 'A' ? COLORS.me : p === 'B' ? COLORS.partner : '#f4faf7';
    ctx.fill();
    ctx.lineWidth = s * 0.05; ctx.strokeStyle = SURFACE.deep; ctx.stroke();
    ctx.fillStyle = '#1b2a26'; ctx.font = font(s * 0.42); ctx.textAlign = 'center'; ctx.textBaseline = 'middle';
    ctx.fillText(who, q[0], q[1] + s * 0.02);
  }
  ctx.textAlign = 'left'; ctx.textBaseline = 'alphabetic';
  // 球：越高畫越大（往上打的球中段最高），影子留在地上
  const sh = tl.shots[cur];
  const u = Math.max(0, Math.min(1, (t - sh.t) / (sh.end - sh.t)));
  const g = map([sh.from[0] + (sh.to[0] - sh.from[0]) * u, sh.from[1] + (sh.to[1] - sh.from[1]) * u]);
  const high = { up: 1, soft: 0.35, down: 0.15 }[sh.line] * 4 * u * (1 - u);
  if (t >= sh.t && t < tl.shots[tl.shots.length - 1].end) { // 最後落地後只留落點的圈，不蓋住人
    ctx.fillStyle = 'rgba(27,42,38,0.35)';
    ctx.beginPath(); ctx.ellipse(g[0], g[1], s * 0.16, s * 0.1, 0, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = '#fff'; ctx.strokeStyle = '#1b2a26'; ctx.lineWidth = s * 0.03;
    ctx.beginPath(); ctx.arc(g[0], g[1] - high * s * 0.8, s * (0.17 + 0.13 * high), 0, Math.PI * 2); ctx.fill(); ctx.stroke();
  }
}

function tacWrap(ctx, text, width) {
  const out = [''];
  for (const ch of text) {
    const k = out.length - 1;
    // 標點不放在行首
    if (ctx.measureText(out[k] + ch).width > width && !/[，。、；：）」？！%]/.test(ch)) out.push(ch); else out[k] += ch;
  }
  return out;
}

// 直式短片的一格（720×1280）：上面戰術名稱，中間球場，下面這一拍在做什麼、怎麼打得穩
function tacFilm(ctx, tac, tl, t, heading) {
  const W = 720, H = 1280, fam = 'system-ui, "PingFang TC", "Microsoft JhengHei", "Noto Sans CJK TC", sans-serif';
  ctx.fillStyle = SURFACE.deep;
  ctx.fillRect(0, 0, W, H);
  ctx.fillStyle = 'rgba(244,250,247,0.8)'; ctx.font = `500 26px ${fam}`;
  ctx.fillText(heading, 40, 58);
  let size = 44;
  do { ctx.font = `700 ${size}px ${fam}`; } while (ctx.measureText(tac.name_zh).width > W - 80 && --size > 26);
  ctx.fillStyle = '#fff';
  ctx.fillText(tac.name_zh, 40, 112);
  tacDraw(ctx, tac, tl, t, 0, 136, W, 892);
  const i = tacStep(tl, t);
  ctx.fillStyle = COLORS.me; ctx.font = `700 40px ${fam}`;
  ctx.fillText(`${i + 1}/${tl.shots.length}`, 40, 1090);
  const off = 40 + ctx.measureText(`${i + 1}/${tl.shots.length}`).width + 22;
  ctx.fillStyle = '#fff'; ctx.font = `700 36px ${fam}`;
  ctx.fillText(tl.shots[i].say, off, 1088);
  ctx.fillStyle = 'rgba(244,250,247,0.86)'; ctx.font = `400 27px ${fam}`;
  tacWrap(ctx, '打得穩：' + tac.stable_zh[0], W - 80).slice(0, 3).forEach((l, k) => ctx.fillText(l, 40, 1146 + k * 40));
}

class TacBoard {
  constructor(tac, heading) {
    this.tac = tac;
    this.heading = heading;
    this.tl = tacTimeline(tac.play);
    this.speed = 1;
    this.playing = !REDUCED;
    this.t = REDUCED ? this.tl.total : 0; // 減少動態時：直接看整套球路
    this.canvas = h('canvas', { role: 'img', 'aria-label': `${tac.name_zh}的球場示意：${tac.play.shots.map((s, i) => `${i + 1} ${s.say_zh}`).join('，')}` });
    this.btn = h('button', { class: 'iconbtn', onclick: () => { if (!this.playing && this.t >= this.tl.total) this.t = 0; this.playing = !this.playing; this.sync(); this.loop(); } });
    this.steps = tac.play.shots.map((s, i) => h('button', { class: 'tac-step', onclick: () => { this.playing = false; this.t = this.tl.shots[i].end - 0.02; this.sync(); this.draw(); } }, h('span', { class: 'num' }, String(i + 1)), s.say_zh));
    this.slow = h('button', { class: 'btn small', 'aria-pressed': 'false', onclick: () => { this.speed = this.speed === 1 ? 0.5 : 1; this.slow.setAttribute('aria-pressed', String(this.speed !== 1)); } }, '慢動作');
    this.save = h('button', { class: 'btn small', title: '錄一輪，存成直式短片（WebM）', onclick: () => this.exportClip() }, '存成短片');
    this.el = h('div', { class: 'tac-board' }, this.canvas,
      h('div', { class: 'tac-ctl' }, this.btn, this.slow, this.save),
      h('ol', { class: 'tac-steps' }, this.steps.map(b => h('li', null, b))),
      h('p', { class: 'small' }, '粗線＝往下打，長虛線＝往上打，點線＝輕放。黃＝我方的球路。'));
    this.ro = new ResizeObserver(() => this.draw());
    this.ro.observe(this.canvas);
    this.sync();
    this.loop();
  }

  sync() {
    this.btn.setAttribute('aria-label', this.playing ? '暫停' : '播放');
    this.btn.replaceChildren(h('span', { 'aria-hidden': 'true', svg: this.playing
      ? '<svg width="14" height="14" viewBox="0 0 14 14"><rect x="2" y="1" width="3.5" height="12" fill="currentColor"/><rect x="8.5" y="1" width="3.5" height="12" fill="currentColor"/></svg>'
      : '<svg width="14" height="14" viewBox="0 0 14 14"><path d="M3 1l10 6-10 6z" fill="currentColor"/></svg>' }));
  }

  loop() {
    if (this.raf || !this.playing) return;
    let last = null;
    const step = ts => {
      this.raf = null;
      if (!this.playing) return;
      if (last != null) this.t += Math.min(0.1, (ts - last) / 1000) * this.speed;
      last = ts;
      if (this.t > this.tl.total) this.t = 0;
      this.draw();
      this.raf = requestAnimationFrame(step);
    };
    this.raf = requestAnimationFrame(step);
  }

  draw() {
    fitCanvas(this.canvas);
    tacDraw(this.canvas.getContext('2d'), this.tac, this.tl, this.t, 0, 0, this.canvas.width, this.canvas.height);
    const i = this.t < TAC_LEAD ? -1 : tacStep(this.tl, this.t);
    this.steps.forEach((b, k) => b.setAttribute('aria-current', k === i ? 'step' : 'false'));
  }

  // 瀏覽器內錄一輪，不經過任何外部服務
  async exportClip() {
    const c = h('canvas', { width: '720', height: '1280' });
    const type = window.MediaRecorder && c.captureStream && ['video/webm;codecs=vp9', 'video/webm;codecs=vp8', 'video/webm'].find(x => MediaRecorder.isTypeSupported(x));
    if (!type) { toast('這個瀏覽器不能錄短片（請用 Chrome、Edge 或 Firefox）'); return; }
    this.save.disabled = true;
    this.save.textContent = '錄製中…';
    try {
      const ctx = c.getContext('2d');
      tacFilm(ctx, this.tac, this.tl, 0, this.heading);
      const stream = c.captureStream(30);
      const rec = new MediaRecorder(stream, { mimeType: type, videoBitsPerSecond: 4e6 });
      const chunks = [];
      rec.ondataavailable = e => { if (e.data.size) chunks.push(e.data); };
      const stopped = new Promise(res => { rec.onstop = res; });
      rec.start();
      const t0 = performance.now();
      await new Promise(res => {
        const step = () => {
          const t = (performance.now() - t0) / 1000;
          tacFilm(ctx, this.tac, this.tl, Math.min(t, this.tl.total), this.heading);
          if (t < this.tl.total) requestAnimationFrame(step); else res();
        };
        step();
      });
      rec.stop();
      await stopped;
      stream.getTracks().forEach(x => x.stop());
      const url = URL.createObjectURL(new Blob(chunks, { type: 'video/webm' }));
      const a = h('a', { href: url, download: `戰術-${this.tac.id}.webm` });
      document.body.append(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 30000);
      toast('已存成短片（WebM）');
    } catch (e) {
      toast('錄製失敗：' + e.message);
    } finally {
      this.save.disabled = false;
      this.save.textContent = '存成短片';
    }
  }

  destroy() {
    this.playing = false;
    if (this.raf) cancelAnimationFrame(this.raf);
    this.ro.disconnect();
  }
}

// ── 依據 ─────────────────────────────────────

const pct = v => Math.round(v * 100) + '%';

// 得分率與 95% 範圍：中間直線是 50%；整段都在一邊，才算明顯高於或低於一半
function tacInterval(r) {
  const X = v => 4 + (Math.max(0.2, Math.min(0.8, v)) - 0.2) / 0.6 * 112;
  return h('span', { class: 'tac-ci', 'aria-hidden': 'true', svg: `<svg viewBox="0 0 120 16" width="120" height="16"><line x1="4" y1="8" x2="116" y2="8" stroke="#cfd8d4" stroke-width="1"/><line x1="${X(0.5)}" y1="1" x2="${X(0.5)}" y2="15" stroke="#7c8a85" stroke-width="1"/><line x1="${X(r.lo)}" y1="8" x2="${X(r.hi)}" y2="8" stroke="#517164" stroke-width="4" stroke-linecap="round"/><circle cx="${X(r.win)}" cy="8" r="4.5" fill="#517164" stroke="#fff" stroke-width="1.5"/></svg>` });
}

function tacEvidence(tac, disc, d) {
  const e = tac.evidence, lib = d.library, ref = d.reference;
  const rows = (e.keys || []).map(k => ref.patterns[k]).filter(p => p[disc]);
  return h('section', null,
    h('h3', null, '依據：', TAC_GRADE[e.grade]),
    rows.length ? h('div', { class: 'tac-scroll' }, h('table', { class: 'status tac-ev' },
      h('tr', null, h('th', null, '職業' + tacDisc(lib, disc).name_zh), h('th', null, '得分率（95% 範圍）'), h('th', null, '')),
      rows.map(p => h('tr', null, h('td', null, p.name_zh, h('div', { class: 'small muted num' }, `每 100 回合 ${p[disc].per100} 次`)),
        h('td', { class: 'num' }, `${pct(p[disc].win)}（${pct(p[disc].lo)}–${pct(p[disc].hi)}）`),
        h('td', null, tacInterval(p[disc])))))) : null,
    e.note_zh ? h('p', null, e.note_zh) : null,
    rows.length ? h('p', { class: 'small muted' }, '得分率是「回合裡出現過這種打法，打的人最後得分的比例」。它們一起出現，不代表照著打就會贏；直線是 50%。') : null,
    (e.sources || []).length ? h('p', { class: 'small' }, '出處：', e.sources.map((s, i) => [i ? '；' : '', h('a', { href: lib.sources[s].url, target: '_blank', rel: 'noreferrer' }, lib.sources[s].text)])) : null,
    rows.length ? h('p', { class: 'small muted' }, '出處：', ref.sources[0]) : null);
}

const tacDisc = (lib, id) => lib.disciplines.find(x => x.id === id);

function tacChecks(advice) {
  if (!advice || !advice.checks.length) return null;
  const mark = { ok: '夠了', short: '還差', unmeasured: '量不到' };
  return h('ul', { class: 'tac-checks' }, advice.checks.map(c => h('li', { class: c.state },
    h('b', null, mark[c.state]), ' ', c.label_zh, '：', c.value_zh ? h('span', { class: 'num' }, `你 ${c.value_zh}，`) : null, h('span', { class: 'num' }, `要 ${c.need_zh}`))));
}

function tacDetail(tac, disc, d, advice) {
  const lib = d.library;
  const phase = lib.phases.find(p => p.id === tac.phase).name_zh;
  const heading = `${tacDisc(lib, disc).name_zh}　${phase}　${TAC_LEVEL[tac.level]}`;
  const board = new TacBoard(tac, heading);
  const el = h('article', { class: 'tac-detail', 'aria-label': tac.name_zh },
    h('header', null, h('div', { class: 'small muted' }, heading), h('h2', { tabindex: '-1' }, tac.name_zh), h('p', { class: 'tac-goal' }, tac.goal_zh)),
    h('div', { class: 'tac-two' }, board.el,
      h('div', { class: 'tac-text' },
        h('section', { class: 'tac-stable' }, h('h3', null, '怎麼打得穩'), h('ul', null, tac.stable_zh.map(x => h('li', null, x))),
          h('p', null, h('b', null, '沒把握時　'), tac.fallback_zh)),
        h('section', null, h('h3', null, '什麼時候用'), h('p', null, tac.when_zh)),
        h('section', null, h('h3', null, '步驟'), h('ol', null, tac.steps_zh.map(x => h('li', null, x)))),
        tac.roles_zh ? h('section', null, h('h3', null, '兩人分工'), h('p', null, tac.roles_zh)) : null,
        h('section', null, h('h3', null, '代價'), h('p', null, tac.risk_zh)),
        h('section', null, h('h3', null, '怎麼練'), h('p', null, tac.drill_zh), h('p', null, h('b', null, '達標　'), tac.test_zh)),
        advice && advice.checks.length ? h('section', null, h('h3', null, '你的條件'), tacChecks(advice)) : null,
        tacEvidence(tac, disc, d))));
  return { el, destroy: () => board.destroy() };
}

// ── 職業統計（這個項目所有的可能） ──────────────────────

function tacReference(disc, d) {
  const ref = d.reference, zh = ref.kinds_zh, name = tacDisc(d.library, disc).name_zh;
  const out = [];
  const sit = ref.situations.filter(x => x.discipline === disc);
  if (sit.length) {
    const DEP = { rear: '後場', mid: '中場', front: '網前' }, SIDE = { fh: '正手側', c: '中間', bh: '反手側' };
    out.push(h('details', { class: 'more' }, h('summary', null, `在每個位置，職業${name}打什麼`), h('div', { class: 'inner' },
      h('p', { class: 'small muted' }, '比例後面括號裡是那種球的得分率。只列占 3% 以上的。'),
      h('div', { class: 'tac-scroll' }, h('table', { class: 'status' }, sit.map(x => h('tr', null,
        h('td', null, DEP[x.depth] + SIDE[x.side]),
        h('td', { class: 'tac-choices' }, x.choices.map(c => h('span', null, `${zh[c.kind]} ${pct(c.share)}`, h('span', { class: 'muted' }, `（${pct(c.win)}）`)))))))))));
    const cs = ref.combos.filter(x => x.discipline === disc);
    const table = list => h('div', { class: 'tac-scroll' }, h('table', { class: 'status' },
      h('tr', null, h('th', null, '我打 → 對手回 → 我再打'), h('th', null, '得分率（95% 範圍）'), h('th', null, ''), h('th', null, '次數')),
      list.map(c => h('tr', null, h('td', null, c.seq.map(k => zh[k]).join(' → ')), h('td', { class: 'num' }, `${pct(c.win)}（${pct(c.lo)}–${pct(c.hi)}）`), h('td', null, tacInterval(c)), h('td', { class: 'num' }, c.n.toLocaleString())))));
    const clear = cs.filter(c => c.clear), rest = cs.filter(c => !c.clear);
    out.push(h('details', { class: 'more' }, h('summary', null, `所有連續三拍的組合（${cs.length} 種）`), h('div', { class: 'inner' },
      h('p', null, `${ref.rallies[disc].rallies.toLocaleString()} 個回合裡出現 50 次以上的組合全部列出。只有 ${clear.length} 種的得分率明顯高於或低於一半：`),
      table(clear),
      h('p', { class: 'small muted' }, '只算真的打到第三拍的回合，第一拍就得分的不在裡面，所以殺球類會看起來比實際差。'),
      h('details', null, h('summary', null, `其他 ${rest.length} 種（跟一半沒有明顯差別）`), table(rest)))));
  } else {
    const LAB = [['strokes.share.smash', '殺球'], ['strokes.share.clear', '高遠球'], ['strokes.share.drop', '切吊'], ['strokes.share.net', '網前與短發'], ['strokes.attack_ratio', '進攻球合計']];
    out.push(h('details', { class: 'more' }, h('summary', null, '職業雙打的球種比例'), h('div', { class: 'inner' },
      h('div', { class: 'tac-scroll' }, h('table', { class: 'status' },
        h('tr', null, h('th', null, ''), ['md', 'wd', 'xd'].map(x => h('th', null, tacDisc(d.library, x).name_zh))),
        LAB.map(([k, zhName]) => h('tr', null, h('td', null, zhName), ['md', 'wd', 'xd'].map(x => h('td', { class: 'num' }, pct(ref.shares[x][k].mean))))))),
      h('p', { class: 'small muted' }, '雙打公開的逐拍資料限非商業使用，這裡只引用論文裡的統計表，所以沒有每種打法的得分率。'),
      h('p', { class: 'small muted' }, '出處：', ref.sources[1]))));
  }
  return h('div', null, h('h2', { class: 'quiet-h' }, '職業比賽的數字'), h('div', { class: 'more-group' }, out));
}

// ── 戰術庫頁 ─────────────────────────────────

function viewTactics(hash) {
  const [path, qs] = hash.slice('#/tactics'.length).split('?');
  const [, disc0, id0] = path.split('/');
  const project = new URLSearchParams(qs || '').get('p') || '';
  const el = h('div', { class: 'tac' }, h('p', { class: 'muted' }, '讀取中…'));
  let detail = null, dead = false;
  (async () => {
    try {
      const d = await tacData();
      const lib = d.library;
      const disc = lib.disciplines.some(x => x.id === disc0) ? disc0 : 'ms';
      const plan = project ? await api(`projects/${encodeURIComponent(project)}/tactics/${disc}`) : null;
      if (dead) return;
      const mine = lib.tactics.filter(t => t.disciplines.includes(disc));
      const advice = new Map((plan ? plan.items : []).map(a => [a.id, a]));
      const byId = new Map(mine.map(t => [t.id, t]));
      // 有分析結果：依程度排；沒有：依處境排
      const groups = plan
        ? TAC_STAGE.map(([k, zh, note]) => [zh, note, plan.items.filter(a => a.stage === k).map(a => byId.get(a.id))])
        : lib.phases.map(p => [p.name_zh, null, mine.filter(t => t.phase === p.id)]);
      const chosen = byId.get(id0) || groups.map(g => g[2][0]).find(Boolean);
      const phaseZh = Object.fromEntries(lib.phases.map(p => [p.id, p.name_zh]));
      const projects = ((S.state && S.state.projects) || []).filter(p => !p.archived);
      const pick = h('select', { 'aria-label': '依哪一次分析排', onchange: () => { location.hash = tacHref(disc, chosen.id, pick.value); } },
        h('option', { value: '' }, '不依分析，照處境列'), projects.map(p => h('option', { value: p.id, selected: p.id === project ? true : null }, p.name)));
      detail = tacDetail(chosen, disc, d, advice.get(chosen.id));
      el.replaceChildren(...[
        h('div', { class: 'crumb' }, project ? h('a', { href: '#/p/' + encodeURIComponent(project) }, '‹ 回到分析') : h('a', { href: '#/' }, '‹ 全部分析')),
        h('h1', null, '戰術庫'),
        h('div', { class: 'tac-bar' },
          h('nav', { class: 'tac-tabs', 'aria-label': '項目' }, lib.disciplines.map(x => h('a', { href: tacHref(x.id, null, project), 'aria-current': x.id === disc ? 'page' : null }, x.name_zh))),
          h('label', { class: 'row small' }, '依我的數字排', pick)),
        plan && !plan.measured ? h('p', { class: 'notice' }, '這次分析還沒有量到墊步、啟動這些數字，先照難度排。') : null,
        plan ? tacUnlock(plan) : null,
        h('div', { class: 'tac-layout' },
          h('nav', { class: 'tac-list', 'aria-label': `${tacDisc(lib, disc).name_zh}的戰術` }, groups.filter(g => g[2].length).map(([zh, note, ts]) => h('section', null,
            h('h2', null, zh, h('span', { class: 'small muted num' }, `　${ts.length}`)),
            note ? h('p', { class: 'small muted' }, note) : null,
            h('ul', null, ts.map(t => h('li', null, h('a', { href: tacHref(disc, t.id, project), 'aria-current': t.id === chosen.id ? 'true' : null }, t.name_zh,
              h('span', { class: 'small muted' }, plan ? phaseZh[t.phase] : TAC_LEVEL[t.level]))))))) ),
          detail.el),
        tacReference(disc, d),
        h('p', { class: 'small muted' }, lib.note_zh)].filter(Boolean));
      // 從清單點進來：窄螢幕時清單在下面，直接帶到那個戰術
      if (id0 && byId.has(id0)) requestAnimationFrame(() => { if (window.innerWidth <= 860) detail.el.scrollIntoView({ block: 'start' }); });
    } catch (e) {
      el.replaceChildren(h('div', { class: 'hero-empty' }, e.message));
    }
  })();
  return { el, destroy: () => { dead = true; if (detail) detail.destroy(); } };
}

function tacUnlock(plan) {
  const u = plan.unlock[0];
  if (!u) return null;
  return h('p', { class: 'notice' }, h('b', null, `先補「${u.label_zh}」`), `（現在 ${u.value_zh}）：能把 ${u.n} 個戰術往前推一級，例如${u.names_zh.map(n => `「${n}」`).join('')}。`, u.train_zh);
}

// ── 分析頁上的戰術建議 ────────────────────────────

function tacSection(d, after) {
  const box = h('section', { class: 'tac-advice', 'aria-label': '戰術建議' });
  const cur = d.project && d.project.discipline;
  const pickRow = h('div', { class: 'tac-pick', role: 'group', 'aria-label': '你打的是哪一種' }, d.disciplines.map(x => h('button', {
    class: 'btn small', 'aria-pressed': String(x.id === cur),
    onclick: async () => {
      if (x.id === cur) return;
      try {
        await api(`projects/${encodeURIComponent(d.id)}/discipline`, { method: 'POST', body: { discipline: x.id } });
        after();
        poll();
      } catch (e) { toast(e.message); }
    } }, x.name_zh)));
  box.append(h('h2', null, '戰術建議'));
  if (!cur) {
    box.append(h('p', null, '你打的是哪一種？選了之後，這裡會依你的數字列出適合的戰術，比較對象也會換成那個項目的職業基準。'), pickRow);
    return box;
  }
  const body = h('div', null, h('p', { class: 'muted' }, '讀取中…'));
  box.append(pickRow, body);
  Promise.all([tacData(), api(`projects/${encodeURIComponent(d.id)}/tactics/${cur}`)]).then(([data, plan]) => {
    const byId = new Map(data.library.tactics.map(t => [t.id, t]));
    const phaseZh = Object.fromEntries(data.library.phases.map(p => [p.id, p.name_zh]));
    const SHOW = { now: 5, next: 4, beyond: 4 };
    body.replaceChildren(...[
      plan.measured ? tacUnlock(plan) : h('p', { class: 'notice' }, '這次還沒有量到墊步、啟動這些數字，先照難度排。'),
      h('div', { class: 'tac-cols' }, TAC_STAGE.map(([k, zh, note]) => {
        const items = plan.items.filter(a => a.stage === k);
        if (!items.length) return null;
        return h('div', null, h('h3', null, zh, h('span', { class: 'small muted num' }, `　${items.length}`)), h('p', { class: 'small muted' }, note),
          h('ul', null, items.slice(0, SHOW[k]).map(a => {
            const t = byId.get(a.id), short = a.checks.filter(c => c.state === 'short');
            return h('li', null, h('a', { href: tacHref(cur, t.id, d.id) }, t.name_zh), h('span', { class: 'small muted' }, ` ${phaseZh[t.phase]}`),
              h('div', { class: 'small' }, short.length ? '還差：' + short.map(c => `${c.label_zh} ${c.value_zh}，要 ${c.need_zh}`).join('；') : t.stable_zh[0]));
          })));
      })),
      h('p', null, h('a', { href: tacHref(cur, null, d.id) }, `看全部 ${plan.items.length} 個戰術與動畫`)),
    ].filter(Boolean));
  }).catch(e => body.replaceChildren(h('p', { class: 'st-failed' }, e.message)));
  return box;
}
