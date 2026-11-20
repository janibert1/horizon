#!/usr/bin/env python3
"""False-positive / positive-control run of the native anticheat's new checks with horizon-bots.

Starts the hplug runner server (grimcompat's fixture), runs legit bots (Java names and Bedrock-prefixed
`.Be` names) and cheating bots against it one scenario at a time, and prints how many flags of each check
each bot name got (logs/anticheat.log). Bots send no keys, so `prediction` flags them by design: it is
listed apart. A bot is not a real client: this does not replace a run with real Java and Bedrock players.

    python3 -I hplug/plugins/grimcompat/fp/run_fp.py [report.md]
"""
import collections, importlib.machinery, importlib.util, os, pathlib, re, shutil, signal, subprocess, sys, tempfile, time

ROOT = pathlib.Path(__file__).resolve().parents[4]
loader = importlib.machinery.SourceFileLoader("hp", str(ROOT / "hplug/hp"))
spec = importlib.util.spec_from_loader("hp", loader)
hp = importlib.util.module_from_spec(spec)
loader.exec_module(hp)
BOTS = hp.TARGET / "horizon-bots"
FIXTURE = ROOT / "hplug/plugins/grimcompat/fixture"

SCENARIOS = [
    # (title, [(args...)] run together, seconds)
    ("legit Java bots (mixed walk/explore/idle)", [["--bots", "4", "--behaviour", "mixed", "--name", "Java"]], 30),
    ("legit Bedrock-named bots (.Be, same moves)", [["--bots", "3", "--behaviour", "mixed", "--name", ".Be"]], 30),
    ("control: timer 1.5x (Tmr)", [["--bots", "1", "--behaviour", "walk", "--name", "Tmr", "--timer", "1.5"]], 20),
    ("control: attacks without swing (Ns)", [["--bots", "1", "--behaviour", "idle", "--name", "NsVictim"],
                                             ["--bots", "1", "--behaviour", "idle", "--name", "Ns", "--attack", "NsVictim0", "--attack-after", "4", "--no-swing"]], 25),
    ("control: attacks with swing, from wherever the bot is (Atk)", [["--bots", "1", "--behaviour", "idle", "--name", "AtkVictim"],
                                             ["--bots", "1", "--behaviour", "idle", "--name", "Atk", "--attack", "AtkVictim0", "--attack-after", "4"]], 25),
    ("control: 4 block uses a tick, 80 a second (Use)", [["--bots", "1", "--behaviour", "flood-use", "--flood", "8", "--name", "Use"]], 15),
    ("control: attacks with swing from 5 blocks above, then 12 (Far)", [["--bots", "1", "--behaviour", "idle", "--name", "FarVictim"],
                                             ["--bots", "1", "--behaviour", "idle", "--height", "29", "--name", "Far", "--attack", "FarVictim0", "--attack-after", "4"]], 25),
    ("control: 100 rotations a tick (Rot)", [["--bots", "1", "--behaviour", "flood-packets", "--flood", "100", "--name", "Rot"]], 15),
]

ONLY = os.environ.get("FP_ONLY")
if ONLY:
    SCENARIOS[:] = [s for s in SCENARIOS if any(o in s[0] for o in ONLY.split("|"))]

def main():
    out = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else None
    import socket
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0)); port = str(s.getsockname()[1])
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="hp-fp-grimcompat-"))
    hs = hp.init_server(tmp, port)
    shutil.copytree(FIXTURE, tmp, dirs_exist_ok=True, ignore=shutil.ignore_patterns("server.toml.append"))
    with open(tmp / "server.toml", "a") as t:
        t.write('\n[anticheat]\nalerts = false\nbedrock_prefix = "."\nbedrock_exempt = ["timer", "combat", "hitbox", "autoclicker", "aim", "place"]\n')
    # the bots need creative + flight like the other bot checks
    t = (tmp / "server.toml").read_text()
    log = tmp / "server.log"
    f = open(log, "w")
    proc = subprocess.Popen(["nice", "-n", "19", hs, "run", "--dir", str(tmp)], stdout=f, stderr=subprocess.STDOUT, start_new_session=True)
    rows = []
    try:
        hp.wait_ready(log, proc)
        aclog = tmp / "logs" / "anticheat.log"
        seen = 0
        for title, procs, seconds in SCENARIOS:
            ps = []
            for args in procs:
                ps.append(subprocess.Popen([str(BOTS), "--server", f"127.0.0.1:{port}", "--seconds", str(seconds), *args],
                                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
            for p in ps:
                try: p.wait(seconds + 60)
                except subprocess.TimeoutExpired: p.kill()
            time.sleep(1)
            lines = aclog.read_text(errors="replace").splitlines() if aclog.exists() else []
            new, seen = lines[seen:], len(lines)
            count = collections.Counter()
            for l in new:
                m = re.match(r"\[[^\]]+\] (\S+) failed (\w+) \((exempt|VL [\d.]+)\)", l)
                if m: count[(m.group(1), m.group(2), "exempt" if m.group(3) == "exempt" else "counted")] += 1
            rows.append((title, count, new))
    finally:
        try: os.killpg(proc.pid, signal.SIGTERM)
        except ProcessLookupError: pass
        try: proc.wait(20)
        except subprocess.TimeoutExpired: os.killpg(proc.pid, signal.SIGKILL)
        f.close()
    text = ["# False-positive run (horizon-bots, native anticheat, monitor mode)\n",
            f"server folder: {tmp}\n"]
    for title, count, new in rows:
        text.append(f"\n## {title}\n")
        if not count:
            text.append("no flags\n")
            continue
        by = collections.defaultdict(collections.Counter)
        for (name, check, kind), n in count.items():
            by[(re.sub(r"\d+$", "", name), check, kind)][name] += n
        text.append("| bot name | check | flags | bots |\n|---|---|---|---|\n")
        for (prefix, check, kind), names in sorted(by.items()):
            text.append(f"| {prefix} | {check}{' (exempt)' if kind == 'exempt' else ''} | {sum(names.values())} | {len(names)} |\n")
        text.append("\nfirst lines:\n```\n" + "\n".join(new[:3]) + "\n```\n")
    report = "".join(text)
    print(report)
    if out: out.write_text(report)

main()
