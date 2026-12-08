/* Lumina Hub front end: no framework, no build step, first paint from one JSON fetch. */

const state = {
  apps: [],
  categories: [],
  env: null,
  cat: '__all',
  q: '',
  jobs: {},       // appId -> {id, state, percent, message, action}
  timers: {},
  pick: {},       // appId -> chosen source id
  current: null,
  settings: { default_source: 'auto' },
  repos: [],
  repoResults: [],
  repoError: '',
  searchTimer: null,
  searchSeq: 0,
  pkg: null,
  pkgRepo: '',
  pkgDeps: null,
  pkgDepsLoading: false,
  pkgJobs: {},
  updates: { items: [], error: '', loading: false, at: 0 },
  updateJobs: {},
  craft: { apps: [], error: '', loading: false, at: 0, filter: 'all', jobs: {} },
};

const $ = (id) => document.getElementById(id);

// -------------------------------------------------------------------- theme

const THEMES = {
  blue: { a: '#4f8dff', b: '#7c5cff', rgb: '79, 141, 255', rgb2: '124, 92, 255', ink: '#a9c6ff', inkLight: '#2c5fd2' },
  orange: { a: '#ff8a3d', b: '#ff5f6d', rgb: '255, 138, 61', rgb2: '255, 95, 109', ink: '#ffc7a3', inkLight: '#a14405' },
  green: { a: '#2fbf71', b: '#12a4a4', rgb: '47, 191, 113', rgb2: '18, 164, 164', ink: '#9be8c0', inkLight: '#0d7444' },
  violet: { a: '#b06bff', b: '#ff5fa2', rgb: '176, 107, 255', rgb2: '255, 95, 162', ink: '#dcc0ff', inkLight: '#7830bb' },
};

let themeName = 'blue';
let modeName = 'dark';

function applyTheme(name) {
  themeName = THEMES[name] ? name : 'blue';
  const theme = THEMES[themeName];
  const style = document.documentElement.style;
  style.setProperty('--accent', theme.a);
  style.setProperty('--accent-2', theme.b);
  style.setProperty('--accent-rgb', theme.rgb);
  style.setProperty('--accent2-rgb', theme.rgb2);
  style.setProperty('--accent-ink', modeName === 'light' ? theme.inkLight : theme.ink);
  document.querySelectorAll('.swatch').forEach((b) => {
    b.classList.toggle('active', b.dataset.theme === themeName);
  });
}

function applyMode(name) {
  modeName = name === 'light' ? 'light' : 'dark';
  document.documentElement.dataset.mode = modeName;
  document.querySelectorAll('.mode-dot').forEach((b) => {
    b.classList.toggle('active', b.dataset.mode === modeName);
  });
  try {
    localStorage.setItem('luminahub-mode', modeName);
  } catch (e) {
    /* private mode: the choice still applies for this session */
  }
  applyTheme(themeName);
}

function storedTheme(key) {
  try {
    return localStorage.getItem(key);
  } catch (e) {
    return null;
  }
}

applyMode(storedTheme('luminahub-mode'));
applyTheme(storedTheme('luminahub-theme'));
const el = (tag, cls, text) => {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text != null) n.textContent = text;
  return n;
};

function initials(app) {
  if (app.glyph) return app.glyph.slice(0, 2);
  return app.name.slice(0, 2);
}

// Real icon artwork from the machine's own icon theme, with the letter tile as the fallback.
function paintIcon(node, app) {
  node.textContent = '';
  node.classList.remove('has-icon');
  node.style.background = `linear-gradient(145deg, ${app.color}, ${shade(app.color, -32)})`;
  const img = el('img', 'icon-img');
  img.alt = '';
  img.loading = 'lazy';
  img.decoding = 'async';
  img.addEventListener('load', () => node.classList.add('has-icon'));
  img.addEventListener('error', () => img.remove());
  img.src = '/api/icon?id=' + encodeURIComponent(app.id);
  node.appendChild(img);
  node.appendChild(el('span', 'icon-letters', initials(app)));
  return node;
}

function iconNode(app, big) {
  return paintIcon(el('div', 'icon' + (big ? ' big' : '')), app);
}

function shade(hex, amount) {
  const m = hex.replace('#', '');
  if (m.length !== 6) return hex;
  const num = parseInt(m, 16);
  const clamp = (v) => Math.max(0, Math.min(255, v));
  const r = clamp((num >> 16) + amount);
  const g = clamp(((num >> 8) & 0xff) + amount);
  const b = clamp((num & 0xff) + amount);
  return `rgb(${r}, ${g}, ${b})`;
}

// ------------------------------------------------------------------ sources

function sourcesOf(app) {
  return app.sources || [];
}

function chosenSource(app) {
  const list = sourcesOf(app);
  const saved = state.pick[app.id];
  if (saved && list.some((s) => s.id === saved && (s.available || s.setup))) return saved;
  const pref = state.settings.default_source || 'auto';
  if (pref === 'repo') {
    const repo = list.find((s) => s.id === 'repo' && s.available);
    if (repo) return 'repo';
  }
  if (pref === 'flatpak') {
    const flatpak = list.find((s) => s.id === 'flatpak' && (s.available || s.setup));
    if (flatpak) return 'flatpak';
  }
  if (app.default_source) return app.default_source;
  const any = list.find((s) => s.available);
  return any ? any.id : list[0] ? list[0].id : 'auto';
}

function renderSourcePicker(app) {
  const wrap = $('d-sources');
  wrap.textContent = '';
  const list = sourcesOf(app);
  const pick = chosenSource(app);

  for (const src of list) {
    // An unavailable source stays clickable when Lumina Hub can set it up first.
    const selectable = src.available || src.setup;
    const btn = el('button', 'source' + (src.id === pick ? ' active' : '') + (selectable ? '' : ' off'));
    btn.disabled = !selectable;

    const top = el('div', 'source-top');
    top.appendChild(el('span', 'source-name', src.label));
    if (src.installed) top.appendChild(el('span', 'source-tag installed', 'installed'));
    else if (!src.available) top.appendChild(el('span', 'source-tag off', 'not available'));
    btn.appendChild(top);
    btn.appendChild(el('div', 'source-detail', src.detail || '—'));
    if (src.available && src.needs_password) {
      btn.appendChild(el('div', 'source-note', 'password is asked in a terminal window'));
    }
    if (!src.available && src.reason) {
      btn.appendChild(el('div', 'source-note', src.reason));
    }
    btn.addEventListener('click', () => {
      state.pick[app.id] = src.id;
      renderSourcePicker(app);
      renderDetailActions(app, $('d-actions'));
    });
    wrap.appendChild(btn);
  }

  const picked = list.find((s) => s.id === pick);
  const hint = $('d-source-hint');
  hint.textContent = '';
  if (picked && picked.command) {
    hint.appendChild(el('span', null, picked.installed ? 'Already installed. Remove it with: ' : 'Or copy this command: '));
    hint.appendChild(el('code', null, picked.command));
    const copy = el('button', 'btn btn-ghost btn-mini', 'Copy');
    copy.addEventListener('click', async () => {
      try {
        await navigator.clipboard.writeText(picked.command);
        toast('Command copied.', 'ok');
      } catch (e) {
        toast('Select the command and copy it by hand.', '');
      }
    });
    hint.appendChild(copy);
  } else if (picked && picked.reason) {
    hint.appendChild(el('span', null, picked.reason));
  }
}

// ------------------------------------------------------------------ helpers

const PREF_LABELS = { auto: 'Repository first', repo: 'Repository only', flatpak: 'Flatpak' };

async function postJson(url, body) {
  const res = await fetch(url, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body || {}),
  });
  let data = {};
  try {
    data = await res.json();
  } catch (e) {
    data = {};
  }
  return { ok: res.ok, data };
}

function copyCommand(command) {
  if (!command) return;
  try {
    navigator.clipboard.writeText(command);
    toast('The exact command was copied to your clipboard.', '');
  } catch (e) {
    toast('Copy this command by hand: ' + command, '');
  }
}

function updatePrefPill() {
  const pref = state.settings.default_source || 'auto';
  const label = PREF_LABELS[pref] || PREF_LABELS.auto;
  $('pref-text').textContent = label;
  $('pref-pill').title = 'Preferred install source: ' + label + ' — click to change';
}

// ------------------------------------------------------------------ repository search

function scheduleRepoSearch() {
  clearTimeout(state.searchTimer);
  const q = state.q.trim();
  if (state.cat === '__installed' || state.cat === '__updates' || state.cat === '__craft' || q.length < 2) {
    state.repoResults = [];
    state.repoError = '';
    const section = $('repo-section');
    if (section) section.hidden = true;
    return;
  }
  const section = $('repo-section');
  if (section) section.hidden = false;
  $('repo-sub').textContent = 'Asking ' + ((state.env && state.env.pm_label) || 'your package manager') + ' for “' + q + '”…';
  $('repo-count').textContent = '';
  const seq = ++state.searchSeq;
  state.searchTimer = setTimeout(() => loadRepoSearch(q, seq), 480);
}

async function loadRepoSearch(q, seq) {
  try {
    const res = await fetch('/api/search?q=' + encodeURIComponent(q));
    const data = await res.json();
    if (seq !== state.searchSeq) return;
    state.repoResults = data.packages || [];
    state.repoError = data.error || '';
    renderRepoResults(q, data.elapsed_ms);
  } catch (e) {
    if (seq !== state.searchSeq) return;
    state.repoResults = [];
    state.repoError = 'Could not reach the package manager. Is Lumina Hub still running?';
    renderRepoResults(q);
  }
}

function renderRepoResults(q, elapsed) {
  if (state.q.trim().length < 2 || state.cat === '__installed') return;
  const wrap = $('repo-results');
  wrap.textContent = '';
  const list = state.repoResults;
  $('repo-section').hidden = false;
  $('repo-count').textContent = list.length ? `${list.length} package${list.length === 1 ? '' : 's'}` : '';
  const pm = (state.env && state.env.pm_label) || 'your repositories';
  if (state.repoError) {
    $('repo-sub').textContent = state.repoError;
    return;
  }
  const refresh = {
    apt: 'sudo apt update',
    dnf: 'sudo dnf makecache',
    zypper: 'sudo zypper refresh',
    pacman: 'sudo pacman -Sy',
  }[state.env && state.env.pm];
  $('repo-sub').textContent = list.length
    ? `From ${pm} for “${q}”. The package manager adds its dependencies automatically.` +
      (elapsed ? `  (${(elapsed / 1000).toFixed(1)} s)` : '')
    : `Nothing in ${pm} matches “${q}”. Try a shorter name, like “gimp” or “python”.` +
      (refresh ? ` If this is the first search, refresh the lists once with “${refresh}”.` : '');

  for (const pkg of list) {
    const row = el('div', 'pkg-row');
    row.appendChild(el('div', 'pkg-icon', pkg.name.slice(0, 2)));
    const body = el('div', 'pkg-body');
    const line = el('div', 'pkg-name');
    line.appendChild(el('span', null, pkg.name));
    if (pkg.version) line.appendChild(el('span', 'pkg-repo', pkg.version));
    if (pkg.repo) line.appendChild(el('span', 'pkg-repo', pkg.repo));
    body.appendChild(line);
    if (pkg.summary) body.appendChild(el('p', 'pkg-summary', pkg.summary));
    row.appendChild(body);

    const side = el('div', 'pkg-side');
    const job = state.pkgJobs[pkg.name];
    if (job && job.state === 'running') {
      side.appendChild(el('span', 'chip', job.percent ? job.percent + '%' : 'Working…'));
    } else if (pkg.installed) {
      side.appendChild(el('span', 'pill-installed', '✓ Installed'));
    } else {
      const btn = el('button', 'btn btn-soft btn-mini', 'Install');
      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        startPkgInstall(pkg.name, '');
      });
      side.appendChild(btn);
    }
    row.appendChild(side);
    row.addEventListener('click', () => openPkg(pkg));
    wrap.appendChild(row);
  }
}

// ------------------------------------------------------------------ package dialog

async function openPkg(pkg) {
  state.pkg = pkg;
  state.pkgRepo = '';
  state.pkgDeps = null;
  state.pkgDepsLoading = true;
  $('p-icon').textContent = pkg.name.slice(0, 2);
  $('p-name').textContent = pkg.name;
  $('p-summary').textContent = pkg.summary || 'A package from your repositories';
  renderPkgMeta();
  renderPkgRepos();
  renderPkgActions();
  renderPkgDeps();
  renderPkgJob();
  const dlg = $('pkg');
  if (!dlg.open) dlg.showModal();
  if (!state.repos.length) await loadRepos();
  if (state.pkg && state.pkg.name === pkg.name) {
    renderPkgRepos();
    renderPkgActions();
  }
  fetchDeps(pkg.name);
}

function renderPkgMeta() {
  const meta = $('p-meta');
  meta.textContent = '';
  if (!state.pkg) return;
  if (state.pkg.repo) meta.appendChild(el('span', 'chip', state.pkg.repo));
  if (state.pkg.version) meta.appendChild(el('span', 'chip', state.pkg.version));
  meta.appendChild(el('span', 'chip', state.pkg.installed ? 'Installed' : 'Not installed'));
}

function enabledRepos() {
  return state.repos.filter((r) => r.enabled);
}

function renderPkgRepos() {
  const wrap = $('p-repos');
  wrap.textContent = '';
  if (!state.pkg) return;
  const canRestrict = state.env && state.env.pm === 'dnf';
  const options = [{ id: '', label: 'Any enabled repository', detail: (state.env && state.env.pm_label) || '' }];
  if (canRestrict) {
    for (const repo of enabledRepos().slice(0, 6)) {
      options.push({ id: repo.id, label: repo.name || repo.id, detail: repo.id });
    }
  }
  for (const option of options) {
    const btn = el('button', 'source' + (state.pkgRepo === option.id ? ' active' : ''));
    const top = el('div', 'source-top');
    top.appendChild(el('span', 'source-name', option.label));
    btn.appendChild(top);
    btn.appendChild(el('div', 'source-detail', option.detail || '—'));
    btn.addEventListener('click', () => {
      state.pkgRepo = option.id;
      renderPkgRepos();
      renderPkgActions();
    });
    wrap.appendChild(btn);
  }
  $('p-hint').textContent = state.pkgRepo
    ? `Only from “${state.pkgRepo}”. If a dependency lives elsewhere, choose “Any enabled repository”.`
    : 'Any enabled repository works; dependencies are installed with the package.';
}

function renderPkgActions() {
  const actions = $('p-actions');
  actions.textContent = '';
  if (!state.pkg) return;
  const name = state.pkg.name;
  const job = state.pkgJobs[name];
  if (job && job.state === 'running') {
    actions.appendChild(el('span', 'chip', job.message || 'Working…'));
    return;
  }
  const installed = state.pkg.installed || (job && job.state === 'done' && job.action === 'install');
  if (installed) {
    const remove = el('button', 'btn btn-ghost', 'Remove');
    remove.addEventListener('click', () => removePkg(name));
    actions.appendChild(remove);
    actions.appendChild(el('span', 'chip accent', 'Installed'));
    return;
  }
  const btn = el('button', 'btn btn-primary', job && job.state === 'failed' ? 'Try again' : 'Install with dependencies');
  btn.addEventListener('click', () => startPkgInstall(name, state.pkgRepo));
  actions.appendChild(btn);

  const copy = el('button', 'btn btn-soft', 'Copy command');
  copy.addEventListener('click', () => {
    const pm = (state.env && state.env.pm) || 'dnf';
    const base = { dnf: 'dnf install -y', zypper: 'zypper install', apt: 'apt-get install -y', pacman: 'pacman -S', apk: 'apk add' }[pm] || (pm + ' install');
    const repo = state.pkgRepo && pm === 'dnf' ? `--repo=${state.pkgRepo} ` : '';
    copyCommand(`sudo ${base} ${repo}${name}`);
  });
  actions.appendChild(copy);
}

function renderPkgDeps() {
  const box = $('p-deps');
  box.textContent = '';
  if (!state.pkg) return;
  if (state.pkgDepsLoading) {
    box.textContent = 'Looking up the dependencies…';
    return;
  }
  const deps = (state.pkgDeps && state.pkgDeps.packages) || [];
  if (deps.length) {
    const line = el('div');
    line.appendChild(el('strong', null, `Also installs ${deps.length} dependenc${deps.length === 1 ? 'y' : 'ies'}: `));
    line.appendChild(el('span', null, deps.slice(0, 24).join(', ') + (deps.length > 24 ? ' …' : '')));
    box.appendChild(line);
  } else {
    box.textContent = (state.pkgDeps && state.pkgDeps.note) || 'Dependencies are installed automatically by your package manager.';
  }
}

async function fetchDeps(name) {
  try {
    const res = await fetch('/api/deps?name=' + encodeURIComponent(name));
    const data = await res.json();
    if (!state.pkg || state.pkg.name !== name) return;
    state.pkgDeps = data;
  } catch (e) {
    if (!state.pkg || state.pkg.name !== name) return;
    state.pkgDeps = { packages: [], note: 'Dependencies are installed automatically by your package manager.' };
  }
  state.pkgDepsLoading = false;
  renderPkgDeps();
}

function renderPkgJob() {
  const panel = $('p-job');
  const job = state.pkg ? state.pkgJobs[state.pkg.name] : null;
  if (!job) {
    panel.hidden = true;
    return;
  }
  panel.hidden = false;
  $('p-job-msg').textContent = job.message || (job.state === 'running' ? 'Working…' : job.state);
  $('p-job-pct').textContent = job.percent ? `${job.percent}%` : '';
  const bar = $('p-job-bar');
  bar.classList.remove('indeterminate');
  bar.style.background = '';
  if (job.state === 'done') {
    bar.style.width = '100%';
  } else if (job.percent > 0) {
    bar.style.width = job.percent + '%';
  } else if (job.state === 'running') {
    bar.style.width = '40%';
    bar.classList.add('indeterminate');
  } else {
    bar.style.width = '100%';
    bar.style.background = 'var(--danger)';
  }
  const log = $('p-log');
  log.textContent = (job.lines || []).slice(-40).join('\n');
  log.scrollTop = log.scrollHeight;
}

async function startPkgInstall(name, repo) {
  const { ok, data } = await postJson('/api/install-pkg', { name, repo: repo || '' });
  if (!ok) {
    toast(data.error || 'Could not start the install.', 'err');
    if (data.command) copyCommand(data.command);
    return;
  }
  handlePkgResult(name, data, 'install');
}

async function removePkg(name) {
  const { ok, data } = await postJson('/api/remove-pkg', { name });
  if (!ok) {
    toast(data.error || 'Could not remove it.', 'err');
    if (data.command) copyCommand(data.command);
    return;
  }
  handlePkgResult(name, data, 'remove');
}

function handlePkgResult(name, data, action) {
  if (data.state === 'terminal') {
    toast(`Finish the ${action} in the ${data.terminal} window.`, 'ok');
    return;
  }
  if (data.state === 'manual') {
    copyCommand(data.command);
    return;
  }
  trackPkgJob(name, {
    id: data.id,
    action,
    state: 'running',
    percent: 0,
    message: data.message,
    lines: data.log || [],
  });
}

function trackPkgJob(name, job) {
  state.pkgJobs[name] = job;
  if (state.pkg && state.pkg.name === name) {
    renderPkgActions();
    renderPkgJob();
  }
  renderRepoResults(state.q.trim());

  const tick = async () => {
    if (!job.id) return;
    try {
      const res = await fetch('/api/job/' + job.id);
      if (res.ok) {
        const data = await res.json();
        job.state = data.state;
        job.percent = data.percent;
        job.message = data.message;
        job.lines = data.log || [];
      }
    } catch (e) {
      /* transient, keep polling */
    }
    if (state.pkg && state.pkg.name === name) {
      renderPkgActions();
      renderPkgJob();
    }
    if (job.state === 'running') {
      setTimeout(tick, 700);
      return;
    }
    renderRepoResults(state.q.trim());
    if (job.state === 'done') {
      toast(`${name} ${job.action === 'remove' ? 'removed' : 'installed'}.`, 'ok');
      if (state.pkg && state.pkg.name === name) state.pkg.installed = job.action === 'install';
      await refresh();
      const seq = ++state.searchSeq;
      if (state.q.trim().length >= 2) loadRepoSearch(state.q.trim(), seq);
      if (state.pkg && state.pkg.name === name) {
        renderPkgMeta();
        renderPkgActions();
      }
    } else {
      toast(`${name}: the package manager reported an error.`, 'err');
    }
  };
  setTimeout(tick, 500);
}

// ------------------------------------------------------------------ settings

async function openSettings() {
  const dlg = $('settings');
  if (!dlg.open) dlg.showModal();
  $('settings-env').textContent = state.env
    ? `${state.env.distro} · ${state.env.pm_label} · ${state.env.flatpak_remote ? 'Flathub ready' : state.env.flatpak ? 'Flatpak without Flathub' : 'no Flatpak'}`
    : '';
  $('apt-fields').hidden = !(state.env && state.env.pm === 'apt');
  renderPrefButtons();
  await loadRepos();
}

function renderPrefButtons() {
  const pref = state.settings.default_source || 'auto';
  document.querySelectorAll('#pref-source button').forEach((b) => {
    b.classList.toggle('active', b.dataset.pref === pref);
  });
}

async function setPref(value) {
  const { ok, data } = await postJson('/api/settings', { default_source: value });
  if (!ok) {
    toast(data.error || 'Could not save the setting.', 'err');
    return;
  }
  state.settings = data;
  renderPrefButtons();
  updatePrefPill();
  renderGrid();
  if (state.current) {
    const fresh = state.apps.find((a) => a.id === state.current.id);
    if (fresh && $('detail').open) openDetail(fresh);
  }
  toast('Preferred source: ' + (PREF_LABELS[value] || value), 'ok');
}

async function loadRepos() {
  try {
    const res = await fetch('/api/repos');
    const data = await res.json();
    state.repos = data.repos || [];
    if (data.settings) {
      state.settings = data.settings;
      renderPrefButtons();
      updatePrefPill();
    }
    if (data.env) state.env = data.env;
    renderRepos();
  } catch (e) {
    $('repo-manage').textContent = 'Could not read the repository list. Is Lumina Hub still running?';
  }
}

function renderRepos() {
  const wrap = $('repo-manage');
  wrap.textContent = '';
  const repos = state.repos;
  $('repo-summary').textContent = repos.length
    ? `${repos.filter((r) => r.enabled).length} of ${repos.length} enabled`
    : '';
  $('repo-manage-hint').textContent = 'Changes ask for your password once, then apply immediately. Adding a repository creates its own file, so nothing else is touched.';
  if (!repos.length) {
    wrap.appendChild(el('p', 'hint', 'No repositories were found in the usual configuration files.'));
    return;
  }
  for (const repo of repos) {
    const item = el('div', 'repo-item' + (repo.enabled ? '' : ' off'));
    const main = el('div', 'repo-item-main');
    const name = el('div', 'repo-item-name');
    name.appendChild(el('span', null, repo.name || repo.id));
    name.appendChild(el('span', 'state-tag' + (repo.enabled ? ' on' : ''), repo.enabled ? 'enabled' : 'disabled'));
    main.appendChild(name);
    main.appendChild(el('div', 'repo-item-id', repo.id));
    if (repo.url) main.appendChild(el('div', 'repo-item-url', repo.url));
    if (repo.note) main.appendChild(el('div', 'repo-item-url', repo.note));
    item.appendChild(main);

    const actions = el('div', 'repo-item-actions');
    if (repo.can_toggle) {
      const toggle = el('button', 'btn btn-ghost btn-mini', repo.enabled ? 'Disable' : 'Enable');
      toggle.addEventListener('click', () => repoAction(repo, repo.enabled ? 'disable' : 'enable'));
      actions.appendChild(toggle);
    }
    if (repo.can_remove) {
      const remove = el('button', 'btn btn-ghost btn-mini', 'Remove');
      remove.addEventListener('click', () => repoAction(repo, 'remove'));
      actions.appendChild(remove);
    }
    item.appendChild(actions);
    wrap.appendChild(item);
  }
}

async function repoAction(repo, action) {
  const label = repo.name || repo.id;
  if (action === 'remove' && !confirm(`Remove the repository “${label}” from this computer?`)) return;
  toast(`${action === 'remove' ? 'Removing' : action === 'enable' ? 'Enabling' : 'Disabling'} ${label}…`, '');
  const { ok, data } = await postJson('/api/repos/action', { file: repo.file, id: repo.id, action });
  if (!ok) {
    toast(data.error || 'Could not change that repository.', 'err');
    return;
  }
  await handlePrivileged(data, async () => {
    await loadRepos();
    await refresh();
    if (state.q.trim().length >= 2) loadRepoSearch(state.q.trim(), ++state.searchSeq);
  });
}

async function addRepo() {
  const payload = {
    name: $('r-name').value,
    url: $('r-url').value,
    key: $('r-key').value,
    suite: $('r-suite').value,
    components: $('r-comps').value,
  };
  $('r-add-hint').textContent = 'Working…';
  const { ok, data } = await postJson('/api/repos/add', payload);
  if (!ok) {
    $('r-add-hint').textContent = data.error || 'Could not add the repository.';
    return;
  }
  $('r-add-hint').textContent = 'Saved ' + (data.path || 'the repository') + '.';
  ['r-name', 'r-url', 'r-key', 'r-suite', 'r-comps'].forEach((id) => {
    $(id).value = '';
  });
  await handlePrivileged(data, async () => {
    toast('Repository added.', 'ok');
    await loadRepos();
    await refresh();
  });
}

async function handlePrivileged(data, after) {
  const result = data.result || data;
  if (result.state === 'job' && result.job) {
    pollPrivileged(result.job, after);
  } else if (result.state === 'terminal') {
    toast(`Finish it in the ${result.terminal} window, then reopen Settings.`, 'ok');
    if (result.command) copyCommand(result.command);
  } else if (result.state === 'manual') {
    copyCommand(result.command);
  } else if (after) {
    await after();
  }
}

async function pollPrivileged(job, after) {
  try {
    const res = await fetch('/api/job/' + job.id);
    if (res.ok) {
      const data = await res.json();
      if (data.state === 'running') {
        setTimeout(() => pollPrivileged(job, after), 800);
        return;
      }
      if (data.state === 'done') toast('Saved.', 'ok');
      else toast('The system reported an error. Check the repository file, then reopen Settings.', 'err');
    }
  } catch (e) {
    setTimeout(() => pollPrivileged(job, after), 1200);
    return;
  }
  if (after) await after();
}

// ------------------------------------------------------------------ updates

function updateForApp(app) {
  const items = state.updates.items || [];
  if (!app.installed || !items.length) return null;
  for (const src of sourcesOf(app)) {
    if (!src.installed || !src.detail) continue;
    const kind = src.id === 'flatpak' ? 'flatpak' : 'repo';
    const target = src.detail.toLowerCase();
    const hit = items.find((u) => (u.kind || 'repo') === kind && u.name.toLowerCase() === target);
    if (hit) return hit;
  }
  return null;
}

function updateKey(item) {
  return (item.kind || 'repo') + ':' + item.name;
}

async function loadUpdates(force) {
  if (state.updates.loading) return;
  state.updates.loading = true;
  renderUpdatesBadge();
  if (state.cat === '__updates') renderUpdates();
  try {
    const res = await fetch('/api/updates' + (force ? '?refresh=1' : ''));
    const data = await res.json();
    state.updates.items = data.items || [];
    state.updates.error = data.error || '';
    state.updates.at = data.checked || 0;
  } catch (e) {
    state.updates.error = 'Could not reach the package manager. Is Lumina Hub still running?';
  }
  state.updates.loading = false;
  renderUpdatesBadge();
  renderGrid();
  if (state.current) {
    const fresh = state.apps.find((a) => a.id === state.current.id);
    if (fresh && $('detail').open) openDetail(fresh);
  }
}

function renderUpdatesBadge() {
  const badge = $('updates-badge');
  if (!badge) return;
  const count = (state.updates.items || []).length;
  if (state.updates.loading && !count) {
    badge.textContent = '…';
    badge.hidden = false;
    return;
  }
  badge.textContent = String(count);
  badge.hidden = count === 0;
}

function renderUpdates() {
  const wrap = $('updates-list');
  if (!wrap) return;
  wrap.textContent = '';
  const st = state.updates;
  const items = st.items || [];
  const pm = (state.env && state.env.pm_label) || 'your package manager';
  $('updates-count').textContent = items.length
    ? `${items.length} update${items.length === 1 ? '' : 's'} ready`
    : '';
  $('update-all').disabled = !items.length;
  renderUpdateJob();

  if (!items.length) {
    const box = el('div', 'empty');
    box.appendChild(el('div', 'empty-icon', st.loading ? '⏳' : st.error ? '⚠️' : '✓'));
    box.appendChild(
      el('h3', null, st.loading ? 'Checking for updates…' : st.error ? 'Could not check for updates' : 'Everything is up to date')
    );
    box.appendChild(
      el(
        'p',
        null,
        st.error ||
          (st.loading
            ? `Asking ${pm} what has changed.`
            : `Nothing to install right now. ${pm} and Flatpak were both checked.`)
      )
    );
    wrap.appendChild(box);
    $('updates-hint').textContent = '';
    return;
  }

  $('updates-hint').textContent = `From ${pm} and Flatpak. Updating asks for your password the same way installing does.`;
  for (const item of items) {
    const row = el('div', 'pkg-row');
    row.appendChild(el('div', 'pkg-icon', item.name.slice(0, 2)));
    const body = el('div', 'pkg-body');
    const line = el('div', 'pkg-name');
    line.appendChild(el('span', null, item.name));
    line.appendChild(el('span', 'pkg-repo', item.kind === 'flatpak' ? 'Flatpak' : item.source || 'repository'));
    body.appendChild(line);
    const detail = item.current ? `${item.current} → ${item.version}` : `New version ${item.version}`;
    body.appendChild(el('p', 'pkg-summary', detail));
    row.appendChild(body);

    const side = el('div', 'pkg-side');
    const job = state.updateJobs[updateKey(item)];
    if (job && job.state === 'running') {
      side.appendChild(el('span', 'chip', job.percent ? job.percent + '%' : 'Updating…'));
    } else {
      const btn = el('button', 'btn btn-soft btn-mini', 'Update');
      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        startUpdate(item);
      });
      side.appendChild(btn);
    }
    row.appendChild(side);
    wrap.appendChild(row);
  }
}

function renderUpdateJob() {
  const panel = $('u-job');
  if (!panel) return;
  const jobs = Object.values(state.updateJobs).filter((j) => j);
  const job = jobs.find((j) => j.state === 'running') || jobs[jobs.length - 1];
  if (!job) {
    panel.hidden = true;
    return;
  }
  panel.hidden = false;
  $('u-job-msg').textContent = job.message || (job.state === 'running' ? 'Updating…' : job.state);
  $('u-job-pct').textContent = job.percent ? `${job.percent}%` : '';
  const bar = $('u-job-bar');
  bar.classList.remove('indeterminate');
  bar.style.background = '';
  if (job.state === 'done') {
    bar.style.width = '100%';
  } else if (job.state === 'running') {
    bar.style.width = job.percent > 0 ? job.percent + '%' : '40%';
    if (!job.percent) bar.classList.add('indeterminate');
  } else {
    bar.style.width = '100%';
    bar.style.background = 'var(--danger)';
  }
  const log = $('u-log');
  log.textContent = (job.lines || []).slice(-40).join('\n');
  log.scrollTop = log.scrollHeight;
}

async function startUpdate(item) {
  const name = item ? item.name : '';
  const kind = item && item.kind === 'flatpak' ? 'flatpak' : 'repo';
  const key = item ? updateKey(item) : '__all';
  const { ok, data } = await postJson('/api/updates/apply', { name, kind });
  if (!ok) {
    toast(data.error || 'Could not start the update.', 'err');
    if (data.command) copyCommand(data.command);
    return;
  }
  if (data.state === 'terminal') {
    toast(`Finish the update in the ${data.terminal} window, then press Check again.`, 'ok');
    return;
  }
  if (!data.id) {
    if (data.command) copyCommand(data.command);
    return;
  }
  state.updateJobs[key] = {
    id: data.id,
    name: item ? item.name : 'All updates',
    state: 'running',
    percent: 0,
    message: data.message,
    lines: data.log || [],
  };
  toast(item ? `Updating ${item.name}…` : 'Updating everything…', '');
  pollUpdate(key);
  renderUpdates();
  renderGrid();
}

function pollUpdate(key) {
  const job = state.updateJobs[key];
  if (!job || !job.id) return;
  setTimeout(async () => {
    try {
      const res = await fetch('/api/job/' + job.id);
      if (res.ok) {
        const data = await res.json();
        job.state = data.state;
        job.percent = data.percent;
        job.message = data.message;
        job.lines = data.log || [];
      }
    } catch (e) {
      /* transient, keep polling */
    }
    if (job.state === 'running') {
      renderUpdates();
      pollUpdate(key);
      return;
    }
    if (job.state === 'done') {
      toast('Updates finished.', 'ok');
      await loadUpdates(true);
      await refresh();
    } else {
      toast('The package manager reported an error. Check the log.', 'err');
      renderUpdates();
    }
  }, 800);
}

// ------------------------------------------------------------------ craft apps

function craftFilter() {
  return state.craft.filter || 'all';
}

async function loadCraft(force) {
  const st = state.craft;
  if (st.loading) return;
  st.loading = true;
  renderCraft();
  try {
    const res = await fetch('/api/craft' + (force ? '?refresh=1' : ''));
    const data = await res.json();
    st.apps = data.apps || [];
    st.error = data.error || '';
    st.at = data.checked || 0;
  } catch (e) {
    st.error = 'Could not read the Craft catalogue. Is Lumina Hub still running?';
  }
  st.loading = false;
  renderCraft();
  renderCraftBadge();
}

function renderCraftBadge() {
  const badge = $('craft-badge');
  if (!badge) return;
  const count = state.craft.apps.filter((a) => a.update).length;
  badge.textContent = String(count);
  badge.hidden = count === 0;
}

function visibleCraft() {
  const list = state.craft.apps;
  const filter = craftFilter();
  if (filter === 'installed') return list.filter((a) => a.installed);
  if (filter === 'updates') return list.filter((a) => a.update);
  return list;
}

function craftIcon(app) {
  const node = el('div', 'icon');
  const color = app.color || '#5b7cfa';
  node.style.background = `linear-gradient(145deg, ${color}, ${shade(color, -34)})`;
  node.appendChild(el('span', 'icon-letters', (app.name || '?').slice(0, 2)));
  if (app.icon) {
    const img = el('img', 'icon-img');
    img.alt = '';
    // Eager, because the tile hides the picture until it arrives: a lazy image inside a
    // hidden box is never considered worth fetching.
    img.loading = 'eager';
    img.decoding = 'async';
    img.addEventListener('load', () => node.classList.add('has-icon'));
    img.addEventListener('error', () => img.remove());
    // The store fetches and keeps the artwork, so the window draws it offline too.
    img.src = '/api/craft/icon?id=' + encodeURIComponent(app.id);
    node.appendChild(img);
  }
  return node;
}

function craftCard(app) {
  const card = el('article', 'card craft-card');
  const top = el('div', 'card-top');
  top.appendChild(craftIcon(app));

  const body = el('div', 'card-body');
  const titleRow = el('div', 'title-row');
  titleRow.appendChild(el('h3', null, app.name));
  if (app.update) titleRow.appendChild(el('span', 'card-flag', 'Update'));
  body.appendChild(titleRow);
  body.appendChild(el('p', 'tag', app.tagline));

  const meta = el('div', 'craft-meta');
  meta.appendChild(el('span', 'chip', 'v' + app.version));
  if (app.installed && app.installed_version && app.installed_version !== app.version) {
    meta.appendChild(el('span', 'chip', 'you have ' + app.installed_version));
  }
  body.appendChild(meta);
  top.appendChild(body);
  card.appendChild(top);

  const foot = el('div', 'card-foot');
  const left = el('div', 'card-meta');
  left.appendChild(el('span', 'src', app.publisher || 'ArtCraft'));
  foot.appendChild(left);

  const job = state.craft.jobs[app.id];
  if (job && job.state === 'running') {
    foot.appendChild(el('span', 'chip', job.percent ? job.percent + '%' : 'Working…'));
  } else if (app.installed && !app.update) {
    foot.appendChild(el('span', 'pill-installed', '✓ Installed'));
  } else {
    const btn = el('button', 'btn btn-primary btn-mini', app.installed ? 'Update' : 'Install');
    if (!app.available) {
      btn.textContent = 'Unavailable';
      btn.className = 'btn btn-ghost btn-mini';
      btn.disabled = true;
      btn.title = app.reason || '';
    } else {
      if (app.needs_password) btn.title = 'Your system asks for the password in a terminal window';
      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        startCraft(app);
      });
    }
    foot.appendChild(btn);
  }
  card.appendChild(foot);

  card.addEventListener('click', () => {
    if (app.page) window.open(app.page, '_blank', 'noreferrer');
  });
  return card;
}

function renderCraft() {
  const st = state.craft;
  if (!$('craft-grid')) return;
  const list = visibleCraft();
  $('craft-installed-count').textContent = String(st.apps.filter((a) => a.installed).length);
  $('craft-update-count').textContent = String(st.apps.filter((a) => a.update).length);
  $('craft-note').textContent = st.apps.length
    ? `${st.apps.length} apps in the suite`
    : st.loading
      ? 'reading the catalogue…'
      : '';
  document.querySelectorAll('[data-craft-filter]').forEach((b) => {
    b.classList.toggle('active', b.dataset.craftFilter === craftFilter());
  });
  $('craft-hint').textContent = st.error
    ? st.error
    : st.apps.length
      ? 'Installed from the same signed release the Craft launcher uses, with its SHA-256 checked first.'
      : '';

  const grid = $('craft-grid');
  grid.textContent = '';
  for (const app of list) grid.appendChild(craftCard(app));

  const empty = $('craft-empty');
  if (!st.apps.length) {
    empty.hidden = false;
    empty.querySelector('h3').textContent = st.loading ? 'Reading the Craft catalogue…' : 'Craft apps are out of reach';
    empty.querySelector('p').textContent = st.loading
      ? 'One request lists the whole suite.'
      : st.error || 'Press “Refresh the catalogue” to try again.';
  } else if (!list.length) {
    empty.hidden = false;
    const updates = craftFilter() === 'updates';
    empty.querySelector('h3').textContent = updates ? 'Every Craft app is up to date' : 'Nothing installed yet';
    empty.querySelector('p').textContent = updates
      ? 'No newer release than the one on this computer.'
      : 'Pick an app above and it lands in your applications menu.';
  } else {
    empty.hidden = true;
  }
  renderCraftJob();
}

async function startCraft(app) {
  const { ok, data } = await postJson('/api/craft/install', { id: app.id });
  if (!ok) {
    toast(data.error || 'Could not start the install.', 'err');
    if (data.command) copyCommand(data.command);
    return;
  }
  if (data.state === 'terminal') {
    toast(`Finish the install in the ${data.terminal} window, then press Refresh.`, 'ok');
    return;
  }
  if (data.state === 'manual') {
    copyCommand(data.command);
    return;
  }
  const job = data.job || {};
  state.craft.jobs[app.id] = {
    id: job.id,
    state: 'running',
    percent: 0,
    message: job.message || 'Working…',
    lines: job.log || [],
  };
  toast(`${app.installed ? 'Updating' : 'Installing'} ${app.name}…`, '');
  renderCraft();
  pollCraft(app);
}

function pollCraft(app) {
  const job = state.craft.jobs[app.id];
  if (!job || !job.id) return;
  setTimeout(async () => {
    try {
      const res = await fetch('/api/job/' + job.id);
      if (res.ok) {
        const data = await res.json();
        job.state = data.state;
        job.percent = data.percent;
        job.message = data.message;
        job.lines = data.log || [];
      }
    } catch (e) {
      /* transient, keep polling */
    }
    if (job.state === 'running') {
      renderCraft();
      pollCraft(app);
      return;
    }
    if (job.state === 'done') {
      toast(`${app.name} is ready.`, 'ok');
      await loadCraft(true);
    } else {
      const reason = craftErrorLine(job.lines);
      toast(
        `${app.name}: the install stopped. ${reason || 'The log at the top of Craft apps has the details.'}`,
        'err'
      );
    }
    renderCraft();
  }, 800);
}

// The one line worth reading when a job stops: the last line that names a problem, or the last
// line there is. The whole log stays on screen above the cards.
function craftErrorLine(lines) {
  const clean = (lines || []).map((l) => (l || '').trim()).filter(Boolean);
  const cue = /(error|fail|denied|dismissed|cannot|can't|not found|no space|not signed|unable|conflict)/i;
  const pick = (line) => {
    const one = line.replace(/\s+/g, ' ');
    return one.length > 170 ? one.slice(0, 167) + '…' : one;
  };
  for (let i = clean.length - 1; i >= 0; i -= 1) {
    if (cue.test(clean[i])) return pick(clean[i]);
  }
  return clean.length ? pick(clean[clean.length - 1]) : '';
}

function renderCraftJob() {
  const panel = $('c-job');
  if (!panel) return;
  const jobs = Object.values(state.craft.jobs || {}).filter((j) => j && j.state);
  const job = jobs.find((j) => j.state === 'running') || jobs[jobs.length - 1];
  if (!job) {
    panel.hidden = true;
    return;
  }
  const wasHidden = panel.hidden;
  panel.hidden = false;
  $('c-job-msg').textContent = job.message || (job.state === 'running' ? 'Working…' : job.state);
  $('c-job-pct').textContent = job.percent ? job.percent + '%' : '';
  const bar = $('c-job-bar');
  bar.classList.remove('indeterminate');
  bar.style.background = '';
  if (job.state === 'done') {
    bar.style.width = '100%';
  } else if (job.percent > 0) {
    bar.style.width = job.percent + '%';
  } else if (job.state === 'running') {
    bar.style.width = '40%';
    bar.classList.add('indeterminate');
  } else {
    bar.style.width = '100%';
    bar.style.background = 'var(--danger)';
  }
  const log = $('c-log');
  log.textContent = (job.lines || []).slice(-40).join('\n');
  log.scrollTop = log.scrollHeight;
  // A job that starts while the person is reading cards further down should not be missed.
  if (wasHidden) panel.scrollIntoView({ block: 'nearest' });
}

// ------------------------------------------------------------------ rendering

function visibleApps() {
  const q = state.q.trim().toLowerCase();
  return state.apps.filter((a) => {
    if (state.cat === '__installed' && !a.installed) return false;
    if (state.cat !== '__all' && state.cat !== '__installed' && a.category !== state.cat) return false;
    if (!q) return true;
    return (
      a.name.toLowerCase().includes(q) ||
      a.tagline.toLowerCase().includes(q) ||
      a.category.toLowerCase().includes(q)
    );
  });
}

function renderSidebar() {
  const cats = $('cats');
  cats.textContent = '';
  for (const c of state.categories) {
    const b = el('button', 'nav-item', c);
    b.dataset.cat = c;
    b.addEventListener('click', () => setCategory(c));
    cats.appendChild(b);
  }
  document.querySelectorAll('[data-cat]').forEach((b) => {
    b.classList.toggle('active', b.dataset.cat === state.cat);
  });
}

function setCategory(cat) {
  state.cat = cat;
  renderSidebar();
  renderGrid();
  scheduleRepoSearch();
  if (cat === '__updates') loadUpdates(false);
  if (cat === '__craft') loadCraft(false);
}

function actionNode(app) {
  const job = state.jobs[app.id];
  const wrap = el('div');
  wrap.style.display = 'flex';
  wrap.style.alignItems = 'center';
  wrap.style.gap = '8px';

  if (job && job.state === 'running') {
    const box = el('div');
    box.style.flex = '1';
    const bar = el('div', 'bar');
    const fill = el('div', 'bar-fill');
    if (job.percent > 0) fill.style.width = job.percent + '%';
    else fill.classList.add('indeterminate');
    bar.appendChild(fill);
    box.appendChild(bar);
    box.appendChild(el('div', 'progress-label', job.percent > 0 ? `${job.percent}% · ${job.message}` : job.message));
    return box;
  }

  if (app.installed) {
    const upd = updateForApp(app);
    if (upd) {
      const btn = el('button', 'btn btn-primary btn-mini', 'Update');
      btn.title = `Update ${upd.name} to ${upd.version || 'the new version'}`;
      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        startUpdate(upd);
      });
      wrap.appendChild(btn);
      return wrap;
    }
    const pill = el('span', 'pill-installed');
    pill.textContent = '✓ Installed';
    wrap.appendChild(pill);
    return wrap;
  }

  const btn = el('button', 'btn btn-primary', job && job.state === 'failed' ? 'Retry' : 'Install');
  if (!app.available) {
    btn.textContent = 'Unavailable';
    btn.disabled = true;
    btn.className = 'btn btn-ghost';
  }
  btn.addEventListener('click', (e) => {
    e.stopPropagation();
    install(app);
  });
  wrap.appendChild(btn);
  return wrap;
}

function cardNode(app) {
  const card = el('article', 'card');
  card.dataset.id = app.id;
  card.addEventListener('click', () => openDetail(app));
  const top = el('div', 'card-top');
  top.appendChild(iconNode(app, false));
  const body = el('div', 'card-body');
  const h = el('h3', null, app.name);
  const tag = el('p', 'tag', app.tagline);
  const titleRow = el('div', 'title-row');
  titleRow.appendChild(h);
  // The pill in the footer already says "Installed"; the badge only has to speak up
  // when that footer has turned into an Update button.
  if (app.installed && updateForApp(app)) titleRow.appendChild(el('span', 'card-flag', 'Installed'));
  body.appendChild(titleRow);
  body.appendChild(tag);
  top.appendChild(body);
  card.appendChild(top);

  const job = state.jobs[app.id];
  if (job && job.state === 'running') {
    const bar = el('div', 'bar');
    const fill = el('div', 'bar-fill');
    if (job.percent > 0) fill.style.width = job.percent + '%';
    else fill.classList.add('indeterminate');
    bar.appendChild(fill);
    card.appendChild(bar);
  }

  const foot = el('div', 'card-foot');
  const meta = el('div', 'card-meta');
  meta.appendChild(el('span', 'src', app.source));
  if (app.size_label) {
    meta.appendChild(el('span', 'sep', '·'));
    meta.appendChild(el('span', 'size', app.size_label));
  }
  foot.appendChild(meta);
  foot.appendChild(actionNode(app));
  card.appendChild(foot);
  return card;
}

function renderGrid() {
  const isUpdates = state.cat === '__updates';
  const isCraft = state.cat === '__craft';
  $('discover').hidden = isUpdates || isCraft;
  $('updates-view').hidden = !isUpdates;
  $('craft-view').hidden = !isCraft;
  if (isUpdates) {
    $('repo-section').hidden = true;
    $('hero').hidden = true;
    renderUpdates();
    return;
  }
  if (isCraft) {
    $('repo-section').hidden = true;
    $('hero').hidden = true;
    renderCraft();
    return;
  }
  const list = visibleApps();
  const grid = $('grid');
  grid.textContent = '';
  const frag = document.createDocumentFragment();
  for (const app of list) frag.appendChild(cardNode(app));
  grid.appendChild(frag);
  $('empty').hidden = list.length > 0;
  $('result-count').textContent = list.length ? `${list.length} app${list.length === 1 ? '' : 's'}` : '';
  const titles = { __all: 'Top picks', __installed: 'Installed on this computer' };
  $('section-title').textContent = titles[state.cat] || state.cat;
  renderHero();
}

function renderHero() {
  const hero = $('hero');
  hero.textContent = '';
  if (state.cat !== '__all' || state.q.trim()) {
    hero.hidden = true;
    return;
  }
  hero.hidden = false;
  const featured = state.apps.filter((a) => a.featured);
  const lead = featured[0] || state.apps[0];
  if (!lead) return;

  const spot = el('div', 'spotlight');
  const glow = el('div', 'glow');
  glow.style.background = lead.color;
  spot.appendChild(glow);
  spot.appendChild(iconNode(lead, true));
  spot.appendChild(el('h2', null, lead.name));
  spot.appendChild(el('p', null, lead.tagline));
  const cta = el('button', 'cta', lead.installed ? 'Open app' : 'Get it now');
  if (lead.installed) cta.classList.add('ghost');
  cta.addEventListener('click', (e) => {
    e.stopPropagation();
    lead.installed ? openDetail(lead) : install(lead);
  });
  spot.appendChild(cta);
  spot.addEventListener('click', () => openDetail(lead));
  spot.style.background = `linear-gradient(135deg, ${lead.color}66, var(--elevated) 72%)`;
  hero.appendChild(spot);

  const side = el('div', 'hero-side');
  for (const app of featured.slice(1, 3)) {
    const mini = el('div', 'mini');
    mini.appendChild(iconNode(app, false));
    const t = el('div', 't');
    t.appendChild(el('h3', null, app.name));
    t.appendChild(el('p', null, app.tagline));
    t.appendChild(el('span', null, app.installed ? 'Installed' : 'Free · ' + app.source));
    mini.appendChild(t);
    mini.addEventListener('click', () => openDetail(app));
    side.appendChild(mini);
  }
  hero.appendChild(side);
}

// ------------------------------------------------------------------ detail

function openDetail(app) {
  state.current = app;
  paintIcon($('d-icon'), app);
  $('d-name').textContent = app.name;
  $('d-tagline').textContent = app.tagline;
  $('d-desc').textContent = app.description;

  const meta = $('d-meta');
  meta.textContent = '';
  meta.appendChild(el('span', 'chip', app.category));
  meta.appendChild(el('span', 'chip', app.installed ? 'Installed' : 'Ready to install'));
  if (app.size_label) meta.appendChild(el('span', 'chip', app.size_label + ' on disk'));

  renderSourcePicker(app);
  renderShots(app);
  renderDetailActions(app, $('d-actions'));

  const foot = $('d-foot');
  foot.textContent = '';
  if (app.homepage) {
    const a = el('a', null, 'Visit website →');
    a.href = app.homepage;
    a.target = '_blank';
    a.rel = 'noreferrer';
    foot.appendChild(a);
  }
  foot.appendChild(el('span', null, 'Installed through your system package manager'));

  renderDetailJob(app);
  const dlg = $('detail');
  if (!dlg.open) dlg.showModal();
}

// The real screenshots of the app, big at the top and switchable underneath.
function renderShots(app) {
  const box = $('d-shots');
  const main = $('d-shot-main');
  const thumbs = $('d-shot-thumbs');
  const list = app.shots || [];
  box.hidden = list.length === 0;
  thumbs.textContent = '';
  if (!list.length) {
    main.removeAttribute('src');
    main.alt = '';
    return;
  }
  main.src = '/shots/' + list[0];
  main.alt = `Screenshot of ${app.name}`;
  list.forEach((name, index) => {
    const thumb = el('button', 'shot-thumb' + (index === 0 ? ' active' : ''));
    thumb.type = 'button';
    thumb.title = `Screenshot ${index + 1}`;
    thumb.setAttribute('aria-label', `Screenshot ${index + 1} of ${app.name}`);
    const img = document.createElement('img');
    img.src = '/shots/' + name;
    img.alt = '';
    img.loading = 'lazy';
    thumb.appendChild(img);
    thumb.addEventListener('click', () => {
      main.src = '/shots/' + name;
      for (const other of thumbs.children) other.classList.remove('active');
      thumb.classList.add('active');
    });
    thumbs.appendChild(thumb);
  });
}

function renderDetailActions(app, actions) {
  actions.textContent = '';
  const job = state.jobs[app.id];
  if (job && job.state === 'running') {
    actions.appendChild(el('span', 'chip', job.message || 'Working…'));
    return;
  }
  if (app.installed) {
    const remove = el('button', 'btn btn-ghost', 'Remove');
    remove.addEventListener('click', () => removeApp(app));
    actions.appendChild(remove);
    const upd = updateForApp(app);
    if (upd) {
      const btn = el('button', 'btn btn-primary', 'Update to ' + (upd.version || 'the new version'));
      btn.addEventListener('click', () => startUpdate(upd));
      actions.appendChild(btn);
      actions.appendChild(el('span', 'chip accent', 'Update available'));
    } else {
      actions.appendChild(el('span', 'chip accent', 'Installed'));
    }
    return;
  }

  const pick = chosenSource(app);
  const info = sourcesOf(app).find((s) => s.id === pick);
  const btn = el('button', 'btn btn-primary', job && job.state === 'failed' ? 'Try again' : 'Install');
  if (!info || !info.available) {
    btn.textContent = 'Not available here';
    btn.className = 'btn btn-ghost';
    btn.disabled = true;
  }
  btn.addEventListener('click', () => install(app, pick));
  actions.appendChild(btn);

  if (info && info.needs_password) {
    const term = el('button', 'btn btn-soft', 'Install in a terminal');
    term.title = 'Opens a terminal window so your system can ask for the password';
    term.addEventListener('click', () => openTerminal(app, pick));
    actions.appendChild(term);
  }
  if (info && info.setup) {
    const setup = el('button', 'btn btn-soft', 'Set up Flatpak');
    setup.addEventListener('click', () => setupFlatpak(app));
    actions.appendChild(setup);
  }
}

function renderDetailJob(app) {
  const panel = $('d-job');
  const job = state.jobs[app.id];
  if (!job) {
    panel.hidden = true;
    return;
  }
  panel.hidden = false;
  $('d-job-msg').textContent = job.message || (job.state === 'running' ? 'Working…' : job.state);
  $('d-job-pct').textContent = job.percent ? `${job.percent}%` : '';
  const bar = $('d-job-bar');
  if (job.state === 'done') {
    bar.style.width = '100%';
    bar.style.background = '';
    bar.classList.remove('indeterminate');
  } else if (job.percent > 0) {
    bar.style.width = job.percent + '%';
    bar.style.background = '';
    bar.classList.remove('indeterminate');
  } else if (job.state === 'running') {
    bar.style.width = '40%';
    bar.style.background = '';
    bar.classList.add('indeterminate');
  } else {
    bar.style.width = '100%';
    bar.style.background = 'var(--danger)';
    bar.classList.remove('indeterminate');
  }
  const log = $('d-log');
  log.textContent = (job.lines || []).slice(-40).join('\n');
  log.scrollTop = log.scrollHeight;
}

// ------------------------------------------------------------------ actions

async function install(app, source) {
  await startJob(app, 'install', source);
}

async function removeApp(app) {
  await startJob(app, 'remove');
}

async function startJob(app, action, source) {
  try {
    const payload = { id: app.id };
    if (source) payload.source = source;
    const res = await fetch('/api/' + action, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
    });
    const data = await res.json();
    if (!res.ok) {
      state.jobs[app.id] = {
        state: 'failed',
        percent: 0,
        message: data.error || 'Could not start.',
        lines: data.command ? [data.command] : [],
        action,
      };
      toast(data.error || 'Could not start. Check the details.', 'err');
      renderGrid();
      if (state.current && state.current.id === app.id) {
        renderDetailActions(state.current, $('d-actions'));
        renderDetailJob(state.current);
      }
      return;
    }
    state.jobs[app.id] = {
      id: data.id,
      action,
      state: 'running',
      percent: 0,
      message: data.message,
      lines: data.log || [],
    };
    toast(`${action === 'install' ? 'Installing' : 'Removing'} ${app.name}…`, '');
    poll(app);
    renderGrid();
    if (state.current && state.current.id === app.id) {
      renderDetailActions(state.current, $('d-actions'));
      renderDetailJob(state.current);
    }
  } catch (e) {
    toast('Could not reach Lumina Hub. Is it still running?', 'err');
  }
}

async function openTerminal(app, source) {
  try {
    const res = await fetch('/api/terminal', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ id: app.id, source }),
    });
    const data = await res.json();
    if (!res.ok) {
      toast(data.error || 'Could not open a terminal.', 'err');
      return;
    }
    toast(`Finish the install in the ${data.terminal} window, then press Refresh.`, 'ok');
  } catch (e) {
    toast('Could not reach Lumina Hub.', 'err');
  }
}

async function setupFlatpak(app) {
  try {
    const res = await fetch('/api/setup-flatpak', { method: 'POST' });
    const data = await res.json();
    if (!res.ok) {
      toast(data.error || 'Could not set up Flatpak.', 'err');
      return;
    }
    state.jobs[app.id] = {
      id: data.id,
      action: 'setup',
      state: 'running',
      percent: 0,
      message: data.message,
      lines: data.log || [],
    };
    toast('Setting up Flatpak…', '');
    poll(app);
    if (state.current && state.current.id === app.id) {
      renderDetailActions(state.current, $('d-actions'));
      renderDetailJob(state.current);
    }
  } catch (e) {
    toast('Could not reach Lumina Hub.', 'err');
  }
}

function poll(app) {
  const job = state.jobs[app.id];
  if (!job || !job.id) return;
  clearTimeout(state.timers[app.id]);
  state.timers[app.id] = setTimeout(async () => {
    try {
      const res = await fetch('/api/job/' + job.id);
      if (!res.ok) return;
      const data = await res.json();
      job.state = data.state;
      job.percent = data.percent;
      job.message = data.message;
      job.lines = data.log || [];

      if (state.current && state.current.id === app.id) {
        renderDetailJob(app);
      }

      if (data.state === 'running') {
        renderGrid();
        poll(app);
        return;
      }

      if (data.state === 'done') {
        toast(
          job.action === 'setup' ? 'Flatpak is ready.' : `${app.name} ${job.action === 'remove' ? 'removed' : 'installed'}.`,
          'ok'
        );
        await refresh();
        const fresh = state.apps.find((a) => a.id === app.id);
        if (fresh && state.current && state.current.id === app.id) openDetail(fresh);
      } else {
        toast(`${app.name}: the package manager reported an error.`, 'err');
        renderGrid();
        if (state.current && state.current.id === app.id) {
          renderDetailActions(app, $('d-actions'));
          renderDetailJob(app);
        }
      }
    } catch (e) {
      /* transient; keep polling */
      poll(app);
    }
  }, 650);
}

// ------------------------------------------------------------------ data

async function bootstrap() {
  try {
    const res = await fetch('/api/store');
    const data = await res.json();
    state.apps = data.apps;
    state.categories = data.categories;
    state.env = data.env;
    if (data.settings) state.settings = data.settings;
    updatePrefPill();

    const parts = [data.env.distro];
    if (data.env.pm_label && data.env.pm_label !== 'unknown') parts.push(data.env.pm_label);
    if (data.env.flatpak_remote) parts.push('Flatpak');
    $('env-text').textContent = parts.join(' · ');
    $('env').title = `${data.env.distro}\nPackage manager: ${data.env.pm_label}\nFlatpak: ${
      data.env.flatpak ? (data.env.flatpak_remote ? 'Flathub available' : 'no Flathub remote') : 'not installed'
    }${data.env.can_elevate ? '' : '\nInstalls ask for the password in a terminal window'}`;

    renderSidebar();
    renderGrid();
    loadUpdates(false);
    // The Craft catalogue is one request; read it in the background so the badge is honest.
    setTimeout(() => loadCraft(false), 1800);
  } catch (e) {
    $('env-text').textContent = 'Offline';
    $('grid').innerHTML = '';
    const msg = el('div', 'empty');
    msg.appendChild(el('h3', null, 'Cannot reach the Lumina Hub service'));
    msg.appendChild(el('p', null, 'Restart Lumina Hub from your applications menu, then reload this page.'));
    $('main').appendChild(msg);
  }
}

async function refresh() {
  try {
    const res = await fetch('/api/store');
    const data = await res.json();
    state.apps = data.apps;
    state.env = data.env;
    renderGrid();
    if (state.pkg && state.pkg.name) {
      const match = state.apps.find((a) => a.id === state.pkg.name);
      if (match) state.pkg.installed = match.installed;
    }
  } catch (e) {
    /* keep what we have */
  }
}

// ------------------------------------------------------------------ toasts

function toast(message, kind) {
  const t = el('div', 'toast ' + (kind || ''), message);
  $('toasts').appendChild(t);
  setTimeout(() => {
    t.style.opacity = '0';
    t.style.transition = 'opacity .3s';
    setTimeout(() => t.remove(), 320);
  }, 4200);
}

// ------------------------------------------------------------------ wiring

$('search').addEventListener('input', (e) => {
  state.q = e.target.value;
  if ((state.cat === '__updates' || state.cat === '__craft') && state.q.trim()) {
    state.cat = '__all';
    renderSidebar();
  }
  renderGrid();
  scheduleRepoSearch();
});

$('btn-settings').addEventListener('click', openSettings);
$('pref-pill').addEventListener('click', openSettings);
$('settings-close').addEventListener('click', () => $('settings').close());
$('settings').addEventListener('click', (e) => {
  if (e.target === $('settings')) $('settings').close();
});
document.querySelectorAll('#pref-source button').forEach((b) => {
  b.addEventListener('click', () => setPref(b.dataset.pref));
});

document.querySelectorAll('.swatch').forEach((b) => {
  b.addEventListener('click', () => {
    applyTheme(b.dataset.theme);
    try {
      localStorage.setItem('luminahub-theme', b.dataset.theme);
    } catch (e) {
      /* private mode: the colour still applies for this session */
    }
  });
});

document.querySelectorAll('.mode-dot').forEach((b) => {
  b.addEventListener('click', () => applyMode(b.dataset.mode));
});
$('r-add').addEventListener('click', addRepo);
$('update-all').addEventListener('click', () => startUpdate(null));
$('updates-refresh').addEventListener('click', () => loadUpdates(true));
$('craft-refresh').addEventListener('click', () => loadCraft(true));
document.querySelectorAll('[data-craft-filter]').forEach((b) => {
  b.addEventListener('click', () => {
    state.craft.filter = b.dataset.craftFilter;
    renderCraft();
  });
});
$('pkg-close').addEventListener('click', () => $('pkg').close());
$('pkg').addEventListener('click', (e) => {
  if (e.target === $('pkg')) $('pkg').close();
});

document.addEventListener('keydown', (e) => {
  if (e.key === '/' && document.activeElement !== $('search')) {
    e.preventDefault();
    $('search').focus();
  }
  if (e.key === 'Escape' && $('detail').open) $('detail').close();
});

$('detail-close').addEventListener('click', () => $('detail').close());
$('detail').addEventListener('click', (e) => {
  if (e.target === $('detail')) $('detail').close();
});

document.querySelectorAll('.nav-item[data-cat]').forEach((b) => {
  b.addEventListener('click', () => setCategory(b.dataset.cat));
});

bootstrap();
