// 網頁後台「設定頁」產生器 (1.1 補五十五, 10-21): every settings page is
// described in /layout.json (`pages.<code>`: sections of rows, each row one
// field of one settings module) and drawn here. Values come from
// GET /api/g/{chat}/s/{module} (the schema, labels and options translated by
// the server, and settings::current); each field is saved on its own with
// POST /api/g/{chat}/s/{module}, which goes through the bot's own
// change_setting — permissions, checks and their messages are the bot's.
//
// Row forms in layout.json:
//   { module, field, control?, label?, help?, presets?, unit?, zero_label?, units?,
//     min?, max?, options?: [{ value, label, description }], options_help?: { value: text },
//     placeholder?, kinds?, variables?, show_if?, disable_if?: { …condition, force?, note? } }
//   { module, control: "message", fields: { text, media, buttons }, label?, help?, variables?, kinds? }
//   { link: { page, title, description, icon?, scope?: "account" }, show_if? }
//   { callout: { tone, title?, text }, show_if? }
//   { facts: { module, items: [{ label, path, format?: "number"|"bool"|"text", on?, off? }] }, label?, help?, show_if? }
//   { action: { module, call: "check", label, help?, button, icon? }, show_if? }
// Conditions: { module, field, equals | not_equals | in | not_in } (the value as the
//   page shows it: GET's `effective` before `value`) | { module, status: "path", … }
//   (GET's `status`) | { rights, … } (the bot's rights) | { flag, … } (the viewer's
//   /api/me flags) | { all: [] } | { any: [] }.
// Controls: switch, segmented, select, cards, number, duration, clock, text, textarea,
//   timezone, lines, content_text (richtext), content, media, buttons, message,
//   kinds (several keys of one list, each flipped on its own: 自動刪除's media kinds).

const TEXTS = {
  'zh-TW': {
    no_layout_title: '這一頁的網頁版還在排版', no_layout_text: '這些設定現在可以先在 Telegram 裡改；網頁版會在下一批補上。',
    no_group: '先選一個群組。', module_off: '這個功能目前關閉。下面的設定會保留，開啟後才生效。',
    partial: '有部分設定沒有載入：{message}', missing_field: '這一列的欄位不存在：{field}', network: '連線中斷，沒有存到。',
    remove_media_title: '移除這個媒體？', remove_media_text: '移除後立刻生效。', unsaved: '有修改還沒儲存',
    toggle_failed: '沒有切換成功：{message}', common: '常用', all_zones: '所有時區', now_zone: '目前',
    invalid_buttons: '有按鈕缺少文字或網址不正確，請先修正。', wait_upload: '檔案還在上傳，請稍候。', too_long: '文字超過上限，請先縮短。',
    saved_all: '已儲存。', checking: '查驗中…', checked: '查驗完成', check_failed: '沒有查驗成功：{message}',
    fact_on: '是', fact_off: '否', kinds_need_one: '至少要保留一種。',
  },
  'zh-CN': {
    no_layout_title: '这一页的网页版还在排版', no_layout_text: '这些设置现在可以先在 Telegram 里改；网页版会在下一批补上。',
    no_group: '先选一个群组。', module_off: '这个功能当前关闭。下面的设置会保留，开启后才生效。',
    partial: '有部分设置没有加载：{message}', missing_field: '这一行的字段不存在：{field}', network: '连接中断，没有保存。',
    remove_media_title: '移除这个媒体？', remove_media_text: '移除后立刻生效。', unsaved: '有修改还没保存',
    toggle_failed: '没有切换成功：{message}', common: '常用', all_zones: '所有时区', now_zone: '当前',
    invalid_buttons: '有按钮缺少文字或网址不正确，请先修正。', wait_upload: '文件还在上传，请稍候。', too_long: '文字超过上限，请先缩短。',
    saved_all: '已保存。', checking: '查验中…', checked: '查验完成', check_failed: '没有查验成功：{message}',
    fact_on: '是', fact_off: '否', kinds_need_one: '至少要保留一种。',
  },
  en: {
    no_layout_title: 'This page is still being laid out for the web', no_layout_text: 'These settings can be changed in Telegram meanwhile; the web gets them in the next batch.',
    no_group: 'Choose a group first.', module_off: 'This feature is off. The settings below are kept and apply once it is on.',
    partial: 'Some settings did not load: {message}', missing_field: 'No such field: {field}', network: 'The connection dropped; nothing was saved.',
    remove_media_title: 'Remove this media?', remove_media_text: 'It goes at once.', unsaved: 'Unsaved changes',
    toggle_failed: 'That did not switch: {message}', common: 'Common', all_zones: 'All time zones', now_zone: 'current',
    invalid_buttons: 'A button lacks text or has a wrong link; fix it first.', wait_upload: 'The file is still uploading.', too_long: 'The text is over the limit; shorten it first.',
    saved_all: 'Saved.', checking: 'Checking…', checked: 'Checked', check_failed: 'The check did not go through: {message}',
    fact_on: 'Yes', fact_off: 'No', kinds_need_one: 'Keep at least one.',
  },
};

const WIDE = new Set(['cards', 'textarea', 'lines', 'content_text', 'richtext', 'content', 'media', 'buttons', 'message', 'kinds']);
const EXPLICIT = new Set(['textarea', 'lines', 'content_text', 'richtext', 'content', 'buttons', 'message']);
const COMMON_ZONES = ['Asia/Taipei', 'Asia/Shanghai', 'Asia/Hong_Kong', 'Asia/Singapore', 'Asia/Kuala_Lumpur', 'Asia/Bangkok', 'Asia/Ho_Chi_Minh', 'Asia/Phnom_Penh', 'Asia/Manila', 'Asia/Tokyo', 'Asia/Dubai', 'Europe/London', 'Europe/Amsterdam', 'America/New_York', 'America/Los_Angeles', 'UTC'];
let zoneCache = null;

const generic = { render: (ctx) => renderPage(ctx) };
/** Every settings page is drawn by the same generator; layout.json says what is on it. */
export default {
  pages: new Proxy({}, {
    get: (_, key) => (typeof key === 'string' && key !== 'then' ? generic : undefined),
    has: (_, key) => typeof key === 'string',
  }),
};

function same(a, b) {
  if (a === b) return true;
  if (a === null || a === undefined || b === null || b === undefined) return false;
  if (typeof a === 'object' || typeof b === 'object') return JSON.stringify(a) === JSON.stringify(b);
  return String(a) === String(b);
}
function getPath(value, path) {
  if (!value || !path) return undefined;
  return String(path).split('.').reduce((v, k) => (v === null || v === undefined ? undefined : v[k]), value);
}
const pad = (n) => String(n).padStart(2, '0');

async function renderPage(ctx) {
  const def = ctx.layout && ctx.layout.pages ? ctx.layout.pages[ctx.page] : null;
  const T = ctx.ui.translator(TEXTS);
  if (!def || !Array.isArray(def.sections) || !def.sections.length) {
    ctx.mount.append(ctx.ui.card({ body: ctx.ui.empty({ icon: 'sliders', title: T('no_layout_title'), text: T('no_layout_text') }) }));
    return;
  }
  if (def.description) ctx.setDescription(ctx.pick(def.description));
  await renderSections(ctx, def, ctx.mount, { toggle: true });
}

/**
 * Draw a settings page's sections into `mount`; other page modules can use
 * it to put settings beside their own content.
 * renderSections(ctx, pageCode | { sections, toggle }, mount, { toggle: false }) → { reload(), modules, destroy() }
 * With `toggle`, the page's main switch (pages.<code>.toggle) goes in the page head.
 */
export async function renderSections(ctx, pageOrDef, mount, opts = {}) {
  const { ui, el, pick } = ctx;
  const T = ui.translator(TEXTS);
  const def = typeof pageOrDef === 'string' ? (ctx.layout.pages || {})[pageOrDef] : pageOrDef;
  if (!def || !Array.isArray(def.sections)) throw new Error('settings: no layout for ' + pageOrDef);
  if (!ctx.chat) { mount.append(ui.card({ body: ui.empty({ icon: 'grid', title: T('no_group'), action: { label: ctx.t('all_groups'), icon: 'grid', href: '/p/groups' } }) })); return null; }

  const names = new Set();
  const want = (m) => { if (m) names.add(m); };
  if (opts.toggle && def.toggle) want(def.toggle.module);
  const walkCondition = (c) => {
    if (!c) return;
    if (Array.isArray(c)) { c.forEach(walkCondition); return; }
    if (c.all) c.all.forEach(walkCondition);
    if (c.any) c.any.forEach(walkCondition);
    want(c.module);
  };
  for (const section of def.sections) {
    walkCondition(section.show_if);
    for (const row of section.rows || []) {
      want(row.module);
      if (row.facts) want(row.facts.module);
      if (row.action) want(row.action.module);
      walkCondition(row.show_if);
      walkCondition(row.disable_if);
    }
  }

  const holder = el('div', { class: 'settings' });
  holder.append(ui.skeleton({ kind: 'rows', count: Math.min(5, def.sections.reduce((n, s) => n + (s.rows || []).length, 0) || 3) }));
  mount.append(holder);

  const modules = new Map();
  const base = '/api/g/' + encodeURIComponent(ctx.chat) + '/s/';
  async function fetchModule(name, bust) {
    const data = await ctx.api.get(base + encodeURIComponent(name), { quiet: true });
    const media = {};
    for (const [key, m] of Object.entries(data.media || {})) {
      if (!m) continue;
      media[key] = { kind: m.kind, url: m.url ? m.url + (bust ? (m.url.includes('?') ? '&' : '?') + 'v=' + Date.now() : '') : null };
    }
    const entry = { name, title: data.title || name, fields: new Map((data.fields || []).map((f) => [f.key, f])), value: data.value || {}, effective: data.effective || {}, status: data.status || {}, media };
    modules.set(name, entry);
    return entry;
  }
  const results = await Promise.allSettled(Array.from(names).map((name) => fetchModule(name)));
  if (!ctx.alive()) return null;
  const failures = results.filter((r) => r.status === 'rejected').map((r) => r.reason);
  if (failures.length && failures.length === results.length) throw failures[0];
  holder.textContent = '';

  const rows = [];
  const sections = [];
  const dirty = new Set();
  // One request at a time per module: each answer carries the module's
  // whole value, so a slower earlier answer must not overwrite a later one.
  const queues = new Map();
  const page = {
    modules,
    save(module, field, value, request) {
      const run = async () => {
        const data = await ctx.api.post(base + encodeURIComponent(module), { field, value, request: request || ctx.api.requestId() }, { quiet: true });
        const entry = modules.get(module);
        if (entry && data && data.value) entry.value = data.value;
        if (entry && data && data.effective) entry.effective = data.effective;
        if (entry && entry.value && Object.prototype.hasOwnProperty.call(entry.value, 'enabled')) ctx.setEnabled(module, !!entry.value.enabled);
        return data;
      };
      const next = (queues.get(module) || Promise.resolve()).then(run, run);
      queues.set(module, next.catch(() => {}));
      return next;
    },
    async reload(module, bust) { await fetchModule(module, bust); },
    /** POST /api/g/{chat}/s/{module}/{call}: an action of the module's page; its status comes back. */
    async call(module, call) {
      const data = await ctx.api.post(base + encodeURIComponent(module) + '/' + encodeURIComponent(call), { request: ctx.api.requestId() }, { quiet: true });
      const entry = modules.get(module);
      if (entry && data && data.status) entry.status = data.status;
      return data;
    },
    refresh() {
      for (const row of rows) row.update();
      for (const section of sections) section.update();
      if (offNote) offNote.update();
      if (headToggle) headToggle.update();
    },
    setDirty(id, on) {
      if (on) dirty.add(id); else dirty.delete(id);
      if (dirty.size) window.addEventListener('beforeunload', guard);
      else window.removeEventListener('beforeunload', guard);
    },
  };
  const guard = (event) => { event.preventDefault(); event.returnValue = ''; };
  ctx.onLeave(() => window.removeEventListener('beforeunload', guard));

  if (failures.length) holder.append(ui.callout({ tone: 'danger', text: T('partial', { message: failures.map((e) => e.message).join('；') }) }));

  // The page's main switch, in the head; while it is off a note says the
  // settings below wait for it.
  let headToggle = null;
  let offNote = null;
  if (opts.toggle && def.toggle && modules.has(def.toggle.module)) {
    const entry = modules.get(def.toggle.module);
    const fieldDef = entry.fields.get(def.toggle.field);
    if (fieldDef) {
      const stateText = el('span', { class: 'switch-state' });
      let busy = false;
      const sw = ui.switch({ checked: !!getPath(entry.value, def.toggle.field), label: fieldDef.label, onChange: async (on) => {
        if (busy) { sw.set(!on); return; }
        busy = true;
        sw.setBusy(true);
        draw();
        try {
          await page.save(def.toggle.module, def.toggle.field, on);
          page.refresh();
        } catch (error) {
          sw.set(!on);
          if (error.status !== 401 && error.status !== 409) ui.toast(T('toggle_failed', { message: error.message }), { tone: 'error' });
        } finally {
          busy = false;
          sw.setBusy(false);
          draw();
        }
      } });
      const box = el('div', { class: 'page-toggle' }, stateText, sw.el);
      const draw = () => { const on = sw.get(); stateText.textContent = on ? ctx.t('state_on') : ctx.t('state_off'); box.classList.toggle('is-on', on); };
      headToggle = { update() { if (!busy) sw.set(!!getPath(modules.get(def.toggle.module).value, def.toggle.field)); draw(); } };
      draw();
      if (ctx.header && ctx.header.actions) ctx.header.actions.append(box);
      const note = ui.callout({ tone: 'info', icon: 'toggle', text: T('module_off') });
      offNote = { update() { note.hidden = !!getPath(modules.get(def.toggle.module).value, def.toggle.field); } };
      holder.append(note);
      offNote.update();
    }
  }

  for (const section of def.sections) {
    const node = ui.card({ title: pick(section.title), description: pick(section.description) });
    const own = [];
    for (const row of section.rows || []) {
      const built = buildRow(ctx, page, row, T);
      if (!built) continue;
      node.body.append(built.el);
      own.push(built);
      rows.push(built);
    }
    sections.push({ update() { node.hidden = (section.show_if && !test(ctx, page, section.show_if)) || (own.length > 0 && own.every((r) => r.el.hidden)); } });
    holder.append(node);
  }
  page.refresh();
  return { modules, reload: async () => { for (const name of modules.keys()) await fetchModule(name); for (const row of rows) row.sync(true); page.refresh(); }, destroy() { holder.remove(); } };
}

// ------------------------------------------------------------ conditions ---
function test(ctx, page, cond) {
  if (!cond) return true;
  if (Array.isArray(cond)) return cond.every((c) => test(ctx, page, c));
  if (cond.all) return cond.all.every((c) => test(ctx, page, c));
  if (cond.any) return cond.any.some((c) => test(ctx, page, c));
  let value;
  if (cond.rights) value = ctx.group && ctx.group.rights ? ctx.group.rights[cond.rights] : undefined;
  else if (cond.flag) value = ctx.me && ctx.me.flags ? ctx.me.flags[cond.flag] : undefined;
  else {
    const entry = page.modules.get(cond.module);
    if (!entry) value = undefined;
    else if (cond.status) value = getPath(entry.status, cond.status);
    else value = getPath(shown(entry), cond.field);
  }
  if ('equals' in cond) return same(value, cond.equals);
  if ('not_equals' in cond) return !same(value, cond.not_equals);
  if ('in' in cond) return (cond.in || []).some((v) => same(value, v));
  if ('not_in' in cond) return !(cond.not_in || []).some((v) => same(value, v));
  return !!value;
}

// ---------------------------------------------------------------- values ---
/** A module's value as the page shows it: what a field means (`effective`,
 *  e.g. 自動刪除's unset kinds following the old switch) over what it holds. */
function shown(entry) {
  if (!entry) return {};
  const effective = entry.effective || {};
  return Object.keys(effective).length ? Object.assign({}, entry.value || {}, effective) : (entry.value || {});
}
function contentOf(value, key) {
  const direct = key ? value[key] : undefined;
  if (direct && typeof direct === 'object' && !Array.isArray(direct)) return { text: direct.text || '', entities: direct.entities || [], html: !!direct.html };
  if (typeof direct === 'string') return { text: direct, entities: value[key + '_entities'] || [] };
  const content = value.content || {};
  return { text: content.text || '', entities: content.entities || [], html: !!content.html };
}
function mediaOf(entry, key) {
  const m = entry.media && entry.media[key];
  if (m) return { kind: m.kind, url: m.url };
  const value = entry.value || {};
  const holder = value[key] && typeof value[key] === 'object' && !Array.isArray(value[key]) ? value[key] : value.content || {};
  if (holder.media_kind && holder.file_id) return { kind: holder.media_kind, url: null };
  return null;
}
function buttonsOf(value, key) {
  if (Array.isArray(value[key])) return value[key];
  if (value.content && Array.isArray(value.content.buttons)) return value.content.buttons;
  return [];
}
function clockOf(value, key) {
  const raw = value[key];
  if (typeof raw === 'string' && /^\d{1,2}:\d{2}$/.test(raw)) { const [h, m] = raw.split(':'); return pad(h) + ':' + m; }
  if (Number.isInteger(raw)) return pad(raw) + ':' + pad(Number(value[key.replace(/_hour$/, '_minute')]) || 0);
  return '';
}
function readValue(entry, row, field) {
  const value = shown(entry);
  if (row.path) return getPath(value, row.path);
  const key = field.key;
  switch (row.control || field.kind) {
    case 'content_text': case 'richtext': return contentOf(value, key);
    case 'content': return Object.assign(contentOf(value, key), { media: mediaOf(entry, key) });
    case 'buttons': return buttonsOf(value, key);
    case 'media': return mediaOf(entry, key);
    case 'clock': return clockOf(value, key);
    case 'kinds': return Array.isArray(value[row.list || 'media_kinds']) ? value[row.list || 'media_kinds'].map(String) : [];
    case 'lines': {
      const raw = value[key];
      if (Array.isArray(raw)) return raw.map(String);
      if (typeof raw === 'string') return raw.split('\n').map((s) => s.trim()).filter(Boolean);
      return [];
    }
    default: return value[key];
  }
}
/** Entities in one order, so equal formatting compares equal. */
function normEntities(list) {
  return (Array.isArray(list) ? list : []).map((e) => {
    const out = {};
    for (const key of Object.keys(e).sort()) out[key] = e[key];
    return out;
  }).sort((a, b) => a.offset - b.offset || b.length - a.length || String(a.type).localeCompare(String(b.type)) || String(a.url || '').localeCompare(String(b.url || '')));
}
/** A button as the server takes it: its words and link, and the color and
 *  custom-emoji icon it was given in Telegram (kept, so a save from the web
 *  does not drop them). */
function wireButton(b) {
  const out = { text: b.text, url: b.url };
  if (b.style) out.style = b.style;
  if (b.icon_custom_emoji_id) out.icon_custom_emoji_id = b.icon_custom_emoji_id;
  return out;
}
/** What the server takes for a field (設計文件 §4.3). */
function toWire(control, value) {
  switch (control) {
    case 'content_text': case 'richtext': return { text: value.text || '', entities: normEntities(value.entities) };
    case 'content': {
      const out = { text: value.text || '', entities: normEntities(value.entities) };
      if (value.media && value.media.upload) out.upload = value.media.upload;
      else if (!value.media) out.media = null;
      return out;
    }
    case 'media': return value && value.upload ? { upload: value.upload } : null;
    case 'lines': return Array.isArray(value) ? value : [];
    case 'buttons': return Array.isArray(value) ? value.map((row) => row.map(wireButton)) : [];
    case 'number': case 'duration': return value === null || value === undefined ? null : Number(value);
    case 'kinds': return value;
    default: return value;
  }
}

// ---------------------------------------------------------------- options ---
function optionsFor(ctx, row, field) {
  const help = row.options_help || {};
  if (Array.isArray(row.options) && row.options.length) {
    return row.options.map((o) => {
      const server = (field.options || []).find((s) => same(s.value, o.value));
      return { value: o.value, label: o.label ? ctx.pick(o.label) : server ? server.label : String(o.value), description: o.description ? ctx.pick(o.description) : help[o.value] ? ctx.pick(help[o.value]) : '' };
    });
  }
  if (field.kind === 'bool') return [{ value: false, label: ctx.t('off') }, { value: true, label: ctx.t('on') }];
  return (field.options || []).map((o) => ({ value: o.value, label: o.label, description: help[o.value] ? ctx.pick(help[o.value]) : '' }));
}
function defaultControl(field, row) {
  if (row.options && field.kind === 'bool') return 'segmented';
  switch (field.kind) {
    case 'bool': return 'switch';
    case 'choice': {
      const options = row.options || field.options || [];
      const length = options.reduce((n, o) => n + String(o.label && typeof o.label === 'object' ? Object.values(o.label)[0] : o.label || o.value).length, 0);
      return options.length <= 5 && length <= 28 ? 'segmented' : 'select';
    }
    case 'integer': return 'number';
    case 'duration': return 'duration';
    case 'clock': return 'clock';
    case 'timezone': return 'timezone';
    case 'lines': return 'lines';
    case 'content_text': return 'content_text';
    case 'content': return 'content';
    case 'media': return 'media';
    case 'buttons': return 'buttons';
    case 'kinds': return 'kinds';
    default: return 'text';
  }
}
function zoneOptions(ctx, T, current) {
  if (!zoneCache) {
    let all = [];
    try { all = Intl.supportedValuesOf('timeZone'); } catch (_) { all = COMMON_ZONES.slice(); }
    if (!all.includes('UTC')) all = all.concat('UTC');
    const now = new Date();
    const offset = (zone) => {
      try {
        const part = new Intl.DateTimeFormat('en-US', { timeZone: zone, timeZoneName: 'shortOffset' }).formatToParts(now).find((p) => p.type === 'timeZoneName');
        return part ? part.value.replace('GMT', 'UTC') : '';
      } catch (_) { return ''; }
    };
    zoneCache = all.map((zone) => ({ zone, hint: offset(zone) }));
  }
  const options = [];
  const seen = new Set();
  const add = (zone, hint, group) => { if (seen.has(zone)) return; seen.add(zone); options.push({ value: zone, label: zone.replace(/_/g, ' '), hint, group }); };
  if (current && !zoneCache.some((z) => z.zone === current)) add(current, T('now_zone'), T('common'));
  for (const zone of COMMON_ZONES) { const found = zoneCache.find((z) => z.zone === zone); add(zone, found ? found.hint : '', T('common')); }
  for (const z of zoneCache) add(z.zone, z.hint, T('all_zones'));
  return options;
}

// ------------------------------------------------------------------- rows ---
let rowSeq = 0;
function buildRow(ctx, page, row, T) {
  if (row.link) return linkRow(ctx, page, row);
  if (row.callout) return calloutRow(ctx, page, row);
  if (row.facts) return factsRow(ctx, page, row, T);
  if (row.action) return actionRow(ctx, page, row, T);
  if (row.control === 'message') return messageRow(ctx, page, row, T);
  return fieldRow(ctx, page, row, T);
}
function visibility(ctx, page, row, node) {
  let shown = null;
  return () => {
    const visible = test(ctx, page, row.show_if);
    if (shown === false && visible) node.dataset.entering = '';
    node.hidden = !visible;
    shown = visible;
  };
}
function linkRow(ctx, page, row) {
  const { el, ui, pick } = ctx;
  const link = row.link;
  let glyph = link.icon;
  if (!glyph && ctx.layout && ctx.layout.nav) {
    for (const scope of ['group', 'channel', 'account']) for (const s of ctx.layout.nav[scope] || []) for (const i of s.items || [s]) if (i.page === link.page && !glyph) glyph = i.icon;
  }
  const href = link.scope === 'account' ? '/p/' + encodeURIComponent(link.page) : ctx.href(link.page);
  const node = el('a', { class: 'link-row', href },
    el('span', { class: 'link-icon' }, ui.icon(glyph || 'sliders')),
    el('span', { class: 'link-text' }, el('strong', { text: pick(link.title) }), link.description ? el('span', { text: pick(link.description) }) : null),
    ui.icon('chevron-right'));
  return { el: node, update: visibility(ctx, page, row, node), sync() {} };
}
function calloutRow(ctx, page, row) {
  const c = row.callout;
  const node = ctx.el('div', { class: 'row-callout' }, ctx.ui.callout({ tone: c.tone || 'info', title: c.title ? ctx.pick(c.title) : null, text: ctx.pick(c.text), icon: c.icon }));
  return { el: node, update: visibility(ctx, page, row, node), sync() {} };
}
function missingRow(ctx, row, T) {
  const node = ctx.el('div', { class: 'row-callout' }, ctx.ui.callout({ tone: 'warn', text: T('missing_field', { field: (row.module || '?') + '.' + (row.field || '?') }) }));
  return { el: node, update() {}, sync() {} };
}

function fieldRow(ctx, page, row, T) {
  const { ui, el, pick } = ctx;
  const entry = page.modules.get(row.module);
  if (!entry) return null;
  const field = entry.fields.get(row.field);
  if (!field) return missingRow(ctx, row, T);
  const control = row.control || defaultControl(field, row);
  const id = 'row-' + (++rowSeq);
  const label = row.label ? pick(row.label) : field.label;
  const baseHelp = row.help ? pick(row.help) : field.help || '';
  let saved = readValue(entry, row, field);
  let comp = null;
  let chain = Promise.resolve();
  let editing = false;
  const fieldUi = ui.field({ label, help: baseHelp, wide: WIDE.has(control), inline: control === 'switch' });

  // One save at a time per field; a failed one puts the control back and
  // says why under it (the bot's own words); a dropped connection offers
  // the same request again.
  const commit = (next, request) => {
    chain = chain.then(() => send(next, request || ctx.api.requestId()));
    return chain;
  };
  async function send(next, request) {
    fieldUi.setError(null);
    fieldUi.setSaving(true);
    if (comp && comp.setBusy) comp.setBusy(true);
    try {
      await page.save(row.module, row.field, toWire(control, next), request);
      if (control === 'media') await page.reload(row.module, true);
      saved = readValue(page.modules.get(row.module), row, field);
      if (!editing && comp) comp.set(displayValue(saved));
      fieldUi.setSaved();
      page.refresh();
      return true;
    } catch (error) {
      if (comp) comp.set(displayValue(saved));
      if (error.status === 401) return false;
      fieldUi.setError(error.code === 'network' ? T('network') : error.message, error.code === 'network' ? () => commit(next, request) : null);
      page.refresh();
      return false;
    } finally {
      fieldUi.setSaving(false);
      if (comp && comp.setBusy) comp.setBusy(false);
    }
  }
  const forced = () => (row.disable_if && test(ctx, page, row.disable_if) && 'force' in row.disable_if ? row.disable_if.force : undefined);
  const displayValue = (v) => { const f = forced(); return f === undefined ? v : f; };
  const onInvalid = (message) => fieldUi.setError(message);
  const presets = row.presets;

  switch (control) {
    case 'switch':
      comp = ui.switch({ checked: !!saved, label, onChange: (v) => commit(v) });
      break;
    case 'segmented':
      comp = ui.segmented({ options: optionsFor(ctx, row, field), value: saved, label, onChange: (v) => commit(v) });
      break;
    case 'cards':
      comp = ui.radioCards({ options: optionsFor(ctx, row, field), value: saved, label, onChange: (v) => commit(v) });
      break;
    case 'select':
      comp = ui.select({ options: optionsFor(ctx, row, field).map((o) => ({ value: o.value, label: o.label, hint: o.description })), value: saved, label, searchable: row.searchable, onChange: (v) => commit(v) });
      break;
    case 'timezone':
      comp = ui.select({ options: zoneOptions(ctx, T, saved), value: saved, label, searchable: true, onChange: (v) => commit(v) });
      break;
    case 'number':
      comp = ui.number({ value: saved, min: row.min ?? field.min, max: row.max ?? field.max, unit: row.unit ? pick(row.unit) : null, presets, placeholder: row.placeholder ? pick(row.placeholder) : '', onChange: (v) => commit(v), onInvalid });
      break;
    case 'duration':
      comp = ui.duration({ value: saved || 0, min: row.min ?? field.min ?? 0, max: row.max ?? field.max, presets, zeroLabel: row.zero_label, units: row.units, onChange: (v) => commit(v), onInvalid });
      break;
    case 'clock':
      comp = ui.clock({ value: saved, presets, onChange: (v) => commit(v), onInvalid });
      break;
    case 'media':
      comp = ui.media({ value: saved, kinds: row.kinds, onChange: async (v) => {
        if (v) { commit(v); return; }
        const ok = await ui.confirm({ title: T('remove_media_title'), text: T('remove_media_text'), confirm: ctx.t('remove'), tone: 'danger' });
        if (ok) commit(null); else comp.set(saved);
      } });
      break;
    case 'text':
      comp = ui.text({ value: saved ?? '', placeholder: row.placeholder ? pick(row.placeholder) : '', maxlength: field.max || null, clearable: !!field.clearable, onChange: (v) => commit(v === null || (v === '' && field.clearable) ? null : v) });
      break;
    case 'kinds':
      comp = kindsControl(ctx, optionsFor(ctx, row, field), saved, (kind, on) => {
        // The bot keeps one kind at least (none listed would mean all).
        if (!on && !comp.get().length) { fieldUi.setError(T('kinds_need_one')); comp.set(saved); return; }
        commit({ kind, on });
      });
      break;
    default:
      return explicitRow(ctx, page, row, T, { entry, field, control, id, label, baseHelp, fieldUi, commitChain: commit, getSaved: () => saved, setSaved: (v) => { saved = v; } });
  }
  fieldUi.controlEl.append(comp.el);
  // Typing in a field is not interrupted by another field's save.
  comp.el.addEventListener('focusin', () => { editing = true; });
  comp.el.addEventListener('focusout', () => { editing = false; });
  const show = visibility(ctx, page, row, fieldUi.el);
  return {
    el: fieldUi.el,
    update() {
      show();
      const locked = !!(row.disable_if && test(ctx, page, row.disable_if));
      fieldUi.setDisabled(locked);
      if (comp.setDisabled) comp.setDisabled(locked);
      fieldUi.setHelp(locked && row.disable_if.note ? pick(row.disable_if.note) : baseHelp);
      if (!editing) { saved = readValue(page.modules.get(row.module), row, field); comp.set(displayValue(saved)); }
    },
    sync() { saved = readValue(page.modules.get(row.module), row, field); comp.set(displayValue(saved)); },
  };
}

/**
 * Several keys of one list, each on or off and saved on its own (自動刪除's
 * media kinds): chips that read as pressed when on.
 * → { el, get, set, setDisabled, setBusy }
 */
function kindsControl(ctx, options, value, onFlip) {
  const { el } = ctx;
  let current = Array.isArray(value) ? value.slice() : [];
  const box = el('div', { class: 'chips kinds', role: 'group' });
  const chips = options.map((option) => {
    const b = el('button', { type: 'button', class: 'chip', 'aria-pressed': 'false', text: option.label, title: option.description || null });
    b.addEventListener('click', () => {
      const on = !current.includes(option.value);
      current = on ? current.concat(option.value) : current.filter((k) => k !== option.value);
      sync();
      onFlip(option.value, on);
    });
    box.append(b);
    return b;
  });
  function sync() { chips.forEach((b, i) => b.setAttribute('aria-pressed', String(current.includes(options[i].value)))); }
  sync();
  return {
    el: box,
    get: () => current.slice(),
    set(v) { current = Array.isArray(v) ? v.slice() : []; sync(); },
    setDisabled(d) { chips.forEach((b) => { b.disabled = !!d; }); },
    setBusy(b) { box.setAttribute('aria-busy', String(!!b)); },
  };
}

// What the bot knows right now beside the settings (the flood queue, today's
// counts, the group's open or closed state): read-only, from GET's `status`.
function factsRow(ctx, page, row, T) {
  const { el, ui, pick } = ctx;
  const facts = row.facts;
  if (!page.modules.get(facts.module)) return null;
  const fieldUi = ui.field({ label: row.label ? pick(row.label) : '', help: row.help ? pick(row.help) : '', wide: true });
  const list = el('dl', { class: 'facts' });
  fieldUi.controlEl.append(list);
  if (!row.label) fieldUi.labelEl.hidden = true;
  const show = visibility(ctx, page, row, fieldUi.el);
  const draw = () => {
    const status = (page.modules.get(facts.module) || {}).status || {};
    list.textContent = '';
    let any = false;
    for (const item of facts.items || []) {
      const value = getPath(status, item.path);
      if (value === undefined || value === null) continue;
      any = true;
      let text;
      if (item.format === 'bool') text = value ? (item.on ? pick(item.on) : T('fact_on')) : (item.off ? pick(item.off) : T('fact_off'));
      else if (item.format === 'text') text = String(value);
      else text = ui.fmt && ui.fmt.number ? ui.fmt.number(value) : String(value);
      const box = el('div', { class: 'fact' + (item.format === 'text' ? ' is-text' : '') + (item.format === 'bool' ? (value ? ' is-on' : ' is-off') : '') },
        item.label ? el('dt', { text: pick(item.label) }) : null, el('dd', { text }));
      list.append(box);
    }
    fieldUi.el.classList.toggle('is-empty', !any);
  };
  draw();
  return { el: fieldUi.el, update() { show(); draw(); if (!list.childElementCount) fieldUi.el.hidden = true; }, sync() { draw(); } };
}

// An action of the module's page, done by the bot's own function (重新查驗群組
// 權限): a button, and the bot's answer under it.
function actionRow(ctx, page, row, T) {
  const { el, ui, pick } = ctx;
  const action = row.action;
  if (!page.modules.get(action.module)) return null;
  const fieldUi = ui.field({ label: pick(action.label), help: action.help ? pick(action.help) : '' });
  const answer = el('div', { class: 'action-answer', hidden: true });
  const go = ui.button({ label: pick(action.button || action.label), icon: action.icon || 'refresh', kind: 'secondary', size: 'sm' });
  go.addEventListener('click', async () => {
    fieldUi.setError(null);
    answer.hidden = true;
    try {
      const data = await ui.busy(go, page.call(action.module, action.call));
      answer.textContent = '';
      answer.append(ui.callout({ tone: 'info', title: T('checked'), text: data && data.text ? data.text : '' }));
      answer.hidden = false;
      page.refresh();
    } catch (error) {
      if (error.status === 401) return;
      fieldUi.setError(error.code === 'network' ? T('network') : T('check_failed', { message: error.message }));
    }
  });
  fieldUi.controlEl.append(go);
  fieldUi.el.append(answer);
  const show = visibility(ctx, page, row, fieldUi.el);
  return { el: fieldUi.el, update() { show(); }, sync() {} };
}

// A field edited at length (rich text, a list, buttons) is saved with its
// own button, and can be put back as it was.
function explicitRow(ctx, page, row, T, parts) {
  const { ui, pick } = ctx;
  const { field, control, id, fieldUi, commitChain } = parts;
  let comp;
  let baseline = null;
  const variables = row.variables || [];
  // Compared with what the editor makes of the saved value (old HTML text
  // reads back as entities), so an untouched field is never "changed".
  const dirtyCheck = () => {
    const dirty = !same(toWire(control, comp.get()), baseline);
    fieldUi.setActions(dirty ? [revert, save] : null);
    page.setDirty(id, !!dirty);
  };
  switch (control) {
    case 'textarea':
      comp = ui.textarea({ value: parts.getSaved() ?? '', rows: row.rows || 4, placeholder: row.placeholder ? pick(row.placeholder) : '', maxlength: field.max || null, onInput: () => dirtyCheck() });
      break;
    case 'lines':
      comp = ui.lines({ value: parts.getSaved(), placeholder: row.placeholder ? pick(row.placeholder) : '', onChange: () => dirtyCheck() });
      break;
    case 'buttons':
      comp = ui.buttons({ value: parts.getSaved(), onChange: () => dirtyCheck() });
      break;
    case 'content':
      comp = ui.message({ value: parts.getSaved(), parts: { text: true, media: true, buttons: false }, variables, sample: ctx.sample(), maxText: field.max || 4096, mediaKinds: row.kinds, placeholder: row.placeholder ? pick(row.placeholder) : '', onChange: () => dirtyCheck() });
      break;
    default:
      comp = ui.richtext({ value: parts.getSaved(), variables, maxLength: field.max || 4096, placeholder: row.placeholder ? pick(row.placeholder) : '', onInput: () => dirtyCheck() });
  }
  baseline = toWire(control, comp.get());
  const revert = ui.button({ label: ctx.t('revert'), kind: 'ghost', size: 'sm', onClick: () => { comp.set(parts.getSaved()); fieldUi.setError(null); dirtyCheck(); } });
  const save = ui.button({ label: ctx.t('save'), kind: 'primary', size: 'sm' });
  save.addEventListener('click', async () => {
    const value = comp.get();
    if (control === 'buttons' && comp.isValid && !comp.isValid()) { fieldUi.setError(T('invalid_buttons')); return; }
    if (control === 'content' && comp.isBusy && comp.isBusy()) { fieldUi.setError(T('wait_upload')); return; }
    if ((control === 'content_text' || control === 'richtext') && value.text.length > (field.max || 4096)) { fieldUi.setError(T('too_long')); return; }
    save.disabled = true;
    const ok = await ui.busy(save, commitChain(value));
    if (ok) {
      if (control === 'content') await page.reload(row.module, true).catch(() => {});
      parts.setSaved(readValue(page.modules.get(row.module), row, field));
      comp.set(parts.getSaved());
      baseline = toWire(control, comp.get());
      page.refresh();
    }
    dirtyCheck();
  });
  fieldUi.controlEl.append(comp.el);
  const show = visibility(ctx, page, row, fieldUi.el);
  return {
    el: fieldUi.el,
    update() {
      show();
      const locked = !!(row.disable_if && test(ctx, page, row.disable_if));
      fieldUi.setDisabled(locked);
      // Another row of the module saved (新增詞條 adds to the list): an
      // untouched editor shows the module as it is now.
      const fresh = readValue(page.modules.get(row.module), row, field);
      if (!same(toWire(control, comp.get()), baseline) || same(toWire(control, fresh), toWire(control, parts.getSaved()))) return;
      parts.setSaved(fresh);
      comp.set(fresh);
      baseline = toWire(control, comp.get());
      dirtyCheck();
    },
    sync(force) {
      const fresh = readValue(page.modules.get(row.module), row, field);
      parts.setSaved(fresh);
      if (force) { comp.set(fresh); baseline = toWire(control, comp.get()); dirtyCheck(); }
    },
  };
}

// The message editor: one module's text, media and buttons in one place,
// each kept in its own field and saved in turn.
function messageRow(ctx, page, row, T) {
  const { ui, pick } = ctx;
  const entry = page.modules.get(row.module);
  if (!entry) return null;
  const names = row.fields || { text: 'text', media: 'media', buttons: 'buttons' };
  const fText = names.text ? entry.fields.get(names.text) : null;
  const fMedia = names.media ? entry.fields.get(names.media) : null;
  const fButtons = names.buttons ? entry.fields.get(names.buttons) : null;
  if (!fText && !fMedia && !fButtons) return missingRow(ctx, { module: row.module, field: Object.values(names).join('/') }, T);
  const id = 'row-' + (++rowSeq);
  const read = () => {
    const current = page.modules.get(row.module);
    const value = current.value || {};
    const out = fText ? contentOf(value, names.text) : { text: '', entities: [] };
    out.media = fMedia ? mediaOf(current, names.media) : null;
    out.buttons = fButtons ? buttonsOf(value, names.buttons) : [];
    return out;
  };
  let saved = read();
  const label = row.label ? pick(row.label) : fText ? fText.label : (fMedia || fButtons).label;
  const help = row.help ? pick(row.help) : '';
  const fieldUi = ui.field({ label, help, wide: true });
  const comp = ui.message({
    value: saved, parts: { text: !!fText, media: !!fMedia, buttons: !!fButtons },
    variables: row.variables || [], sample: ctx.sample(), maxText: (fText && fText.max) || 4096, captionMax: row.caption_max || 1024,
    mediaKinds: row.kinds, placeholder: row.placeholder ? pick(row.placeholder) : '', onChange: () => dirtyCheck(),
  });
  let baseline = comp.get();
  const changes = () => {
    const now = comp.get();
    const textChanged = !!fText && (now.text !== baseline.text || !same(normEntities(now.entities), normEntities(baseline.entities)));
    const mediaChanged = !!fMedia && (now.media ? !!now.media.upload : !!saved.media);
    const buttonsChanged = !!fButtons && !same(toWire('buttons', now.buttons || []), toWire('buttons', saved.buttons || []));
    return { now, textChanged, mediaChanged, buttonsChanged };
  };
  const revert = ui.button({ label: ctx.t('revert'), kind: 'ghost', size: 'sm', onClick: () => { comp.set(saved); fieldUi.setError(null); dirtyCheck(); } });
  const save = ui.button({ label: ctx.t('save'), kind: 'primary', size: 'sm' });
  function dirtyCheck() {
    const c = changes();
    const dirty = c.textChanged || c.mediaChanged || c.buttonsChanged;
    fieldUi.setActions(dirty ? [revert, save] : null);
    page.setDirty(id, dirty);
  }
  async function step(name, value) {
    await page.save(row.module, name, value);
  }
  save.addEventListener('click', async () => {
    fieldUi.setError(null);
    const problem = comp.problem();
    if (problem) { fieldUi.setError(T({ busy: 'wait_upload', buttons: 'invalid_buttons', length: 'too_long' }[problem])); return; }
    const c = changes();
    const steps = [];
    const textStep = ['text', () => step(names.text, { text: c.now.text || '', entities: normEntities(c.now.entities) })];
    const mediaStep = ['media', () => step(names.media, c.now.media && c.now.media.upload ? { upload: c.now.media.upload } : null)];
    // A caption has a shorter limit: shorten the text before adding media,
    // and remove media before lengthening the text.
    if (c.now.media && c.now.media.upload) { if (c.textChanged) steps.push(textStep); if (c.mediaChanged) steps.push(mediaStep); }
    else { if (c.mediaChanged) steps.push(mediaStep); if (c.textChanged) steps.push(textStep); }
    if (c.buttonsChanged) steps.push(['buttons', () => step(names.buttons, toWire('buttons', c.now.buttons || []))]);
    fieldUi.setSaving(true);
    let failed = null;
    const done = new Set();
    await ui.busy(save, (async () => {
      for (const [name, run] of steps) {
        try { await run(); done.add(name); } catch (error) { failed = error; break; }
      }
    })());
    fieldUi.setSaving(false);
    if (done.has('media') || failed) await page.reload(row.module, true).catch(() => {});
    const keep = comp.get();
    saved = read();
    if (failed) {
      if (failed.status !== 401) fieldUi.setError(failed.code === 'network' ? T('network') : failed.message);
      // What did get saved is the new baseline; what did not stays in the editor.
      if (done.has('text')) baseline = { text: keep.text, entities: keep.entities };
      if (done.has('media')) keep.media = saved.media;
      if (done.has('buttons')) keep.buttons = saved.buttons;
      comp.set(keep);
    } else {
      comp.set(saved);
      baseline = comp.get();
      fieldUi.setSaved();
    }
    page.refresh();
    dirtyCheck();
  });
  fieldUi.controlEl.append(comp.el);
  const show = visibility(ctx, page, row, fieldUi.el);
  return {
    el: fieldUi.el,
    update() { show(); },
    sync(force) { saved = read(); if (force) { comp.set(saved); baseline = comp.get(); dirtyCheck(); } },
  };
}
