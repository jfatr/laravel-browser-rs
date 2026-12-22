// Run with `node -e <this file> <Playwright's cli.js> <limit>`: one endpoint in front of up to
// `limit` Chromium processes. A Chromium does most of the work of opening contexts and pages on
// one thread, so test processes running at the same time each get their own while there are
// enough. One after another, they all use the first.
//
// Every further Chromium has its own Node process, this file run as `... worker`. This one keeps
// every client's socket and only copies bytes, so it can tell when a Chromium goes away.
const net = require('node:net');
const { spawn } = require('node:child_process');
const [node, cli, limit] = process.argv;
const { chromium } = require(require('node:path').dirname(cli));
// Clients need the path to connect, so it stays out of the arguments, which every user can list.
const PATH_KEY = 'LARAVEL_BROWSER_SHARED_PATH';
const worker = limit === 'worker';
const path = worker ? process.env[PATH_KEY] : `/${require('node:crypto').randomUUID()}`;
// How long clients wait for a Chromium to start. They give up after 10 s in all.
const START_MS = 5000;

(async () => {
    // Closing stdin requests shutdown, including when the owner exits unexpectedly.
    const stopped = new Promise(resolve => process.stdin.once('end', resolve));
    process.stdin.resume();
    const browser = await chromium.launchServer({
        host: '127.0.0.1', port: 0, wsPath: path, timeout: 20000,
    });
    const closed = new Promise(resolve => browser.once('close', resolve));
    const { port } = new URL(browser.wsEndpoint());

    if (worker) {
        console.log(port);
        await Promise.race([stopped, closed]);
        await browser.close();
        process.exit(0);
    }

    const first = { clients: 0, port };
    // The Chromium processes to choose from. One that is slow to start is out until it does.
    const pool = new Set([first]);
    const workers = new Set();
    const grow = () => {
        const child = spawn(node, [...process.execArgv, cli, 'worker'], {
            env: { ...process.env, [PATH_KEY]: path },
            stdio: ['pipe', 'pipe', 'inherit'],
        });
        const slot = { clients: 0 };
        workers.add(child);
        pool.add(slot);
        slot.port = new Promise((resolve, reject) => {
            const leave = reason => {
                pool.delete(slot);
                reject(new Error(`a shared Chromium ${reason}`));
            };
            const late = setTimeout(leave, START_MS, 'is slow to start');
            const stop = () => {
                clearTimeout(late);
                workers.delete(child);
                leave('stopped');
            };
            // Before touching its streams, which it lacks when it couldn't be spawned.
            child.once('error', stop);
            child.once('exit', stop);
            child.stdin.on('error', () => {});
            child.stdout.once('data', line => {
                if (!workers.has(child)) return;
                clearTimeout(late);
                slot.port = Number(line);
                pool.add(slot);
                resolve(slot.port);
            });
        });
        return slot;
    };
    const serve = (socket, port) => new Promise((resolve, reject) => {
        const upstream = net.connect({ port, host: '127.0.0.1', noDelay: true });
        upstream.once('error', reject);
        upstream.once('connect', () => {
            for (const [from, to] of [[socket, upstream], [upstream, socket]]) {
                from.on('error', () => {});
                from.once('close', () => to.destroy());
                from.pipe(to);
            }
            resolve();
        });
    });
    const listener = net.createServer({ pauseOnConnect: true, noDelay: true }, async socket => {
        let slot = [...pool].reduce((a, b) => (b.clients < a.clients ? b : a));
        if (slot.clients > 0 && workers.size + 1 < Number(limit)) slot = grow();
        slot.clients++;
        socket.on('error', () => {});
        socket.once('close', () => slot.clients--);
        try {
            await serve(socket, await slot.port);
        } catch (error) {
            console.error(error);
            if (socket.destroyed) return;
            slot.clients--;
            slot = first;
            slot.clients++;
            await serve(socket, first.port).catch(() => socket.destroy());
        }
    });
    await new Promise((resolve, reject) => {
        listener.once('error', reject);
        listener.listen(0, '127.0.0.1', resolve);
    });
    console.log(`ws://127.0.0.1:${listener.address().port}${path}`);

    await Promise.race([stopped, closed]);
    listener.close();
    await Promise.all([
        browser.close(),
        ...[...workers].map(child => new Promise(resolve => {
            child.once('exit', resolve);
            child.stdin.end();
        })),
    ]);
    process.exit(0);
})().catch(error => { console.error(error); process.exit(1); });
