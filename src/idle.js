// Run with `node -e <this file> <timeout in ms> <marker>`: starts the frontend and stops it once
// no test process has used it for that long. It is the only one that does either, so there is
// never a frontend without somebody to stop it.
//
// It prints its address, `<port> <token> <its pid>`, then reads from stdin one line of JSON with the command to run and
// the frontend's identity. The marker is the file where other processes find it.
//
// Each process using the frontend keeps a connection open here. The system closes it when the
// process ends, however it ends, and keeps it while the process is paused. The process sends the
// token and is told `held`, and then the frontend isn't stopped, or `stopping`, and then the
// connection closes when the frontend has ended. When the frontend ends all the same, it is told
// why. It may send `stop`, for a frontend that doesn't work: that waits until everyone still
// connected has asked for it.
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const net = require('node:net');
const timeout = Number(process.argv[1]);
const marker = process.argv[2];
const token = require('node:crypto').randomUUID();
const GRACE_MS = 5000;

// Each user's connection, and whether it asked for the stop.
const users = new Map();
let address;
let frontend;
let idle;
let stopping = false;

// Everything the command started is in its process group, which may outlive its first process.
const signal = name => {
    try {
        return Boolean(frontend?.pid) && process.kill(-frontend.pid, name);
    } catch {
        return false;
    }
};
const ends = async (name, within) => {
    const deadline = Date.now() + within;
    signal(name);
    while (signal(0)) {
        if (Date.now() > deadline) return false;
        await new Promise(resolve => setTimeout(resolve, 100));
    }
    return true;
};
const end = async reason => {
    if (stopping) return;
    stopping = true;
    for (const socket of users.keys()) socket.write(`${reason}\n`);
    if (!(await ends('SIGTERM', GRACE_MS))) await ends('SIGKILL', 1000);
    try {
        if (fs.readFileSync(marker, 'utf8').endsWith(address)) fs.unlinkSync(marker);
    } catch {
        // It is gone, or it stays and leads nowhere.
    }
    process.exit();
};
const update = () => {
    clearTimeout(idle);
    if (stopping) return;
    if (users.size === 0) idle = setTimeout(end, timeout, 'stopping');
    else if ([...users.values()].every(Boolean)) end('stopping');
};

const heard = (socket, line) => {
    if (users.has(socket)) {
        if (line !== 'stop') return socket.destroy();
        users.set(socket, true);
    } else {
        if (line !== token) return socket.destroy();
        socket.write(stopping ? 'stopping\n' : 'held\n');
        if (stopping) return;
        users.set(socket, false);
    }
    update();
};
const listener = net.createServer(socket => {
    let rest = '';
    socket.on('error', () => {});
    socket.on('data', data => {
        const lines = (rest + data).split('\n');
        rest = lines.pop();
        if (rest.length > 100) socket.destroy();
        for (const line of lines) if (!socket.destroyed) heard(socket, line);
    });
    socket.once('close', () => {
        if (users.delete(socket)) update();
    });
});
listener.listen(0, '127.0.0.1', () => {
    address = `${listener.address().port} ${token} ${process.pid}`;
    console.log(address);
});
// Its reader goes away after the first line.
process.stdout.on('error', () => {});

const launch = ({ command, args, cwd, env, identity }) => {
    if (stopping) return;
    const failed = error => end(`the command couldn't start: ${error.message}`);
    try {
        // This process's stderr is the frontend's log.
        frontend = spawn(command, args, { cwd, env, detached: true, stdio: ['ignore', 2, 2] });
        frontend.once('error', failed);
        frontend.once('exit', (code, name) =>
            end(`the command ended with ${name ? `signal ${name}` : `code ${code}`}`),
        );
        if (!frontend.pid) return;
        // The process that asked for this may be gone, so nobody may see the marker half written.
        const beside = `${marker}.${token}`;
        fs.writeFileSync(beside, `${frontend.pid}\n${identity}\n${address}`, { mode: 0o600, flag: 'wx' });
        fs.renameSync(beside, marker);
    } catch (error) {
        failed(error);
    }
};
let request = '';
process.stdin.setEncoding('utf8');
process.stdin.on('error', () => {});
process.stdin.on('data', data => {
    request += data;
    if (!request.endsWith('\n')) return;
    launch(JSON.parse(request));
    process.stdin.destroy();
});
// The process that started this one failed or died before it asked for a frontend.
process.stdin.once('close', () => {
    if (!request.endsWith('\n')) end('stopping');
});
