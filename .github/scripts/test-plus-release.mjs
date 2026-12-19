import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash, generateKeyPairSync, verify } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

// 每次用临时测试签名，不读取生产签名配置，也不访问 GitHub。
const dir = mkdtempSync(join(tmpdir(), 'rc-plus-release-'));
const script = fileURLToPath(new URL('./publish-release.mjs', import.meta.url));
const { privateKey, publicKey } = generateKeyPairSync('ed25519');
const jwk = privateKey.export({ format: 'jwk' });
const env = {
  TAG: 'plus-v1.3.6-10', GITHUB_REPO: 'zxbdzh/rc-plus', NOTES: 'RC Plus',
  EXE_PATH: 'remote-control.exe', APK_PATH: 'remote-control.apk', RC_PLUS_APK_CODE: '103006010',
  UPDATE_SIGNING_KEY: Buffer.from(jwk.d, 'base64url').toString('hex'),
  RC_PLUS_UPDATE_PUBLIC_KEY: Buffer.from(jwk.x, 'base64url').toString('hex'),
};
function run(extra = {}) {
  const result = spawnSync(process.execPath, [script, '--manifest'], {
    cwd: dir, encoding: 'utf8', env: { ...env, ...extra },
  });
  if (result.error) throw result.error;
  return result;
}
try {
  writeFileSync(join(dir, env.EXE_PATH), 'win');
  writeFileSync(join(dir, env.APK_PATH), 'apk');
  const ok = run();
  assert.equal(ok.status, 0, ok.stderr);
  const m = JSON.parse(readFileSync(join(dir, 'latest.json'), 'utf8'));
  assert.equal(m.android.code, 103006010);
  for (const [part, name, data] of [[m, env.EXE_PATH, 'win'], [m.android, env.APK_PATH, 'apk']]) {
    const url = `https://github.com/zxbdzh/rc-plus/releases/download/plus-v1.3.6-10/${name}`;
    assert.equal(part.version, '1.3.6-10');
    assert.equal(part.sha256, createHash('sha256').update(data).digest('hex'));
    assert.deepEqual(part.urls, [`https://ghfast.top/${url}`, `https://gh-proxy.com/${url}`, url]);
  }
  const payload = Buffer.from(`remote-control-update-v1\n1.3.6-10\n${m.sha256}\n`);
  assert(verify(null, payload, publicKey, Buffer.from(m.sig, 'hex')));
  writeFileSync(join(dir, 'CHANGELOG.md'), '## 1.3.6-10\n\n- First\n- Second\n\n## 1.3.6-1\n- Older\n');
  assert.equal(run({ NOTES: '' }).status, 0);
  assert.equal(JSON.parse(readFileSync(join(dir, 'latest.json'), 'utf8')).notes, '- First\n- Second');
  writeFileSync(join(dir, 'CHANGELOG.md'), '## 1.3.6-100\n- Wrong revision\n');
  for (const [extra, reason] of [
    [{ GITHUB_REPO: 'someone/other' }, /own repository/], [{ CNB_REPO: 'upstream' }, /own repository/],
    [{ TAG: 'v1.3.6' }, /Expected plus-v/], [{ TAG: 'plus-v1.3.6-1000' }, /overflow/],
    [{ RC_PLUS_APK_CODE: '103006001' }, /versionCode mismatch/],
    [{ RC_PLUS_UPDATE_PUBLIC_KEY: '00'.repeat(32) }, /public key mismatch/],
    [{ APK_PATH: '' }, /both release assets/], [{ NOTES: '' }, /release notes/],
  ]) {
    const failed = run(extra);
    assert.notEqual(failed.status, 0);
    assert.match(failed.stderr, reason);
  }
  console.log('RC Plus: signed Windows + Android manifest and 8 rejection cases passed');
} finally {
  rmSync(dir, { recursive: true, force: true });
}
