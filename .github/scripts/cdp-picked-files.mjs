// Puts files from disk into the self-test page's file inputs, as a person picking them would, over DevTools (CDP),
// then runs the page's selftestPicked() (examples/hello/app/htdocs/selftest.php). For WebView2 on Windows, started
// with --remote-debugging-port:
//
//   node cdp-picked-files.mjs <port> <file for fetch and XHR>... -- <file for the plain form>
//
// First it picks a big file and at once a small one: the shell copies picked files into memory (UPLOAD_SCRIPT), and the
// big file's copy, ready later, must not take the small one's place.
//
// The page writes the results to its selftest.log; this prints what the page returned.
import { mkdtempSync, rmSync, truncateSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const [port, ...rest] = process.argv.slice(2);
const split = rest.indexOf('--');
const picked = split < 0 ? rest : rest.slice(0, split);
const formFile = split < 0 ? null : rest[split + 1];

const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
// `node cdp-picked-files.mjs <port> --inspect`: where each page is, and what it logged (a stuck window)
if (rest[0] === '--inspect') {
    for (const target of targets) {
        console.log(`${target.type}: ${target.url} (${target.title})`);
    }
}
const page = targets.find((target) => target.type === 'page' && target.url.startsWith('http://app.localhost/'))
    ?? (rest[0] === '--inspect' ? targets.find((target) => target.type === 'page') : null);
if (!page) {
    console.error('no app page among', targets.map((target) => target.url));
    process.exit(1);
}

const socket = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = reject;
});
let next = 0;
const waiting = new Map();
socket.onmessage = (event) => {
    const message = JSON.parse(event.data);
    const reply = waiting.get(message.id);
    if (reply) {
        waiting.delete(message.id);
        reply(message);
    }
};
const send = (method, params = {}) => new Promise((resolve, reject) => {
    const id = ++next;
    waiting.set(id, (message) => (message.error ? reject(new Error(`${method}: ${JSON.stringify(message.error)}`))
        : resolve(message.result)));
    socket.send(JSON.stringify({ id, method, params }));
});

if (rest[0] === '--inspect') {
    const logged = [];
    socket.addEventListener('message', (event) => {
        const message = JSON.parse(event.data);
        if (message.method === 'Runtime.consoleAPICalled' || message.method === 'Runtime.exceptionThrown'
            || message.method === 'Log.entryAdded') {
            logged.push(JSON.stringify(message.params).slice(0, 400));
        }
    });
    await send('Runtime.enable');
    await send('Log.enable');
    const state = await send('Runtime.evaluate', {
        expression: 'JSON.stringify({ href: location.href, ready: document.readyState, error: window.__startupError ?? null, text: document.body?.innerText?.slice(0, 300) })',
        returnByValue: true,
    });
    console.log('page:', state.result?.value);
    await new Promise((resolve) => setTimeout(resolve, 1000));
    console.log('logged:', logged.length ? logged.join('\n') : '(nothing)');
    socket.close();
    process.exit(0);
}

const { root } = await send('DOM.getDocument', { depth: 0 });
const setFiles = async (selector, files) => {
    const { nodeId } = await send('DOM.querySelector', { nodeId: root.nodeId, selector });
    if (!nodeId) {
        throw new Error(`no ${selector} in the page`);
    }
    await send('DOM.setFileInputFiles', { nodeId, files });
};
const evaluate = async (expression) => {
    const { result, exceptionDetails } = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    return result?.value ?? exceptionDetails;
};

const dir = mkdtempSync(join(tmpdir(), 'picked-'));
const [big, small] = [join(dir, 'big.bin'), join(dir, 'small.txt')];
writeFileSync(big, '');
truncateSync(big, 200 * 1024 * 1024);
writeFileSync(small, 'small');
await setFiles('#picked', [big]);
await setFiles('#picked', [small]);
// 5 s: longer than the big file's copy takes
const kept = await evaluate(`(async () => {
    await new Promise((resolve) => setTimeout(resolve, 5000));
    const name = [...document.getElementById('picked').files].map((file) => file.name).join();
    await fetch('/selftest/report', { method: 'POST', body: JSON.stringify({
        ok: name === 'small.txt', name: 'a file picked after a bigger one stays', detail: name }) });
    return name;
})()`);
console.log('picked a big file, then a small one; the input has:', JSON.stringify(kept));
await setFiles('#picked', []);
rmSync(dir, { recursive: true, force: true });

await setFiles('#picked', picked);
if (formFile) {
    await setFiles('#form-file', [formFile]);
}
console.log('selftestPicked():', JSON.stringify(await evaluate('window.selftestPicked()')));
socket.close();
