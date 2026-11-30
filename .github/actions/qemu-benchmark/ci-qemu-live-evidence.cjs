const { execFile, spawn } = require('node:child_process');
const { constants } = require('node:fs');
const { mkdir, mkdtemp, open, readdir, rm, writeFile } = require('node:fs/promises');
const path = require('node:path');
const { promisify } = require('node:util');

const runnerFiles = ['runner-host.txt', 'runner-environment.json', 'runner-image.txt',
    'runner-image-pull-seconds.txt'];
const guestFiles = ['phase', 'host.json', 'cache-events.tsv', 'console.log', 'qemu.log',
    'qemu-rss-kib.txt', 'ssh.log', 'boot-probes.log', 'host-build.log', 'workload.log'];
const limit = 2 * 1024 * 1024;

async function copyTail(source, target) {
    let file;
    try {
        file = await open(source, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
        const stat = await file.stat();
        if (!stat.isFile()) return false;
        const size = Math.min(stat.size, limit);
        const buffer = Buffer.alloc(size);
        const { bytesRead } = await file.read(buffer, 0, size, stat.size - size);
        await mkdir(path.dirname(target), { recursive: true });
        await writeFile(target, buffer.subarray(0, bytesRead));
        return true;
    } catch (error) {
        if (error.code === 'ENOENT' || error.code === 'ELOOP') return false;
        throw error;
    } finally {
        await file?.close();
    }
}

async function publishSnapshot({ source, scratch, name, upload }) {
    const stage = await mkdtemp(path.join(scratch, 'qemu-snapshot-'));
    try {
        let hasFiles = false;
        async function collect(relative) {
            const target = path.join(stage, relative);
            if (await copyTail(path.join(source, relative), target)) hasFiles = true;
        }

        for (const file of runnerFiles) await collect(file);
        const states = await readdir(source, { withFileTypes: true }).catch(error => {
            if (error.code === 'ENOENT') return [];
            throw error;
        });
        for (const state of states) {
            if (!state.isDirectory() || !/^(x86_64|aarch64)-(kvm|tcg)\.[a-zA-Z0-9]+$/.test(state.name)) continue;
            for (const file of guestFiles) await collect(path.join(state.name, file));
        }
        if (hasFiles) await upload(name, stage);
    } finally {
        await rm(stage, { recursive: true, force: true });
    }
}

async function runWithEvidence({ command, args, name, source, scratch, upload, warn,
    firstDelay = 5000, interval = 60000 }) {
    const env = { ...process.env, BENCH_LIVE_EVIDENCE: 'true' };
    delete env.ACTIONS_RUNTIME_TOKEN;
    delete env['INPUT_GITHUB-TOKEN'];
    const child = spawn(command, args, { env, stdio: 'inherit', detached: true });
    function forwardSignal(signal) {
        if (!child.pid) return;
        try {
            process.kill(-child.pid, signal);
        } catch (error) {
            if (error.code !== 'ESRCH') warn(`Could not interrupt the QEMU runner: ${error.message}`);
        }
    }
    process.on('SIGINT', forwardSignal);
    process.on('SIGTERM', forwardSignal);
    let sequence = 0;
    let timer;
    let uploadInProgress;
    let finished = false;
    function schedule(delay) {
        timer = setTimeout(() => {
            uploadInProgress = publishSnapshot({
                source, scratch, name: `${name}-${++sequence}`, upload,
            }).catch(error => warn(`Live QEMU evidence upload failed: ${error.message}`)).finally(() => {
                if (!finished) schedule(interval);
            });
        }, delay);
    }
    schedule(firstDelay);
    try {
        return await new Promise((resolve, reject) => {
            child.once('error', reject);
            child.once('close', (code, signal) => {
                if (signal) reject(new Error(`QEMU runner terminated by ${signal}`));
                else resolve(code);
            });
        });
    } finally {
        finished = true;
        clearTimeout(timer);
        try {
            await uploadInProgress;
        } finally {
            process.off('SIGINT', forwardSignal);
            process.off('SIGTERM', forwardSignal);
        }
    }
}

async function uploadArtifact(name, root) {
    const env = {
        ...process.env,
        INPUT_NAME: name,
        INPUT_PATH: root,
        'INPUT_IF-NO-FILES-FOUND': 'error',
        'INPUT_RETENTION-DAYS': '7',
        'INPUT_COMPRESSION-LEVEL': '6',
        'INPUT_INCLUDE-HIDDEN-FILES': 'false',
        INPUT_OVERWRITE: 'false',
        // Each snapshot is a separate artifact, all from the same workflow step.
        GITHUB_OUTPUT: '/dev/null',
    };
    const { stdout } = await promisify(execFile)(process.execPath, [process.env.QEMU_ARTIFACT_UPLOADER], {
        env, timeout: 45000, killSignal: 'SIGKILL',
    });
    process.stdout.write(stdout);
}

module.exports = { runWithEvidence, uploadArtifact };
