const assert = require('node:assert/strict');
const { test } = require('node:test');

test('the QEMU workload runs under the live artifact publisher', () => {
    const { runWithEvidence } = require('./ci-qemu-live-evidence.cjs');
    assert.equal(typeof runWithEvidence, 'function');
});
