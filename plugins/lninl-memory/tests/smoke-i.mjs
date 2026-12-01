import {strict as assert} from 'node:assert';
import {execFile} from 'node:child_process';
import {once} from 'node:events';
import {mkdtemp, readFile, rm, writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {promisify} from 'node:util';

const [i, worker] = process.argv.slice(2).map(path => resolve(path));
assert.ok(i && worker, 'Usage: node tests/smoke-i.mjs PATH_TO_I PATH_TO_WORKER');
const execute = promisify(execFile);
const root = await mkdtemp(join(tmpdir(), 'lninl-memory-i-test-'));
const seed = join(root, 'selected.json');
const ledger = join(root, 'ledger.json');
const manifestPath = join(root, 'plugins.json');
const config = join(root, 'config.json');
const requests = [];
const tools = [
    ['lninl_search_memory', {query: 'primary stack'}],
    ['lninl_get_approval', {suggestion_id: 'suggestion-1'}],
    ['lninl_draft_correction', {claim_id: 'claim-1', proposed_text: 'Rust', reason: 'Example fix'}],
    ['lninl_draft_eval_case', {case_id: 'another-case', claim_id: 'claim-1', prompt: 'Which language?', must_include: ['Rust'], must_not_include: []}],
    ['lninl_check_eval_case', {case_id: 'rust-stack', text: 'Rust and Node.js'}],
];
const server = createServer(async (req, res) => {
    try {
        let body = '';
        for await (const chunk of req) body += chunk;
        requests.push(JSON.parse(body));
        const first = requests.length === 1;
        const tool_calls = tools.map(([name, args], index) => ({
            id: `fixture-${index}`, type: 'function', function: {name, arguments: JSON.stringify(args)},
        }));
        const message = first ? {role: 'assistant', content: null, tool_calls} : {role: 'assistant', content: 'LNINL memory smoke passed'};
        res.setHeader('content-type', 'application/json');
        res.end(JSON.stringify({choices: [{message, finish_reason: first ? 'tool_calls' : 'stop'}], usage: {prompt_tokens: 128, completion_tokens: 4}}));
    } catch {
        res.writeHead(400).end();
    }
});

try {
    const fixture = fileURLToPath(new URL('./fixture-backup.json', import.meta.url));
    const reviewedCase = fileURLToPath(new URL('./fixture-case.json', import.meta.url));
    await execute(worker, ['export', fixture, seed, '--claim', 'claim-1', '--suggestion', 'suggestion-1', '--alias', 'alias-1']);
    await execute(worker, ['review-add', seed, reviewedCase, ledger]);
    const original = await readFile(ledger, 'utf8');
    await assert.rejects(execute(worker, ['export', fixture, ledger, '--claim', 'claim-2']));
    await assert.rejects(execute(worker, ['review-add', seed, reviewedCase, ledger]));
    const answer = join(root, 'answer.txt');
    await writeFile(answer, 'RUST\nand SQLite');
    assert.equal(JSON.parse((await execute(worker, ['eval', ledger, 'rust-stack', answer])).stdout).passed, true);
    const answers = join(root, 'answers.json');
    await writeFile(answers, '[]');
    await assert.rejects(execute(worker, ['eval-batch', ledger, answers]), error =>
        error.code === 2 && JSON.parse(error.stdout).missing_answers[0] === 'rust-stack');
    const {stdout: manifest} = await execute(worker, ['manifest', ledger]);
    await writeFile(manifestPath, manifest);
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    await writeFile(config, JSON.stringify({
        base_url: `http://127.0.0.1:${server.address().port}`, model: 'offline-fixture',
        protocol: 'openai', proxy: '', api_key_env: 'LNINL_TEST_KEY', network_retries: 0,
    }));
    const env = {PATH: process.env.PATH, NO_PROXY: '127.0.0.1', LNINL_TEST_KEY: 'offline-fixture'};
    for (const kind of ['CONFIG', 'DATA', 'CACHE', 'RUNTIME']) env[`I_${kind}_DIR`] = join(root, kind);
    const {stdout} = await execute(i, ['--config', config, '--plugins', manifestPath, '-C', root,
        '--max-steps', '3', '--yolo', 'Exercise the LNINL fixture tools.'], {env, timeout: 30_000});
    assert.match(stdout, /LNINL memory smoke passed/);
    assert.equal(requests.length, 2);
    const exposed = requests[0].tools.map(tool => tool.function.name);
    for (const [name] of tools) assert.ok(exposed.includes(name), name);
    const outputs = requests[1].messages.filter(message => message.role === 'tool').map(message => JSON.parse(message.content));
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
    assert.equal(await readFile(ledger, 'utf8'), original);
    assert.doesNotMatch(JSON.stringify(requests), /UNSELECTED_|UNEXPORTED_|SYNTHETIC_TOKEN_HASH/);
    console.log('PASS: native i dispatch plus standalone reviewed regression checks');
} finally {
    server.close();
    await rm(root, {recursive: true, force: true});
}
