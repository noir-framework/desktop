// Runs a JavaScript expression in one of the app's pages over DevTools (CDP), as if a person had clicked, and prints
// its value. For WebView2 on Windows, started with --remote-debugging-port (the close tests, close-tests.ps1):
//
//   node cdp-eval.mjs <port> <page path, e.g. /> <expression>
//
// The expression is not awaited: one that starts a long request returns at once.
const [port, path, expression] = process.argv.slice(2);

const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const page = targets.find((target) => target.type === 'page' && new URL(target.url).pathname === path
    && target.url.startsWith('http://app.localhost/'));
if (!page) {
    console.error(`no app page at ${path} among`, targets.map((target) => `${target.type} ${target.url}`));
    process.exit(1);
}

const socket = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = reject;
});
const result = await new Promise((resolve) => {
    socket.onmessage = (event) => {
        const message = JSON.parse(event.data);
        if (message.id === 1) {
            resolve(message.result ?? message.error);
        }
    };
    // userGesture: a click by a person, so a target=_blank link may open its window
    socket.send(JSON.stringify({
        id: 1,
        method: 'Runtime.evaluate',
        params: { expression, userGesture: true, returnByValue: true },
    }));
});
console.log(JSON.stringify(result?.result?.value ?? result?.exceptionDetails ?? result));
socket.close();
