'use strict';
// 羽球教練介面：不靠任何外部函式庫，離線可用。

const TOKEN = document.querySelector('meta[name=bm-token]').content;
const REDUCED = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
const $ = (sel, root = document) => root.querySelector(sel);

function h(tag, attrs, ...kids) {
  const el = document.createElement(tag);
  if (attrs) {
    for (const [k, v] of Object.entries(attrs)) {
      if (v == null || v === false) continue;
      if (k === 'class') el.className = v;
      else if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
      else if (k === 'svg') el.innerHTML = v; // 只用在程式內建的固定圖形
      else el.setAttribute(k, v === true ? '' : v);
    }
  }
  for (const k of kids.flat(Infinity)) {
    if (k == null || k === false) continue;
    el.append(k instanceof Node ? k : document.createTextNode(String(k)));
  }
  return el;
}

const S = {
  state: null,
  pending: loadPending(),
};

function loadPending() {
  try { return JSON.parse(sessionStorage.getItem('bm-pending') || '[]'); } catch { return []; }
}
function savePending() {
  try { sessionStorage.setItem('bm-pending', JSON.stringify(S.pending)); } catch { /* 無痕模式等情況：只放記憶體 */ }
}

function setOffline(off) { $('#offline').hidden = !off; }

async function api(path, { method = 'GET', body } = {}) {
  let r;
  try {
    r = await fetch('/api/' + path, {
      method,
      headers: Object.assign({ 'X-BM-Token': TOKEN }, body !== undefined ? { 'Content-Type': 'application/json' } : {}),
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
  } catch (e) {
    setOffline(true);
    throw new Error('連不到主程式');
  }
  setOffline(false);
  let j = {};
  try { j = await r.json(); } catch { /* 空回應 */ }
  if (!r.ok) throw new Error(j.error || ('錯誤 ' + r.status));
  return j;
}

let toastTimer = null;
function toast(msg) {
  const t = $('#toast');
  t.textContent = msg;
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.hidden = true; }, 4200);
}

const pad = (n, w = 2) => String(n).padStart(w, '0');
function fmtDate(u) {
  if (!u) return '';
  const d = new Date(u * 1000);
  return `${d.getMonth() + 1}/${d.getDate()} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}
function fmtSize(b) {
  if (b >= 1048576) return (b / 1048576).toFixed(1) + ' MB';
  return Math.max(1, Math.round(b / 1024)) + ' KB';
}
function fmtDur(ms) { return ms < 1000 ? ms + ' ms' : (ms / 1000).toFixed(1) + ' 秒'; }
function clock(us) {
  const s = Math.max(0, us / 1e6);
  const m = Math.floor(s / 60);
  return `${pad(m)}:${(s - m * 60).toFixed(1).padStart(4, '0')}`;
}
function rel(us) {
  const s = us / 1e6;
  return (s >= 0 ? '+' : '−') + Math.abs(s).toFixed(2) + ' s';
}
function stem(name) { return (name || '').replace(/^\d{8}-\d{6}(-\d+)?-/, '').replace(/\.[^.]+$/, ''); }

const ACTIVE = ['queued', 'waiting_install', 'running'];
const JOB_LABEL = {
  queued: '排隊中', waiting_install: '準備分析工具中', running: '分析中', done: '分析完成',
  failed: '分析失敗', cancelled: '已取消', interrupted: '上次分析中斷',
};
const MOD_LABEL = { ran: '完成', failed: '失敗', blocked: '條件不足', planned: '尚未實作', skipped: '略過' };
const GROUPS = [
  ['core', '核心', '一定會裝，負責匯入、球場標定、擊球聲與擊球事件'],
  ['footwork', '步法', ''],
  ['deep', '深入分析', ''],
  ['demo', '示範與動畫', ''],
  ['tool', '工具', ''],
  ['other', '其他', ''],
  ['planned', '規劃中', '還沒推出；裝了說明檔，報告裡會告訴你缺什麼'],
];

// ── 安裝進度（頂列） ─────────────────────────────

function installSummary(st) {
  const items = (st.install.items || []).filter(i => !i.planned);
  const total = items.reduce((a, i) => a + (i.total || 0), 0);
  const done = items.reduce((a, i) => a + (['installed', 'already_installed'].includes(i.state) ? i.total : i.done || 0), 0);
  const n = items.filter(i => ['installed', 'already_installed'].includes(i.state)).length;
  const failed = items.filter(i => i.state === 'failed');
  return { items, total, done, n, failed };
}

function updateInstallPill() {
  const st = S.state;
  const pill = $('#install-pill');
  if (!st) { pill.hidden = true; return; }
  const s = installSummary(st);
  const recent = st.install.finished_unix && (Date.now() / 1000 - st.install.finished_unix) < 8;
  if (!st.install.running && !recent && s.failed.length === 0) { pill.hidden = true; renderInstallPop(); return; }
  pill.hidden = false;
  const frac = s.total ? s.done / s.total : 0;
  $('.ring .fg', pill).setAttribute('stroke-dashoffset', String(50.3 * (1 - frac)));
  $('#install-pill-text').textContent = st.install.running
    ? `安裝中 ${s.n}/${s.items.length}`
    : (s.failed.length ? `${s.failed.length} 個沒裝好` : '功能都裝好了');
  renderInstallPop();
}

function renderInstallPop() {
  const pop = $('#install-pop');
  if (pop.hidden || !S.state) return;
  const s = installSummary(S.state);
  pop.replaceChildren(
    h('h3', null, S.state.install.running ? '背景安裝中' : '安裝結果'),
    h('p', { class: 'small muted' }, '安裝時介面照常可用；分析會等需要的功能裝好再開始。'),
    ...s.items.map(i => h('div', { class: 'it' },
      h('div', { class: 'row', style: 'justify-content:space-between' },
        h('span', null, i.title_zh),
        h('span', { class: 'small ' + (i.state === 'failed' ? 'st-failed' : 'muted') }, {
          queued: '排隊', downloading: `${Math.round(100 * (i.done || 0) / Math.max(1, i.total))}%`,
          installed: '已安裝', already_installed: '已安裝', failed: '失敗',
        }[i.state] || i.state)),
      i.state === 'downloading' ? h('div', { class: 'bar' }, h('i', { style: `width:${100 * (i.done || 0) / Math.max(1, i.total)}%` })) : null,
      i.message_zh ? h('div', { class: 'small st-failed' }, i.message_zh) : null)),
  );
}

$('#install-pill').addEventListener('click', () => {
  const pop = $('#install-pop');
  pop.hidden = !pop.hidden;
  renderInstallPop();
});
document.addEventListener('click', e => {
  const pop = $('#install-pop');
  if (!pop.hidden && !pop.contains(e.target) && !$('#install-pill').contains(e.target)) pop.hidden = true;
});

// ── 輪詢 ─────────────────────────────────────

let pollTimer = null;
let current = null; // 目前畫面：{ onState?, destroy? }

async function poll() {
  clearTimeout(pollTimer);
  try {
    S.state = await api('state');
    updateInstallPill();
    if (current && current.onState) current.onState(S.state);
  } catch { /* 顯示離線橫幅就好，稍後重試 */ }
  pollTimer = setTimeout(poll, S.state && S.state.busy ? 1200 : 4000);
}

function readyPlugins() { return (S.state ? S.state.plugins : []).filter(p => p.ready); }
function pluginReady(id) { return readyPlugins().some(p => p.id === id); }
function pluginQueued(id) {
  return !!(S.state && S.state.install.items.some(i => i.id === id && ['queued', 'downloading'].includes(i.state)));
}

// ── 路由 ─────────────────────────────────────

// 回首頁：網址已經是 #/ 時，改 hash 不會觸發 hashchange，直接重畫
function goHome() {
  if (location.hash === '#/' || location.hash === '') route(); else location.hash = '#/';
}

async function route() {
  if (current && current.destroy) current.destroy();
  document.querySelectorAll('.modal-bg').forEach(m => m.remove());
  current = null;
  const view = $('#view');
  const hash = location.hash || '#/';
  if (!S.state) {
    try { S.state = await api('state'); } catch (e) {
      view.replaceChildren(h('div', { class: 'hero-empty' }, '連不到主程式：', e.message));
      return;
    }
  }
  let v;
  if (hash.startsWith('#/p/')) v = viewProject(decodeURIComponent(hash.slice(4)));
  else if (hash === '#/features') v = viewFeatures(false);
  else if (hash === '#/progress') v = viewProgress();
  else if (/^#\/tactics(?=$|[/?])/.test(hash)) v = viewTactics(hash);
  else if (hash === '#/new') v = viewNew();
  else if (hash === '#/setup' || (readyPlugins().length === 0 && S.state.catalog && !(S.state.install.items || []).length)) v = viewFeatures(true);
  else v = viewHome();
  current = v;
  view.replaceChildren(v.el);
  view.focus({ preventScroll: true });
  window.scrollTo(0, 0);
  updateInstallPill();
}
window.addEventListener('hashchange', route);

// ── 功能（安裝）畫面 ─────────────────────────────

function viewFeatures(firstRun) {
  const el = h('div');
  const chosen = new Set();
  let initialized = false;

  function catalogById() { return new Map((S.state.catalog || []).map(p => [p.id, p])); }

  function closeDeps(id, cat, acc = new Set()) {
    const p = cat.get(id);
    if (!p || acc.has(id)) return acc;
    acc.add(id);
    for (const d of p.depends || []) closeDeps(d, cat, acc);
    return acc;
  }

  function render() {
    const st = S.state;
    const cat = st.catalog;
    const byId = catalogById();
    if (cat && !initialized) {
      for (const p of cat) {
        if (p.status !== 'ready') continue;
        if (p.installed_version) continue;
        if (p.required || (firstRun && p.recommended)) closeDeps(p.id, byId).forEach(x => chosen.add(x));
      }
      initialized = true;
    }
    const parts = [
      h('h1', null, firstRun ? '選擇要安裝的功能' : '功能'),
      h('p', { class: 'lead' }, firstRun
        ? '核心先裝，其他功能在背景下載。裝的同時就可以先把影片丟進來。'
        : '每個功能都是獨立的小程式，用到才執行。可以隨時加裝。'),
    ];
    if (!cat) {
      parts.push(h('div', { class: 'notice' },
        h('div', null, '找不到外掛庫：', st.repo.error || '沒有設定'),
        h('div', { class: 'small' }, '外掛庫是一個放了 catalog.json 的資料夾或網址。發行版的 repo/ 資料夾放在主程式旁就會自動找到。')));
      parts.push(repoForm(st));
      parts.push(h('h2', null, '已安裝'));
      parts.push(h('div', { class: 'list' }, st.plugins.length ? st.plugins.map(p => h('div', { class: 'item' },
        h('div', null, h('div', { class: 'title' }, p.title_zh), h('div', { class: 'meta' }, h('span', null, p.description_zh))),
        h('span', { class: 'tag ' + (p.ready ? 'ok' : '') }, p.status === 'planned' ? '規劃中' : (p.ready ? '可用' : '缺執行檔')))) : h('div', { class: 'empty' }, '還沒有安裝任何功能。')));
      el.replaceChildren(...parts);
      return;
    }
    if (st.repo.platform && st.repo.platform !== st.platform) {
      parts.push(h('div', { class: 'notice' }, `這個外掛庫是給 ${st.repo.platform} 用的，你的電腦是 ${st.platform}；裝了可能無法執行。`));
    }
    const groups = new Map();
    for (const p of cat) {
      const g = GROUPS.some(x => x[0] === p.group) ? p.group : 'other';
      if (!groups.has(g)) groups.set(g, []);
      groups.get(g).push(p);
    }
    for (const [gid, gname, gnote] of GROUPS) {
      const list = groups.get(gid);
      if (!list) continue;
      if (gid === 'planned') {
        parts.push(h('details', { class: 'more', style: 'margin-top:28px' },
          h('summary', null, `規劃中（${list.length} 個，還沒推出）`),
          h('div', { class: 'inner' }, h('p', { class: 'small muted', style: 'margin-top:0' }, gnote), h('div', { class: 'list' }, list.map(p => featureRow(p, byId))))));
        continue;
      }
      parts.push(h('div', { class: 'group-title' }, h('h3', null, gname), gnote ? h('span', { class: 'note' }, gnote) : null));
      parts.push(h('div', { class: 'list' }, list.map(p => featureRow(p, byId))));
    }
    const need = [...chosen].map(id => byId.get(id)).filter(p => p && !p.installed_version);
    const size = need.reduce((a, p) => a + p.size, 0);
    const running = st.install.running;
    parts.push(h('div', { class: 'stickybar' },
      h('div', null,
        h('div', { class: 'num', style: 'font-size:22px;font-weight:700' }, need.length ? fmtSize(size) : '—'),
        h('div', { class: 'small muted' }, need.length ? `要下載 ${need.length} 個功能` : '選取的功能都裝好了')),
      h('span', { class: 'spacer' }),
      firstRun ? null : h('a', { class: 'btn quiet', href: '#/' }, '回首頁'),
      h('button', {
        class: 'btn primary big', disabled: need.length === 0 ? true : null,
        onclick: async () => {
          try {
            S.state.install = await api('install', { method: 'POST', body: { ids: need.map(p => p.id) } });
            toast('背景安裝中，可以先把影片丟進來');
            goHome();
            poll();
          } catch (e) { toast('沒辦法開始安裝：' + e.message); }
        },
      }, running ? '加入安裝' : (firstRun ? '安裝並開始' : '安裝選取的功能'))));
    if (!firstRun) parts.push(h('details', { class: 'more' }, h('summary', null, '外掛庫位置'), h('div', { class: 'inner' }, repoForm(st))));
    if (!firstRun && st.settings) parts.push(h('details', { class: 'more' }, h('summary', null, '執行與效能'), h('div', { class: 'inner' }, perfForm(st))));
    el.replaceChildren(...parts);
  }

  function featureRow(p, byId) {
    const installed = !!p.installed_version;
    const planned = p.status !== 'ready';
    const locked = p.required || installed;
    const checked = installed || chosen.has(p.id);
    const deps = (p.depends || []).map(d => byId.get(d)).filter(Boolean).filter(d => !d.required);
    const tags = [];
    if (installed) tags.push(h('span', { class: 'tag ok' }, '已安裝 ' + p.installed_version));
    if (p.update_available) tags.push(h('span', { class: 'tag warn' }, '有新版 ' + p.version));
    if (planned) tags.push(h('span', { class: 'tag' }, '規劃中'));
    const input = planned ? h('span') : h('input', {
      type: 'checkbox', checked: checked ? true : null, disabled: locked ? true : null, 'aria-label': p.title_zh,
      onchange: e => {
        if (e.target.checked) closeDeps(p.id, byId).forEach(x => chosen.add(x));
        else {
          chosen.delete(p.id);
          // 取消時，連帶取消依賴它的功能
          let changed = true;
          while (changed) {
            changed = false;
            for (const id of [...chosen]) {
              const q = byId.get(id);
              if (q && !q.required && (q.depends || []).some(d => !chosen.has(d) && !byId.get(d)?.installed_version && !byId.get(d)?.required)) { chosen.delete(id); changed = true; }
            }
          }
        }
        render();
      },
    });
    return h('label', { class: 'feature' + (locked ? ' locked' : '') + (planned ? ' planned' : '') },
      input,
      h('span', null, h('span', { class: 'title', style: 'font-weight:700' }, p.title_zh), tags),
      h('span', { class: 'size num' }, planned ? '' : fmtSize(p.size)),
      h('span', { class: 'desc' }, p.description_zh, deps.length ? h('span', { class: 'muted' }, `（需要：${deps.map(d => d.title_zh).join('、')}）`) : null));
  }

  // 只有安裝狀態或目錄變了才重畫，避免使用者正在勾選時畫面跳動
  const sig = () => JSON.stringify([(S.state.catalog || []).map(p => [p.id, p.installed_version]), S.state.install.running, S.state.repo.location]);
  let lastSig = sig();
  render();
  return { el, onState: () => { const s2 = sig(); if (s2 !== lastSig) { lastSig = s2; render(); } } };
}

function repoForm(st) {
  const input = h('input', { type: 'text', value: st.repo.location || '', placeholder: '/path/to/repo 或 https://…/catalog.json' });
  return h('div', { class: 'field' },
    h('span', null, '外掛庫位置'),
    input,
    h('div', { class: 'row' }, h('button', {
      class: 'btn', onclick: async () => {
        try { S.state = await api('settings', { method: 'POST', body: { repo: input.value } }); toast('已更新外掛庫位置'); route(); } catch (e) { toast(e.message); }
      },
    }, '使用這個位置')));
}

// 執行設定（settings.json 裡給一般使用者調的幾項；外掛沙箱這種安全設定不放在介面上）
function perfForm(st) {
  const s = st.settings;
  const bg = h('input', { type: 'checkbox', checked: s.background_priority ? true : null });
  const numIn = (v, min, max) => h('input', { type: 'number', min: String(min), max: String(max), step: '1', value: String(v) });
  const cores = numIn(s.reserve_cores, 0, Math.max(0, s.cores - 1));
  const stall = numIn(s.stall_timeout_min, 0, 1440);
  const up = numIn(s.upload_limit_mb, 1, 1048576);
  const int = el => (/^\d+$/.test(el.value.trim()) ? Number(el.value.trim()) : NaN);
  return h('div', null,
    h('label', { class: 'row', style: 'margin:8px 0' }, bg, h('span', null, '分析時讓別的程式先用電腦（背景優先序）')),
    h('label', { class: 'field' }, h('span', null, `分析時保留幾個核心不用（這台有 ${s.cores} 個）`), cores),
    h('label', { class: 'field' }, h('span', null, '外掛幾分鐘沒有進度就當成卡住（0＝不限）'), stall),
    h('label', { class: 'field' }, h('span', null, '單一上傳檔案的上限（MB）'), up),
    h('div', { class: 'row' }, h('button', { class: 'btn', onclick: async () => {
      const body = { background_priority: bg.checked, reserve_cores: int(cores), stall_timeout_min: int(stall), upload_limit_mb: int(up) };
      if ([body.reserve_cores, body.stall_timeout_min, body.upload_limit_mb].some(Number.isNaN)) { toast('請填 0 以上的整數'); return; }
      try { S.state = await api('settings', { method: 'POST', body }); toast('已儲存；之後的分析與上傳照新設定'); route(); } catch (e) { toast(e.message); }
    } }, '儲存')),
    h('p', { class: 'small muted' }, '存在 bmcoach 資料夾的 settings.json。外掛沙箱這類安全設定不放在這裡。'));
}

// ── 首頁 ─────────────────────────────────────

// 在自己的 Google Colab 跑「影片轉骨架」（筆記本在 repo 的 colab/；說明見 docs/USAGE.md）
const COLAB_URL = 'https://colab.research.google.com/github/EEGE1698/bmcoach/blob/main/colab/bmcoach_colab.ipynb';

// 俯視球場（13.4 × 6.1 公尺，照實際比例；不拉伸）
const COURT_SVG = `<svg class="court-mark" viewBox="-6 -6 1352 622" aria-hidden="true">
<rect x="0" y="0" width="1340" height="610"/>
<line x1="0" y1="46" x2="1340" y2="46"/><line x1="0" y1="564" x2="1340" y2="564"/>
<line x1="472" y1="0" x2="472" y2="610"/><line x1="868" y1="0" x2="868" y2="610"/>
<line x1="76" y1="0" x2="76" y2="610"/><line x1="1264" y1="0" x2="1264" y2="610"/>
<line x1="0" y1="305" x2="472" y2="305"/><line x1="868" y1="305" x2="1340" y2="305"/>
<line x1="670" y1="-10" x2="670" y2="620" stroke-dasharray="6 6"/></svg>`;

function viewHome() {
  const el = h('div');
  const listBox = h('div');
  const status = h('p', { class: 'small upload-status', 'aria-live': 'polite' });
  const demoBtn = h('button', { class: 'btn on-court', onclick: () => startDemo(false) }, '用示範資料試跑');
  const fullBtn = h('button', { class: 'btn on-court', onclick: () => startDemo(true), title: '雙機位、120 fps、球與球拍：3D 骨架、發力鏈、落地風險、球種都會跑（約半分鐘）' }, '完整示範（雙機位 3D）');
  const pickBtn = h('button', { class: 'btn primary big', onclick: () => openFileBrowser(addPaths) }, '從電腦選檔案');
  // 示範是給第一次用的人：還沒有分析時放在投放區裡，有了之後退到清單下面的一行
  const demoLabel = h('span', { class: 'demo-label' }, '還沒有影片？');
  const demoRow = h('div', { class: 'demo-row' }, demoLabel, demoBtn, fullBtn);
  const demoSlot = h('div');
  // 投放區：左邊是要做的事（靠左對齊），右邊是照比例畫的球場，拖檔案進來時球場線變黃
  const court = h('section', { class: 'dropcourt' });
  court.append(
    h('div', { class: 'inner' },
      h('h1', null, '丟一場比賽影片進來'),
      h('p', null, '拖進這個框，或從電腦選。一支影片就能給建議；同一場有好幾個角度的影片，會用擊球聲自動對時。'),
      h('div', { class: 'row' }, pickBtn),
      h('p', { class: 'formats' }, '也收擊球聲錄音（WAV）和骨架資料（JSONL、Good-Badminton 輸出）。影片很長、電腦沒有 GPU：可以先',
        h('a', { href: COLAB_URL, target: '_blank', rel: 'noopener' }, '用 Colab 轉成骨架'), '，再把骨架和原片一起丟進來。'),
      demoSlot,
      status),
    h('figure', { class: 'court-wrap' }, h('div', { svg: COURT_SVG }), h('figcaption', null, '拖到這裡')));
  court.addEventListener('dragover', e => { e.preventDefault(); court.classList.add('over'); });
  court.addEventListener('dragleave', () => court.classList.remove('over'));
  court.addEventListener('drop', async e => {
    e.preventDefault();
    court.classList.remove('over');
    const items = [...(e.dataTransfer.items || [])];
    if (items.some(i => i.webkitGetAsEntry && i.webkitGetAsEntry()?.isDirectory)) {
      toast('資料夾（例如 Good-Badminton 輸出）請用「從電腦選檔案」選取');
    }
    const files = [...e.dataTransfer.files].filter((f, i) => !(items[i] && items[i].webkitGetAsEntry && items[i].webkitGetAsEntry()?.isDirectory));
    if (files.length) await uploadFiles(files, status);
  });

  let demoBusy = false;
  async function startDemo(full) {
    if (demoBusy) return; // 連點只開一份專案
    demoBusy = true;
    demoBtn.disabled = fullBtn.disabled = true;
    try {
      const r = await api('demo', { method: 'POST', body: { full } });
      location.hash = '#/p/' + encodeURIComponent(r.id);
      poll();
    } catch (e) {
      toast('沒辦法開始示範：' + e.message);
      demoBusy = false;
      demoBtn.disabled = fullBtn.disabled = false;
    }
  }

  function render() {
    const st = S.state;
    const canDemo = pluginReady('synth') || pluginQueued('synth');
    const all = st.projects || [];
    // 封存的先收起來（檔案、結果都還在）；按一下才列出
    const archived = all.filter(p => p.archived);
    const projects = S.showArchived ? all : all.filter(p => !p.archived);
    const returning = all.length > 0;
    court.classList.toggle('compact', returning);
    demoLabel.textContent = returning ? '試用示範資料：' : '還沒有影片？';
    demoBtn.className = fullBtn.className = returning ? 'btn quiet small' : 'btn on-court';
    demoRow.hidden = !canDemo;
    if (returning) demoSlot.replaceChildren(); else demoSlot.replaceChildren(demoRow);
    // replaceChildren 會把 null 印成文字，所以只放真的有的東西
    listBox.replaceChildren(...[
      h('h2', null, '你的分析'),
      h('div', { class: 'list' }, returning
        ? (projects.length ? projects.map(projectRow) : h('div', { class: 'empty' }, '分析都封存了。'))
        : h('div', { class: 'empty' }, '還沒有分析。比賽影片丟進上面的框就會開始。')),
      archived.length ? h('button', { class: 'linkbtn ink', onclick: () => { S.showArchived = !S.showArchived; render(); } },
        S.showArchived ? '收起封存的分析' : `顯示封存的 ${archived.length} 個分析`) : null,
      returning ? demoRow : null,
    ].filter(Boolean));
  }

  el.append(court, listBox);
  render();
  return { el, onState: () => render() };
}

function projectRow(p) {
  const job = p.job;
  let right;
  if (job && ACTIVE.includes(job.state)) {
    const n = job.steps.filter(s => s.state !== 'running').length;
    right = h('div', { style: 'min-width:180px' },
      h('div', { class: 'small' }, JOB_LABEL[job.state], job.steps.length ? ` ${n} 步` : ''),
      h('div', { class: 'bar busy' }, h('i', { style: 'width:100%' })));
  } else if (job && ['failed', 'interrupted'].includes(job.state)) {
    right = h('span', { class: 'small st-failed' }, JOB_LABEL[job.state]);
  } else if (p.top) {
    right = h('span', { class: 'tier ' + (p.top.tier || '') }, p.n_findings > 1 ? `${p.n_findings} 項發現` : '1 項發現');
  } else {
    right = h('span', { class: 'small muted' }, p.last_run ? '沒有足夠證據的發現' : '還沒分析');
  }
  return h('a', { class: 'item', href: '#/p/' + encodeURIComponent(p.id) },
    h('div', null,
      h('div', { class: 'title' }, p.name, p.archived ? h('span', { class: 'tag' }, '已封存') : null),
      h('div', { class: 'meta' },
        h('span', { class: 'num' }, fmtDate(p.created_unix)),
        p.sources.length ? h('span', null, p.sources.filter(s => s.kind !== 'audio_source' || p.sources.length === 1).map(s => stem(s.name)).join('、')) : null,
        p.top ? h('span', null, '先改：', p.top.title_zh) : null)),
    right);
}

// ── 加檔案：上傳（拖進來）或選路徑（不複製） ───────────────

function uploadOne(file, onProgress, onStart) {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    if (onStart) onStart(xhr);
    xhr.open('POST', '/api/upload?name=' + encodeURIComponent(file.name));
    xhr.setRequestHeader('X-BM-Token', TOKEN);
    xhr.upload.onprogress = e => { if (e.lengthComputable) onProgress(e.loaded / e.total); };
    xhr.onload = () => {
      let j = {};
      try { j = JSON.parse(xhr.responseText); } catch { /* */ }
      if (xhr.status >= 200 && xhr.status < 300) resolve(j); else reject(new Error(j.error || ('上傳失敗 ' + xhr.status)));
    };
    xhr.onerror = () => reject(new Error('上傳中斷'));
    xhr.onabort = () => reject(Object.assign(new Error('已取消'), { cancelled: true }));
    xhr.send(file);
  });
}

async function uploadFiles(files, statusEl) {
  const added = [];
  // 大影片傳錯了可以停：取消正在傳的這個和後面還沒傳的（沒傳完的部分留在上傳資料夾，標成不完整，不會被拿去分析）
  let xhr = null, stop = false;
  const cancel = h('button', { class: 'linkbtn ink', onclick: () => { stop = true; if (xhr) xhr.abort(); } }, '取消上傳');
  const text = h('span');
  statusEl.replaceChildren(text, ' ', cancel);
  const total = [...files].reduce((s, f) => s + (f.size || 0), 0) || 1;
  let done = 0;
  for (let i = 0; i < files.length && !stop; i++) {
    const f = files[i];
    try {
      const r = await uploadOne(f, frac => {
        const all = files.length > 1 ? `，全部 ${Math.round(100 * (done + frac * f.size) / total)}%` : '';
        text.textContent = `複製第 ${i + 1}/${files.length} 個檔案 ${Math.round(frac * 100)}%${all}（原檔不動）`;
      }, x => { xhr = x; });
      added.push(r.info);
    } catch (e) {
      if (!e.cancelled) toast(`${f.name}：${e.message}`);
    }
    done += f.size || 0;
  }
  xhr = null;
  statusEl.replaceChildren();
  if (stop) toast(added.length ? `已取消；先加入已傳完的 ${added.length} 個檔案` : '已取消上傳');
  if (added.length) {
    S.pending.push(...added);
    savePending();
    location.hash = '#/new';
  }
}

async function addPaths(paths) {
  if (!paths.length) return;
  try {
    const infos = await api('inspect', { method: 'POST', body: { paths } });
    for (const i of infos) if (!S.pending.some(p => p.path === i.path)) S.pending.push(i);
    savePending();
    if (location.hash === '#/new') route(); else location.hash = '#/new';
  } catch (e) { toast(e.message); }
}

function openFileBrowser(onPick) {
  const sel = new Map();
  const content = h('div', { class: 'content' });
  const count = h('span', { class: 'small muted' }, '還沒選');
  const addBtn = h('button', { class: 'btn primary', disabled: true, onclick: () => { close(); onPick([...sel.keys()]); } }, '加入');
  const bg = h('div', { class: 'modal-bg', onclick: e => { if (e.target === bg) close(); } },
    h('div', { class: 'modal', role: 'dialog', 'aria-modal': 'true', 'aria-label': '從電腦選檔案' },
      h('header', null, h('h3', null, '從電腦選檔案'), h('button', { class: 'btn quiet', onclick: () => close() }, '關閉')),
      h('p', { class: 'small muted', style: 'margin:0 20px 8px' }, '只記住檔案位置，不會複製、移動或修改你的檔案。可以選影片、骨架資料（.jsonl）、聲音，或 Good-Badminton 的輸出資料夾。'),
      content,
      h('footer', null, count, h('span', { class: 'spacer' }), h('button', { class: 'btn', onclick: () => close() }, '取消'), addBtn)));
  function close() { bg.remove(); document.removeEventListener('keydown', onKey); }
  function onKey(e) { if (e.key === 'Escape') close(); }
  document.addEventListener('keydown', onKey);
  document.body.append(bg);

  function toggle(ent) {
    if (sel.has(ent.path)) sel.delete(ent.path); else sel.set(ent.path, ent);
    count.textContent = sel.size ? `已選 ${sel.size} 個` : '還沒選';
    addBtn.disabled = sel.size === 0;
  }

  const KIND = { video: '影片', audio_source: '聲音', perception_contract: '骨架資料', gb_output: 'Good-Badminton 輸出' };
  async function load(path) {
    let l;
    try { l = await api('fs?path=' + encodeURIComponent(path || '')); } catch (e) { toast(e.message); return; }
    const rows = [];
    if (l.parent) rows.push(h('div', { class: 'ent', onclick: () => load(l.parent) }, h('span', null, '‹'), h('span', null, '上一層'), h('span')));
    for (const ent of l.entries) {
      const pickable = !!ent.kind;
      const row = h('div', { class: 'ent' + (sel.has(ent.path) ? ' sel' : ''), tabindex: '0' },
        h('span', { 'aria-hidden': 'true' }, ent.is_dir ? '▸' : (pickable ? '◦' : '')),
        h('span', null, ent.name, ent.kind ? h('span', { class: 'k' }, '　', KIND[ent.kind] || ent.kind) : null),
        h('span', { class: 'small muted num' }, ent.is_dir ? '' : fmtSize(ent.size)));
      const act = () => {
        if (ent.is_dir && !ent.kind) { load(ent.path); return; }
        if (pickable) { toggle(ent); row.classList.toggle('sel', sel.has(ent.path)); }
      };
      row.addEventListener('click', act);
      row.addEventListener('dblclick', () => { if (ent.is_dir) load(ent.path); });
      row.addEventListener('keydown', e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); act(); } });
      rows.push(row);
    }
    content.replaceChildren(
      h('div', { class: 'fs-roots' }, l.roots.map(r => h('button', { class: 'chip', onclick: () => load(r) }, r))),
      h('p', { class: 'fs-path' }, l.path),
      h('div', { class: 'fs-list' }, rows.length ? rows : h('div', { class: 'empty' }, '這個資料夾是空的')));
  }
  load('');
}

// ── 新分析：確認檔案、選「哪個是你」 ───────────────────

function viewNew() {
  const el = h('div');
  if (!S.pending.length) { location.hash = '#/'; return { el }; }
  const usable = S.pending.filter(p => p.kind);
  const withTracks = usable.find(p => p.tracks && p.tracks.length);
  const tracks = withTracks ? withTracks.tracks : [];
  const near = tracks.find(t => t.side === 'near') || tracks[0];
  let me = near ? near.id : null;
  const onlyVideo = usable.length > 0 && usable.every(p => p.kind === 'video' || p.kind === 'audio_source');
  const first = usable[0] || S.pending[0];
  const nameInput = h('input', { type: 'text', value: '分析 ' + stem(first.name) });
  const lefty = h('input', { type: 'checkbox' });
  const installing = S.state && S.state.install.running;

  const fileList = h('div', { class: 'list files' }, S.pending.map((p, i) => h('div', { class: 'item' },
    h('div', null,
      h('div', { class: 'title' }, stem(p.name) || p.name),
      h('div', { class: 'meta' },
        h('span', { class: 'kind' + (p.kind ? '' : ' bad') }, p.kind ? p.label_zh : '認不出來，會略過'),
        p.size ? h('span', { class: 'num' }, fmtSize(p.size)) : null,
        p.note_zh ? h('span', null, p.note_zh) : null)),
    h('button', { class: 'btn quiet', onclick: () => { S.pending.splice(i, 1); savePending(); route(); } }, '不用這個'))));

  const parts = [
    h('h1', null, '確認要分析的檔案'),
    h('p', { class: 'lead' }, '原始檔案不會被修改。拖進來的檔案會先複製一份到資料夾。'),
    fileList,
    h('div', { class: 'row', style: 'margin-top:10px' }, h('button', { class: 'btn', onclick: () => openFileBrowser(addPaths) }, '再加檔案')),
  ];
  if (usable.some(p => p.kind === 'video')) {
    parts.push(perceptionNotice(onlyVideo));
  }
  if (tracks.length) {
    parts.push(h('h2', null, '哪一個是你？'));
    parts.push(h('div', { class: 'choice', role: 'radiogroup' },
      tracks.map(t => h('label', null, h('input', { type: 'radio', name: 'me', value: t.id, checked: t.id === me ? true : null, onchange: () => { me = t.id; } }),
        h('span', null, t.label_zh), t.frames ? h('span', { class: 'small muted num' }, `${t.frames} 幀`) : null)),
      h('label', null, h('input', { type: 'radio', name: 'me', value: '', onchange: () => { me = null; } }), h('span', null, '還不確定，之後再選'))));
  }
  parts.push(h('label', { class: 'row', style: 'margin-top:16px' }, lefty, h('span', null, '我是左手持拍')));
  const disc = h('select', null, h('option', { value: '' }, '之後再選'), ((S.state && S.state.disciplines) || []).map(x => h('option', { value: x.id }, x.name_zh)));
  parts.push(h('label', { class: 'field' }, h('span', null, '打哪一種'), disc, h('span', { class: 'small muted', style: 'font-weight:400' }, '決定列哪些戰術、跟哪個項目的職業基準比。')));
  parts.push(h('label', { class: 'field' }, h('span', null, '名稱'), nameInput));
  const go = h('button', {
    class: 'btn primary big', disabled: usable.length === 0 ? true : null,
    onclick: async () => {
      go.disabled = true;
      try {
        const r = await api('projects', { method: 'POST', body: { sources: usable.map(p => ({ path: p.path })), me, left_handed: lefty.checked, discipline: disc.value || null, name: nameInput.value, run: true } });
        S.pending = [];
        savePending();
        location.hash = '#/p/' + encodeURIComponent(r.id);
        poll();
      } catch (e) { toast(e.message); go.disabled = false; }
    },
  }, '開始分析');
  parts.push(h('div', { class: 'row' }, go, installing ? h('span', { class: 'small muted' }, '功能還在安裝，裝好會自動開始。') : null));
  el.replaceChildren(...parts);
  return { el };
}

// ── 專案頁 ─────────────────────────────────────

const TIER_HINT = {
  confirmed: '確認級：次數夠多，可以放心照著練',
  suspected: '疑似級：有跡象，再多錄一兩場確認',
  observation: '觀察級：只看到幾次，先記著就好',
};
function tierEl(tier, label) {
  return h('span', { class: 'tier ' + (tier || ''), title: TIER_HINT[tier] || '' }, label || '');
}

function coverageEl(cov) {
  if (!cov) return null;
  const cells = [];
  for (let i = 0; i < cov.yes; i++) cells.push(h('i', { class: 'yes' }));
  for (let i = 0; i < cov.no; i++) cells.push(h('i', { class: 'no' }));
  for (let i = 0; i < cov.unseen; i++) cells.push(h('i', { class: 'unseen' }));
  return h('div', { class: 'cov', role: 'img', 'aria-label': `有 ${cov.yes}、沒有 ${cov.no}、看不到 ${cov.unseen}` }, cells);
}

function revBadge(rev) {
  if (!rev) return null;
  const t = { new: '新', tier: rev.note_zh, updated: '數值更新', withdrawn: '撤回' }[rev.kind] || rev.note_zh;
  return h('span', { class: 'rev' }, t);
}

function detailList(f, onClip) {
  const rows = [];
  const add = (k, ...v) => rows.push(h('dt', null, k), h('dd', null, ...v));
  if (f.situation_zh) add('情境', f.situation_zh);
  if (f.coverage) add('量測', coverageEl(f.coverage), h('div', { class: 'small' }, f.coverage_zh));
  for (const m of f.metrics) add(f.coverage ? '' : '量測', m.label_zh, '：', h('span', { class: 'num' }, m.value_zh), m.band_zh ? h('span', { class: 'muted' }, `（${m.band_zh}）`) : null);
  if (f.causes_zh.length) add('因果', f.causes_zh.map(c => h('div', null, c)));
  for (const a of f.advice) add(a.role === 'cue' ? '提示' : '練習', h('span', { class: a.role === 'cue' ? 'cue-l' : '' }, a.text_zh), h('span', { class: 'small muted' }, `（錯用風險：${a.risk_zh}）`));
  if (f.target_zh) add('達標', f.target_zh);
  if (f.clips.length) add('片段', h('div', { class: 'chips' }, f.clips.map(c => h('button', { class: 'chip num', onclick: () => onClip(c.t_us, f), title: '在重播裡看這一球' }, c.clock, c.note_zh ? `（${c.note_zh}）` : ''))));
  for (const a of f.withheld) add('暫不給', h('span', { class: 'withheld' }, `${a.text_zh}（錯用風險${a.risk_zh}，證據目前只到${f.tier_zh}）`));
  if (f.tier_notes_zh.length) add('等級', h('span', { class: 'small muted' }, f.tier_notes_zh.join('；')));
  return h('dl', { class: 'detail' }, rows);
}

// 細節鏡頭比的是「對手出手那一刻起的墊步與第一步」，只對步法類發現有意義；
// 落地、發力、擊球點、球路的發現配上墊步對照會答非所問，所以不配
const COMPARE_PRODUCERS = ['footwork', 'contrast'];

function pickReps(anim, f) {
  if (!anim || !anim.reps || !anim.reps.length) return null;
  if (!COMPARE_PRODUCERS.includes(f.producer)) return null;
  const reps = anim.reps.filter(r => r.clip && r.clip.skel && r.clip.skel.length);
  const byT = new Map(reps.map(r => [r.opp_hit_t, r]));
  const good = reps.find(r => r.outcome === 'good' && r.split === true) || reps.find(r => r.outcome === 'good');
  if (f.kind === 'strength') return good ? { bad: null, good } : null;
  let bad = null;
  for (const c of f.clips) {
    const r = byT.get(c.t_us);
    if (r && r.outcome !== 'good') { bad = r; break; }
  }
  if (!bad) bad = reps.find(r => r.outcome === 'bad') || null;
  return bad || good ? { bad, good } : null;
}

function viewProject(id) {
  const el = h('div');
  let detail = null;
  let anim = null;
  let shownRun = -1;
  let shownJobState = null;
  let shownBusy = null;
  let revealed = false;
  let replay = null;
  let compare = null;
  let timer = null;
  let dead = false;
  const runningBox = h('div');

  // force：名稱這類設定改了（分析次數、忙不忙都沒變），整頁也要重畫
  async function load(force) {
    clearTimeout(timer);
    if (dead) return;
    try {
      detail = await api('projects/' + encodeURIComponent(id));
    } catch (e) {
      el.replaceChildren(h('div', { class: 'hero-empty' }, e.message, ' ', h('a', { href: '#/' }, '回首頁')));
      return;
    }
    const run = detail.runs[0] ? detail.runs[0].run : 0;
    const job = detail.job;
    const active = job && ACTIVE.includes(job.state);
    const runChanged = run !== shownRun;
    if (runChanged) {
      anim = null;
      if (detail.anim) {
        try { anim = await api('projects/' + encodeURIComponent(id) + '/anim'); } catch { anim = null; }
      }
    }
    // 開始重算、算完：都要重畫（舊結果要標成「上一次的」、算完換掉）
    if (runChanged || force === true || !!active !== shownBusy) {
      renderAll();
      shownRun = run;
      shownBusy = !!active;
    }
    renderRunning();
    shownJobState = job ? job.state : null;
    if (active) timer = setTimeout(load, 1000);
  }

  function renderRunning() {
    const job = detail.job;
    if (!job) { runningBox.replaceChildren(); return; }
    const active = ACTIVE.includes(job.state);
    const bad = ['failed', 'interrupted', 'cancelled'].includes(job.state);
    if (!active && !bad) { runningBox.replaceChildren(); return; }
    runningBox.replaceChildren(h('section', { class: 'running', 'aria-live': 'polite' },
      h('div', { class: 'row', style: 'justify-content:space-between' },
        h('h3', null, JOB_LABEL[job.state] || job.state, active && job.step_total ? h('span', { class: 'num muted', style: 'margin-left:8px' }, `${job.step_no}/${job.step_total}`) : null),
        active ? h('button', { class: 'btn quiet', onclick: async () => { try { await api(`jobs/${job.id}/cancel`, { method: 'POST' }); load(); } catch (e) { toast(e.message); } } }, '取消')
          : h('button', { class: 'btn', onclick: rerun }, '重新分析')),
      h('p', { class: bad ? 'st-failed' : 'muted', style: 'margin:4px 0 8px' }, job.message_zh),
      active ? h('div', { class: 'bar busy' }, h('i', { style: 'width:100%' })) : null,
      active ? h('p', { class: 'small muted', style: 'margin:8px 0 0' }, '可以關掉這個分頁，分析會在背景繼續；之後回來就能看結果。') : null,
      job.steps.length ? h('ol', { class: 'steps' }, job.steps.map(s => h('li', null,
        h('span', { class: 'dot ' + s.state, 'aria-hidden': 'true' }),
        h('span', null, s.title_zh, s.detail_zh ? h('div', { class: 'small muted' }, s.reused ? '沿用上次結果' : s.detail_zh.slice(0, 140)) : null),
        h('span', { class: 'small muted num' }, s.state === 'running' ? (s.frac != null ? Math.round(s.frac * 100) + '%' : '') : fmtDur(s.elapsed_ms))))) : null));
  }

  async function rerun() {
    try { await api(`projects/${encodeURIComponent(id)}/run`, { method: 'POST', body: {} }); shownJobState = 'queued'; load(); poll(); } catch (e) { toast(e.message); }
  }

  function seekReplay(t_us, f) {
    if (!replay) { toast('這次分析沒有動畫資料（需要「球場骨架動畫」功能）'); return; }
    // 從某一項發現點進來：重播上方列出這一項的每一球，可以直接上一球／下一球，不用捲回去找
    if (f && f.clips && f.clips.length) replay.setFocus(f.title_zh, f.clips, f.clips.findIndex(c => c.t_us === t_us));
    else replay.setFocus(null);
    replay.seek(t_us - 800000);
    replay.play();
    replay.el.scrollIntoView({ behavior: REDUCED ? 'auto' : 'smooth', block: 'center' });
  }

  function renderAll() {
    if (replay) replay.destroy();
    if (compare) compare.destroy();
    replay = null;
    compare = null;
    const d = detail;
    const last = d.runs[0];
    const revs = new Map(d.revisions.map(r => [r.id, r]));
    const parts = [];
    parts.push(h('div', { class: 'crumb' }, h('a', { href: '#/' }, '‹ 全部分析')));
    const reveal = !revealed && d.runs.length > 0;
    const busy = d.job && ['queued', 'running', 'waiting_install'].includes(d.job.state);
    // 還沒選哪一個是你：下面會有「選哪一個是我」的主要按鈕，同一個畫面只留一個實心按鈕
    const needWho = d.project && d.project.me == null && Array.isArray(d.tracks) && d.tracks.length && !busy;
    let tplDetails = null;
    const openTemplates = () => { if (!tplDetails) return; tplDetails.open = true; tplDetails.scrollIntoView({ behavior: REDUCED ? 'auto' : 'smooth', block: 'center' }); };
    parts.push(h('div', { class: 'phead' },
      h('div', null,
        h('h1', null, d.name),
        h('div', { class: 'meta' },
          h('span', null, d.sources.filter(s => !(s.kind === 'audio_source' && s.note_zh)).map(s => stem(s.name)).join('、')),
          last ? h('span', { class: 'num' }, `第 ${last.run} 次分析 ${fmtDate(last.started_unix)}`) : h('span', null, '還沒分析'),
          last ? h('span', { class: 'num' }, `耗時 ${fmtDur(last.total_ms)}`) : null,
          d.project && d.project.me != null ? h('span', null, `你是編號 ${d.project.me}`) : h('span', null, '還沒指定哪個是你'),
          last ? h('button', { class: 'linkbtn ink', onclick: openTemplates }, `跟「${(d.template && d.template.name_zh) || '基準'}」比`) : null)),
      h('div', { class: 'row' },
        last && d.findings.length ? h('button', { class: 'btn', onclick: () => copySummary(d) }, '複製摘要') : null,
        d.has_frame ? h('button', { class: 'btn', onclick: () => courtModal(d, load) }, '手動點球場角') : null,
        h('button', { class: 'btn', onclick: () => identityModal(d, load) }, '我是哪一個'),
        h('button', { class: needWho ? 'btn' : 'btn primary', onclick: rerun }, '重新分析'))));
    parts.push(runningBox);
    // 還沒選哪一個是你：建議不會是針對你的。分析跑完、有人可選時，放在最上面提醒（不是只有角落一個按鈕）
    if (needWho) {
      parts.push(h('section', { class: 'notice who' },
        h('div', null, h('b', null, '先選哪一個是你'), '：選了之後，建議才會是針對你的動作（影片裡偵測到 ', String(d.tracks.length), ' 個人）。'),
        h('button', { class: 'btn primary', onclick: () => identityModal(d, load) }, '選哪一個是我')));
    }
    // 骨架是在別台裝置（例如 Colab）轉好、跟原片一起帶進來的：說明配到哪支影片，也就不需要「影片轉骨架」
    const paired = d.sources.filter(s => s.kind === 'perception_contract' && s.note_zh && s.note_zh.startsWith('對應影片'));
    if (paired.length) {
      parts.push(h('p', { class: 'small muted paired' }, '骨架來自其他裝置：', paired.map(s => `${stem(s.name)} → ${s.note_zh.replace(/^對應影片/, '')}`).join('；')));
    }
    const hasSkeleton = d.sources.some(s => s.kind === 'perception_contract' || s.kind === 'gb_output');
    if (d.sources.some(s => s.kind === 'video') && !hasSkeleton && !pluginReady('perception')) {
      parts.push(perceptionNotice(true));
    }

    const fs = d.findings;
    const failed = last ? last.modules.filter(m => m.status === 'failed') : [];
    if (failed.length) {
      parts.push(h('section', { class: 'fail-banner', role: 'alert' },
        failed.map(m => h('p', null, h('b', null, `「${m.title_zh}」失敗：`), m.detail_zh || '沒有說明原因'))));
    }
    if (last) {
      // 改了設定正在重算：舊結果先留著看，但標清楚是上一次的，跑完自動換上新的
      const dim = busy ? ' updating' : '';
      if (busy) parts.push(h('p', { class: 'updating-note' }, `正在依新設定重新分析；下面先顯示第 ${last.run} 次的結果，跑完會自動換上新的。`));
      if (fs.length) {
        const hero = heroEl(fs[0], revs.get(fs[0].id));
        if (dim) hero.classList.add('updating');
        parts.push(hero);
      } else {
        parts.push(h('div', { class: 'hero-empty' + dim }, '這次的證據還不夠提出建議。看看下面「補上這些，能多看到」。'));
      }
      if (fs.length > 1) {
        parts.push(h('h2', null, '其他發現'));
        parts.push(h('div', { class: 'findings' + dim }, fs.slice(1).map(f => findingRow(f, revs.get(f.id)))));
      }
      if ((d.stale || []).length) {
        parts.push(h('details', { class: 'more stale' },
          h('summary', null, `過期的結果（${d.stale.length}）：這次沒有重新確認，不列入建議`),
          h('div', { class: 'inner' }, h('ul', { class: 'stale-list' }, d.stale.map(f => h('li', null,
            h('div', null, h('span', { style: 'font-weight:700' }, f.title_zh), ' ', tierEl(f.tier, f.tier_zh)),
            h('div', { class: 'small muted' }, f.stale_reason_zh)))),
            h('p', { class: 'small muted' }, '補上條件、重新分析後，還成立的會回到上面；不成立的會撤回。'))));
      }
      const withdrawn = d.revisions.filter(r => r.kind === 'withdrawn');
      if (withdrawn.length) {
        parts.push(h('p', { class: 'small muted' }, '這次撤回：', withdrawn.map(r => r.title_zh).join('、'), '（多了證據之後不成立）'));
      }
      if (anim) {
        replay = new Replay(anim);
        parts.push(h('h2', null, '重播'));
        parts.push(replay.el);
      }
      parts.push(tacSection(d, () => load(true)));
      // 次要的東西收成一組（一個框、列與列之間用線分開），不是一疊一樣大的卡片
      const more = [];
      parts.push(h('h2', { class: 'quiet-h' }, '更多'));
      tplDetails = h('details', { class: 'more' }, h('summary', null, '跟誰比（範本）'), h('div', { class: 'inner' }, templateBox(d, load)));
      more.push(tplDetails);
      if (last.unlock.length) {
        more.push(h('details', { class: 'more' }, h('summary', null, `補上資料能多看到 ${last.unlock.length} 項`), h('div', { class: 'inner' },
          h('ul', { class: 'unlock' }, last.unlock.map(u => h('li', null, h('div', null, u.hint_zh), h('div', { class: 'gets' }, '能多看到：', u.unlocks.join('、'))))))));
      }
      if (d.carried && d.carried.length) {
        more.push(h('details', { class: 'more' }, h('summary', null, `這次沒選的功能：上次的 ${d.carried.length} 項發現（沒有重新確認）`),
          h('div', { class: 'inner' }, h('ul', { class: 'carried' }, d.carried.map(f => h('li', null, tierEl(f.tier, f.tier_zh), ' ', f.title_zh))),
            h('p', { class: 'small muted' }, '要重新確認，在「選擇要跑的分析」把它們勾回來再分析一次。'))));
      }
      if (d.modules && d.modules.length) more.push(selectionPanel(d, () => { shownJobState = 'queued'; load(); poll(); }));
      more.push(h('details', { class: 'more' }, h('summary', null, '改名、封存'), h('div', { class: 'inner' }, manageBox(d, () => load(true)))));
      more.push(h('details', { class: 'more' }, h('summary', null, '還在規劃的分析'), h('div', { class: 'inner' },
        last.planned.length ? h('table', { class: 'status' }, last.planned.map(m => h('tr', null, h('td', null, m.title_zh), h('td', { class: 'small' }, m.detail_zh))))
          : h('p', { class: 'muted' }, '沒有裝規劃中功能的說明檔。'))));
      more.push(h('details', { class: 'more' }, h('summary', null, '這次每個功能的執行狀態'), h('div', { class: 'inner' },
        h('table', { class: 'status' }, last.modules.map(m => h('tr', null,
          h('td', null, m.title_zh),
          h('td', { class: 'st st-' + m.status }, MOD_LABEL[m.status] || m.status),
          h('td', { class: 'small num muted' }, m.elapsed_ms ? fmtDur(m.elapsed_ms) : ''),
          h('td', { class: 'small' }, m.detail_zh)))))));
      more.push(h('details', { class: 'more' }, h('summary', null, '分析紀錄'), h('div', { class: 'inner' },
        h('table', { class: 'status' }, d.runs.map(r => h('tr', null,
          h('td', { class: 'num' }, `第 ${r.run} 次`),
          h('td', { class: 'num' }, fmtDate(r.started_unix)),
          h('td', { class: 'num muted' }, fmtDur(r.total_ms)),
          h('td', { class: 'small' }, `${r.modules.filter(m => m.status === 'ran').length} 個功能完成`)))),
        h('p', { class: 'small muted' }, '資料夾：', d.dir))));
      parts.push(h('div', { class: 'more-group' }, more));
    }
    if (reveal) {
      // 第一次看到結果：由上往下依序出現（重點先到），之後輪詢更新不再播
      revealed = true;
      parts.forEach((x, k) => { if (x && x.classList) { x.classList.add('reveal'); x.style.animationDelay = `${Math.min(k, 8) * 70}ms`; } });
    }
    el.replaceChildren(...parts);
  }

  function heroEl(f, rev) {
    const cue = f.advice.find(a => a.role === 'cue');
    const practice = f.advice.find(a => a.role === 'practice');
    const reps = pickReps(anim, f);
    // 有對照動畫才分兩欄；沒有就整張給文字，說明放在片段下面（不留一大塊空白）
    let side = null, note = null;
    if (reps) {
      compare = new Compare(anim, reps.bad, reps.good);
      side = h('div', { class: 'side' }, compare.el);
    } else {
      const msg = !anim ? '裝了「球場骨架動畫」功能，這裡會出現「這一球 vs 你的好球」的骨架對照。'
        : !COMPARE_PRODUCERS.includes(f.producer) ? '「這一球 vs 你的好球」對照目前只做步法（墊步、第一步）；這一項點上面的時間，到下面的重播看那一球。'
        : '這項發現沒有對應的接球片段。';
      note = h('p', { class: 'small hero-note' }, msg);
    }
    // 「現在 → 目標」放在表面：學員一眼看到差多少；其他依據收在「為什麼這麼說」。
    // 有覆蓋率的發現（例：墊步 6/12），覆蓋率本身就是「現在」，目標直接接在它下面；
    // 沒有的，用第一個量測值當「現在」（它跟目標講的是同一件事）
    const cov = !!f.coverage_zh;
    const m0 = cov ? null : f.metrics[0];
    const gap = m0 || f.target_zh ? h('dl', { class: 'gap' },
      m0 ? [h('dt', null, '現在'), h('dd', null, m0.label_zh, '：', h('span', { class: 'num' }, m0.value_zh))] : null,
      f.target_zh ? [h('dt', null, '目標'), h('dd', null, f.target_zh)] : null) : null;
    const kv = [];
    const add = (k, v) => kv.push(h('dt', null, k), h('dd', null, v));
    if (f.situation_zh) add('什麼時候', f.situation_zh);
    for (const m of f.metrics.slice(cov ? 0 : 1, cov ? 2 : 3)) add(cov ? '量到' : '也量到', [m.label_zh, '：', h('span', { class: 'num' }, m.value_zh)]);
    if (f.causes_zh.length) add('會影響', f.causes_zh[0]);
    // 片段：先給 3 個，其他收起來
    const clipBtn = c => h('button', { class: 'chip num', onclick: () => seekReplay(c.t_us, f) }, c.clock, c.note_zh ? `（${c.note_zh}）` : '');
    const clips = f.clips.length ? h('div', { class: 'chips', style: 'margin-top:14px' },
      h('span', { class: 'small', style: 'opacity:.8' }, '看這幾球：'),
      f.clips.slice(0, 3).map(clipBtn),
      f.clips.length > 3 ? h('details', { class: 'chips-more' }, h('summary', { class: 'chip' }, `還有 ${f.clips.length - 3} 球`), f.clips.slice(3).map(clipBtn)) : null) : null;
    return h('section', { class: side ? 'hero' : 'hero solo', 'aria-label': '先改這一件' },
      h('div', null,
        h('div', { class: 'label' }, h('span', null, '先改這一件', revBadge(rev)), h('span', { class: 'row', style: 'gap:10px' }, tierEl(f.tier, f.tier_zh), h('span', null, f.kind_zh))),
        h('h1', null, f.title_zh),
        f.coverage ? coverageEl(f.coverage) : null,
        f.coverage_zh ? h('div', { class: 'covtext num' }, f.coverage_zh) : null,
        cov ? gap : null,
        cue ? h('p', { class: 'cue' }, cue.text_zh) : null,
        cov ? null : gap,
        practice ? h('p', { class: 'practice' }, h('b', null, '怎麼練　'), practice.text_zh) : null,
        h('p', { class: 'small', style: 'opacity:.75;margin:8px 0 0' }, '練一陣子再錄一場上傳，會自動跟這次比，在「進步」看得到有沒有變好。'),
        clips,
        note,
        h('details', { class: 'hero-more' }, h('summary', null, '為什麼這麼說'),
          kv.length ? h('dl', { class: 'kv' }, kv) : null,
          f.withheld.length ? h('p', { class: 'small', style: 'opacity:.75' }, '暫不給：', f.withheld.map(a => a.text_zh).join('；'), `（證據目前只到${f.tier_zh}）`) : null)),
      side);
  }

  // 這次沒選的功能：發現沿用上次的結果，標出來
  // 這次沒選的功能留下的發現不在主清單裡（另外收在「這次沒選的功能」），所以這裡不用再標
  function findingRow(f, rev) {
    const wrap = h('div', { class: 'finding' });
    const body = h('div', { class: 'body' }, detailList(f, seekReplay));
    const head = h('button', { class: 'head', 'aria-expanded': 'false', onclick: () => {
      const open = wrap.classList.toggle('open');
      head.setAttribute('aria-expanded', open ? 'true' : 'false');
    } },
      tierEl(f.tier, f.tier_zh),
      h('span', null, h('span', { style: 'font-weight:700' }, f.title_zh), revBadge(rev), h('div', { class: 'meta' }, h('span', null, f.kind_zh), f.coverage_zh ? h('span', { class: 'num' }, f.coverage_zh) : null)),
      h('span', { class: 'chev', 'aria-hidden': 'true' }, '⌄'));
    wrap.append(head, body);
    return wrap;
  }

  load();
  return {
    el,
    destroy: () => { dead = true; clearTimeout(timer); if (replay) replay.destroy(); if (compare) compare.destroy(); },
  };
}

// 開始前勾選：只跑勾的功能（需要的前置步驟執行時會自動帶入）；沒勾的不跑、不下載
const STAGE_ZH = { scan: '前處理', initial: '初步分析', deep: '深入分析', demo: '畫面與動畫', long_term: '長期追蹤' };
// after：存檔並開始分析之後怎麼更新畫面（跟「重新分析」一樣只更新這一頁的資料，不整頁重新載入、不跳回頂端）
function selectionPanel(d, after) {
  const sel = d.project && d.project.selected;
  const boxes = new Map();
  const groups = {};
  for (const m of d.modules) (groups[m.stage] = groups[m.stage] || []).push(m);
  const status = h('span', { class: 'small muted' });
  const count = () => {
    const n = [...boxes.values()].filter(b => b.checked).length;
    status.textContent = n === boxes.size ? '（全部）' : `（${n}／${boxes.size} 項）`;
  };
  const body = h('div', { class: 'inner' },
    h('p', { class: 'small muted' }, '只跑勾的功能；它們用得到的前置步驟（包括能讓結果更準的）會自動帶入。沒勾的不跑、不下載，上次的結果照舊顯示。'),
    Object.keys(groups).map(st => h('fieldset', { class: 'sel-group' },
      h('legend', null, STAGE_ZH[st] || st),
      groups[st].map(m => {
        const cb = h('input', { type: 'checkbox', onchange: count });
        cb.checked = !sel || sel.includes(m.id);
        boxes.set(m.id, cb);
        const dl = (m.downloads || []).map(x => `${x.what_zh}（約 ${x.size_mb} MB）`).join('、');
        return h('label', { class: 'sel-item' }, cb,
          h('span', null, m.title_zh, m.description_zh ? h('div', { class: 'small muted' }, m.description_zh) : null,
            dl ? h('div', { class: 'small' }, '第一次跑會下載：', dl) : null));
      }))),
    h('div', { class: 'row', style: 'margin-top:8px' },
      h('button', { class: 'btn quiet', onclick: () => { boxes.forEach(b => { b.checked = true; }); count(); } }, '全選'),
      h('button', { class: 'btn primary', onclick: async () => {
        const ids = [...boxes].filter(([, b]) => b.checked).map(([id]) => id);
        if (!ids.length) { toast('至少要勾一項'); return; }
        try {
          await api(`projects/${encodeURIComponent(d.id)}/selection`, { method: 'POST', body: { selected: ids.length === boxes.size ? null : ids } });
          await api(`projects/${encodeURIComponent(d.id)}/run`, { method: 'POST', body: {} });
          panel.open = false;
          after();
        } catch (e) { toast(e.message); }
      } }, '存檔並重新分析')));
  count();
  const panel = h('details', { class: 'more' }, h('summary', null, '選擇要跑的分析', status), body);
  return panel;
}

// ── 改名、封存（不刪任何東西）──────────────────────

function manageBox(d, after) {
  const input = h('input', { type: 'text', value: d.name, maxlength: '80', 'aria-label': '分析名稱' });
  const archived = !!(d.project && d.project.archived);
  const post = async (what, body, msg) => {
    try {
      await api(`projects/${encodeURIComponent(d.id)}/${what}`, { method: 'POST', body });
      // 首頁清單用的是全域狀態：馬上更新，回首頁才不會看到舊名字、還沒收起來的封存
      try { S.state = await api('state'); } catch { /* 下一次輪詢會補上 */ }
      toast(msg);
      after();
    } catch (e) { toast(e.message); }
  };
  return h('div', null,
    h('label', { class: 'field' }, h('span', null, '名稱'), input),
    h('div', { class: 'row' },
      h('button', { class: 'btn', onclick: () => post('name', { name: input.value }, '已改名') }, '儲存名稱'),
      h('button', { class: 'btn', onclick: () => post('archive', { archived: !archived }, archived ? '已取消封存' : '已封存，首頁清單先收起來') }, archived ? '取消封存' : '封存')),
    h('p', { class: 'small muted' }, '封存只是從首頁清單收起來，檔案和結果都還在，隨時可以取消封存。改名只改顯示的名字，資料夾不動。'));
}

// ── 複製摘要：貼到聊天軟體給球友、教練看 ──────────────

function summaryText(d) {
  const last = d.runs[0];
  const lines = [`${d.name}（第 ${last.run} 次分析，${fmtDate(last.started_unix)}）`];
  d.findings.slice(0, 5).forEach((f, i) => {
    const cue = f.advice.find(a => a.role === 'cue');
    const practice = f.advice.find(a => a.role === 'practice');
    const m = f.metrics[0];
    lines.push('', `${i + 1}. ${f.title_zh}（${f.tier_zh}）`);
    // 跟頁面一樣：有覆蓋率（例：墊步 6/12）就用它當「現在」
    if (f.coverage_zh) lines.push(`   現在：${f.coverage_zh}`);
    else if (m) lines.push(`   現在：${m.label_zh} ${m.value_zh}`);
    if (f.target_zh) lines.push(`   目標：${f.target_zh}`);
    if (cue) lines.push(`   提示：${cue.text_zh}`);
    if (practice) lines.push(`   怎麼練：${practice.text_zh}`);
    if (f.clips.length) lines.push(`   看這幾球（影片時間）：${f.clips.slice(0, 5).map(c => c.clock).join('、')}`);
  });
  if (d.findings.length > 5) lines.push('', `另外還有 ${d.findings.length - 5} 項，在分析頁看得到。`);
  return lines.join('\n');
}

async function copySummary(d) {
  const text = summaryText(d);
  try {
    await navigator.clipboard.writeText(text);
    toast('已複製摘要，可以直接貼到聊天軟體');
  } catch {
    // 瀏覽器不讓寫剪貼簿：把文字放在視窗裡，自己選取複製
    const area = h('textarea', { class: 'copybox', readonly: true, rows: '14', 'aria-label': '摘要' });
    area.value = text;
    const bg = h('div', { class: 'modal-bg', onclick: e => { if (e.target === bg) bg.remove(); } },
      h('div', { class: 'modal', role: 'dialog', 'aria-modal': 'true', 'aria-label': '摘要' },
        h('header', null, h('h3', null, '摘要'), h('button', { class: 'btn quiet', onclick: () => bg.remove() }, '關閉')),
        h('div', { class: 'content' }, h('p', { class: 'small muted' }, '瀏覽器不讓程式直接寫剪貼簿，請自己選取複製。'), area)));
    document.body.append(bg);
    area.focus();
    area.select();
  }
}

function identityModal(d, after) {
  const tracks = Array.isArray(d.tracks) ? d.tracks : [];
  let me = d.project ? d.project.me : null;
  const lefty = h('input', { type: 'checkbox', checked: d.project && d.project.handedness === 'left' ? true : null });
  const numInput = h('input', { type: 'text', inputmode: 'numeric', value: me != null ? String(me) : '', placeholder: '例如 1', 'aria-describedby': 'me-err' });
  const numErr = h('p', { class: 'field-err', id: 'me-err', role: 'alert' });
  numInput.addEventListener('input', () => { numErr.textContent = ''; numInput.removeAttribute('aria-invalid'); });
  const body = tracks.length
    ? h('div', { class: 'choice' }, tracks.map(t => h('label', null, h('input', { type: 'radio', name: 'me2', checked: t.id === me ? true : null, onchange: () => { me = t.id; } }), h('span', null, t.label_zh))))
    : h('div', null, h('label', { class: 'field' }, h('span', null, '骨架資料裡你的編號'), numInput), numErr);
  const bg = h('div', { class: 'modal-bg', onclick: e => { if (e.target === bg) bg.remove(); } },
    h('div', { class: 'modal', role: 'dialog', 'aria-modal': 'true', 'aria-label': '我是哪一個' },
      h('header', null, h('h3', null, '我是哪一個'), h('button', { class: 'btn quiet', onclick: () => bg.remove() }, '關閉')),
      h('div', { class: 'content' }, body, h('label', { class: 'row', style: 'margin:16px 0' }, lefty, h('span', null, '我是左手持拍'))),
      h('footer', null, h('span', { class: 'small muted' }, '改完會重新分析；姿態等前段結果會沿用，不必重算。'), h('span', { class: 'spacer' }),
        h('button', { class: 'btn primary', onclick: async () => {
          if (!tracks.length) {
            // 只收 0 以上的整數；空白＝不指定。「1號」「abc」以前會變成 NaN，送出去被當成「不指定」，默默清掉原本的設定
            const raw = numInput.value.trim();
            if (raw !== '' && !/^\d+$/.test(raw)) {
              numErr.textContent = '編號要是數字（例如 1）；不想指定就留空';
              numInput.setAttribute('aria-invalid', 'true');
              numInput.focus();
              return;
            }
            me = raw === '' ? null : Number(raw);
          }
          try {
            await api(`projects/${encodeURIComponent(d.id)}/identity`, { method: 'POST', body: { me, left_handed: lefty.checked } });
            bg.remove();
            toast('已更新，重新分析中');
            after();
            poll();
          } catch (e) { toast(e.message); }
        } }, '儲存並重新分析'))));
  document.body.append(bg);
}

// ── 影片要先轉成骨架 ──────────────────────────────

function perceptionNotice(onlyVideo) {
  const ready = pluginReady('perception');
  const queued = pluginQueued('perception');
  const inCatalog = S.state && S.state.catalog && (S.state.catalog.plugins || []).some(p => p.id === 'perception');
  const box = h('div', { class: 'notice' });
  if (ready) {
    box.append('影片會先在背景轉成骨架（第一次會下載模型，約 41 MB），再接著分析。');
  } else if (queued) {
    box.append('「影片轉骨架」正在安裝，裝好會自動開始分析這支影片。');
  } else {
    box.append(onlyVideo ? '只有影片時，要先裝「影片轉骨架」功能才能分析步法與揮拍；沒裝的話這次只分析聲音。' : '影片需要「影片轉骨架」功能；其他資料照常分析。');
    if (inCatalog) {
      box.append(' ', h('button', { class: 'btn', onclick: async () => {
        try { await api('install', { method: 'POST', body: { ids: ['perception'] } }); toast('開始安裝「影片轉骨架」'); poll(); } catch (e) { toast(e.message); }
      } }, '安裝「影片轉骨架」'));
    } else {
      box.append(' ', h('a', { href: '#/features' }, '到「功能」頁安裝'));
    }
  }
  return box;
}

// ── 比較對象（範本）與找影子 ─────────────────────────

function templateBox(d, after) {
  const box = h('section', { class: 'tplbox', 'aria-label': '比較對象' });
  const t = d.template || {};
  const sel = h('select', { 'aria-label': '比較對象' }, h('option', { value: t.id || 'baseline' }, t.name_zh || '基準'));
  const status = h('span', { class: 'small muted', 'aria-live': 'polite' });
  api('templates').then(list => {
    sel.replaceChildren(...list.map(x => h('option', { value: x.id, selected: x.id === (t.id || 'baseline') ? true : null }, x.kind === 'baseline' ? x.name_zh : `${x.name_zh}（${x.n_metrics} 項）`)));
  }).catch(() => {});
  sel.addEventListener('change', async () => {
    try {
      await api(`projects/${encodeURIComponent(d.id)}/template`, { method: 'POST', body: { template: sel.value === 'baseline' ? null : sel.value } });
      toast('已換比較對象，重新分析中');
      after();
      poll();
    } catch (e) { toast(e.message); }
  });
  const save = h('button', { class: 'btn', disabled: d.has_metrics ? null : true, onclick: () => saveTemplateModal(d) }, '把這次存成範本');
  const shadows = d.shadows || [];
  box.append(...[
    h('div', { class: 'row' }, h('label', { class: 'row' }, h('span', null, '比較對象'), sel), save, status),
    t.missing ? h('p', { class: 'small st-failed' }, '原本選的範本找不到了，這次先跟基準比。') : null,
    t.hand_note_zh ? h('p', { class: 'small muted' }, t.hand_note_zh) : null,
    shadows.length
      ? h('div', { class: 'shadows' }, h('span', { class: 'small muted' }, '你最像：'), shadows.slice(0, 3).map(x => h('span', { class: 'shadow' }, x.name_zh, h('span', { class: 'small muted' }, `${x.verdict_zh}（比了 ${x.shared} 項）`))))
      : h('p', { class: 'small muted' }, d.has_metrics ? '存幾個想學的人（教練、選手）的影片分析當範本，這裡會告訴你最像誰。' : '分析完會出現可以比較的數字。'),
  ].filter(Boolean));
  return box;
}

function saveTemplateModal(d) {
  const name = h('input', { type: 'text', value: d.name.replace(/^分析\s*/, ''), placeholder: '例如：林教練、某選手' });
  const bg = h('div', { class: 'modal-bg', onclick: e => { if (e.target === bg) bg.remove(); } },
    h('div', { class: 'modal', role: 'dialog', 'aria-modal': 'true', 'aria-label': '存成範本' },
      h('header', null, h('h3', null, '把這次存成範本'), h('button', { class: 'btn quiet', onclick: () => bg.remove() }, '關閉')),
      h('div', { class: 'content' },
        h('p', null, '用這次分析的關鍵數字（墊步、第一步、發力順序、球種比例…）建一個範本。適合拿想學的人的影片來建，之後你的分析可以跟他比，也會告訴你最像誰。'),
        h('label', { class: 'field' }, h('span', null, '範本名稱'), name)),
      h('footer', null, h('span', { class: 'spacer' }),
        h('button', { class: 'btn primary', onclick: async () => {
          try {
            const r = await api('templates', { method: 'POST', body: { name: name.value, projects: [d.id] } });
            bg.remove();
            toast(`已存成範本「${r.name_zh}」（${r.n_metrics} 項）`);
          } catch (e) { toast(e.message); }
        } }, '存成範本'))));
  document.body.append(bg);
  name.focus();
}

// ── 手動點球場四個角 ─────────────────────────────

function courtModal(d, after) {
  const ORDER = ['近端左角', '近端右角', '遠端右角', '遠端左角'];
  let pts = (d.manual_court || []).map(p => [p[0], p[1]]);
  const img = new Image();
  const canvas = h('canvas', { class: 'court-pick', tabindex: '0', 'aria-label': '球場畫面：依序點四個角' });
  const hint = h('p', { 'aria-live': 'polite' });
  const save = h('button', { class: 'btn primary' }, '儲存並重新分析');
  function draw() {
    if (!img.naturalWidth) return;
    const ctx = canvas.getContext('2d');
    canvas.width = img.naturalWidth;
    canvas.height = img.naturalHeight;
    ctx.drawImage(img, 0, 0);
    const s = Math.max(2, img.naturalWidth / 400);
    ctx.lineWidth = s;
    ctx.strokeStyle = COLORS.me;
    ctx.fillStyle = COLORS.me;
    if (pts.length > 1) {
      ctx.beginPath();
      pts.forEach((p, i) => i ? ctx.lineTo(p[0], p[1]) : ctx.moveTo(p[0], p[1]));
      if (pts.length === 4) ctx.closePath();
      ctx.stroke();
    }
    pts.forEach((p, i) => {
      ctx.beginPath(); ctx.arc(p[0], p[1], 4 * s, 0, Math.PI * 2); ctx.fill();
      label(ctx, String(i + 1), p[0], p[1] - 10 * s, '#ffffff', 9 * s);
    });
    hint.textContent = pts.length < 4 ? `點第 ${pts.length + 1} 個：${ORDER[pts.length]}（近端＝離鏡頭近的底線）` : '四個角都點好了。點錯可以按「重點」。';
    save.disabled = pts.length !== 4;
  }
  canvas.addEventListener('click', e => {
    if (pts.length >= 4) return;
    const r = canvas.getBoundingClientRect();
    pts.push([(e.clientX - r.left) * canvas.width / r.width, (e.clientY - r.top) * canvas.height / r.height]);
    draw();
  });
  img.onload = draw;
  img.onerror = () => { hint.textContent = '讀不到畫面'; };
  // 圖片也要帶通行碼（放在標頭，不放網址），所以用 fetch 取回再顯示
  fetch(`/api/projects/${encodeURIComponent(d.id)}/frame`, { headers: { 'X-BM-Token': TOKEN } })
    .then(r => r.ok ? r.blob() : Promise.reject(new Error('讀不到畫面')))
    .then(b => {
      // 圖片解完就放掉暫存網址（反覆開關這個視窗不會一直累積記憶體）
      const u = URL.createObjectURL(b);
      img.addEventListener('load', () => URL.revokeObjectURL(u), { once: true });
      img.addEventListener('error', () => URL.revokeObjectURL(u), { once: true });
      img.src = u;
    })
    .catch(() => { hint.textContent = '讀不到畫面（只有從影片分析的專案才有）'; });
  save.onclick = async () => {
    try {
      await api(`projects/${encodeURIComponent(d.id)}/court`, { method: 'POST', body: { corners: pts } });
      bg.remove();
      toast('已存球場角點，重新分析中');
      after();
      poll();
    } catch (e) { toast(e.message); }
  };
  const bg = h('div', { class: 'modal-bg', onclick: e => { if (e.target === bg) bg.remove(); } },
    h('div', { class: 'modal wide', role: 'dialog', 'aria-modal': 'true', 'aria-label': '手動點球場角' },
      h('header', null, h('h3', null, '手動點球場四個角'), h('button', { class: 'btn quiet', onclick: () => bg.remove() }, '關閉')),
      h('div', { class: 'content' },
        h('p', { class: 'small muted' }, '自動找不到、或找錯球場線時用。點外側的雙打線角；只用在第一支機位。'),
        canvas, hint),
      h('footer', null,
        h('button', { class: 'btn quiet', onclick: () => { pts = []; draw(); } }, '重點'),
        d.manual_court ? h('button', { class: 'btn quiet', onclick: async () => {
          try { await api(`projects/${encodeURIComponent(d.id)}/court`, { method: 'POST', body: { corners: null } }); bg.remove(); toast('改回自動找球場線，重新分析中'); after(); poll(); } catch (e) { toast(e.message); }
        } }, '改回自動') : null,
        h('span', { class: 'spacer' }), save)));
  document.body.append(bg);
  canvas.focus();
}

// ── 進步：跨分析的關鍵數字與這週練習 ─────────────────────

const SERIES_COLOR = '#4d7664';

function viewProgress() {
  const el = h('div');
  const body = h('div', null, h('p', { class: 'muted' }, '讀取中…'));
  el.append(h('div', { class: 'crumb' }, h('a', { href: '#/' }, '‹ 全部分析')), h('h1', null, '進步'), body);
  api('progress').then(render).catch(e => body.replaceChildren(h('p', { class: 'st-failed' }, e.message)));
  function render(d) {
    const parts = [];
    if (!d.series.length) {
      parts.push(h('div', { class: 'hero-empty' }, '還沒有可以追蹤的數字。分析幾次之後，這裡會畫出每項指標的變化。'));
      body.replaceChildren(...parts);
      return;
    }
    parts.push(h('p', { class: 'lead' }, `${d.n_projects} 次分析。線是每次分析的數字，淡色帶是基準範圍。`));
    // 這頁的主角是「這週練什麼、練了有沒有變好」：每項練習旁邊直接畫它的數字，不另外排一格一格的卡片
    const byKey = new Map(d.series.map(s => [s.key, s]));
    const used = new Set();
    if (d.practice.length) {
      parts.push(h('h2', null, '這週練習'));
      parts.push(h('ol', { class: 'plan' }, d.practice.map(p => {
        const s = p.metric ? byKey.get(p.metric) : null;
        if (s) used.add(s.key);
        return h('li', { class: 'prow' },
          h('div', { class: 'ptext' },
            h('div', { class: 'title' }, p.title_zh),
            h('div', null, p.practice_zh),
            p.target_zh ? h('div', { class: 'small muted' }, '達標：', p.target_zh) : null),
          s ? metricBlock(s) : h('div', { class: 'small muted pnone' }, '這項沒有單一數字可以畫；下次分析看這個發現還在不在。'));
      })));
      parts.push(h('p', { class: 'small muted' }, '依最近一次分析的優先順序：', h('a', { href: '#/p/' + encodeURIComponent(d.practice[0].project) }, d.practice[0].project_name)));
    }
    const rest = d.series.filter(s => !used.has(s.key));
    const more = [];
    if (rest.length) {
      const list = h('div', { class: 'mlist' }, rest.map(metricRow));
      if (used.size) {
        more.push(h('details', { class: 'more' }, h('summary', null, `其他數字（${rest.length} 項）`), h('div', { class: 'inner' }, list)));
      } else {
        parts.push(h('h2', null, '數字'), h('div', { class: 'more-group mlist-box' }, list));
      }
    }
    // 圖的替代：所有數字的表格
    more.push(h('details', { class: 'more' }, h('summary', null, '用表格看所有數字'), h('div', { class: 'inner' },
      h('table', { class: 'status' },
        h('tr', null, h('th', null, '指標'), h('th', null, '日期'), h('th', null, '分析'), h('th', null, '數值')),
        d.series.flatMap(s => s.points.map(pt => h('tr', null,
          h('td', null, s.label_zh), h('td', { class: 'num' }, fmtDate(pt.unix)), h('td', null, pt.name), h('td', { class: 'num' }, fmtVal(s, pt.value)))))))));
    parts.push(h('div', { class: 'more-group', style: 'margin-top:20px' }, more));
    body.replaceChildren(...parts);
  }
  return { el };
}

const fmtVal = (s, v) => (v * s.scale).toFixed(s.digits) + s.unit;

// 跟上一次比：箭頭＝數字往上或往下；字與顏色＝這樣是好是壞（有的指標越低越好；只有範圍的看離基準近或遠）
function deltaEl(s) {
  const pts = s.points;
  if (pts.length < 2) return h('div', { class: 'delta muted' }, '只有 1 次，下次分析後看得到變化');
  const last = pts[pts.length - 1];
  const dv = last.value - pts[pts.length - 2].value;
  const shown = (Math.abs(dv) * s.scale).toFixed(s.digits);
  const same = Number(shown) === 0;
  const word = same ? '持平' : { better: s.band && !s.band.better ? '更接近基準' : '進步', worse: s.band && !s.band.better ? '離基準更遠' : '退步', inside: '都在基準內' }[s.trend] || '有變化';
  return h('div', { class: 'delta ' + (same ? '' : s.trend === 'better' ? 'good' : s.trend === 'worse' ? 'bad' : '') },
    h('span', { 'aria-hidden': 'true' }, same ? '– ' : dv > 0 ? '▲ ' : '▼ '),
    same ? word : `${dv > 0 ? '+' : '−'}${shown}${s.unit} ${word}`,
    h('span', { class: 'muted' }, '（跟上一次比）'));
}

function bandText(s) {
  if (!s.band) return null;
  const f = v => fmtVal(s, v);
  return h('div', { class: 'small muted' }, `基準 ${s.band.lo === s.band.hi ? f(s.band.lo) : f(s.band.lo) + '–' + f(s.band.hi)}`,
    s.band.better === 'lower' ? '，越低越好' : s.band.better === 'higher' ? '，越高越好' : '');
}

// 練習旁邊的數字：最近一次（大字）、跟上一次比、歷次變化、基準
function metricBlock(s) {
  const last = s.points[s.points.length - 1];
  return h('div', { class: 'mblock' },
    h('div', { class: 'small muted' }, s.label_zh),
    h('div', { class: 'value num' }, fmtVal(s, last.value)),
    deltaEl(s),
    s.points.length > 1 ? spark(s, v => fmtVal(s, v), 260, 56) : scaleBar(s),
    bandText(s));
}

// 只有一次分析：畫一條尺，淡色帶是基準範圍，短線是這次的數字（看得出離基準多遠）
function scaleBar(s) {
  const v = s.points[s.points.length - 1].value;
  let lo = v, hi = v;
  if (s.band) { lo = Math.min(lo, s.band.lo); hi = Math.max(hi, s.band.hi); }
  const pad = (hi - lo) * 0.15 || Math.abs(v) * 0.5 || 1;
  lo -= pad; hi += pad;
  const W = 260, H = 22;
  const x = u => (u - lo) / (hi - lo) * W;
  const NS = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(NS, 'svg');
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`);
  svg.setAttribute('class', 'scalebar');
  svg.setAttribute('role', 'img');
  svg.setAttribute('aria-label', `${s.label_zh}：${fmtVal(s, v)}${s.band ? `；基準 ${fmtVal(s, s.band.lo)} 到 ${fmtVal(s, s.band.hi)}` : ''}`);
  const add = (tag, attrs) => { const e = document.createElementNS(NS, tag); for (const k in attrs) e.setAttribute(k, attrs[k]); svg.append(e); return e; };
  add('line', { x1: 0, x2: W, y1: H / 2, y2: H / 2, stroke: 'var(--rule)', 'stroke-width': 2 });
  if (s.band) add('rect', { x: x(s.band.lo) - (s.band.lo === s.band.hi ? 1.5 : 0), y: 4, width: Math.max(3, x(s.band.hi) - x(s.band.lo)), height: H - 8, fill: SERIES_COLOR, 'fill-opacity': 0.22 });
  add('rect', { x: x(v) - 2, y: 0, width: 4, height: H, fill: 'var(--ink)' });
  return svg;
}

// 其他數字：一列一項（名稱、最近一次、變化、小圖），不排成等大的卡片
function metricRow(s) {
  const last = s.points[s.points.length - 1];
  return h('div', { class: 'mrow' },
    h('div', null, h('div', null, s.label_zh), bandText(s)),
    h('div', { class: 'value num' }, fmtVal(s, last.value)),
    deltaEl(s),
    s.points.length > 1 ? spark(s, v => fmtVal(s, v), 200, 40) : scaleBar(s));
}

// 趨勢小圖：等距排歷次分析（日期在提示與表格裡），基準範圍是淡色帶；滑過或用方向鍵看每一次
function spark(s, fmt, W = 260, H = 70) {
  const P = 8;
  const pts = s.points;
  const vals = pts.map(p => p.value);
  let lo = Math.min(...vals), hi = Math.max(...vals);
  if (s.band) { lo = Math.min(lo, s.band.lo); hi = Math.max(hi, s.band.hi); }
  if (hi - lo < 1e-9) { lo -= 1; hi += 1; }
  const x = i => pts.length === 1 ? W / 2 : P + i * (W - 2 * P) / (pts.length - 1);
  const y = v => H - P - (v - lo) / (hi - lo) * (H - 2 * P);
  const NS = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(NS, 'svg');
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`);
  svg.setAttribute('class', 'spark');
  svg.setAttribute('tabindex', '0');
  svg.setAttribute('role', 'img');
  svg.setAttribute('aria-label', `${s.label_zh}：${pts.map(p => fmt(p.value)).join('、')}`);
  const add = (tag, attrs) => { const e = document.createElementNS(NS, tag); for (const k in attrs) e.setAttribute(k, attrs[k]); svg.append(e); return e; };
  if (s.band) add('rect', { x: 0, y: y(s.band.hi), width: W, height: Math.max(1, y(s.band.lo) - y(s.band.hi)), fill: SERIES_COLOR, 'fill-opacity': 0.1 });
  if (pts.length > 1) add('polyline', { points: pts.map((p, i) => `${x(i)},${y(p.value)}`).join(' '), fill: 'none', stroke: SERIES_COLOR, 'stroke-width': 2, 'stroke-linejoin': 'round', 'stroke-linecap': 'round' });
  const cross = add('line', { y1: 0, y2: H, stroke: 'var(--ink-3)', 'stroke-width': 1, visibility: 'hidden' });
  const dot = add('circle', { r: 4, fill: SERIES_COLOR, stroke: '#fff', 'stroke-width': 2, cx: x(pts.length - 1), cy: y(pts[pts.length - 1].value) });
  const wrap = h('div', { class: 'spark-wrap' });
  const tip = h('div', { class: 'spark-tip', hidden: true });
  wrap.append(svg, tip);
  let sel = pts.length - 1;
  function show(i, visible) {
    sel = i;
    dot.setAttribute('cx', x(i));
    dot.setAttribute('cy', y(pts[i].value));
    cross.setAttribute('x1', x(i));
    cross.setAttribute('x2', x(i));
    cross.setAttribute('visibility', visible ? 'visible' : 'hidden');
    tip.hidden = !visible;
    if (visible) {
      tip.replaceChildren(h('strong', { class: 'num' }, fmt(pts[i].value)), h('div', { class: 'small' }, fmtDate(pts[i].unix)), h('div', { class: 'small muted' }, pts[i].name));
      tip.style.left = (100 * x(i) / W) + '%';
    }
  }
  svg.addEventListener('pointermove', e => {
    const r = svg.getBoundingClientRect();
    const fx = (e.clientX - r.left) / r.width * W;
    let best = 0;
    pts.forEach((p, i) => { if (Math.abs(x(i) - fx) < Math.abs(x(best) - fx)) best = i; });
    show(best, true);
  });
  svg.addEventListener('pointerleave', () => show(pts.length - 1, false));
  svg.addEventListener('focus', () => show(sel, true));
  svg.addEventListener('blur', () => show(pts.length - 1, false));
  svg.addEventListener('keydown', e => {
    if (e.key === 'ArrowLeft' && sel > 0) { show(sel - 1, true); e.preventDefault(); }
    if (e.key === 'ArrowRight' && sel < pts.length - 1) { show(sel + 1, true); e.preventDefault(); }
  });
  return wrap;
}

// ── 重播：鏡頭視角＋俯視＋時間軸 ─────────────────────

const HL = 6.70, HW = 3.05, SW = 2.59, SS = 1.98, LS = 5.94;
const COURT_SEGS = [
  [[-HW, -HL], [HW, -HL]], [[-HW, HL], [HW, HL]], [[-HW, -HL], [-HW, HL]], [[HW, -HL], [HW, HL]],
  [[-SW, -HL], [-SW, HL]], [[SW, -HL], [SW, HL]],
  [[-HW, -SS], [HW, -SS]], [[-HW, SS], [HW, SS]],
  [[-HW, -LS], [HW, -LS]], [[-HW, LS], [HW, LS]],
  [[0, -HL], [0, -SS]], [[0, SS], [0, HL]],
];
const BONES = [[5, 6], [5, 7], [7, 9], [6, 8], [8, 10], [5, 11], [6, 12], [11, 12], [11, 13], [13, 15], [12, 14], [14, 16], [15, 17], [16, 18], [15, 19], [16, 20], [17, 19], [18, 20]];
// 與 app.css 同一組低飽和色；深色球場上的圖形對比 ≥ 3、標籤文字 ≥ 4.5
const COLORS = { me: '#e9cc64', partner: '#8fd3ff', other: 'rgba(244,250,247,0.82)', line: 'rgba(244,250,247,0.75)', out: '#d8aaac', good: '#9fd2b3', ghost: '#e4ece8' };
const SURFACE = { cam: '#42554d', court: '#517164', deep: '#485e55' };
// 你、隊友（雙打同半場）、對手／其他
function roleColor(a, id, me) {
  if (id === me) return COLORS.me;
  return (a.roles && a.roles[id] === 'partner') ? COLORS.partner : COLORS.other;
}

function proj(H, x, y) {
  const X = H[0][0] * x + H[0][1] * y + H[0][2];
  const Y = H[1][0] * x + H[1][1] * y + H[1][2];
  const W = H[2][0] * x + H[2][1] * y + H[2][2];
  return [X / W, Y / W];
}

function bsearch(arr, t) {
  let lo = 0, hi = arr.length - 1;
  if (hi < 0) return -1;
  if (t <= arr[0]) return 0;
  if (t >= arr[hi]) return hi;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (arr[mid] <= t) lo = mid; else hi = mid;
  }
  return (t - arr[lo] <= arr[hi] - t) ? lo : hi;
}

function fitCanvas(c) {
  const dpr = Math.min(2, window.devicePixelRatio || 1);
  const w = Math.max(1, Math.round(c.clientWidth * dpr));
  const hgt = Math.max(1, Math.round(c.clientHeight * dpr));
  if (c.width !== w || c.height !== hgt) { c.width = w; c.height = hgt; }
  return dpr;
}

// shell = 外面有人形外殼：頭已經畫成外殼的橢圓，這裡只在鼻子點一下，看得出臉朝哪
function drawSkeleton(ctx, pts, map, color, width, shell) {
  const P = i => (pts[2 * i] == null || pts[2 * i + 1] == null) ? null : map(pts[2 * i], pts[2 * i + 1]);
  ctx.strokeStyle = color;
  ctx.fillStyle = color;
  ctx.lineWidth = width;
  ctx.lineCap = 'round';
  for (const [a, b] of BONES) {
    const p = P(a), q = P(b);
    if (!p || !q) continue;
    ctx.beginPath();
    ctx.moveTo(p[0], p[1]);
    ctx.lineTo(q[0], q[1]);
    ctx.stroke();
  }
  const nose = P(0), ls = P(5), rs = P(6);
  if (nose && !shell) {
    const r = ls && rs ? Math.max(3, Math.hypot(ls[0] - rs[0], ls[1] - rs[1]) * 0.32) : width * 2;
    ctx.beginPath();
    ctx.arc(nose[0], nose[1], r, 0, Math.PI * 2);
    ctx.stroke();
  }
  // 關節點（肩、肘、腕、髖、膝、踝）＋鼻子：深色細框讓它在外殼上也分得出來
  ctx.lineWidth = Math.max(1, width * 0.35);
  ctx.strokeStyle = 'rgba(24,34,30,0.6)';
  for (const j of [0, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]) {
    const p = P(j);
    if (!p || (j === 0 && !shell)) continue;
    ctx.beginPath();
    ctx.arc(p[0], p[1], width * (j === 0 ? 0.7 : 0.95), 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
  }
}

// ── 人形外殼 ──────────────────────────────────
// 只有骨架像火柴人；外殼給上臂、前臂、大腿、小腿與軀幹（胸、腰、臀）粗細。
// 半透明鋪在骨架下面，骨架與關節畫在最上面，關節怎麼轉仍看得清楚。
// 粗細是身高的比例（一般成人量測，取偏瘦的一端）；缺點的那一段不畫，不補猜。
const SHELL = {
  on: (() => { try { return localStorage.getItem('bm.shell') !== '0'; } catch (e) { return true; } })(),
  subs: new Set(),
  set(v) {
    this.on = v;
    try { localStorage.setItem('bm.shell', v ? '1' : '0'); } catch (e) { /* 存不了就只在這次有效 */ }
    for (const f of this.subs) f();
  },
};

// 殘影：手腕、腳踝過去 0.35 秒的軌跡（越舊越淡）——看得出往哪出發、煞停滑多遠、揮拍的弧線
const TRAIL = {
  on: (() => { try { return localStorage.getItem('bm.trail') !== '0'; } catch (e) { return true; } })(),
  subs: new Set(),
  set(v) {
    this.on = v;
    try { localStorage.setItem('bm.trail', v ? '1' : '0'); } catch (e) { /* 存不了就只在這次有效 */ }
    for (const f of this.subs) f();
  },
};

// 骨架：預設不畫（一般人看形體靠輪廓，看不太懂骨架），要檢查關節角度的人再打開
const SKEL = {
  on: (() => { try { return localStorage.getItem('bm.skel') === '1'; } catch (e) { return false; } })(),
  subs: new Set(),
  set(v) {
    this.on = v;
    try { localStorage.setItem('bm.skel', v ? '1' : '0'); } catch (e) { /* 只在這次有效 */ }
    for (const f of this.subs) f();
  },
};
// 外殼關掉時骨架一定要畫，不然畫面上什麼都沒有
const showSkeleton = () => SKEL.on || !SHELL.on;

// 重播與細節鏡頭各有「人形」「骨架」「殘影」勾選框，兩邊同步；畫面拆掉時要呼叫 off()
function prefToggle(pref, text, title, redraw) {
  const cb = h('input', { type: 'checkbox', checked: pref.on, onchange: e => pref.set(e.target.checked) });
  const sync = () => { cb.checked = pref.on; redraw(); };
  pref.subs.add(sync);
  return { el: h('label', { class: 'shell-toggle', title }, cb, text), off: () => pref.subs.delete(sync) };
}

function viewToggles(redraw) {
  const a = prefToggle(SHELL, '人形', '骨架外面加上半透明的身體粗細', redraw);
  const s = prefToggle(SKEL, '骨架', '畫出骨架與關節點（檢查關節角度用）', redraw);
  const b = prefToggle(TRAIL, '殘影', '手腕、腳踝過去 0.35 秒的軌跡', redraw);
  return { els: [a.el, s.el, b.el], off: () => { a.off(); s.off(); b.off(); } };
}

const TRAIL_JOINTS = [9, 10, 15, 16];
// frames：骨架幀；k：現在這一幀；back：往回看幾幀；map 用現在這一幀的座標（看得出相對於現在的位置）
function drawTrail(ctx, frames, k, back, map, color, dpr) {
  ctx.save();
  ctx.strokeStyle = color;
  ctx.lineWidth = 2 * dpr;
  ctx.lineCap = 'round';
  for (const j of TRAIL_JOINTS) {
    let prev = null;
    for (let i = k; i >= Math.max(0, k - back); i--) {
      const f = frames[i];
      const p = f && f[2 * j] != null && f[2 * j + 1] != null ? map(f[2 * j], f[2 * j + 1]) : null;
      if (p && prev) {
        ctx.globalAlpha = 0.6 * (1 - (k - i) / (back + 1));
        ctx.beginPath(); ctx.moveTo(prev[0], prev[1]); ctx.lineTo(p[0], p[1]); ctx.stroke();
      }
      prev = p; // 中間缺資料就斷開，不連成假的線
    }
  }
  ctx.restore();
}

// 段長 ÷ 身高（Drillis & Contini 人體比例）：上臂、前臂、大腿、小腿
const SEG_OF_H = [[5, 7, 0.186], [6, 8, 0.186], [7, 9, 0.146], [8, 10, 0.146], [11, 13, 0.245], [12, 14, 0.245], [13, 15, 0.246], [14, 16, 0.246]];

// 這一格估出的身高（影像像素）：每段各估一次，取第二大的——
// 往鏡頭方向伸的段會變短（低估），單一亂跳的點會變長（高估），第二大兩邊都躲開。
function frameStature(f) {
  if (!f) return null;
  const has = j => f[2 * j] != null && f[2 * j + 1] != null;
  const est = [];
  for (const [a, b, k] of SEG_OF_H) if (has(a) && has(b)) est.push(Math.hypot(f[2 * a] - f[2 * b], f[2 * a + 1] - f[2 * b + 1]) / k);
  if (has(5) && has(6) && has(11) && has(12)) {
    est.push(Math.hypot((f[10] + f[12] - f[22] - f[24]) / 2, (f[11] + f[13] - f[23] - f[25]) / 2) / 0.288); // 肩中點到髖中點
  }
  if (est.length < 2) return null;
  est.sort((x, y) => y - x);
  return est[1];
}

// 每一格的身高取前後 0.4 秒的中位數，外殼才不會忽胖忽瘦；附近都估不出來就是 null（不畫外殼）
const STATURES = new WeakMap();
function statures(frames, fps) {
  let out = STATURES.get(frames);
  if (out) return out;
  const raw = frames.map(frameStature);
  const w = Math.max(2, Math.round((fps || 30) * 0.4));
  out = raw.map((_, i) => {
    const xs = [];
    for (let j = Math.max(0, i - w); j <= Math.min(raw.length - 1, i + w); j++) if (raw[j] != null) xs.push(raw[j]);
    if (!xs.length) return null;
    xs.sort((x, y) => x - y);
    return xs[xs.length >> 1];
  });
  STATURES.set(frames, out);
  return out;
}

// 兩端粗細不同的圓柱（兩個圓的外公切線）
function capsulePath(p, r1, q, r2) {
  const path = new Path2D();
  const dx = q[0] - p[0], dy = q[1] - p[1], d = Math.hypot(dx, dy);
  if (d <= Math.abs(r1 - r2) + 1e-6) {
    const [c, r] = r1 >= r2 ? [p, r1] : [q, r2];
    path.arc(c[0], c[1], r, 0, Math.PI * 2);
    return path;
  }
  const th = Math.atan2(dy, dx), al = Math.acos((r1 - r2) / d);
  path.arc(p[0], p[1], r1, th + al, th + 2 * Math.PI - al);
  path.arc(q[0], q[1], r2, th - al, th + al);
  path.closePath();
  return path;
}

// 一段肢體的外形：起點、中段（肌肉最粗處）、終點三個寬度，兩端圓頭；只有一圈外框（不會在裡面多出圓圈）
function limbPath(p, r1, m, rm, q, r2) {
  const path = new Path2D();
  const dx = q[0] - p[0], dy = q[1] - p[1], L = Math.hypot(dx, dy);
  if (L < 1e-6) {
    path.arc(p[0], p[1], Math.max(r1, r2), 0, Math.PI * 2);
    return path;
  }
  const ux = dx / L, uy = dy / L, nx = -uy, ny = ux, th = Math.atan2(dy, dx);
  const side = (c, r, s) => [c[0] + nx * r * s, c[1] + ny * r * s];
  const a = side(p, r1, 1), b = side(m, rm, 1), c = side(q, r2, 1);
  const d = side(q, r2, -1), e = side(m, rm, -1), f = side(p, r1, -1);
  path.moveTo(a[0], a[1]);
  path.quadraticCurveTo(2 * b[0] - (a[0] + c[0]) / 2, 2 * b[1] - (a[1] + c[1]) / 2, c[0], c[1]);
  path.arc(q[0], q[1], r2, th + Math.PI / 2, th - Math.PI / 2, true);
  path.quadraticCurveTo(2 * e[0] - (d[0] + f[0]) / 2, 2 * e[1] - (d[1] + f[1]) / 2, f[0], f[1]);
  path.arc(p[0], p[1], r1, th - Math.PI / 2, th + Math.PI / 2, true);
  path.closePath();
  return path;
}

// 穿過每個點的平滑封閉曲線（Catmull-Rom）
function smoothClosedPath(pts) {
  const path = new Path2D(), n = pts.length;
  path.moveTo(pts[0][0], pts[0][1]);
  for (let i = 0; i < n; i++) {
    const p0 = pts[(i - 1 + n) % n], p1 = pts[i], p2 = pts[(i + 1) % n], p3 = pts[(i + 2) % n];
    path.bezierCurveTo(p1[0] + (p2[0] - p0[0]) / 6, p1[1] + (p2[1] - p0[1]) / 6, p2[0] - (p3[0] - p1[0]) / 6, p2[1] - (p3[1] - p1[1]) / 6, p2[0], p2[1]);
  }
  path.closePath();
  return path;
}

// 軀幹分成胸廓與骨盆兩塊（像素描用的木頭人），在腰部重疊：腰自然收進去，轉身時兩塊各自轉。
// 肩線、髖線用實際的點（歪斜、扭轉都跟著）；寬度依轉身程度在「正面寬」和「側面厚」之間取，側身時不會變成一條線。
function torsoParts(Ls, Rs, Lh, Rh, H) {
  const Sm = [(Ls[0] + Rs[0]) / 2, (Ls[1] + Rs[1]) / 2], Hm = [(Lh[0] + Rh[0]) / 2, (Lh[1] + Rh[1]) / 2];
  let ux = Sm[0] - Hm[0], uy = Sm[1] - Hm[1];
  const len = Math.hypot(ux, uy);
  if (len > 1e-6) { ux /= len; uy /= len; } else { ux = 0; uy = -1; }
  const n = [-uy, ux];
  const across = (A, B) => (A[0] - B[0]) * n[0] + (A[1] - B[1]) * n[1];
  const lineDir = (A, B, minLen) => {
    const dx = A[0] - B[0], dy = A[1] - B[1], l = Math.hypot(dx, dy);
    if (l < minLen) return n;
    const s = across(A, B) >= 0 ? 1 : -1;
    return [s * dx / l, s * dy / l];
  };
  const ds = lineDir(Ls, Rs, 0.05 * H), dh = lineDir(Lh, Rh, 0.04 * H);
  // 正面時肩點約寬 0.21、髖點約寬 0.14 身高；比這窄就是轉身了
  const cs = Math.min(1, Math.abs(across(Ls, Rs)) / (0.21 * H)), ch = Math.min(1, Math.abs(across(Lh, Rh)) / (0.14 * H));
  const half = (breadth, depth, c) => 0.5 * H * Math.hypot(breadth * c, depth * Math.sqrt(1 - c * c));
  const w0 = Math.max(Math.hypot(Ls[0] - Rs[0], Ls[1] - Rs[1]) / 2 - 0.012 * H, 0.055 * H); // 肩峰在肩關節內側一點
  const wc = half(0.17, 0.12, cs), ww = half(0.14, 0.11, (cs + ch) / 2);
  const wh = Math.max(half(0.18, 0.125, ch), Math.hypot(Lh[0] - Rh[0], Lh[1] - Rh[1]) / 2 + 0.035 * H);
  const at = t => [Sm[0] + (Hm[0] - Sm[0]) * t, Sm[1] + (Hm[1] - Sm[1]) * t];
  const pt = (c, d, w, du) => [c[0] + d[0] * w + ux * du * H, c[1] + d[1] * w + uy * du * H];
  const C = at(0.28), W1 = at(0.7), W0 = at(0.55);
  const chest = [
    pt(Sm, n, 0, 0.03), pt(Sm, ds, w0, 0.012), pt(C, n, wc, 0), pt(W1, n, ww * 0.95, 0),
    pt(W1, n, -ww * 0.95, 0), pt(C, n, -wc, 0), pt(Sm, ds, -w0, 0.012),
  ];
  const pelvis = [
    pt(W0, n, ww * 0.9, 0), pt(Hm, dh, wh, 0), pt(Hm, dh, wh * 0.5, -0.05),
    pt(Hm, dh, -wh * 0.5, -0.05), pt(Hm, dh, -wh, 0), pt(W0, n, -ww * 0.9, 0),
  ];
  return { chest, pelvis, u: [ux, uy] };
}

// [起點, 終點, 起點直徑, 上 1/3 處直徑, 終點直徑]（身高的比例）
const LIMBS = [
  [5, 7, 0.055, 0.05, 0.04], [6, 8, 0.055, 0.05, 0.04],          // 上臂
  [7, 9, 0.042, 0.044, 0.03], [8, 10, 0.042, 0.044, 0.03],      // 前臂（肌肉在近肘那段）
  [11, 13, 0.085, 0.078, 0.056], [12, 14, 0.085, 0.078, 0.056], // 大腿
  [13, 15, 0.056, 0.062, 0.036], [14, 16, 0.056, 0.062, 0.036], // 小腿（小腿肚在上 1/3）
];
const FEET = [[15, 17, 19], [16, 18, 20]]; // 踝、腳跟、大腳趾

// 依「由後往前」的順序回傳身體各塊：腿 → 骨盆 → 胸廓 → 脖子、頭 → 手臂（手臂常在身體前面）
function shellShapes(P, H) {
  const parts = [];
  const box = [Infinity, Infinity, -Infinity, -Infinity];
  const grow = (p, r) => { box[0] = Math.min(box[0], p[0] - r); box[1] = Math.min(box[1], p[1] - r); box[2] = Math.max(box[2], p[0] + r); box[3] = Math.max(box[3], p[1] + r); };
  const capsule = (p, d1, q, d2) => { grow(p, d1 * H / 2); grow(q, d2 * H / 2); return capsulePath(p, d1 * H / 2, q, d2 * H / 2); };
  const limb = (a, b, da, dm, db) => {
    const p = P(a), q = P(b);
    if (!p || !q) return null;
    const m = [p[0] + (q[0] - p[0]) * 0.3, p[1] + (q[1] - p[1]) * 0.3];
    grow(p, da * H / 2);
    grow(q, db * H / 2);
    return limbPath(p, da * H / 2, m, dm * H / 2, q, db * H / 2);
  };
  const push = path => { if (path) parts.push(path); };
  // 腿與腳
  for (const side of [0, 1]) {
    push(limb(...LIMBS[4 + side]));
    push(limb(...LIMBS[6 + side]));
    const [an, he, to] = FEET[side];
    const A = P(an), He = P(he), T = P(to);
    if (A && He) push(capsule(A, 0.034, He, 0.03)); // 腳踝接到腳跟
    if (He && T) push(capsule(He, 0.03, T, 0.024));
  }
  const Ls = P(5), Rs = P(6), Lh = P(11), Rh = P(12);
  let u = [0, -1];
  if (Ls && Rs && Lh && Rh) {
    const t = torsoParts(Ls, Rs, Lh, Rh, H);
    u = t.u;
    push(smoothClosedPath(t.pelvis));
    push(smoothClosedPath(t.chest));
    for (const p of t.chest.concat(t.pelvis)) grow(p, 0.02 * H);
  } else {
    if (Lh && Rh) push(capsule(Lh, 0.11, Rh, 0.11));
    if (Ls && Rs) push(capsule(Ls, 0.07, Rs, 0.07)); // 只有肩帶
  }
  // 頭：從耳朵（兩耳取中點）往鼻子移 35%——頭顱中心在耳孔前面一點，側臉時鼻子才會在頭的前緣；長軸沿脊椎
  const le = P(3), re = P(4), nose = P(0);
  const ear = le && re ? [(le[0] + re[0]) / 2, (le[1] + re[1]) / 2] : le || re;
  const hc = ear && nose ? [ear[0] + (nose[0] - ear[0]) * 0.35, ear[1] + (nose[1] - ear[1]) * 0.35] : ear || nose;
  if (hc) {
    if (Ls && Rs) push(capsule([(Ls[0] + Rs[0]) / 2, (Ls[1] + Rs[1]) / 2], 0.05, hc, 0.046)); // 脖子
    const head = new Path2D();
    head.ellipse(hc[0], hc[1], 0.044 * H, 0.06 * H, Math.atan2(-u[0], u[1]), 0, Math.PI * 2);
    grow(hc, 0.06 * H);
    parts.push(head);
  }
  // 手臂與手（手：沿前臂方向的小橢圓，不是一顆球）
  for (const side of [0, 1]) {
    push(limb(...LIMBS[side]));
    push(limb(...LIMBS[2 + side]));
    const el = P(7 + side), wr = P(9 + side);
    if (el && wr) {
      const L = Math.hypot(wr[0] - el[0], wr[1] - el[1]) || 1;
      const tip = [wr[0] + (wr[0] - el[0]) / L * 0.055 * H, wr[1] + (wr[1] - el[1]) / L * 0.055 * H];
      push(capsule(wr, 0.032, tip, 0.036));
    }
  }
  return { parts, box };
}

// 人看形體靠的是輪廓：重點的人輪廓清楚、身體淡淡的；不是重點的人剛好看得到就好
const SHELL_STYLE = {
  focus: { fill: 0.22, edge: 0.95, inner: 0.55 },
  side: { fill: 0.1, edge: 0.55, inner: 0 },
  ghost: { fill: 0.05, edge: 0.3, inner: 0 },
};
let shellBuf = null;

// 'rgba(r,g,b,a)' → ['rgb(r,g,b)', a]：剪影要用不透明色畫，透明度最後一次給
function solidColor(c) {
  const m = /^rgba\(([^,]+),([^,]+),([^,]+),([^)]+)\)$/.exec(c.replace(/\s+/g, ''));
  return m ? [`rgb(${m[1]},${m[2]},${m[3]})`, Number(m[4])] : [c, 1];
}

// 身體的填色：同一個顏色往白色混一半（直接用原色疊在綠底上會變成髒髒的橄欖色）
function bodyTint(c) {
  const m = /^#([0-9a-f]{6})$/i.exec(c);
  if (!m) return c;
  const v = parseInt(m[1], 16);
  const mix = x => Math.round(x + (255 - x) * 0.5);
  return `rgb(${mix(v >> 16)},${mix((v >> 8) & 255)},${mix(v & 255)})`;
}

// stature：影像像素的身高（statures() 算的）；map 必須是等比例縮放＋平移。style：SHELL_STYLE 裡的一種
// 畫法：先在暫存畫布畫好（只用這個人的範圍）再一次貼上，重疊處不會越疊越深。
// 夠大的人（畫面上 140 px 以上）另外畫各塊之間的輪廓，前面那塊會遮住後面那塊的線，像素描用的木頭人；
// 太小時只畫最外圈，免得糊成一團。
function drawShell(ctx, pts, map, color, stature, dpr, style = SHELL_STYLE.focus) {
  if (!(stature > 0)) return;
  const o0 = map(0, 0), o1 = map(1, 0);
  const H = stature * Math.hypot(o1[0] - o0[0], o1[1] - o0[1]);
  if (!(H > 12 * dpr)) return; // 人小到這樣，骨架就夠了
  const P = i => (pts[2 * i] == null || pts[2 * i + 1] == null) ? null : map(pts[2 * i], pts[2 * i + 1]);
  const { parts, box } = shellShapes(P, H);
  if (!parts.length) return;
  const edge = Math.max(1, Math.min(1.8, H / dpr / 110)) * dpr;
  const x0 = Math.max(0, Math.floor(box[0] - 2 * edge)), y0 = Math.max(0, Math.floor(box[1] - 2 * edge));
  const x1 = Math.min(ctx.canvas.width, Math.ceil(box[2] + 2 * edge)), y1 = Math.min(ctx.canvas.height, Math.ceil(box[3] + 2 * edge));
  const w = x1 - x0, hh = y1 - y0;
  if (w <= 0 || hh <= 0) return;
  if (!shellBuf) shellBuf = document.createElement('canvas');
  if (shellBuf.width < w || shellBuf.height < hh) {
    shellBuf.width = Math.max(shellBuf.width, w);
    shellBuf.height = Math.max(shellBuf.height, hh);
  }
  const o = shellBuf.getContext('2d');
  const [solid, alpha] = solidColor(color);
  const pass = (draw, opacity) => {
    if (!(opacity > 0)) return;
    o.setTransform(1, 0, 0, 1, 0, 0);
    o.globalCompositeOperation = 'source-over';
    o.clearRect(0, 0, w, hh);
    o.setTransform(1, 0, 0, 1, -x0, -y0);
    o.lineJoin = 'round';
    draw();
    ctx.save();
    ctx.globalAlpha = opacity * alpha;
    ctx.drawImage(shellBuf, 0, 0, w, hh, x0, y0, w, hh);
    ctx.restore();
  };
  // 1) 身體：淡淡的同色系
  pass(() => { o.fillStyle = bodyTint(solid); for (const p of parts) o.fill(p); }, style.fill);
  // 2) 各塊之間的輪廓（只在夠大時）：由後往前，每塊先挖掉自己範圍裡後面那幾塊的線，再描自己的邊
  if (style.inner > 0 && H / dpr >= 140) {
    pass(() => {
      o.strokeStyle = solid;
      o.lineWidth = edge * 0.7;
      for (const p of parts) {
        o.globalCompositeOperation = 'destination-out';
        o.fillStyle = '#000';
        o.fill(p);
        o.globalCompositeOperation = 'source-over';
        o.stroke(p);
      }
    }, style.inner);
  }
  // 3) 最外圈：每塊都描邊，再把整個剪影內部挖掉，只留外緣
  pass(() => {
    o.strokeStyle = solid;
    o.lineWidth = 2 * edge;
    for (const p of parts) o.stroke(p);
    o.globalCompositeOperation = 'destination-out';
    o.fillStyle = '#000';
    for (const p of parts) o.fill(p);
  }, style.edge);
}

function label(ctx, text, x, y, color, size) {
  ctx.font = `600 ${size}px system-ui, "PingFang TC", "Microsoft JhengHei", sans-serif`;
  const w = ctx.measureText(text).width;
  ctx.fillStyle = 'rgba(39,52,46,0.85)';
  ctx.fillRect(x - w / 2 - 6, y - size - 4, w + 12, size + 8);
  ctx.fillStyle = color;
  ctx.textAlign = 'center';
  ctx.fillText(text, x, y);
  ctx.textAlign = 'left';
}

// 一隻鞋印：f＝[x, y, 朝向（弧度，可能是 null）]（球場公尺）；side 0＝左腳、1＝右腳。
// 鞋底前寬後窄，大腳趾那側（內側）前緣多一點，看得出左右腳。沒有朝向時只畫一個點（不猜方向）。
function drawShoe(ctx, map, s, f, side, color, alpha, scale, solid, dpr) {
  if (!(alpha > 0.02)) return;
  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.strokeStyle = color;
  ctx.fillStyle = color;
  ctx.lineWidth = 1.2 * dpr;
  const c = map(f[0], f[1]);
  if (f[2] == null) {
    ctx.beginPath(); ctx.arc(c[0], c[1], Math.max(2.5 * dpr, 0.06 * s * scale), 0, Math.PI * 2);
    if (solid) ctx.fill(); else ctx.stroke();
    ctx.restore();
    return;
  }
  const L = 0.27 * scale, dx = Math.cos(f[2]), dy = Math.sin(f[2]);
  const inner = side === 0 ? -1 : 1; // 左腳的內側在朝向的右手邊
  const nx = -dy * inner, ny = dx * inner;
  const heel = map(f[0] - dx * L * 0.36, f[1] - dy * L * 0.36);
  const mid = map(f[0] + dx * L * 0.05, f[1] + dy * L * 0.05);
  const toe = map(f[0] + dx * L * 0.33 - nx * 0.012 * scale, f[1] + dy * L * 0.33 - ny * 0.012 * scale);
  const path = limbPath(heel, 0.04 * s * scale, mid, 0.05 * s * scale, toe, 0.052 * s * scale);
  if (solid) ctx.fill(path); else ctx.stroke(path);
  ctx.restore();
}

class Replay {
  constructor(a) {
    this.a = a;
    this.t0 = a.t_us[0];
    this.t1 = a.t_us[a.t_us.length - 1];
    this.t = this.t0;
    this.playing = false;
    this.speed = 1;
    this.me = a.me != null ? String(a.me) : null;
    this.tracks = (a.tracks || []).map(String);
    this.order = this.tracks.filter(id => id !== this.me).concat(this.tracks.includes(this.me) ? [this.me] : []); // 你畫在最上層
    this.toggles = viewToggles(() => this.draw());
    this.crop = this.computeCrop();
    this.cam = h('canvas', { role: 'img', 'aria-label': '鏡頭視角重播：球場線與骨架' });
    this.top = h('canvas', { role: 'img', 'aria-label': '俯視腳步' });
    // 放大：跟著你、只看身邊 5 公尺，鞋印看得清楚
    this.zoom = false;
    this.zoomBtn = h('button', { class: 'linkbtn small', onclick: () => { this.zoom = !this.zoom; this.zoomBtn.textContent = this.zoom ? '看整個球場' : '放大你的腳步'; this.draw(); } }, '放大你的腳步');
    this.tl = h('div', { class: 'timeline', role: 'slider', tabindex: '0', 'aria-label': '時間軸', 'aria-valuemin': '0', 'aria-valuemax': String(Math.round((this.t1 - this.t0) / 1e5) / 10) });
    this.headEl = h('div', { class: 'head' });
    this.tEl = h('span', { class: 't num' }, clock(0));
    this.btn = h('button', { class: 'iconbtn', 'aria-label': '播放', onclick: () => this.toggle() });
    this.setBtn();
    // 速度：三個切換鈕（教學時常在慢速、正常之間切，下拉選單要多點一下）
    this.speedBtns = [0.25, 0.5, 1].map(s => h('button', { class: 'seg', 'aria-pressed': s === 1 ? 'true' : 'false', onclick: () => this.setSpeed(s) }, s + '×'));
    const speed = h('div', { class: 'speedseg', role: 'group', 'aria-label': '速度' }, this.speedBtns);
    // 一格一格看：停在墊步落地、擊球那一瞬間
    const stepBtn = (dir, label, key, path) => h('button', { class: 'stepbtn', 'aria-label': label, title: `${label}（${key}）`, onclick: () => this.step(dir),
      svg: `<svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true"><path d="${path}" fill="currentColor"/></svg>` });
    const prevF = stepBtn(-1, '上一格', ',', 'M2 1h2v12H2zM12 1L5 7l7 6z');
    const nextF = stepBtn(1, '下一格', '.', 'M10 1h2v12h-2zM2 1l7 6-7 6z');
    // 從某一項發現點進來時，上方列出那一項的每一球（見 setFocus）
    this.focus = null;
    this.focusEl = h('div', { class: 'focusbar', hidden: true });
    const marks = (a.reps || []).map(r => h('div', {
      class: 'mark ' + (r.outcome || 'none'),
      style: `left:${100 * (r.opp_hit_t - this.t0) / Math.max(1, this.t1 - this.t0)}%`,
      title: `${clock(r.opp_hit_t - this.t0)} ${r.outcome === 'good' ? '好球' : r.outcome === 'bad' ? '壞球' : ''}｜墊步：${r.split === true ? '有' : r.split === false ? '沒有' : '看不到'}`,
    }));
    // 節拍帶：你的每一拍在軌道下方畫一小格（黃），對手出手的那一拍是上面的長格（好壞上色）
    const span = Math.max(1, this.t1 - this.t0);
    const mine = (a.hits || []).filter(x => this.me != null && String(x.track) === String(this.me) && x.t_us >= this.t0 && x.t_us <= this.t1)
      .map(x => h('div', { class: 'hit', style: `left:${100 * (x.t_us - this.t0) / span}%`, title: `${clock(x.t_us - this.t0)} 你擊球` }));
    this.tl.append(h('div', { class: 'track' }), ...marks, ...mine, this.headEl);
    this.el = h('section', { class: 'replay', tabindex: '-1' },
      this.focusEl,
      h('div', { class: 'views' },
        h('div', null, this.cam, h('p', { class: 'cap' }, '鏡頭視角（黃色是你）')),
        h('div', null, this.top, h('p', { class: 'cap row', style: 'justify-content:space-between' }, h('span', null, '俯視腳步（近端在下）'), this.zoomBtn))),
      h('div', { class: 'controls' }, this.btn, prevF, nextF, this.tEl, this.tl, speed, ...this.toggles.els),
      h('div', { class: 'legend' },
        h('span', null, h('i', { style: 'background:' + COLORS.good }), '好球'),
        h('span', null, h('i', { style: 'background:' + COLORS.out }), '壞球'),
        h('span', null, h('i', { style: 'background:#a3afab' }), '沒有標註'),
        h('span', null, h('i', { class: 'tick', style: 'background:' + COLORS.me }), '你擊球'),
        h('span', null, '長格是一次接球（對手出手的時刻），下面的短格是你出手'),
        h('span', { class: 'keys' }, '鍵盤：', ...[['←', '→', '一秒'], [',', '.', '一格'], ['[', ']', '上一球／下一球'], ['空白鍵', null, '播放']]
          .map(([a, b, what]) => h('span', { class: 'key' }, h('kbd', null, a), b ? h('kbd', null, b) : null, ' ', what)))));
    const seekFrom = e => {
      const r = this.tl.getBoundingClientRect();
      const f = Math.min(1, Math.max(0, (e.clientX - r.left) / r.width));
      this.seek(this.t0 + f * (this.t1 - this.t0));
    };
    // 按在接球記號附近（6 像素內）就對齊到那一球對手出手的時刻；拖曳時照指到的位置
    const snapAt = e => {
      const r = this.tl.getBoundingClientRect();
      let best = null;
      for (const rep of a.reps || []) {
        const x = r.left + r.width * (rep.opp_hit_t - this.t0) / Math.max(1, this.t1 - this.t0);
        const dx = Math.abs(x - e.clientX);
        if (dx <= 6 && (!best || dx < best.dx)) best = { dx, t: rep.opp_hit_t };
      }
      return best ? best.t : null;
    };
    let dragging = false;
    this.tl.addEventListener('pointerdown', e => {
      dragging = true;
      this.tl.setPointerCapture(e.pointerId);
      const s = snapAt(e);
      if (s != null) this.seek(s); else seekFrom(e);
    });
    this.tl.addEventListener('pointermove', e => { if (dragging) seekFrom(e); });
    this.tl.addEventListener('pointerup', () => { dragging = false; });
    // 鍵盤：重播區裡任何地方有焦點都能用（點畫面也會把焦點帶進來）
    this.el.addEventListener('pointerdown', e => { if (e.target.tagName === 'CANVAS') this.el.focus({ preventScroll: true }); });
    this.el.addEventListener('keydown', e => {
      const tag = e.target.tagName;
      if (tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA' || e.ctrlKey || e.metaKey || e.altKey) return;
      const keys = { ArrowRight: () => this.seek(this.t + 1e6), ArrowLeft: () => this.seek(this.t - 1e6), '.': () => this.step(1), ',': () => this.step(-1), ']': () => this.jump(1), '[': () => this.jump(-1) };
      if (e.key === ' ' && tag !== 'BUTTON') keys[' '] = () => this.toggle();
      if (keys[e.key]) { keys[e.key](); e.preventDefault(); }
    });
    this.ro = new ResizeObserver(() => this.layout());
    this.ro.observe(this.el);
    this.raf = null;
    this.last = null;
    requestAnimationFrame(() => this.layout());
  }

  computeCrop() {
    const a = this.a;
    const H = a.h_court_to_image;
    let xs = [], ys = [];
    for (const [x, y] of [[-HW, -HL], [HW, -HL], [HW, HL], [-HW, HL]]) { const p = proj(H, x, y); xs.push(p[0]); ys.push(p[1]); }
    for (const id of this.tracks) {
      const frames = a.skel[id] || [];
      for (let i = 0; i < frames.length; i += 7) {
        const f = frames[i];
        if (!f) continue;
        for (let j = 0; j < f.length; j += 2) if (f[j] != null) { xs.push(f[j]); ys.push(f[j + 1]); }
      }
    }
    let x0 = Math.min(...xs), x1 = Math.max(...xs), y0 = Math.min(...ys), y1 = Math.max(...ys);
    const px = (x1 - x0) * 0.05, py = (y1 - y0) * 0.06;
    x0 = Math.max(0, x0 - px); x1 = Math.min(a.width || x1 + px, x1 + px);
    y0 = Math.max(0, y0 - py); y1 = Math.min(a.height || y1 + py, y1 + py);
    return { x0, y0, w: Math.max(10, x1 - x0), h: Math.max(10, y1 - y0) };
  }

  layout() {
    const w = this.cam.clientWidth;
    if (!w) return;
    const ch = Math.min(520, w * this.crop.h / this.crop.w);
    this.cam.style.height = ch + 'px';
    this.top.style.height = (window.innerWidth <= 860 ? Math.min(420, this.top.clientWidth * 1.4) : ch) + 'px';
    this.draw();
  }

  setBtn() {
    this.btn.setAttribute('aria-label', this.playing ? '暫停' : '播放');
    this.btn.innerHTML = this.playing
      ? '<svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true"><rect x="2" y="1" width="3.5" height="12" fill="currentColor"/><rect x="8.5" y="1" width="3.5" height="12" fill="currentColor"/></svg>'
      : '<svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true"><path d="M3 1l10 6-10 6z" fill="currentColor"/></svg>';
  }

  toggle() { if (this.playing) this.pause(); else this.play(); }

  setSpeed(s) {
    this.speed = s;
    this.speedBtns.forEach(b => b.setAttribute('aria-pressed', b.textContent === s + '×' ? 'true' : 'false'));
  }

  /** 前後一格（停下來看）：以影片的每一幀為單位 */
  step(dir) {
    this.pause();
    const ts = this.a.t_us;
    let i = bsearch(ts, this.t);
    if (ts[i] > this.t) i -= 1; // 目前這一格＝最後一個不晚於現在的
    i = Math.max(0, i);
    if (dir > 0) i = Math.min(ts.length - 1, i + 1);
    else if (this.t <= ts[i] + 1) i = Math.max(0, i - 1);
    this.seek(ts[i]);
  }

  /** 上一球／下一球：有在看某一項發現時，跳那一項的片段；不然跳接球記號 */
  jump(dir) {
    if (this.focus) {
      const j = this.focus.idx + dir;
      if (j >= 0 && j < this.focus.clips.length) this.gotoClip(j);
      return;
    }
    const R = (this.a.reps || []).map(r => r.opp_hit_t).sort((x, y) => x - y);
    const cur = this.t + 800000; // 跳過去時會停在出手前 0.8 秒
    const r = dir > 0 ? R.find(x => x > cur + 100000) : R.filter(x => x < cur - 100000).pop();
    if (r == null) return;
    this.seek(r - 800000);
    this.play();
  }

  setFocus(title, clips, idx) {
    this.focus = title && clips && clips.length ? { title, clips, idx: Math.max(0, idx) } : null;
    this.renderFocus();
  }

  gotoClip(i) {
    this.focus.idx = i;
    this.renderFocus();
    this.seek(this.focus.clips[i].t_us - 800000);
    this.play();
  }

  renderFocus() {
    const F = this.focus;
    // 重畫會換掉按鈕：原本焦點在這一列的，畫完放回同一個按鈕（用鍵盤的人不會掉出重播區）
    const act = this.focusEl.contains(document.activeElement) ? document.activeElement.dataset.act : null;
    this.focusEl.hidden = !F;
    if (!F) { this.focusEl.replaceChildren(); if (act) this.el.focus({ preventScroll: true }); return; }
    const c = F.clips[F.idx];
    this.focusEl.replaceChildren(
      h('span', { class: 'ftitle' }, F.title),
      h('span', { class: 'num' }, `第 ${F.idx + 1}／${F.clips.length} 球　${c.clock}`, c.note_zh ? `（${c.note_zh}）` : ''),
      h('span', { class: 'spacer' }),
      h('button', { class: 'linkbtn', 'data-act': 'prev', disabled: F.idx === 0 ? true : null, onclick: () => this.gotoClip(F.idx - 1) }, '‹ 上一球'),
      h('button', { class: 'linkbtn', 'data-act': 'next', disabled: F.idx >= F.clips.length - 1 ? true : null, onclick: () => this.gotoClip(F.idx + 1) }, '下一球 ›'),
      h('button', { class: 'linkbtn', 'data-act': 'close', 'aria-label': '不看這一項了', title: '不看這一項了', onclick: () => this.setFocus(null) }, '✕'));
    if (act) {
      const b = this.focusEl.querySelector(`[data-act="${act}"]`);
      if (b && !b.disabled) b.focus({ preventScroll: true }); else this.el.focus({ preventScroll: true });
    }
  }

  play() {
    if (this.t >= this.t1) this.t = this.t0;
    this.playing = true;
    this.setBtn();
    this.last = null;
    if (!this.raf) this.raf = requestAnimationFrame(ts => this.tick(ts));
  }
  pause() { this.playing = false; this.setBtn(); }
  seek(t) { this.t = Math.min(this.t1, Math.max(this.t0, t)); this.draw(); }

  tick(ts) {
    this.raf = null;
    if (!this.playing) return;
    if (this.last != null) this.t += (ts - this.last) * 1000 * this.speed;
    this.last = ts;
    if (this.t >= this.t1) { this.t = this.t1; this.pause(); }
    this.draw();
    if (this.playing) this.raf = requestAnimationFrame(t2 => this.tick(t2));
  }

  frameIndex() { return bsearch(this.a.t_us, this.t); }

  draw() {
    const a = this.a;
    const i = this.frameIndex();
    if (i < 0) return;
    this.headEl.style.left = `${100 * (this.t - this.t0) / Math.max(1, this.t1 - this.t0)}%`;
    this.tl.setAttribute('aria-valuenow', String(Math.round((this.t - this.t0) / 1e5) / 10));
    this.tEl.textContent = clock(this.t - this.t0);
    this.drawCam(i);
    this.drawTop(i);
  }

  drawCam(i) {
    const c = this.cam;
    const dpr = fitCanvas(c);
    const ctx = c.getContext('2d');
    const a = this.a;
    const cr = this.crop;
    const s = c.width / cr.w;
    const map = (x, y) => [(x - cr.x0) * s, (y - cr.y0) * s];
    ctx.fillStyle = SURFACE.cam;
    ctx.fillRect(0, 0, c.width, c.height);
    ctx.strokeStyle = COLORS.line;
    ctx.lineWidth = 1.5 * dpr;
    for (const [p, q] of COURT_SEGS) {
      const P = map(...proj(a.h_court_to_image, p[0], p[1]));
      const Q = map(...proj(a.h_court_to_image, q[0], q[1]));
      ctx.beginPath(); ctx.moveTo(P[0], P[1]); ctx.lineTo(Q[0], Q[1]); ctx.stroke();
    }
    ctx.setLineDash([6 * dpr, 5 * dpr]);
    ctx.lineWidth = 2.5 * dpr;
    const N1 = map(...proj(a.h_court_to_image, -HW - 0.3, 0)), N2 = map(...proj(a.h_court_to_image, HW + 0.3, 0));
    ctx.beginPath(); ctx.moveTo(N1[0], N1[1]); ctx.lineTo(N2[0], N2[1]); ctx.stroke();
    ctx.setLineDash([]);
    // 先鋪所有人的外殼，再畫所有人的骨架：骨架永遠在外殼上面
    const styleOf = id => id === this.me ? SHELL_STYLE.focus : roleColor(a, id, this.me) === COLORS.partner ? SHELL_STYLE.side : SHELL_STYLE.ghost;
    if (SHELL.on) {
      for (const id of this.order) {
        const frames = a.skel[id] || [];
        if (frames[i]) drawShell(ctx, frames[i], map, roleColor(a, id, this.me), statures(frames, a.fps)[i], dpr, styleOf(id));
      }
    }
    if (TRAIL.on && this.me != null && (a.skel[this.me] || [])[i]) {
      drawTrail(ctx, a.skel[this.me], i, Math.round((a.fps || 30) * 0.35), map, COLORS.me, dpr);
    }
    if (showSkeleton()) {
      for (const id of this.order) {
        const f = (a.skel[id] || [])[i];
        if (!f) continue;
        const isMe = id === this.me;
        ctx.globalAlpha = isMe || !SHELL.on ? 1 : 0.6;
        drawSkeleton(ctx, f, map, roleColor(a, id, this.me), (isMe ? 3.2 : 2.2) * dpr, SHELL.on);
        ctx.globalAlpha = 1;
      }
    }
    this.drawEvents(ctx, i, map, dpr);
    ctx.font = `700 ${15 * dpr}px ${getComputedStyle(document.body).getPropertyValue('--num') || 'sans-serif'}`;
    ctx.fillStyle = 'rgba(244,250,247,0.9)';
    ctx.fillText(clock(this.t - this.t0), 10 * dpr, 22 * dpr);
  }

  feet(id, i, map) {
    const f = (this.a.skel[id] || [])[i];
    if (!f) return null;
    const pts = [15, 16].map(j => f[2 * j] != null ? map(f[2 * j], f[2 * j + 1]) : null).filter(Boolean);
    if (!pts.length) return null;
    return [pts.reduce((s, p) => s + p[0], 0) / pts.length, Math.max(...pts.map(p => p[1]))];
  }

  headTop(id, i, map) {
    const f = (this.a.skel[id] || [])[i];
    if (!f || f[0] == null) return null;
    return map(f[0], f[1]);
  }

  drawEvents(ctx, i, map, dpr) {
    if (!this.me) return;
    const roles = this.a.roles || {};
    // 沒有擊球者資料時才退回：第一個對手（雙打不會標到隊友頭上）
    const fallback = this.tracks.find(t => t !== this.me && roles[t] !== 'partner');
    const size = 13 * dpr;
    for (const r of this.a.reps || []) {
      const dt = this.t - r.opp_hit_t;
      const hitter = r.opp_hitter != null ? r.opp_hitter : fallback;
      if (dt >= 0 && dt <= 450000 && hitter != null) {
        const p = this.headTop(hitter, i, map);
        if (p) label(ctx, '對手擊球', p[0], p[1] - 16 * dpr, '#f4faf7', size);
      }
      const ft = this.feet(this.me, i, map);
      if (!ft) continue;
      if (r.split === false && dt >= 0 && dt <= 450000) label(ctx, '沒有墊步', ft[0], ft[1] + 26 * dpr, COLORS.out, size);
      if (r.split_land_t != null) {
        const d2 = this.t - r.split_land_t;
        if (d2 >= -60000 && d2 <= 380000) label(ctx, '墊步落地', ft[0], ft[1] + 26 * dpr, COLORS.good, size);
      }
      if (r.first_t != null) {
        const d3 = this.t - r.first_t;
        if (d3 >= 0 && d3 <= 380000) label(ctx, `出發 ${r.first_delay_s != null ? r.first_delay_s.toFixed(2) + ' s' : ''}`, ft[0], ft[1] + 48 * dpr, r.first_delay_s > 0.25 ? COLORS.out : COLORS.me, size);
      }
    }
  }

  drawTop(i) {
    const c = this.top;
    const dpr = fitCanvas(c);
    const ctx = c.getContext('2d');
    const W = c.width, Hh = c.height;
    const a = this.a;
    const feet = a.feet || {};
    // 放大時跟著你（取前後半秒的平均位置，畫面不會晃）；不然看整個球場
    let cx = 0, cy = 0, span = null;
    if (this.zoom && this.me != null) {
      const pos = a.court[this.me] || [];
      const pts = [];
      for (let k = Math.max(0, i - 15); k <= Math.min(pos.length - 1, i + 15); k++) if (pos[k]) pts.push(pos[k]);
      if (pts.length) { cx = pts.reduce((s, q) => s + q[0], 0) / pts.length; cy = pts.reduce((s, q) => s + q[1], 0) / pts.length; span = 5; }
    }
    const s = span ? Math.min(W, Hh) / span : Math.min(W / (2 * HW + 1.6), Hh / (2 * HL + 1.6));
    const map = (x, y) => [W / 2 + (x - cx) * s, Hh / 2 - (y - cy) * s];
    // 場外深一點、場內是球場色，看得出哪裡是場地
    ctx.fillStyle = SURFACE.deep;
    ctx.fillRect(0, 0, W, Hh);
    const c0 = map(-HW, HL), c1 = map(HW, -HL);
    ctx.fillStyle = SURFACE.court;
    ctx.fillRect(c0[0], c0[1], c1[0] - c0[0], c1[1] - c0[1]);
    ctx.strokeStyle = COLORS.line;
    ctx.lineWidth = 1.5 * dpr;
    for (const [p, q] of COURT_SEGS) {
      const P = map(p[0], p[1]), Q = map(q[0], q[1]);
      ctx.beginPath(); ctx.moveTo(P[0], P[1]); ctx.lineTo(Q[0], Q[1]); ctx.stroke();
    }
    // 球網：剛好從一邊的邊線到另一邊，兩端是網柱
    const n1 = map(-HW, 0), n2 = map(HW, 0);
    ctx.lineWidth = 3 * dpr;
    ctx.beginPath(); ctx.moveTo(n1[0], n1[1]); ctx.lineTo(n2[0], n2[1]); ctx.stroke();
    ctx.fillStyle = COLORS.line;
    for (const q of [n1, n2]) { ctx.beginPath(); ctx.arc(q[0], q[1], 3 * dpr, 0, Math.PI * 2); ctx.fill(); }
    // 腳印：踩穩的那一刻留下鞋印（越舊越淡，看得出步伐怎麼走），現在的兩隻腳畫實心
    const back = Math.round((a.fps || 30) * 1.6);
    const shoeScale = span ? 1 : 1.7; // 整場看時鞋印放大一點才看得到
    for (const id of this.order) {
      const ff = feet[id];
      if (!ff) continue;
      const isMe = id === this.me;
      const col = roleColor(a, id, this.me);
      const weight = isMe ? 1 : 0.45;
      for (const side of [0, 1]) {
        let moving = true;
        for (let k = Math.max(2, i - back); k <= i; k++) {
          const now = ff[k] && ff[k][side], prev = ff[k - 2] && ff[k - 2][side];
          const still = now && prev && Math.hypot(now[0] - prev[0], now[1] - prev[1]) < 0.05;
          if (still && moving && k < i) drawShoe(ctx, map, s, now, side, col, weight * 0.55 * (1 - (i - k) / (back + 1)), shoeScale, false, dpr);
          moving = !still;
        }
        const cur = ff[i] && ff[i][side];
        if (cur) drawShoe(ctx, map, s, cur, side, col, weight, shoeScale, true, dpr);
      }
    }
    // 沒有腳的資料（舊的分析）：退回畫位置點
    for (const id of this.order) {
      if (feet[id]) continue;
      const p = (a.court[id] || [])[i];
      if (!p) continue;
      const q = map(p[0], p[1]);
      ctx.fillStyle = roleColor(a, id, this.me);
      ctx.beginPath(); ctx.arc(q[0], q[1], (id === this.me ? 6 : 4.5) * dpr, 0, Math.PI * 2); ctx.fill();
    }
  }

  destroy() {
    this.playing = false;
    if (this.raf) cancelAnimationFrame(this.raf);
    this.ro.disconnect();
    this.toggles.off();
  }
}

// ── 細節鏡頭：這一球 vs 你的好球（以對手擊球對齊、慢動作循環） ─────────

class Compare {
  constructor(a, bad, good) {
    this.a = a;
    this.reps = [bad, good].filter(Boolean);
    this.labels = [bad ? '這一球' : null, good ? '你的好球' : null].filter(Boolean);
    this.tmin = -800000;
    this.tmax = 1400000;
    this.t = -500000;
    this.speed = 0.4;
    this.playing = !REDUCED;
    this.norms = this.reps.map(r => this.normalize(r));
    this.canvases = this.reps.map((r, k) => h('canvas', { role: 'img', 'aria-label': `${this.labels[k]}的骨架細節` }));
    this.prog = h('i');
    this.btn = h('button', { class: 'iconbtn', 'aria-label': '暫停', onclick: () => { this.playing = !this.playing; this.setBtn(); if (this.playing) this.loop(); } });
    this.setBtn();
    this.toggles = viewToggles(() => this.draw());
    // 疊影：兩球疊在同一個畫面（以對手擊球的瞬間、髖的位置對齊），差在哪裡一眼看得出來；只有一球時沒有這個選項
    let saved = null;
    try { saved = localStorage.getItem('bm.cmpmode'); } catch (e) { /* 沒有就用預設 */ }
    this.overlay = this.reps.length === 2 && saved !== 'side';
    this.figs = this.reps.map((r, k) => h('figure', null, this.canvases[k],
      h('figcaption', null, h('span', null, this.labels[k]), h('span', { class: 'num' }, this.summary(r)))));
    this.legend = h('figcaption', { class: 'cmp-legend' },
      this.reps.map((r, k) => h('span', null, h('i', { style: 'background:' + this.repColor(k) }), this.labels[k] + (k === 1 ? '（淡）' : ''), '：', h('span', { class: 'num' }, this.summary(r)))));
    this.modeBtn = h('button', { class: 'btn quiet small', onclick: () => this.setMode(!this.overlay) });
    this.saveBtn = h('button', { class: 'btn quiet small', title: '錄下疊影慢動作一輪（約 6 秒），存成影片檔分享', onclick: () => this.exportClip() }, '存成短片');
    const extra = this.reps.length === 2 ? [this.modeBtn, this.saveBtn] : [];
    this.el = h('div', null,
      h('div', { class: 'compare' }, this.figs),
      h('div', { class: 'cmp-controls', style: 'margin-top:8px' }, this.btn, h('div', { class: 'bar' }, this.prog), h('span', { class: 'small num nowrap', style: 'opacity:.8' }, '慢動作 0.4×')),
      h('div', { class: 'cmp-options' }, h('div', { class: 'row', style: 'gap:12px' }, ...this.toggles.els), h('div', { class: 'row', style: 'gap:8px' }, ...extra)),
      h('p', { class: 'small', style: 'opacity:.75;margin:6px 0 0' }, '兩球以對手擊球的瞬間對齊。看腳：墊步時腳會離開虛線（地面），旁邊會標「離地」。'));
    this.setMode(this.overlay, true);
    this.raf = null;
    this.last = null;
    this.ro = new ResizeObserver(() => this.draw());
    this.ro.observe(this.el);
    if (this.playing) this.loop(); else requestAnimationFrame(() => this.draw());
  }

  // 疊影時：這一球用你的黃色（重點），你的好球是淡淡的白色輪廓（對照）；並排時都是黃色
  repColor(k) {
    if (!this.overlay) return COLORS.me;
    return k === 0 ? COLORS.me : COLORS.ghost;
  }

  setMode(overlay, quiet) {
    this.overlay = overlay && this.reps.length === 2;
    if (!quiet) { try { localStorage.setItem('bm.cmpmode', this.overlay ? 'overlay' : 'side'); } catch (e) { /* 只在這次有效 */ } }
    this.modeBtn.textContent = this.overlay ? '改成並排' : '改成疊影';
    if (this.figs[1]) this.figs[1].hidden = this.overlay;
    const cap = this.figs[0].querySelector('figcaption');
    if (this.overlay && cap !== this.legend) cap.replaceWith(this.legend);
    if (!this.overlay && cap === this.legend) this.legend.replaceWith(h('figcaption', null, h('span', null, this.labels[0]), h('span', { class: 'num' }, this.summary(this.reps[0]))));
    this.legend.querySelectorAll('i').forEach((el, k) => { el.style.background = this.repColor(k); el.style.opacity = k === 0 ? '1' : '0.45'; });
    this.el.querySelector('.compare').classList.toggle('overlay', this.overlay);
    this.draw();
  }

  // 錄一輪疊影慢動作（瀏覽器內錄，不經過任何外部服務），存成 WebM 影片
  async exportClip() {
    const c = this.canvases[0];
    const type = window.MediaRecorder && c.captureStream && ['video/webm;codecs=vp9', 'video/webm;codecs=vp8', 'video/webm'].find(x => MediaRecorder.isTypeSupported(x));
    if (!type) { toast('這個瀏覽器不能錄短片（請用 Chrome、Edge 或 Firefox）'); return; }
    if (!this.overlay) this.setMode(true);
    this.saveBtn.disabled = true;
    this.saveBtn.textContent = '錄製中…';
    try {
      const stream = c.captureStream(30);
      const rec = new MediaRecorder(stream, { mimeType: type, videoBitsPerSecond: 4e6 });
      const chunks = [];
      rec.ondataavailable = e => { if (e.data.size) chunks.push(e.data); };
      const stopped = new Promise(res => { rec.onstop = res; });
      this.t = this.tmin;
      this.playing = true;
      this.setBtn();
      this.loop();
      rec.start();
      await new Promise(res => setTimeout(res, (this.tmax - this.tmin) / 1000 / this.speed + 300));
      rec.stop();
      await stopped;
      stream.getTracks().forEach(x => x.stop());
      const url = URL.createObjectURL(new Blob(chunks, { type: 'video/webm' }));
      const a = h('a', { href: url, download: 'bmcoach-疊影對比.webm' });
      document.body.append(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 30000);
      toast('已存成短片（WebM）');
    } catch (e) {
      toast('錄製失敗：' + e.message);
    } finally {
      this.saveBtn.disabled = false;
      this.saveBtn.textContent = '存成短片';
    }
  }

  summary(r) {
    const parts = [];
    if (r.split === true) parts.push('有墊步');
    else if (r.split === false) parts.push('沒有墊步');
    if (r.first_delay_s != null) parts.push(`出發 ${r.first_delay_s.toFixed(2)} s`);
    return parts.join('，');
  }

  setBtn() {
    this.btn.setAttribute('aria-label', this.playing ? '暫停' : '播放');
    this.btn.innerHTML = this.playing
      ? '<svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true"><rect x="2" y="1" width="3.5" height="12" fill="currentColor"/><rect x="8.5" y="1" width="3.5" height="12" fill="currentColor"/></svg>'
      : '<svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true"><path d="M3 1l10 6-10 6z" fill="currentColor"/></svg>';
  }

  // 地面＝前後各 0.18 秒那兩幀腳踝位置的平均：人往前移動時地面跟著走，
  // 墊步離地（通常短於 0.36 秒）時兩端都還在地上，所以腳會高於地面線。身高取附近的中位數。
  normalize(r) {
    const ts = r.clip.t_rel_us, fr = r.clip.skel, n = ts.length;
    const ank = new Array(n).fill(null), body = new Array(n).fill(null);
    for (let k = 0; k < n; k++) {
      const f = fr[k];
      if (!f) continue;
      const ay = [15, 16].map(j => f[2 * j + 1]).filter(v => v != null);
      const sy = [5, 6].map(j => f[2 * j + 1]).filter(v => v != null);
      if (ay.length) ank[k] = Math.max(...ay);
      if (ay.length && sy.length) body[k] = Math.max(...ay) - Math.min(...sy);
    }
    const WIN = 180000;
    const near = (t, dir) => {
      // 從 t 往 dir 方向找最近一個有腳踝的幀
      let k = bsearch(ts, t);
      while (k >= 0 && k < n && ank[k] == null) k += dir;
      return k >= 0 && k < n ? ank[k] : null;
    };
    const ground = new Array(n).fill(null), size = new Array(n).fill(null);
    let j0 = 0, j1 = 0;
    for (let k = 0; k < n; k++) {
      const a = near(ts[k] - WIN, -1), b = near(ts[k] + WIN, 1);
      ground[k] = a != null && b != null ? (a + b) / 2 : (a != null ? a : b);
      while (ts[j0] < ts[k] - WIN) j0++;
      if (j1 < k) j1 = k;
      while (j1 < n - 1 && ts[j1 + 1] <= ts[k] + WIN) j1++;
      const bs = [];
      for (let j = j0; j <= j1; j++) if (body[j] != null) bs.push(body[j]);
      if (bs.length) { bs.sort((x, y) => x - y); size[k] = bs[bs.length >> 1]; }
    }
    return { ground, size };
  }

  loop() {
    if (this.raf) return;
    const step = ts => {
      this.raf = null;
      if (!this.playing) return;
      if (this.last != null) this.t += (ts - this.last) * 1000 * this.speed;
      this.last = ts;
      if (this.t > this.tmax) this.t = this.tmin;
      this.draw();
      this.raf = requestAnimationFrame(step);
    };
    this.last = null;
    this.raf = requestAnimationFrame(step);
  }

  draw() {
    this.prog.style.width = `${100 * (this.t - this.tmin) / (this.tmax - this.tmin)}%`;
    if (this.overlay) {
      // 好球先畫（在下面），這一球疊在上面
      const ctx = this.frame(this.canvases[0]);
      [1, 0].forEach(k => this.drawRep(ctx, k));
    } else {
      this.reps.forEach((r, k) => this.drawRep(this.frame(this.canvases[k]), k));
    }
  }

  // 底色、地面虛線、時間
  frame(c) {
    const dpr = fitCanvas(c);
    const ctx = c.getContext('2d');
    const W = c.width, Hh = c.height;
    ctx.fillStyle = SURFACE.deep;
    ctx.fillRect(0, 0, W, Hh);
    ctx.strokeStyle = 'rgba(244,250,247,0.45)';
    ctx.setLineDash([5 * dpr, 5 * dpr]);
    ctx.lineWidth = 1.5 * dpr;
    ctx.beginPath(); ctx.moveTo(W * 0.08, Hh * 0.86); ctx.lineTo(W * 0.92, Hh * 0.86); ctx.stroke();
    ctx.setLineDash([]);
    ctx.font = `700 ${14 * dpr}px ${getComputedStyle(document.body).getPropertyValue('--num') || 'sans-serif'}`;
    ctx.fillStyle = 'rgba(244,250,247,0.9)';
    ctx.fillText(rel(this.t), 8 * dpr, 20 * dpr);
    const size = 12 * dpr;
    if (Math.abs(this.t) < 90000) label(ctx, '對手擊球', W / 2, 26 * dpr + size, '#f4faf7', size);
    ctx.dpr = dpr;
    return ctx;
  }

  // 腳離開地面線多高：墊步就是看這個。量到的高度超過畫面 1.2% 才標，標記用這一球的顏色
  liftMark(ctx, f, map, groundY, color, ghost, dpr, Hh) {
    const ys = [15, 16, 17, 18, 19, 20].filter(j => f[2 * j] != null && f[2 * j + 1] != null).map(j => map(f[2 * j], f[2 * j + 1]));
    if (!ys.length) return;
    const low = ys.reduce((a, b) => (b[1] > a[1] ? b : a));
    const gap = groundY - Math.max(...ys.map(q => q[1]));
    if (gap < 0.012 * Hh) return;
    const x = low[0] + (ghost ? -14 : 14) * dpr;
    ctx.save();
    ctx.globalAlpha = ghost ? 0.45 : 1;
    ctx.strokeStyle = color;
    ctx.lineWidth = 1.5 * dpr;
    ctx.beginPath();
    ctx.moveTo(x - 4 * dpr, groundY - gap); ctx.lineTo(x + 4 * dpr, groundY - gap);
    ctx.moveTo(x, groundY - gap); ctx.lineTo(x, groundY);
    ctx.moveTo(x - 4 * dpr, groundY); ctx.lineTo(x + 4 * dpr, groundY);
    ctx.stroke();
    if (!ghost) {
      ctx.fillStyle = color;
      ctx.font = `600 ${11 * dpr}px ${getComputedStyle(document.body).getPropertyValue('--num') || 'sans-serif'}`;
      ctx.fillText('離地', x + 6 * dpr, groundY - gap / 2 + 4 * dpr);
    }
    ctx.restore();
  }

  // 疊影時兩球的標籤分在左右兩側（不壓在人身上），前面加上是哪一球
  drawRep(ctx, k) {
    const r = this.reps[k], n = this.norms[k], dpr = ctx.dpr;
    const W = ctx.canvas.width, Hh = ctx.canvas.height;
    const color = this.repColor(k);
    const ts = r.clip.t_rel_us;
    const i = bsearch(ts, this.t);
    const f = r.clip.skel[i];
    const g = n.ground[i];
    const s = (Hh * 0.5) / (n.size[i] || 100);
    const groundY = Hh * 0.86;
    if (f && g != null) {
      const xs = [22, 24].map(j => f[j]).filter(v => v != null);
      const sh = [10, 12].map(j => f[j]).filter(v => v != null);
      const hx = xs.length ? xs.reduce((a, b) => a + b) / xs.length : sh.length ? sh.reduce((a, b) => a + b) / sh.length : null;
      if (hx != null) {
        const map = (x, y) => [W / 2 + (x - hx) * s, groundY + (y - g) * s];
        const ghost = this.overlay && k !== 0;
        if (SHELL.on) drawShell(ctx, f, map, color, statures(r.clip.skel, this.a.fps)[i], dpr, ghost ? SHELL_STYLE.ghost : SHELL_STYLE.focus);
        if (!ghost && TRAIL.on) drawTrail(ctx, r.clip.skel, i, Math.round((this.a.fps || 30) * 0.35), map, color, dpr);
        this.liftMark(ctx, f, map, groundY, color, ghost, dpr, Hh);
        if (showSkeleton() && (!ghost || !SHELL.on)) {
          ctx.globalAlpha = ghost ? 0.35 : 1;
          drawSkeleton(ctx, f, map, color, (ghost ? 2 : 3) * dpr, SHELL.on);
          ctx.globalAlpha = 1;
        }
      }
    }
    const size = 12 * dpr;
    const who = this.overlay ? (k === 0 ? '這一球：' : '好球：') : '';
    const y0 = Hh - 8 * dpr;
    const x = this.overlay ? (k === 0 ? W * 0.77 : W * 0.23) : W / 2;
    if (r.split_land_t != null) {
      const d = this.t - (r.split_land_t - r.opp_hit_t);
      if (d >= -50000 && d <= 300000) label(ctx, who + '墊步落地', x, y0, COLORS.good, size);
    } else if (r.split === false && this.t >= 0 && this.t <= 350000) {
      label(ctx, who + '沒有墊步', x, y0, COLORS.out, size);
    }
    if (r.first_t != null) {
      const d = this.t - (r.first_t - r.opp_hit_t);
      if (d >= 0 && d <= 350000) label(ctx, `${who}出發 ${r.first_delay_s.toFixed(2)} s`, x, y0 - size - 12 * dpr, r.first_delay_s > 0.25 ? COLORS.out : (this.overlay ? color : COLORS.me), size);
    }
  }

  destroy() {
    this.playing = false;
    if (this.raf) cancelAnimationFrame(this.raf);
    this.ro.disconnect();
    this.toggles.off();
  }
}

// ── 啟動 ─────────────────────────────────────

route().then(poll);
