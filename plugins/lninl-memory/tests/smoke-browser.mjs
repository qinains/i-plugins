import {strict as assert} from 'node:assert';
import {execFile, spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtemp, readFile, rm} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {promisify} from 'node:util';

const [app, worker, archive] = process.argv.slice(2).map(path => resolve(path));
assert.ok(app && worker && archive, 'Usage: node tests/smoke-browser.mjs PATH_TO_I PATH_TO_WORKER PATH_TO_ZIP');
const require = createRequire(join(app, 'web/package.json'));
const {chromium} = require('playwright');
const {expect} = require('@playwright/test');
const root = await mkdtemp(join(tmpdir(), 'lninl-memory-web-test-'));
const seed = join(root, 'selected.json');
const ledger = join(root, 'lninl-memory.json');
const tools = [
    ['lninl_search_memory', {query: 'primary stack'}],
    ['lninl_get_approval', {suggestion_id: 'suggestion-1'}],
    ['lninl_draft_correction', {claim_id: 'claim-1', proposed_text: 'Rust', reason: 'Example fix'}],
    ['lninl_draft_eval_case', {case_id: 'another-case', claim_id: 'claim-1', prompt: 'Which language?', must_include: ['Rust'], must_not_include: []}],
    ['lninl_check_eval_case', {case_id: 'rust-stack', text: 'Rust and Node.js'}],
];
let server, browser;

try {
    const fixture = fileURLToPath(new URL('./fixture-backup.json', import.meta.url));
    const execute = promisify(execFile);
    const reviewedCase = fileURLToPath(new URL('./fixture-case.json', import.meta.url));
    await execute(worker, ['export', fixture, seed, '--claim', 'claim-1', '--suggestion', 'suggestion-1', '--alias', 'alias-1']);
    await execute(worker, ['review-add', seed, reviewedCase, ledger]);
    const original = await readFile(ledger, 'utf8');
    server = spawn(process.execPath, ['web/serve.mjs'], {cwd: app, env: {...process.env, PORT: '0'}, stdio: ['ignore', 'pipe', 'inherit']});
    const baseUrl = await new Promise((accept, reject) => {
        const timer = setTimeout(() => reject(new Error('Static server startup timed out')), 10_000);
        let collected = '';
        server.stdout.on('data', chunk => {
            collected += chunk;
            const match = /http:\/\/127\.0\.0\.1:\d+/u.exec(collected);
            if (match) { clearTimeout(timer); accept(match[0]); }
        });
        server.once('error', error => { clearTimeout(timer); reject(error); });
        server.once('exit', code => { clearTimeout(timer); reject(new Error(`Static server exited (${code})`)); });
    });
    browser = await chromium.launch();
    const page = await browser.newPage({baseURL: baseUrl, serviceWorkers: 'block', locale: 'en-US'});
    await page.goto('/');
    await expect(page.locator('#status')).toHaveText('Ready');
    await page.locator('#file-input').setInputFiles(ledger);
    await expect(page.locator('[data-file="lninl-memory.json"]')).toHaveCount(1);
    await page.locator('#settings-btn').click();
    await page.locator('[data-settings-tab=plugins]').click();
    await page.locator('#plugin-file').setInputFiles(archive);
    await expect(page.locator('#plugin-preview')).toContainText('LNINL Memory');
    await page.locator('#plugin-install').click();
    const card = page.locator('[data-plugin-id="lninl.memory"]');
    await expect(card).toContainText('Disabled');
    page.once('dialog', dialog => dialog.accept());
    await card.locator('[data-plugin-action=enable]').click();
    await expect(card).toContainText('Enabled');
    await page.locator('[data-settings-tab=connection]').click();
    await page.locator('#base-url').fill(`${baseUrl}/mock/v1`);
    await page.locator('#model').fill('offline-fixture');
    await page.locator('#stream').uncheck();
    await page.locator('#save-config').click();
    await page.locator('#close-settings').click();

    const bodies = [];
    await page.route('**/mock/v1/chat/completions', route => {
        const body = route.request().postDataJSON();
        bodies.push(body);
        const first = bodies.length === 1;
        const message = {role: 'assistant', content: first ? null : 'Browser memory smoke passed'};
        if (first) message.tool_calls = tools.map(([name, args], index) => ({
            id: `fixture-${index}`, type: 'function', function: {
                name: body.tools.find(tool => tool.function.name.startsWith(`p_${name}_`))?.function.name,
                arguments: JSON.stringify(args),
            },
        }));
        return route.fulfill({json: {choices: [{index: 0, message, finish_reason: first ? 'tool_calls' : 'stop'}]}});
    });
    await page.locator('#input').fill('Exercise the LNINL fixture tools.');
    await page.locator('#input').press('Enter');
    for (const [name] of tools) {
        await expect(page.locator('#approval-description')).toContainText(name);
        await page.locator('#approve').click();
    }
    await expect(page.locator('#output')).toContainText('Browser memory smoke passed');
    assert.equal(bodies.length, 2);
    const outputs = bodies[1].messages.filter(message => message.role === 'tool').map(message => JSON.parse(message.content));
    assert.equal(outputs.length, 5);
    assert.equal(outputs[0].results[0].provenance.source_id, 'source-42');
    assert.equal(outputs[0].results[0].matched_alias, 'Primary Stack');
    assert.equal(outputs[1].decision.status, 'applied');
    assert.equal(outputs[2].status, 'pending_review');
    assert.equal(outputs[2].persisted, false);
    assert.equal(outputs[3].status, 'pending_review');
    assert.equal(outputs[3].persisted, false);
    assert.equal(outputs[4].result.passed, false);
    assert.deepEqual(outputs[4].result.missing, ['SQLite']);
    assert.deepEqual(outputs[4].result.forbidden, ['Node.js']);
    assert.doesNotMatch(JSON.stringify(bodies), /UNSELECTED_|UNEXPORTED_|SYNTHETIC_TOKEN_HASH/);
    assert.equal(await page.evaluate(async () => {
        const fs = await import('/platform.js');
        return new TextDecoder().decode(await fs.opfsRead(await fs.opfsOpen(), 'lninl-memory.json', 512 * 1024));
    }), original);
    console.log('PASS: Chromium installed the Wasm package and dispatched all five read-only tools');
} finally {
    try { await browser?.close(); }
    finally {
        if (server && server.exitCode === null && server.signalCode === null) {
            const exited = once(server, 'exit');
            server.kill();
            await exited;
        }
        await rm(root, {recursive: true, force: true});
    }
}
