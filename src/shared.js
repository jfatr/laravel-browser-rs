// Run with `node -e <this file> <Playwright's cli.js> <limit>`: one endpoint in front of up to
// `limit` Chromium processes. A Chromium does most of the work of opening contexts and pages on
// one thread, so test processes running at the same time each get their own while there are
// enough. One after another, they all use the first.
//
// Every further Chromium has its own Node process, `... worker <path>`, which this one hands the
// client's socket to, so no traffic of its tests passes through here.
const net = require('node:net');
const { spawn } = require('node:child_process');
const [node, cli, limit, workerPath] = process.argv;
const { chromium } = require(require('node:path').dirname(cli));
const worker = limit === 'worker';
const path = worker ? workerPath : `/${require('node:crypto').randomUUID()}`;

(async () => {
    // Closing stdin requests shutdown, including when the runner exits unexpectedly; a worker
    // stops with the process that started it.
    const stopped = new Promise(resolve => {
        if (worker) {
            process.once('disconnect', resolve);
        } else {
            process.stdin.once('end', resolve);
            process.stdin.resume();
        }
    });
    const browser = await chromium.launchServer({
        host: '127.0.0.1', port: 0, wsPath: path, timeout: 20000,
    });
    const closed = new Promise(resolve => browser.once('close', resolve));
    const { port } = new URL(browser.wsEndpoint());

    const serve = (socket, released) => {
        const upstream = net.connect(port, '127.0.0.1');
        for (const [from, to] of [[socket, upstream], [upstream, socket]]) {
            from.setNoDelay(true);
            from.on('error', () => {});
            from.once('close', () => to.destroy());
            from.pipe(to);
        }
        socket.once('close', released);
    };

    if (worker) {
        // The owner may be gone already, which `stopped` handles.
        const released = () => process.connected && process.send('released', () => {});
        // The socket is missing when the client left before it got here.
        process.on('message', (_, socket) => (socket ? serve(socket, released) : released()));
        process.send('ready');
        await Promise.race([stopped, closed]);
        await browser.close();
        process.exit(0);
    }

    const first = { clients: 0, open: async socket => serve(socket, () => first.clients--) };
    const pool = [first];
    const workers = new Set();
    const grow = () => {
        const child = spawn(node, [...process.execArgv, cli, 'worker', path], {
            stdio: ['ignore', 'ignore', 'inherit', 'ipc'],
        });
        workers.add(child);
        const ready = new Promise((resolve, reject) => {
            child.on('message', message => (message === 'ready' ? resolve() : slot.clients--));
            child.on('error', reject);
            child.once('close', () => {
                workers.delete(child);
                if (pool.includes(slot)) pool.splice(pool.indexOf(slot), 1);
                reject(new Error('a shared Chromium stopped'));
            });
        });
        const slot = {
            clients: 0,
            open: async socket => {
                await ready;
                child.send('client', socket, () => {});
            },
        };
        pool.push(slot);
        return slot;
    };
    const listener = net.createServer({ pauseOnConnect: true }, async socket => {
        socket.on('error', () => {});
        const idlest = pool.reduce((a, b) => (b.clients < a.clients ? b : a));
        const slot = idlest.clients > 0 && pool.length < Number(limit) ? grow() : idlest;
        slot.clients++;
        try {
            await slot.open(socket);
        } catch (error) {
            console.error(error);
            first.clients++;
            first.open(socket);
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
            child.once('close', resolve);
            if (child.connected) child.disconnect();
        })),
    ]);
    process.exit(0);
})().catch(error => { console.error(error); process.exit(1); });
