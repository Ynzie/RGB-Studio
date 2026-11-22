// Updates from GitHub Releases.
//
// Publishing (tools\publish-update.ps1) uploads two files to a release:
//   RGB-Studio-Setup.exe         the installer
//   RGB-Studio-Setup.exe.sha256  its SHA-256
// This module checks the repo's latest release, and when the user clicks
// Install: downloads both (GitHub hosts only), checks the hash, runs the
// installer silently and quits; the installer starts the new version.

const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { spawn } = require('child_process');

const ASSET = 'RGB-Studio-Setup.exe';
const MAX_BYTES = 600 * 1024 * 1024;
const ALLOWED_HOSTS = /^(github\.com|([a-z0-9-]+\.)*githubusercontent\.com)$/i;

let cfg = null;      // { owner, repo, version, dir, log, onStatus, quit }
let latest = null;   // release info when newer than us
let status = { state: 'idle' };
let busy = false;

function repoFromPackage(pkg) {
  const url = typeof pkg.repository === 'string' ? pkg.repository : (pkg.repository && pkg.repository.url) || '';
  const m = url.match(/github\.com[/:]([\w.-]+)\/([\w.-]+?)(\.git)?$/i);
  return m ? { owner: m[1], repo: m[2] } : null;
}

// 1.2.10 > 1.2.9 ; ignores a leading "v" and anything after "-"
function newer(a, b) {
  const p = (v) => String(v).replace(/^v/i, '').split('-')[0].split('.').map((n) => parseInt(n, 10) || 0);
  const x = p(a); const y = p(b);
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    if ((x[i] || 0) !== (y[i] || 0)) return (x[i] || 0) > (y[i] || 0);
  }
  return false;
}

function set(s) {
  status = s;
  try { cfg.onStatus(s); } catch (_) {}
}

// fetch() that only follows redirects to GitHub's own hosts.
async function ghFetch(url, opts = {}) {
  for (let hop = 0; hop < 5; hop++) {
    const u = new URL(url);
    const okHost = ALLOWED_HOSTS.test(u.hostname) || u.hostname === 'api.github.com';
    if (u.protocol !== 'https:' || !okHost) {
      throw new Error('refusing to download from ' + u.hostname);
    }
    const res = await fetch(url, {
      redirect: 'manual',
      headers: { 'User-Agent': 'RGB-Studio-Updater', Accept: opts.accept || 'application/octet-stream' },
    });
    if (res.status >= 300 && res.status < 400 && res.headers.get('location')) {
      url = new URL(res.headers.get('location'), url).toString();
      continue;
    }
    if (!res.ok) throw new Error('HTTP ' + res.status);
    return res;
  }
  throw new Error('too many redirects');
}

async function check(manual) {
  if (!cfg) return status;
  if (busy) return status;
  try {
    if (manual) set({ state: 'checking' });
    const res = await ghFetch(`https://api.github.com/repos/${cfg.owner}/${cfg.repo}/releases/latest`,
      { accept: 'application/vnd.github+json' });
    const rel = await res.json();
    const asset = (rel.assets || []).find((a) => a.name === ASSET);
    const sum = (rel.assets || []).find((a) => a.name === ASSET + '.sha256');
    const prefix = `https://github.com/${cfg.owner}/${cfg.repo}/releases/download/`;
    if (!rel.tag_name || rel.draft || rel.prerelease || !asset || !sum
      || !asset.browser_download_url.startsWith(prefix) || !sum.browser_download_url.startsWith(prefix)) {
      latest = null;
      set({ state: 'none', current: cfg.version, note: 'No installable release on GitHub yet.' });
      return status;
    }
    if (!newer(rel.tag_name, cfg.version)) {
      latest = null;
      set({ state: 'none', current: cfg.version });
      return status;
    }
    latest = { version: rel.tag_name.replace(/^v/i, ''), notes: String(rel.body || '').slice(0, 2000),
      url: asset.browser_download_url, sumUrl: sum.browser_download_url, size: asset.size, page: rel.html_url };
    set({ state: 'available', current: cfg.version, version: latest.version, notes: latest.notes });
  } catch (e) {
    cfg.log('update check failed: ' + e.message);
    if (manual) set({ state: 'error', error: 'Couldn’t reach GitHub (' + e.message + ')' });
  }
  return status;
}

async function install() {
  if (!latest || busy) return status;
  busy = true;
  try {
    set({ state: 'downloading', version: latest.version, progress: 0 });
    const expected = (await (await ghFetch(latest.sumUrl)).text()).trim().slice(0, 64).toLowerCase();
    if (!/^[0-9a-f]{64}$/.test(expected)) throw new Error('the release has no valid checksum');
    const res = await ghFetch(latest.url);
    const total = +res.headers.get('content-length') || latest.size || 0;
    if (total > MAX_BYTES) throw new Error('installer is unexpectedly large');
    const hash = crypto.createHash('sha256');
    const parts = [];
    let got = 0;
    let lastPct = -1;
    for await (const chunk of res.body) {
      got += chunk.length;
      if (got > MAX_BYTES) throw new Error('installer is unexpectedly large');
      hash.update(chunk);
      parts.push(Buffer.from(chunk));
      const pct = total ? Math.floor((got / total) * 100) : 0;
      if (pct !== lastPct) { lastPct = pct; set({ state: 'downloading', version: latest.version, progress: pct }); }
    }
    if (hash.digest('hex') !== expected) throw new Error('download didn’t match its checksum - not installing it');
    fs.mkdirSync(cfg.dir, { recursive: true });
    const file = path.join(cfg.dir, `RGB-Studio-Setup-${latest.version}.exe`);
    fs.writeFileSync(file, Buffer.concat(parts));
    // Verify the file on disk too, right before running it.
    const onDisk = crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
    if (onDisk !== expected) throw new Error('installer changed on disk - not installing it');
    set({ state: 'installing', version: latest.version });
    cfg.log('installing update ' + latest.version);
    // Give RGB Studio a moment to close (and release its files), then run the
    // installer silently; --force-run starts the new version when it's done.
    const q = file.replace(/'/g, "''");
    const ps = `Start-Sleep -Seconds 3; Start-Process -FilePath '${q}' -ArgumentList '/S','--force-run'`;
    const child = spawn('powershell.exe', ['-NoProfile', '-WindowStyle', 'Hidden', '-EncodedCommand',
      Buffer.from(ps, 'utf16le').toString('base64')], { detached: true, stdio: 'ignore', windowsHide: true });
    await new Promise((resolve, reject) => {
      child.once('spawn', resolve);
      child.once('error', (e) => reject(new Error('couldn\u2019t start the installer: ' + e.message)));
    });
    child.unref();
    setTimeout(() => cfg.quit(), 300);
  } catch (e) {
    busy = false;
    cfg.log('update failed: ' + e.message);
    set({ state: 'error', version: latest && latest.version, error: e.message });
  }
  return status;
}

// Remove installers from earlier updates.
function cleanup() {
  try {
    for (const f of fs.readdirSync(cfg.dir)) {
      if (/^RGB-Studio-Setup-.*\.exe$/i.test(f)) fs.rmSync(path.join(cfg.dir, f), { force: true });
    }
  } catch (_) {}
}

function init(options) {
  const repo = repoFromPackage(options.pkg || {});
  if (!repo) return false;
  cfg = { ...repo, version: options.version, dir: options.dir, log: options.log, onStatus: options.onStatus, quit: options.quit };
  cleanup();
  return true;
}

module.exports = { init, check, install, getStatus: () => status, getLatest: () => latest, newer, repoFromPackage };
