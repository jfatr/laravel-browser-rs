#!/usr/bin/env python3
"""Measure the engines in turns on the pages of tests/fixtures/engines: see README.md beside this file.

Linux only, as root on a machine that does nothing else: a cgroup of its own counts the CPU time of each
run, Node and Chrome included, whoever their parent is.
"""
import argparse
import json
import os
import re
import shutil
import signal
import statistics
import subprocess
import tempfile
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
RUST = [
    ("playwright", ""),
    ("playwright", "prewarm"),
    ("playwright-page-waits", ""),
    ("playwright-page-waits", "prewarm"),
    ("direct", ""),
    ("direct", "prewarm"),
    ("direct-unsteady", ""),
    ("direct-unsteady", "prewarm"),
]
# On another browser, which --cdp or --bareweb starts: only when --only names them.
OTHERS = ["playwright-cdp", "direct-cdp", "bareweb"]
SCENARIOS = 12
# How many seconds a run may take, and what it started may outlive it.
LONGEST = 600
LEFT = 10


class Group:
    """A cgroup, of version 1 or 2, that a run and all it starts belong to."""

    def __init__(self):
        base = Path("/sys/fs/cgroup")
        self.second = (base / "cgroup.controllers").exists()
        self.path = (base if self.second else base / "cpuacct") / f"engines-{os.getpid()}"
        self.path.mkdir()

    def join(self):
        (self.path / "cgroup.procs").write_text(str(os.getpid()))

    def processes(self):
        return [int(pid) for pid in (self.path / "cgroup.procs").read_text().split()]

    def cpu(self):
        if self.second:
            return int(re.search(r"usage_usec (\d+)", (self.path / "cpu.stat").read_text())[1]) / 1e6
        return int((self.path / "cpuacct.usage").read_text()) / 1e9

    def kill(self):
        for pid in self.processes():
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass

    def is_empty_within(self, seconds):
        limit = time.monotonic() + seconds
        while self.processes() and time.monotonic() < limit:
            time.sleep(0.01)
        return not self.processes()

    def close(self):
        self.path.rmdir()


def count(text):
    """A number of the command line that has to be one or more."""
    number = int(text)
    if number < 1:
        raise argparse.ArgumentTypeError(f"{text} is less than 1")
    return number


def memory(pids):
    """Proportional memory in MiB: what several processes share counts once. By kind of process."""
    kinds = {}
    for pid in pids:
        try:
            rollup = Path(f"/proc/{pid}/smaps_rollup").read_text()
            command = Path(f"/proc/{pid}/cmdline").read_bytes()
        except OSError:
            continue
        found = re.search(r"^Pss:\s+(\d+)", rollup, re.M)
        program = os.path.basename(command.split(b"\0")[0].decode(errors="replace"))
        kind = "chrome" if "chrom" in program else program if program in ("node", "blood-browser", "bareweb") else "runner"
        if found:
            kinds[kind] = kinds.get(kind, 0) + int(found[1]) / 1024
    return kinds


def run(command, group, env, cwd, sample):
    """Run a command to its end, and wait until nothing it started is left."""
    peak = {"total": 0}
    done = threading.Event()

    def watch():
        while not done.wait(0.05):
            kinds = memory(group.processes())
            total = sum(kinds.values())
            if total > peak["total"]:
                peak.clear()
                peak.update(kinds, total=total)

    watcher = threading.Thread(target=watch, daemon=True)
    # Files and not pipes, whose end would wait for whatever still has them open.
    with tempfile.TemporaryFile("w+") as output, tempfile.TemporaryFile("w+") as errors:
        process = None
        try:
            if sample:
                watcher.start()
            before = group.cpu()
            start = time.monotonic()
            process = subprocess.Popen(command, cwd=cwd, env=env, stdout=output, stderr=errors, preexec_fn=group.join)
            try:
                process.wait(LONGEST)
                problem = f"failed with {process.returncode}" if process.returncode else None
            except subprocess.TimeoutExpired:
                problem = f"took more than the {LONGEST} seconds a run may take"
            wall = time.monotonic() - start
            if problem is None and not group.is_empty_within(LEFT):
                problem = "left processes behind"
        finally:
            done.set()
            if watcher.ident:
                watcher.join()
            # Nothing is left of a run that ended well: this is for the others, an interrupted one too.
            while not group.is_empty_within(0.1):
                group.kill()
                if process:
                    process.poll()
            if process:
                process.wait()
        output.seek(0)
        errors.seek(0)
        printed = output.read()
        if problem:
            raise SystemExit(f"{command} {problem}\n{printed[-3000:]}\n{errors.read()[-3000:]}")
    measured = {"wall_ms": wall * 1000, "cpu_ms": (group.cpu() - before) * 1000}
    if sample:
        measured["peak_mib"] = peak
    return measured, printed


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--rounds", type=count, default=10)
    parser.add_argument("--workers", type=count, nargs="+", default=[1, 4])
    parser.add_argument("--repeats", type=count, default=3, help="of the scenarios, per worker count up to 2")
    parser.add_argument("--only", nargs="+", help="names of engines, with +prewarm")
    parser.add_argument("--cdp", help="the command that starts the browser of playwright-cdp and direct-cdp")
    parser.add_argument("--bareweb", help="the command that starts bareweb")
    parser.add_argument("--scenarios", help="names of scenarios with commas between them, instead of all")
    parser.add_argument("--memory", action="store_true", help="sample the memory, which slows the runs")
    parser.add_argument("--binary", default=ROOT / "target/release/examples/engine-bench")
    parser.add_argument("--pest", help="a folder with Pest Browser and Playwright installed, such as baseline")
    parser.add_argument("--php", default="php", help="the PHP that runs Pest")
    parser.add_argument("--output", required=True)
    arguments = parser.parse_args()

    names = [name + (f"+{option}" if option else "") for name, option in RUST]
    if arguments.pest:
        names.append("pest")
    names = [name for name in names + OTHERS if name in (arguments.only or names)]
    pest = server = profiles = None
    samples = []
    group = Group()
    try:
        # The sweep of an interrupted run takes what deletes its browser profiles too, so they go in here.
        profiles = tempfile.mkdtemp(prefix="engines-")
        own = dict(os.environ, TMPDIR=profiles)
        for key, value in (("ENGINES_CDP", arguments.cdp), ("ENGINES_BAREWEB", arguments.bareweb),
                           ("ENGINES_SCENARIOS", arguments.scenarios)):
            if value:
                own[key] = value
        server = subprocess.Popen(["php", "-S", "127.0.0.1:0", str(ROOT / "tests/fixtures/engines/router.php")],
                                  env=dict(os.environ, PHP_CLI_SERVER_WORKERS="6"), stdout=subprocess.DEVNULL,
                                  stderr=subprocess.PIPE, text=True)
        url = re.search(r"http://[\d.]+:\d+", next(line for line in server.stderr if "http://" in line))[0]
        threading.Thread(target=server.stderr.read, daemon=True).start()
        for workers in arguments.workers:
            repeats = arguments.repeats if workers <= 2 else arguments.repeats * 2
            if arguments.pest:
                # Pest shares files out between its workers, not tests: a copy for each repeat.
                if pest:
                    shutil.rmtree(pest)
                pest = Path(tempfile.mkdtemp(prefix="Engines", dir=arguments.pest))
                for copy in range(repeats):
                    shutil.copy(HERE / "EnginesTest.php", pest / f"Copy{copy}Test.php")
            for turn in range(arguments.rounds + 1):
                # Another engine begins each round, and the first round only warms up.
                order = names[turn % len(names):] + names[: turn % len(names)]
                for name in order:
                    if name == "pest":
                        command = [arguments.php, "vendor/bin/pest", f"--test-directory={pest.name}", "--colors=never",
                                   "--no-coverage"]
                        if workers > 1:
                            command += ["--parallel", f"--processes={workers}"]
                        command.append(pest.name)
                        measured, _ = run(command, group, dict(own, ENGINES_URL=url), arguments.pest, arguments.memory)
                        measured["tests"] = repeats * SCENARIOS
                    else:
                        engine, _, option = name.partition("+")
                        command = [str(arguments.binary), engine, str(workers), str(repeats), url] + [option] * bool(option)
                        measured, output = run(command, group, own, ROOT, arguments.memory)
                        measured.update(json.loads(output))
                    if turn > 0:
                        samples.append({"engine": name, "workers": workers, "round": turn, **measured})
    finally:
        try:
            if server:
                server.terminate()
            if pest:
                shutil.rmtree(pest, ignore_errors=True)
            if profiles:
                shutil.rmtree(profiles, ignore_errors=True)
        finally:
            group.close()
    model = re.search(r"model name\s*: (.*)", Path("/proc/cpuinfo").read_text())
    machine = {"cores": os.cpu_count(), "cpu": model and model[1],
               "memory_gib": round(os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / 2**30, 1)}
    Path(arguments.output).write_text(json.dumps({"machine": machine, "samples": samples}) + "\n")
    report(samples)


def middle(values):
    """The median and the interquartile range."""
    low, half, high = statistics.quantiles(values, n=4) if len(values) > 1 else values * 3
    return f"{half:.0f} ({low:.0f}-{high:.0f})"


def report(samples):
    for workers in sorted({sample["workers"] for sample in samples}):
        print(f"\n{workers} worker(s): median (quartiles)")
        print("| engine | first page ms | tests ms | ms per test | process ms | CPU ms | peak MiB |")
        print("|---|---|---|---|---|---|---|")
        for name in dict.fromkeys(sample["engine"] for sample in samples):
            of = [sample for sample in samples if (sample["engine"], sample["workers"]) == (name, workers)]
            if not of:
                continue
            def column(key):
                return middle([sample[key] for sample in of]) if key in of[0] else "-"
            each = "-"
            if "suite_ms" in of[0]:
                each = f'{statistics.median(sample["suite_ms"] / sample["tests"] for sample in of):.1f}'
            peak = middle([sample["peak_mib"]["total"] for sample in of]) if "peak_mib" in of[0] else "-"
            print(f'| {name} | {column("ready_ms")} | {column("suite_ms")} | {each} | {column("wall_ms")} | {column("cpu_ms")} | {peak} |')


if __name__ == "__main__":
    main()
