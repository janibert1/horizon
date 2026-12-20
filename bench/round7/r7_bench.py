#!/usr/bin/env python3
"""Round 7 driver (20/12/2026, iMac). r6_bench.py with: a second scenario `smp` (scoreboard teams, ~3000 summoned
entities, observer clocks, hopper rings, crops; same vanilla console commands on both servers), entity counts before and
after the window, optional HPLUG_PROFILE and macOS `sample` of the server process.

usage: r7_bench.py LABEL KIND BOTS BEHAVIOUR [--scenario plain|smp] [--measure 120] [--warmup 30] [--profile] [--sample]
  KIND: paper | h59 (all plugins) | h0 (same engine, zero plugins). Binaries in $R7_BIN (default b1220-bench/rel).
Everything stays inside /Users/jan/horizon-port/b1220-bench, servers listen on 127.0.0.1 only, nice 19."""
import argparse, json, os, re, shutil, socket, statistics, subprocess, sys, threading, time

BASE = "/Users/jan/horizon-port/b1220-bench"
BIN2 = os.environ.get("R7_BIN", BASE + "/rel")
RES = "/Users/jan/horizon-port/horizon/.local/horizon-client/26.3"
RUNNER0 = BIN2 + "/hplug-runner-h0"
BOTS = BIN2 + "/horizon-bots"
PAPER = "/Users/jan/horizon-port/bench-r4/paper-26.3-249.jar"
JAVA = "/Users/jan/horizon-port/java25/jre.bundle/Contents/Home/bin/java"
AIKAR = ("-XX:+UseG1GC -XX:+ParallelRefProcEnabled -XX:MaxGCPauseMillis=200 -XX:+UnlockExperimentalVMOptions "
         "-XX:+DisableExplicitGC -XX:+AlwaysPreTouch -XX:G1NewSizePercent=30 -XX:G1MaxNewSizePercent=40 "
         "-XX:G1HeapRegionSize=8M -XX:G1ReservePercent=20 -XX:G1HeapWastePercent=5 -XX:G1MixedGCCountTarget=4 "
         "-XX:InitiatingHeapOccupancyPercent=15 -XX:G1MixedGCLiveThresholdPercent=90 "
         "-XX:G1RSetUpdatingPauseTimePercent=5 -XX:SurvivorRatio=32 -XX:+PerfDisableSharedMem "
         "-XX:MaxTenuringThreshold=1").split()
PROPS = {"level-seed": "12345", "view-distance": "10", "simulation-distance": "10", "online-mode": "false",
         "white-list": "false", "gamemode": "creative", "force-gamemode": "true", "spawn-protection": "0",
         "max-players": "200", "difficulty": "easy", "sync-chunk-writes": "true"}
DONE = re.compile(r"INFO\]: Done \(")
AVG = re.compile(r"Average time per tick: ([0-9.]+) ?ms")
PCT = re.compile(r"P50: ([0-9.]+) ?ms P95: ([0-9.]+) ?ms P99: ([0-9.]+) ?ms")


def free_port():
    s = socket.socket(); s.bind(("127.0.0.1", 0)); p = s.getsockname()[1]; s.close(); return p


def cpu_seconds(text):
    days, _, rest = text.rpartition("-")
    sec = 0.0
    for p in rest.split(":"):
        sec = sec * 60 + float(p)
    return sec + (float(days) * 86400 if days else 0)


def tree_usage(root):
    out = subprocess.run(["ps", "-A", "-o", "pid=,ppid=,rss=,time="], capture_output=True, text=True).stdout
    rows = {}
    for line in out.splitlines():
        a = line.split()
        if len(a) == 4:
            rows[int(a[0])] = (int(a[1]), int(a[2]) * 1024, cpu_seconds(a[3]))
    tree, front = {root}, [root]
    while front:
        par = front.pop()
        for pid, (ppid, _, _) in rows.items():
            if ppid == par and pid not in tree:
                tree.add(pid); front.append(pid)
    return sum(rows[p][1] for p in tree if p in rows), sum(rows[p][2] for p in tree if p in rows)


class Server:
    def __init__(self, cmd, cwd, log):
        self.lines, self.lock = [], threading.Lock()
        self.log = open(log, "w")
        self.p = subprocess.Popen(cmd, cwd=cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                  text=True, errors="replace")
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.p.stdout:
            with self.lock:
                self.lines.append(line.rstrip("\n"))
            self.log.write(line); self.log.flush()

    def count(self):
        with self.lock:
            return len(self.lines)

    def since(self, n):
        with self.lock:
            return self.lines[n:]

    def wait_done(self, timeout):
        end = time.time() + timeout
        while time.time() < end:
            if any(DONE.search(l) for l in self.since(0)):
                return
            if self.p.poll() is not None:
                raise RuntimeError("server exited: " + "\n".join(self.since(0)[-15:]))
            time.sleep(0.1)
        raise RuntimeError("no Done within %s s" % timeout)

    def console(self, line):
        self.p.stdin.write(line + "\n"); self.p.stdin.flush()

    def stop(self):
        if self.p.poll() is None:
            try:
                self.console("stop"); self.p.wait(timeout=120)
            except Exception:
                self.p.kill(); self.p.wait()
        self.log.close()


def tick_query(server):
    start = server.count(); server.console("tick query")
    end = time.time() + 5; avg = pct = None
    while time.time() < end and (avg is None or pct is None):
        for line in server.since(start):
            m = AVG.search(line)
            if m and avg is None: avg = float(m.group(1))
            m = PCT.search(line)
            if m and pct is None: pct = tuple(float(g) for g in m.groups())
        time.sleep(0.05)
    if avg is None or pct is None:
        return None
    return {"average": avg, "p50": pct[0], "p95": pct[1], "p99": pct[2]}


def setup_horizon(kind, d, port, parallel):
    d.mkdir(parents=True)
    hs = BIN2 + "/horizon-server"
    r = subprocess.run([hs, "init", "--eula", "--world", "world", "--seed", "12345", "--port", str(port),
                        "--no-whitelist", "--offline", "--yes"], cwd=str(d), capture_output=True, text=True)
    if r.returncode:
        raise RuntimeError("init failed " + r.stdout + r.stderr)
    t = (d / "server.toml").read_text()
    runner = RUNNER0 if kind == "h0" else BIN2 + "/hplug-runner"
    t = re.sub(r'^(path = )".*?"', '\\1"%s"' % runner, t, flags=re.M)
    t = re.sub(r'^(resources = )".*?"', '\\1"%s"' % RES, t, flags=re.M)
    t = re.sub(r'^(port = )\d+', '\\g<1>%d' % port, t, flags=re.M)
    t = re.sub(r'^bind = ""( +# listen.*)$', r'bind = "127.0.0.1"\1', t, flags=re.M)
    t = re.sub(r'(\[panel\]\nbind = )".*?"', r'\1""', t)
    t = re.sub(r'(\[discord\][^\[]*?enabled = )true', r'\1false', t, flags=re.S)
    t = re.sub(r'(\[world\][^\[]*?game_mode = )"survival"', r'\1"creative"', t, flags=re.S)
    t, n = re.subn(r"^parallel_tick = (true|false)", "parallel_tick = " + ("true" if parallel else "false"), t, flags=re.M)
    assert n == 1, "no parallel_tick key"
    t = re.sub(r'^(max_players = )\d+', r'\g<1>200', t, flags=re.M)
    t, n = re.subn(r'^(every = )".*?"', r'\1"0"', t, flags=re.M)      # no automatic backups during the window
    t += '\n[anticheat]\nenabled = true\n[anticheat.prediction]\ntolerance = 1000.0\n'
    (d / "server.toml").write_text(t)
    cfg = d / "config/hplug"; cfg.mkdir(parents=True, exist_ok=True)
    # as `hp test` does for other plugins' tests: the login lock, the map-video intro lock and Mojang lookups would
    # change what the (offline, scripted) bots can do; everything else runs on defaults
    (cfg / "horizonsauth.json").write_text('{"enabled": false}')
    (cfg / "mapvideo.json").write_text('{"intro_enabled": false}')
    (cfg / "skins.json").write_text('{"auto_by_name": false}')
    return [hs, "run", "--dir", str(d)]


def setup_paper(d, port, heap):
    d.mkdir(parents=True)
    (d / "server.properties").write_text("".join("%s=%s\n" % kv for kv in dict(PROPS, **{"server-port": str(port)}).items()))
    (d / "eula.txt").write_text("eula=true\n")
    shared = pathlib_shared()
    for n in ("cache", "libraries", "versions"):
        os.makedirs(shared + "/" + n, exist_ok=True)
        os.symlink(shared + "/" + n, str(d / n))
    (d / "bukkit.yml").write_text("settings:\n  connection-throttle: -1\n")
    return [JAVA, "-Xms%s" % heap, "-Xmx%s" % heap] + AIKAR + ["-Duser.timezone=UTC", "-jar", PAPER, "--nogui"]


def pathlib_shared():
    return "/Users/jan/horizon-port/bench-r4/paper-shared"


def load():
    return list(os.getloadavg())


def top_other(skip_pids):
    out = subprocess.run(["ps", "-A", "-o", "pid=,pcpu=,comm="], capture_output=True, text=True).stdout.splitlines()
    rows = []
    for l in out:
        a = l.split(None, 2)
        if len(a) == 3:
            try: rows.append((float(a[1]), a[2][-40:]))
            except ValueError: pass
    return sorted(rows, reverse=True)[:5]


PLATFORM_Y = 180
MOBS = (["cow"] * 4 + ["sheep"] * 4 + ["pig"] * 3 + ["chicken"] * 4 + ["villager"] * 2 + ["husk"] * 2 + ["spider"])


def smp_commands():
    """Vanilla commands that build the SMP-like load on a 128x128 platform above world spawn (identical for both)."""
    y = PLATFORM_Y
    c = ["fill -64 %d -64 63 %d 63 stone" % (y, y)]
    for a in ("-64 %d -64 63 %d -64", "-64 %d 63 63 %d 63", "-64 %d -64 -64 %d 63", "63 %d -64 63 %d 63", "-64 %d 0 63 %d 0"):
        c.append("fill " + a % (y + 1, y + 2) + " glass")
    # 2400 mobs in the north half (60 x 40 grid, 2 x 1.5 blocks apart) and 600 more entities on top of them
    for i in range(2400):
        c.append("summon %s %d.5 %d %.1f {PersistenceRequired:1b}" % (MOBS[i % len(MOBS)], -60 + 2 * (i % 60), y + 1,
                                                                      -61 + 1.5 * (i // 60)))
    for i in range(300):
        c.append("summon armor_stand %d.5 %d %d.5" % (-60 + 2 * (i % 60), y + 1, -62 + 12 * (i // 60)))
        c.append('summon item %d.5 %d %d.5 {Item:{id:"minecraft:stick",count:1},Age:-32768,PickupDelay:32767}'
                 % (-60 + 2 * (i % 60), y + 1, -56 + 12 * (i // 60)))
    # 160 observer clocks, each driving a lamp and a sticky piston
    for i in range(160):
        x, z = -60 + 6 * (i % 20), 4 + 3 * (i // 20)
        c += ["setblock %d %d %d redstone_lamp" % (x + 2, y + 1, z),
              "setblock %d %d %d sticky_piston[facing=up]" % (x - 1, y + 1, z),
              "setblock %d %d %d observer[facing=east]" % (x, y + 1, z),
              "setblock %d %d %d observer[facing=west]" % (x + 1, y + 1, z)]
    # 80 hopper rings carrying a stack round and round
    for i in range(80):
        x, z = -60 + 6 * (i % 20), 30 + 4 * (i // 20)
        for dx, dz, f in ((0, 0, "east"), (1, 0, "south"), (1, 1, "west"), (0, 1, "north")):
            items = '{Items:[{Slot:0b,id:"minecraft:cobblestone",count:16}]}' if (dx, dz) == (0, 0) else ""
            c.append("setblock %d %d %d hopper[facing=%s]%s" % (x + dx, y + 1, z + dz, f, items))
    # crop farm: water strips every 8 blocks, wheat on moist farmland
    c.append("fill -60 %d 47 59 %d 61 farmland[moisture=7]" % (y, y))
    for z in (50, 58):
        c.append("fill -60 %d %d 59 %d %d water" % (y, z, y, z))
    for a, b in ((47, 49), (51, 57), (59, 61)):
        c.append("fill -60 %d %d 59 %d %d wheat" % (y + 1, a, y + 1, b))
    for n, colour in enumerate(("red", "blue", "green", "yellow", "aqua", "gold", "white", "gray")):
        c += ["team add t%d" % n, "team modify t%d color %s" % (n, colour), "team modify t%d friendlyFire false" % n]
    c += ["team join t0 @e[type=cow,limit=100]", "team join t1 @e[type=villager,limit=100]"]
    return c


def setup_smp(srv):
    for c in ("setworldspawn 0 100 0", "gamerule spawn_mobs false", "gamerule spawn_monsters false",
              "forceload add -64 -64 63 63"):
        srv.console(c)
    time.sleep(20)
    for c in smp_commands():
        srv.console(c)


def count(srv, selector):
    n = srv.count(); srv.console("execute if entity @e[%s]" % selector)
    end = time.time() + 60
    while time.time() < end:
        for l in srv.since(n):
            m = re.search(r"(?:[Cc]ount: (\d+)|Test failed)", l)
            if m:
                return int(m.group(1) or 0)
        time.sleep(0.2)
    return None


def redstone_hits(srv):
    """Powered observers seen in 60 samples of 6 clocks spread over ~1.7 s (0 would mean the clocks are not running)."""
    n = srv.count()
    for _ in range(10):
        for i in range(6):
            srv.console("execute if block %d %d %d observer[powered=true]" % (-60 + 6 * i, PLATFORM_Y + 1, 4))
        time.sleep(0.17)
    time.sleep(1)
    return sum("Test passed" in l for l in srv.since(n))


def smp_plugin_config(wd):
    """The bare Paper server has no mob limiter or item clearer: switch the plugins' ones off so that both servers hold
    the same entities (the plugins stay linked and their hooks still run)."""
    cfg = wd / "config/hplug"
    (cfg / "clearlagg.json").write_text(json.dumps({"imported": "defaults", "messages": {}, "prefs": {},
        "config": {"auto-clear": {"enabled": False}, "optimizations": {"mob-spawn-limiter": {"enabled": False}}}}))
    (cfg / "loadguard.json").write_text(json.dumps({"imported": "defaults",
        "config": {"animal-limits": {"enabled": False}, "item-cleanup": {"enabled": False}}}))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("label"); ap.add_argument("kind"); ap.add_argument("bots", type=int); ap.add_argument("behaviour")
    ap.add_argument("--parallel", type=int, default=0); ap.add_argument("--measure", type=int, default=120)
    ap.add_argument("--warmup", type=int, default=30); ap.add_argument("--join-every", type=float, default=0.5)
    ap.add_argument("--scenario", default="plain"); ap.add_argument("--profile", action="store_true")
    ap.add_argument("--sample", action="store_true"); ap.add_argument("--heap", default="6g"); ap.add_argument("--prime", action="store_true")
    a = ap.parse_args()
    out = BASE + "/out"; os.makedirs(out, exist_ok=True)
    wd = __import__("pathlib").Path(BASE + "/work/" + a.label)
    shutil.rmtree(str(wd), ignore_errors=True); wd.parent.mkdir(parents=True, exist_ok=True)
    port = free_port()
    meta = {"label": a.label, "kind": a.kind, "bots": a.bots, "behaviour": a.behaviour, "parallel_tick": a.parallel,
            "scenario": a.scenario,
            "heap": a.heap if a.kind == "paper" else None, "measure_s": a.measure, "warmup_s": a.warmup,
            "date": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "load_before": load(), "top_before": top_other(()),
            "paper_jar": "paper-26.3-249.jar" if a.kind == "paper" else None}
    cmd = setup_paper(wd, port, a.heap) if a.kind == "paper" else setup_horizon(a.kind, wd, port, a.parallel)
    if a.scenario == "smp" and a.kind != "paper":
        smp_plugin_config(wd)
    cmd = ["nice", "-n", "19"] + cmd
    if a.profile:
        os.environ["HPLUG_PROFILE"] = out + "/" + a.label + ".prof"
    t0 = time.time()
    srv = Server(cmd, str(wd), out + "/" + a.label + ".log")
    res = dict(meta)
    try:
        srv.wait_done(600 if a.prime else 300)
        res["start_seconds"] = round(time.time() - t0, 2)
        if a.prime:
            return
        srv.console("gamerule respawn_radius 0"); time.sleep(5)
        if a.scenario == "smp":
            setup_smp(srv)
            res["entities_setup"] = count(srv, "type=!player")
            res["setup_errors"] = sorted({l[-160:] for l in srv.since(0) if re.search(
                r"Unknown or incomplete|Incorrect argument|Expected |not loaded|Unable to summon|Invalid", l)})[:12]
        total = a.bots * a.join_every + a.warmup + a.measure
        bots_p = subprocess.Popen(["true"] if a.bots == 0 else
                                  ["nice", "-n", "19", BOTS, "--server", "127.0.0.1:%d" % port, "--bots", str(a.bots),
                                   "--behaviour", a.behaviour, "--join-every", str(a.join_every),
                                   "--seconds", str(int(total) + (30 if a.scenario == "smp" else 0)), "--seed", "12345", "--report", "-"]
                                  + (["--explore-speed", "8"] if a.behaviour == "mixed" else []),
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        blines = []
        threading.Thread(target=lambda: blines.extend(bots_p.stdout), daemon=True).start()
        time.sleep(a.bots * a.join_every + 3)
        if a.scenario == "smp":
            for n in range(8):
                srv.console("team join t%d @a[team=,limit=%d]" % (n, max(1, a.bots // 8)))
        time.sleep(max(0, a.warmup - 3))
        sampler = None
        if a.sample:
            pids = subprocess.run(["pgrep", "-f", "hplug-runner.*" + a.label], capture_output=True, text=True).stdout.split()
            res["sample_pids"] = pids
        ms = time.time(); rss, cpu, ticks, loads = [], [], [], []
        _, lc = tree_usage(srv.p.pid); lt = time.time(); nq = time.time()
        while time.time() - ms < a.measure:
            time.sleep(1); now = time.time()
            if a.sample and sampler is None and now - ms > 20:
                kids = subprocess.run(["ps", "-A", "-o", "pid=,ppid=,comm="], capture_output=True, text=True).stdout
                target = next((l.split()[0] for l in kids.splitlines() if l.strip().endswith("hplug-runner")
                               or "/hplug-runner" in l), str(srv.p.pid))
                sampler = subprocess.Popen(["sample", target, "20", "-file", out + "/" + a.label + ".sample"],
                                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            r, c = tree_usage(srv.p.pid)
            rss.append(r); cpu.append((c - lc) / (now - lt) * 100); lc, lt = c, now
            if now >= nq:
                q = tick_query(srv)
                if q: ticks.append(q)
                loads.append(os.getloadavg()[0]); nq = now + 5
        res["top_during_end"] = top_other(())
        if sampler:
            sampler.wait(timeout=120)
        if a.scenario == "smp":
            res["entities_end"] = count(srv, "type=!player")
            res["redstone_hits"] = redstone_hits(srv)
        bots_p.wait(timeout=total + 120); time.sleep(0.5)
        samples, rest = [], []
        for line in list(blines):
            try: s = json.loads(line)
            except ValueError: s = None
            if isinstance(s, dict) and "t" in s: samples.append(s)
            elif isinstance(s, dict) and set(s) == {"spawn"}: continue
            else: rest.append(line)
        window = [l for l in samples if l["t"] >= samples[-1]["t"] - a.measure] if samples else []
        summ = json.loads("".join(rest)) if "".join(rest).strip() else {}
        mean = lambda xs: round(statistics.fmean(xs), 2) if xs else None
        res.update({
            "mspt": {k: mean([t[k] for t in ticks]) for k in ("average", "p50", "p95", "p99")},
            "mspt_worst_p99": max([t["p99"] for t in ticks], default=None),
            "mspt_max_avg_window": max([t["average"] for t in ticks], default=None),
            "tps": round(min(20.0, 1000 / max(statistics.fmean([t["average"] for t in ticks]), 1e-9)), 2) if ticks else None,
            "rss_mb": {"mean": mean([r / 1e6 for r in rss]), "max": round(max(rss) / 1e6, 1) if rss else None},
            "cpu_percent": mean(cpu), "tick_queries": len(ticks),
            "chunks_per_second": mean([l["chunks_per_second"] for l in window]),
            "unique_per_second": round((window[-1]["unique"] - window[0]["unique"]) / max(len(window) - 1, 1), 2) if len(window) > 1 else None,
            "waited_ticks_per_second": round((window[-1]["waited_ticks"] - window[0]["waited_ticks"]) / max(len(window) - 1, 1), 2) if len(window) > 1 and "waited_ticks" in window[0] else None,
            "pulled_back": summ.get("pulled_back"), "bots_joined": summ.get("joined"),
            "bots_failed": len([b for b in summ.get("per_bot", []) if b.get("error")]),
            "moved_too_quickly": sum("moved too quickly!" in l for l in srv.since(0)),
            "moved_wrongly": sum("moved wrongly!" in l for l in srv.since(0)),
            "load_during_mean": mean(loads), "load_during_max": round(max(loads), 2) if loads else None,
        })
    except Exception as e:
        res["error"] = str(e)
    finally:
        srv.stop()
        res["load_after"] = load()
        if not a.prime:
            open(out + "/" + a.label + ".json", "w").write(json.dumps(res, indent=1) + "\n")
        print(json.dumps(res))


if __name__ == "__main__":
    main()
