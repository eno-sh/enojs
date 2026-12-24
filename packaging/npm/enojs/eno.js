#!/usr/bin/env node
'use strict';

const { spawnSync } = require('child_process');
const crypto = require('crypto');
const fs = require('fs');
const https = require('https');
const os = require('os');
const path = require('path');

const RUNTIME_VERSION = '0.1.0';
const RELEASE_URL = `https://github.com/eno-sh/enojs/releases/tag/v${RUNTIME_VERSION}`;
const WINDOWS_ARCHIVE = `eno-${RUNTIME_VERSION}-wasm-experimental-windows-x86_64.exe`;
const WINDOWS_SHA256 = 'cef53c298c4c3d03494e34f48faac7d82628091d724004e8a251a2726788ee96';
const WINDOWS_URL = `https://github.com/eno-sh/enojs/releases/download/v${RUNTIME_VERSION}/${WINDOWS_ARCHIVE}`;

function fail(message) {
  process.stderr.write(`eno: ${message}\n`);
  process.exit(1);
}

function exitFromResult(result) {
  if (result.signal) {
    try {
      process.kill(process.pid, result.signal);
    } catch (err) {
      // Fall back to a normal failure exit if the signal cannot be re-raised.
    }
    process.exit(1);
  }
  process.exit(result.status === null ? 1 : result.status);
}

function runUnix() {
  const script = path.join(__dirname, 'eno.sh');
  const result = spawnSync('/bin/sh', [script, ...process.argv.slice(2)], { stdio: 'inherit' });
  if (result.error) fail(`could not start /bin/sh: ${result.error.message}`);
  exitFromResult(result);
}

function windowsEdition() {
  const raw = process.env.ENO_EDITION || 'auto';
  const edition = raw.toLowerCase();
  if (edition === 'auto' || edition === 'wasm') return;
  if (['core', 'core-ai', 'core-container', 'epic', 'go'].includes(edition)) {
    fail(`Eno v${RUNTIME_VERSION} has no '${edition}' edition for windows-x86_64. Available editions: wasm. See ${RELEASE_URL}`);
  }
  fail(`Unknown ENO_EDITION '${raw}' (expected: wasm on Windows x64)`);
}

function windowsCacheRoot() {
  const base = process.env.LOCALAPPDATA || process.env.USERPROFILE || os.homedir();
  return path.join(base, 'eno-sh', WINDOWS_SHA256);
}

function sha256File(file) {
  return new Promise((resolve, reject) => {
    const hash = crypto.createHash('sha256');
    const stream = fs.createReadStream(file);
    stream.on('data', chunk => hash.update(chunk));
    stream.on('error', reject);
    stream.on('end', () => resolve(hash.digest('hex')));
  });
}

function downloadFile(url, dest, redirects = 0) {
  return new Promise((resolve, reject) => {
    const req = https.get(url, { headers: { 'User-Agent': `eno-launcher/${RUNTIME_VERSION}` } }, res => {
      const status = res.statusCode || 0;
      if ([301, 302, 303, 307, 308].includes(status) && res.headers.location) {
        res.resume();
        if (redirects >= 10) {
          reject(new Error(`too many redirects downloading ${WINDOWS_ARCHIVE}`));
          return;
        }
        let next;
        try {
          next = new URL(res.headers.location, url).toString();
        } catch (err) {
          reject(new Error(`invalid redirect URL: ${err.message}`));
          return;
        }
        if (!next.startsWith('https://')) {
          reject(new Error(`refusing non-HTTPS redirect for ${WINDOWS_ARCHIVE}`));
          return;
        }
        downloadFile(next, dest, redirects + 1).then(resolve, reject);
        return;
      }
      if (status !== 200) {
        res.resume();
        reject(new Error(`download failed (${status}) for ${WINDOWS_ARCHIVE}`));
        return;
      }
      const out = fs.createWriteStream(dest, { mode: 0o600 });
      let failed = false;
      const onError = err => {
        if (failed) return;
        failed = true;
        out.destroy();
        reject(err);
      };
      res.on('error', onError);
      out.on('error', onError);
      out.on('finish', () => {
        out.close(closeErr => {
          if (closeErr) reject(closeErr);
          else resolve();
        });
      });
      res.pipe(out);
    });
    req.on('error', reject);
  });
}

async function runWindows() {
  const rawArch = process.arch;
  const arch = rawArch === 'x64' ? 'x86_64' : rawArch === 'arm64' ? 'aarch64' : rawArch;
  if (arch !== 'x86_64') {
    fail(`Eno v${RUNTIME_VERSION} has no launcher for windows-${arch} yet. Other platforms are coming soon. See ${RELEASE_URL}`);
  }
  windowsEdition();

  const root = windowsCacheRoot();
  const target = path.join(root, 'eno.exe');
  if (!fs.existsSync(target)) {
    fs.mkdirSync(root, { recursive: true });
    const tmp = path.join(root, `.download-${process.pid}-${Date.now()}`);
    try {
      process.stderr.write(`eno: fetching ${WINDOWS_ARCHIVE} from eno-sh/enojs\n`);
      await downloadFile(WINDOWS_URL, tmp);
      const digest = await sha256File(tmp);
      if (digest !== WINDOWS_SHA256) {
        throw new Error(`SHA-256 mismatch for ${WINDOWS_ARCHIVE}: expected ${WINDOWS_SHA256}, got ${digest}`);
      }
      try {
        fs.renameSync(tmp, target);
      } catch (err) {
        if (!fs.existsSync(target)) throw err;
      }
    } catch (err) {
      if (fs.existsSync(tmp)) fs.rmSync(tmp, { force: true });
      fail(err && err.message ? err.message : String(err));
    } finally {
      if (fs.existsSync(tmp)) fs.rmSync(tmp, { force: true });
    }
  }

  const result = spawnSync(target, process.argv.slice(2), { stdio: 'inherit' });
  if (result.error) fail(`could not start ${target}: ${result.error.message}`);
  exitFromResult(result);
}

if (process.platform === 'win32') {
  runWindows().catch(err => fail(err && err.message ? err.message : String(err)));
} else {
  runUnix();
}
