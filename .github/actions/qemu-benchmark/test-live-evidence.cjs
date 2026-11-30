const assert = require('node:assert/strict');
const { test } = require('node:test');

test('the QEMU workload runs under the live artifact publisher', () => {
    const { runWithEvidence } = require('./ci-qemu-live-evidence.cjs');
    assert.equal(typeof runWithEvidence, 'function');
});

const { mkdtemp, mkdir, readFile, readdir, rm, symlink, writeFile } = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');

test('an interrupted workload leaves diagnostics in off-runner snapshots', { timeout: 10000 }, async t => {
    const root = await mkdtemp(path.join(os.tmpdir(), 'test-qemu-evidence-'));
    t.after(() => rm(root, { recursive: true, force: true }));
    const source = path.join(root, 'runner');
    const guestName = 'x86_64-tcg.ABC123';
    const guest = path.join(source, guestName);
    const scratch = path.join(root, 'scratch');
    const stop = path.join(root, 'stop');
    await mkdir(guest, { recursive: true });
    await mkdir(scratch);
    await writeFile(path.join(source, 'runner-host.txt'), 'runner load\n');
    await writeFile(path.join(guest, 'phase'), 'waiting for SSH\n');
    await writeFile(path.join(guest, 'console.log'), 'A'.repeat(2 * 1024 * 1024) + 'booting\n');
    await writeFile(path.join(guest, 'key'), 'private guest key');
    await symlink('key', path.join(guest, 'ssh.log'));

    const names = [];
    const warnings = [];
    const { runWithEvidence } = require('./ci-qemu-live-evidence.cjs');
    await assert.rejects(runWithEvidence({
        command: process.execPath,
        args: ['-e', `
            const timer = setInterval(() => {
                if (require('node:fs').existsSync(process.argv[1])) process.kill(process.pid, 'SIGTERM');
            }, 5);
            setTimeout(() => { clearInterval(timer); process.exit(3); }, 3000);
        `, stop],
        source, scratch, name: 'live-qemu-vps-x64', firstDelay: 0, interval: 10,
        warn: message => warnings.push(message),
        upload: async (name, snapshot) => {
            names.push(name);
            if (names.length === 1) throw new Error('temporary backend outage');
            const current = path.join(snapshot, guestName);
            assert.equal(await readFile(path.join(snapshot, 'runner-host.txt'), 'utf8'), 'runner load\n');
            assert.equal(await readFile(path.join(current, 'phase'), 'utf8'), 'waiting for SSH\n');
            const console = await readFile(path.join(current, 'console.log'), 'utf8');
            assert.equal(console.length, 2 * 1024 * 1024);
            assert.ok(console.endsWith('booting\n'));
            assert.deepEqual((await readdir(current)).sort(), ['console.log', 'phase']);
            // Model the uploader retaining its copy after the runner is lost.
            await writeFile(path.join(root, 'off-runner.log'), console);
            await writeFile(stop, '');
        },
    }), /QEMU runner terminated by SIGTERM/);
    assert.ok(names.length >= 2);
    assert.deepEqual(names.slice(0, 2), ['live-qemu-vps-x64-1', 'live-qemu-vps-x64-2']);
    assert.deepEqual(warnings, ['Live QEMU evidence upload failed: temporary backend outage']);
    assert.ok((await readFile(path.join(root, 'off-runner.log'), 'utf8')).endsWith('booting\n'));
    assert.deepEqual(await readdir(scratch), []);
});
