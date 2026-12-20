#!/usr/bin/env python3
"""End to end: every RCON command our tools send, against a real Horizon server with all plugins.

The server (hplug-runner) and its test players run here or, with --ssh, on a build host whose RCON port is
tunnelled back. The callers' own code then talks to it: Ori's `rcon_cmd` and reply parsers, the shop's
`rcon.js` with server.js's regexes, the Reddit bot's stats function, mc-orchestrator's check scripts. The
callers are only read. Passwords are random per run; the server listens on loopback.

  rcon_e2e.py --bin DIR --resources DIR [--ssh user@host --remote-tree DIR] --mcrcon PATH [--callers HOME]
  (PATH: the `mcrcon` command of the PyPI package `mcrcon`, which takes `--password`, as the callers pass it)
  rcon_e2e.py serve ...   (internal: the server and the players)
Exit 0 when every check passes. --dump FILE keeps the replies.

Migrated data: --data DIR (on the server host) lays a converted server folder (world, config/hplug, plugins,
ops/whitelist/bans; credentials already blanked) over the fresh one, and --expect DIR (a copy of it on this host)
checks the replies against its stores. The server and the players then run under macOS `sandbox-exec` with
outbound network denied; the run is refused where that is not available.
"""
import argparse, ast, asyncio, importlib.machinery, importlib.util, json, os, pathlib, queue, re, secrets, shlex, shutil, signal
import socket, struct, subprocess, sys, tempfile, threading, time, types

HERE = pathlib.Path(__file__).resolve().parent
# loopback only: no outbound TCP, UDP or DNS (real data must not reach any outside service)
SANDBOX = ('(version 1)(allow default)(deny network*)(allow network-bind (local ip "localhost:*"))'
           '(allow network-inbound (local ip "localhost:*"))(allow network-outbound (remote ip "localhost:*"))')


# ---------------------------------------------------------------- serve: the server and its players
def descendants(pid):
    """{pid: process group} of every process below `pid`."""
    out = subprocess.run(["ps", "-A", "-o", "pid=,ppid=,pgid="], capture_output=True, text=True, check=True).stdout
    rows = [tuple(map(int, line.split())) for line in out.splitlines()]
    found, parents = {}, [pid]
    while parents:
        parent = parents.pop()
        for child, its_parent, group in rows:
            if its_parent == parent and child not in found:
                found[child] = group
                parents.append(child)
    return found


def group_runs(group):
    try:
        os.killpg(group, 0)
        return True
    except (ProcessLookupError, PermissionError):
        return False


def stop_server(server, srv, grace=150):
    """Ends the supervisor and its engine, then removes `srv`. The engine has a process group of its own,
    and the supervisor gives it 120 s to save: `grace` outlasts that. `srv` stays while anything runs."""
    groups = {server.pid, *descendants(server.pid).values()}  # looked up while the engine is still its child
    try:
        os.killpg(server.pid, signal.SIGTERM)
        server.wait(grace)
    except (ProcessLookupError, subprocess.TimeoutExpired):
        pass
    groups.update(descendants(server.pid).values())
    for group in groups:
        if group_runs(group):
            os.killpg(group, signal.SIGKILL)
    server.wait(10)
    end = time.time() + 10
    while any(map(group_runs, groups)):
        if time.time() > end:
            print(f"the server did not end; {srv} is left", file=sys.stderr, flush=True)
            return False
        time.sleep(0.1)
    shutil.rmtree(srv, ignore_errors=True)
    return True


def serve(a):
    loader = importlib.machinery.SourceFileLoader("hp", str(HERE.parent / "hplug/hp"))
    os.environ["HP_BIN_DIR"], os.environ["HP_RESOURCES"] = a.bin, a.resources
    hp = importlib.util.module_from_spec(importlib.util.spec_from_loader("hp", loader))
    loader.exec_module(hp)
    password = sys.stdin.readline().strip()
    srv = pathlib.Path(tempfile.mkdtemp(prefix="rcon-e2e-"))
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = str(s.getsockname()[1])
    hs = hp.init_server(srv, port)
    jail = []
    if a.data:
        if not shutil.which("sandbox-exec"):
            sys.exit("--data needs sandbox-exec (outbound network denied)")
        jail = ["sandbox-exec", "-p", SANDBOX]
        toml = (srv / "server.toml").read_text()
        # clones the files where the file system can (APFS): a real world is gigabytes
        subprocess.run(["cp", "-c", "-R", f"{a.data}/.", str(srv)], check=True)
        (srv / "server.toml").write_text(toml)
    toml = (srv / "server.toml").read_text()
    extra = f'enable-rcon = true\n"rcon.port" = {a.rport}\n"rcon.password" = "{password}"\nhorizon-pregen = true\nallow-flight = true\n'
    assert "\n[properties]\n" in toml
    (srv / "server.toml").write_text(toml.replace("\n[properties]\n", "\n[properties]\n" + extra, 1))
    conf = srv / "config/hplug"
    conf.mkdir(parents=True, exist_ok=True)
    # as `hp test`: test players cannot log in, watch an intro or ask Mojang for a skin
    for name, value in {"horizonsauth": {"enabled": False}, "mapvideo": {"intro_enabled": False},
                        "skins": {"auto_by_name": False}, "locatorbarlimiter": {"enabled": False},
                        "resetvote": {"min_playtime_hours": 0}, "trustedhelperguard": {"trusted_players": ["helperx"]}}.items():
        store = conf / f"{name}.json"   # a migrated store keeps its data beside these settings
        store.write_text(json.dumps({**(json.loads(store.read_text()) if store.is_file() else {}), **value}))
    if a.data:   # listeners that would otherwise take every interface
        for name, key in (("voicechat", "bind"), ("votifier", "host")):
            store = conf / f"{name}.json"
            store.write_text(json.dumps({**(json.loads(store.read_text()) if store.is_file() else {}), key: "127.0.0.1"}))
    log = open(srv / "server.log", "w")
    # stdin is the driver's: the server (its console reads stdin) and the bots must not eat those lines
    server = subprocess.Popen([*jail, "nice", "-n", "19", hs, "run", "--dir", str(srv)], stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
    bots, lock = [], threading.Lock()

    def say(line):
        with lock:
            print(line, flush=True)

    def bot(name, script):
        p = subprocess.Popen([*jail, str(pathlib.Path(a.bin) / "hp-client"), "--server", f"127.0.0.1:{port}", "--name", name, "--script", script], stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        bots.append(p)

        def pump():
            for line in p.stdout:
                say(f"BOT {name} {line.rstrip()}")
            say(f"BOT {name} EXITED {p.wait()}")
        threading.Thread(target=pump, daemon=True).start()

    def stop():
        for p in bots:
            p.kill()
        signal.signal(signal.SIGTERM, signal.SIG_IGN)  # a second one must not cut the cleanup short
        stop_server(server, srv)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    try:
        hp.wait_ready(srv / "server.log", server, 300 if a.data else 90)
        say(f"READY {srv}")
        def until(token):      # one `await` gives up after 90 s; the driver can be further behind than that
            return "; ".join([f"await {token}"] * 6)
        bot("Tester", f"wait 8; cmd rewards weblink; {until('GO-MSG')}; cmd msg @a[name=Buddy] BOTSEL-token; "
                      f"{until('GO-TEAM')}; cmd teammsg BOTTEAM-token; wait 600")
        bot("Buddy", "wait 600")
        bot("helperx", f"{until('GO-HELPER')}; cmd gamemode creative; wait 600")
        bot("Kickme", "wait 600")
        for line in sys.stdin:     # the driver closes it when it is done
            if line.startswith("LOG "):
                text = (srv / "server.log").read_text(errors="replace")
                for hit in [l for l in text.splitlines() if line[4:].strip() in l][-20:]:
                    say(f"LOG {hit}")
                say("LOGEND")
            elif line.startswith("CMD "):  # the control endpoint's console, as the panel uses it
                out = subprocess.run([hs, "--dir", str(srv), "cmd", *line[4:].split()], capture_output=True, text=True, timeout=30)
                for reply in (out.stdout + out.stderr).splitlines():
                    say(f"CMD {reply}")
                say("CMDEND")
    finally:
        stop()


# ---------------------------------------------------------------- driver
class Server:
    def __init__(self, a, password):
        inner = ["python3", "-u"]
        args = ["serve", "--bin", a.bin, "--resources", a.resources, "--rport", str(a.rport)]
        if a.data:
            args += ["--data", a.data]
        if a.ssh:
            self.local_port = free_port()
            script = f"{a.remote_tree}/scripts/rcon_e2e.py"
            cmd = ["ssh", "-o", "ExitOnForwardFailure=yes", "-L", f"127.0.0.1:{self.local_port}:127.0.0.1:{a.rport}", a.ssh,
                   " ".join(map(shlex.quote, shlex.split(a.remote_prefix) + inner + [script] + args))]
        else:
            self.local_port = a.rport
            cmd = [sys.executable, "-u", __file__] + args
        self.p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.p.stdin.write(password + "\n")
        self.p.stdin.flush()
        self.lines, self.inbox = [], queue.Queue()
        threading.Thread(target=lambda: [self.inbox.put(l.rstrip("\n")) for l in self.p.stdout], daemon=True).start()

    def wait(self, pattern, since=0, timeout=30):
        """The first line at or after `since` matching `pattern`, or None."""
        end = time.time() + timeout
        while True:
            for l in self.lines[since:]:
                if re.search(pattern, l):
                    return l
            since = len(self.lines)
            try:
                self.lines.append(self.inbox.get(timeout=max(0.05, end - time.time())))
            except queue.Empty:
                if time.time() >= end or self.p.poll() is not None:
                    return None

    def drain(self, secs):
        self.wait(r"(?!)", len(self.lines), secs)

    def cmd(self, line):
        """`horizon-server cmd <line>` on the server host; its output."""
        since = len(self.lines)
        self.p.stdin.write(f"CMD {line}\n")
        self.p.stdin.flush()
        assert self.wait(r"^CMDEND", since, 40), "no answer from horizon-server cmd"
        return "\n".join(l[4:] for l in self.lines[since:] if l.startswith("CMD "))

    def close(self):
        try:
            self.p.stdin.close()
            self.p.wait(210)  # longer than `stop_server` takes at its slowest
        except (BrokenPipeError, subprocess.TimeoutExpired):
            self.p.terminate()
            try:
                self.p.wait(210)
            except subprocess.TimeoutExpired:
                self.p.kill()


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Rcon:
    def __init__(self, port, password):
        self.s = socket.create_connection(("127.0.0.1", port), timeout=90)
        self.send(1, 3, password)
        assert self.packet()[0] == 1, "rcon login refused"
        self.n = 1

    def send(self, i, kind, body):
        data = struct.pack("<ii", i, kind) + body.encode() + b"\0\0"
        self.s.sendall(struct.pack("<i", len(data)) + data)

    def packet(self):
        def exactly(n):
            out = b""
            while len(out) < n:
                chunk = self.s.recv(n - len(out))
                if not chunk:
                    raise ConnectionError("rcon closed")
                out += chunk
            return out
        body = exactly(struct.unpack("<i", exactly(4))[0])
        return struct.unpack("<i", body[:4])[0], body[8:-2].decode(errors="replace")

    def command(self, text):
        """The whole reply: every packet of it (a marker request tells where it ends)."""
        self.n += 1
        self.send(self.n, 2, text)
        parts = [self.packet()[1]]
        self.n += 1
        self.send(self.n, 100, "")
        while True:
            i, body = self.packet()
            if i == self.n:
                return parts[0] if len(parts) == 1 else "".join(parts), [len(p) for p in parts]
            parts.append(body)


def function_from(path, name, env):
    """One function of a caller's module, run as written without importing the module (which needs its secrets)."""
    tree = ast.parse(pathlib.Path(path).read_text())
    node = next(n for n in tree.body if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef)) and n.name == name)
    exec(compile(ast.Module([node], []), str(path), "exec"), env)
    return env[name]


def ori_module(home, mcrcon, port, password):
    """ori_bot.minecraft as it is, with its config and file access replaced."""
    pkg = types.ModuleType("ori_bot")
    pkg.__path__ = [str(home / "discord-bot/ori_bot")]
    config = types.ModuleType("ori_bot.config")
    config.RCON_PASSWORD, config.RCON_PORT, config.RCON_HOST = password, str(port), "127.0.0.1"
    sys.modules.update({"ori_bot": pkg, "ori_bot.config": config, "ori_bot.mc_fs": types.ModuleType("ori_bot.mc_fs")})
    pkg.config, pkg.mc_fs = config, sys.modules["ori_bot.mc_fs"]
    mc = importlib.import_module("ori_bot.minecraft")
    mc.MCRCON = mcrcon
    mc._chunky_saved_summary = lambda: ""      # reads the live server's folder
    return mc


def drive(a):
    password = secrets.token_hex(16)
    a.rport = a.rport or 25000 + secrets.randbelow(10000)
    home = a.home = pathlib.Path(a.callers)
    srv = Server(a, password)
    failures, notes, record = [], [], []

    def check(label, ok, detail=""):
        print(("PASS " if ok else "FAIL ") + label + ("" if ok else f"  -> {detail!r}"), flush=True)
        if not ok:
            failures.append(label)

    try:
        assert srv.wait(r"^READY", timeout=a.start_timeout), "server did not start"
        for name in ("Tester", "Buddy", "helperx", "Kickme"):
            assert srv.wait(rf"^BOT {name} POS:", timeout=120 if a.expect else 60), f"{name} did not join"
        r = Rcon(srv.local_port, password)

        def rc(command, expect=None, label=None):
            reply, sizes = r.command(command)
            record.append({"command": command, "reply": reply, "packets": sizes})
            if expect is not None:
                check(label or command, re.search(expect, reply) is not None, reply[:400])
            return reply

        def mark():
            srv.drain(0.2)
            return len(srv.lines)

        def heard(name, token, since, timeout=8):
            return srv.wait(rf"^BOT {name} CHAT: .*{re.escape(token)}", since, timeout)

        def bound(name, sender, target, token, since, timeout=5):
            return srv.wait(rf"^BOT {name} BOUND: {sender} \| {target} \| .*{re.escape(token)}", since, timeout)

        TEAM = r"(chat\.square_brackets|\[red\])"   # hp-client has no text for the bracket key
        if a.expect:        # before any command changes the data
            migrated(a, srv.local_port, password, rc, check, record)
        # ---- the message commands, from the console/RCON
        m = mark()
        rc("say SAY-token hi @a", r"^$", "say: empty reply")
        line = heard("Buddy", "SAY-token", m)
        check("say reaches players, selector expanded", line and "Buddy" in line and "@a" not in line, line)
        check("say is from Rcon", bound("Buddy", "Rcon", "", "SAY-token", m), "no BOUND line")
        m = mark()
        rc("me ME-token", r"^$", "me: empty reply")
        check("me reaches players", heard("Buddy", "ME-token", m) and heard("Tester", "ME-token", m), "nothing")
        for alias in ("msg", "tell", "w"):
            m = mark()
            rc(f"{alias} Buddy {alias.upper()}-token", rf"^You whisper to Buddy: {alias.upper()}-token$", f"{alias}: reply")
            check(f"{alias} reaches the target, from Rcon", bound("Buddy", "Rcon", "", f"{alias.upper()}-token", m), "nothing")
            check(f"{alias} reaches nobody else", not heard("Tester", f"{alias.upper()}-token", m, 1), "Tester heard it")
        m = mark()
        rc("msg @a ALL-token", r"You whisper to Buddy: ALL-token", "msg @a: a reply line per target")
        check("msg @a reaches everyone", all(heard(n, "ALL-token", m) for n in ("Tester", "Buddy", "helperx")), "someone missed it")
        m = mark()
        rc("execute as Tester run msg Buddy EXEC-token", r"^$", "execute as … msg: empty reply")
        check("execute as msg: target hears it from Tester", bound("Buddy", "Tester", "", "EXEC-token", m), "nothing")
        check("execute as msg: sender gets the outgoing line", bound("Tester", "Tester", "Buddy", "EXEC-token", m), "nothing")
        m = mark()
        rc("tellraw Tester \"GO-MSG\"")
        check("a player's msg with a selector reaches the target", bound("Buddy", "Tester", "", "BOTSEL-token", m, 30), "nothing")
        check("... and the sender sees it as outgoing", bound("Tester", "Tester", "Buddy", "BOTSEL-token", m), "nothing")
        check("... not as incoming to themself", not srv.wait(r"^BOT Tester BOUND: Tester \|  \| .*BOTSEL-token", m, 1), "got incoming")
        rc("teammsg TEAM-console", r"(?i)entity is required", "teammsg from the console is refused")
        rc("team add red")
        rc("team join red Tester")
        rc("team join red Buddy")
        m = mark()
        rc("execute as Tester run teammsg TEAM-token", r"^$", "execute as … teammsg: empty reply")
        check("teammsg reaches the teammate", bound("Buddy", "Tester", TEAM, "TEAM-token", m), "nothing")
        check("teammsg shows the sender theirs", heard("Tester", "TEAM-token", m), "nothing")
        check("teammsg stays in the team", not heard("helperx", "TEAM-token", m, 1), "helperx heard it")
        m = mark()
        rc("tellraw Tester \"GO-TEAM\"")
        check("a player's own teammsg reaches the teammate", bound("Buddy", "Tester", TEAM, "BOTTEAM-token", m, 30), "nothing")

        # ---- the panel/API console (`horizon-server cmd`) is the server too, not a player
        rc("team add ghosts")
        rc("team join ghosts Player")  # an account of that name must not stand in for the console
        rc("team join ghosts Buddy")
        m = mark()
        srv.cmd("say CTLSAY-token")
        check("cmd say is from Server", bound("Buddy", "Server", "", "CTLSAY-token", m), "no such BOUND line")
        m = mark()
        srv.cmd("msg Buddy CTLMSG-token")
        check("cmd msg is from Server", bound("Buddy", "Server", "", "CTLMSG-token", m), "no such BOUND line")
        m = mark()
        out = srv.cmd("teammsg CTLTEAM-token")
        check("cmd teammsg is refused", re.search(r"(?i)entity is required", out), out)
        check("cmd teammsg reaches nobody", not heard("Buddy", "CTLTEAM-token", m, 1), "Buddy heard it")
        rc("team remove ghosts")

        # ---- tellraw, title, give, clear, selectors
        m = mark()
        rc('tellraw @a ["",{"text":"[Discord] ","color":"blue","bold":true},{"text":"Jan"},{"text":": RAW-token"}]', r"^$", "Ori's tellraw @a")
        check("tellraw reaches players", heard("Buddy", "[Discord] Jan: RAW-token", m), "nothing")
        m = mark()
        rc("title @a times 10 200 20", r"(?i)changed title")
        rc('title @a subtitle {"text":"SUB-token","color":"light_purple"}', r"(?i)subtitle")
        rc('title @a title {"text":"TITLE-token","bold":true}', r"(?i)title")
        check("title reaches players", srv.wait(r"^BOT Buddy TITLE: TITLE-token", m, 8), "nothing")
        check("subtitle reaches players", srv.wait(r"^BOT Buddy SUBTITLE: SUB-token", m, 8), "nothing")
        rc("give Buddy minecraft:emerald_block 3", r"Gave 3 \[Block of Emerald\] to Buddy")
        rc("clear Buddy minecraft:emerald_block", r"Removed [1-9]", "clear: the item watch's `Removed [1-9]`")
        rc("data get entity Buddy Pos", r"Buddy has the following entity data: \[")
        rc("tp Buddy 0 200 0", r"Teleported Buddy")
        rc("effect give Buddy minecraft:slow_falling 30 1 true", r"Applied effect")
        rc("attribute Buddy minecraft:max_health base set 2000", r"set to")
        rc("effect give Buddy minecraft:instant_health 1 250 true", r"Applied effect")

        # ---- moderation and server commands
        m = mark()
        rc("kick Kickme KICK-token", r"Kicked Kickme: KICK-token")
        check("kick disconnects with the reason", srv.wait(r"^BOT Kickme .*(KICK-token|EXITED)", m, 10), "still on")
        wl = rc("whitelist add Notch", r"Added Notch to the whitelist")
        rc("whitelist reload", r"(?i)reloaded")
        ban = rc("ban Griefer1 Trust revoked -- a monitored command was reversed (#1)", r"Banned Griefer1")
        rc("pardon Griefer1", r"Unbanned Griefer1")
        rc("list", r"There are \d+ of a max of \d+ players online:")
        rc("save-off", r"(?i)saving is now disabled")
        rc("save-all flush", r"Saved the game")
        rc("save-on", r"(?i)saving is now enabled")
        rc("save-all", r"Saved the game")

        # ---- plugin commands
        tps = rc("tps", r"TPS from last 1m, 5m, 15m: ")
        mspt = rc("mspt", r"\d+\.\d")
        perf = rc("perfmon stats", r"MSPT 1m: min=")
        chunky = rc("chunky progress", r"\[Chunky\] No tasks running\.")
        rc("chunky status", r"\[Chunky\]", "monitor's `chunky status` answers as Chunky")
        bluemap = rc("bluemap", r"Render-Threads")
        check("bluemap: one line per message", bluemap.splitlines()[-2:] == ["Render-Threads are stopped!", "0 pending render tasks"], bluemap)
        rc("bluemap reload", r"BlueMap")
        rc("endlock unlock", r"End portal is now OPEN")
        rc("endlock lock", r"(?i)End portal is now (LOCKED|CLOSED)")
        status = rc("resetvoteadmin webstatus", r"^OK \d+ \d+ \d+ \d+ \d+ (true|false)\s*$")
        vote = rc("resetvoteadmin webvote Buddy yes", r"^OK")
        unvote = rc("resetvoteadmin webunvote Buddy", r"^OK removed")
        rc("resetvoteadmin webunvote Buddy", r"^OK novote")
        if not a.expect:     # migrated data brings its own spawn region
            rc("claimadmin spawn set -20 -20 20 20")
        wg = rc("rg addmember -w world spawn Buddy", r"^Added player Buddy to region 'spawn'\.")
        rc("rg addmember -w world spawn Kickme", r"^Added player Kickme to region 'spawn'\.", "rg addmember: a player who left")
        rc("rg addmember -w world spawn NeverJoined", r"Unknown player NeverJoined", "rg addmember: a name never seen says so (Ori warns on it)")
        flag = rc("rg flag -w world_the_end __global__ entry allow")
        if "Could not find a region" in flag:
            notes.append("`rg flag -w world_the_end __global__ ...` fails: worldguard has no __global__ for a world without region data (hplug/plugins/worldguard)")
        rc("rg remove stronghold-portal-1", r"(?i)stronghold-portal-1", "rg remove of a region that is not there says so")
        m = mark()
        rc("op helperx", r"Made helperx a server operator")
        rc("tellraw helperx \"GO-HELPER\"")
        line = srv.wait(r"^BOT helperx CHAT: .*Logged as #(\d+)", m, 10)
        check("the guarded helper's command is recorded", line, "no record")
        if line:
            number = re.search(r"#(\d+)", line)[1]
            rc(f"thg reverse {number}", r"^Reversed #\d+: restored helperx's gamemode to ")

        # ---- the web shop
        line = srv.wait(r"^BOT Tester CHAT: .*link code: (\S+)", 0, 10)
        code = re.search(r"link code: (?:§.)*([A-Z0-9]+)", line)[1] if line else "NOCODE"
        rc("reward give Tester 1000")
        shop(a, home, srv.local_port, password, code, check, record)

        # ---- the callers' own code against the same server
        ori(a, home, srv.local_port, password, check, notes, record,
            dict(tps=tps, mspt=mspt, perf=perf, chunky=chunky, bluemap=bluemap, wl=wl, ban=ban,
                 status=status, vote=vote, unvote=unvote, wg=wg), r)
        others(a, home, srv, password, check, notes)

        # ---- deploy/verify scripts' probes: they must answer, not break the connection
        for command in ("plugins", "version", "version essentials", "worldedit version", "maintenance", "lagg check", "invsee"):
            rc(command)

        # ---- long output: several packets of 4096
        for i in range(400):
            r.command(f"tag Buddy add long-output-tag-{i:04d}")
        reply, sizes = r.command("tag Buddy list")
        record.append({"command": "tag Buddy list", "reply": reply, "packets": sizes})
        check("long reply arrives whole", all(f"long-output-tag-{i:04d}" in reply for i in range(400)), len(reply))
        check("long reply is cut into 4096-character packets", len(sizes) >= 3 and all(n == 4096 for n in sizes[:-1]), sizes)
        check("the connection still works after it", "players online" in r.command("list")[0])
    finally:
        srv.close()
        if a.dump:
            pathlib.Path(a.dump).write_text(json.dumps(record, indent=1, ensure_ascii=False))
            pathlib.Path(a.dump + ".log").write_text("\n".join(srv.lines) + "\n")
    for n in notes:
        print("NOTE " + n)
    print(f"{len(failures)} failed" if failures else "RESULT: PASS")
    return 1 if failures else 0


def rcon_js(home, port, password, command, record):
    """One command through the shop backend's own rcon.js."""
    js = f"""const {{rconCommand}}=require({json.dumps(str(home / 'horizons-shop-backend/rcon.js'))});
rconCommand('127.0.0.1',{port},process.env.PW,{json.dumps(command)}).then(r=>process.stdout.write(JSON.stringify(r)),e=>{{console.error(e.message);process.exit(1)}})"""
    out = subprocess.run(["node", "-e", js], capture_output=True, text=True, env={**os.environ, "PW": password}, timeout=30)
    reply = json.loads(out.stdout) if out.returncode == 0 else f"<{out.stderr.strip()}>"
    record.append({"command": command, "reply": reply, "caller": "rcon.js"})
    return reply


def migrated(a, port, password, rc, check, record):
    """Replies against what the converted folder holds. Only counts and totals are printed."""
    base = pathlib.Path(a.expect)
    load = lambda name: json.loads((base / name).read_text())
    white, banned = load("whitelist.json"), load("banned-players.json")
    reply = rc("whitelist list")
    m = re.search(r"(\d+) whitelisted", reply)
    check(f"whitelist list counts the {len(white)} migrated entries", m and int(m[1]) == len(white), reply[:120])
    reply = rc("banlist players")
    m = re.search(r"There (?:are|is) (\d+) ban", reply)
    check(f"banlist counts the {len(banned)} migrated bans", (int(m[1]) if m else 0) == len(banned), reply[:120])
    shop_data = load("config/hplug/rewards.json")
    balances, owned = shop_data["balances"], shop_data["claims"]
    users = sorted(set(balances) | set(owned))
    wrong_balance, wrong_owned = 0, 0
    r = Rcon(port, password)
    for user in users:
        uuid = f"{user[:8]}-{user[8:12]}-{user[12:16]}-{user[16:20]}-{user[20:]}" if "-" not in user else user
        reply = r.command(f"reward web balance {uuid}")[0].strip()
        wrong_balance += not re.search(rf"(?<!\d){balances.get(user, 0)}(?!\d)", reply)
        reply = r.command(f"reward web owned {uuid}")[0].strip()
        have = {x for x in re.sub(r"^OK\s*", "", reply).split(",") if x}
        wrong_owned += have != set(owned.get(user, []))
    check(f"shard balance of all {len(users)} migrated players", users and wrong_balance == 0, f"{wrong_balance} differ")
    check(f"owned shop items of all {len(users)} migrated players", users and wrong_owned == 0, f"{wrong_owned} differ")
    user = max(balances, key=balances.get)
    uuid = user if "-" in user else f"{user[:8]}-{user[8:12]}-{user[12:16]}-{user[16:20]}-{user[20:]}"
    reply = rcon_js(a.home, port, password, f"reward web balance {uuid}", record)
    check("rcon.js reads the richest migrated balance", str(balances[user]) in reply, "differs")


def shop(a, home, port, password, code, check, record):
    """The shop's rcon.js, and server.js's own reply patterns (read from it)."""
    source = (home / "horizons-shop-backend/server.js").read_text()
    pattern = {name: re.search(rf"const {name}Match = [\w.()]*?\.match\((/.*/)\);", source) for name in ("balance", "owned")}
    pattern["verify"] = re.search(r"const m = reply\.trim\(\)\.match\((/.*/)\);", source)
    assert all(pattern.values()), "server.js no longer parses replies as expected"
    pattern = {k: v[1] for k, v in pattern.items()}
    buys = sorted(set(re.findall(r'reply(?:\.trim\(\))?(?:\.startsWith\(| === )"([A-Z]+)', source)))

    def call(command):
        return rcon_js(home, port, password, command, record)

    def match(name, reply):
        js = f"console.log(JSON.stringify({json.dumps(reply)}.trim().match({pattern[name]})))"
        return json.loads(subprocess.run(["node", "-e", js], capture_output=True, text=True, check=True).stdout)

    reply = call(f"reward web verify {code}")
    m = match("verify", reply)
    check("shop verify: server.js parses uuid and name", m and m[2] == "Tester", reply)
    uuid = m[1] if m else "00000000-0000-0000-0000-000000000000"
    reply = call(f"reward web balance {uuid}")
    m = match("balance", reply)
    check("shop balance parses", m and int(m[1]) >= 1000, reply)
    before = int(m[1]) if m else 0
    for command, expect in ((f"reward web buy {uuid} 100 cat_hat", r"^OK"),
                            (f"reward web buypack {uuid} starter_pack 150 halo,cape", r"^OK"),
                            (f"reward web buyrank {uuid} 50 2", r"^OK")):
        reply = call(command)
        check(f"shop {command.split()[2]}", re.search(expect, reply.strip()), reply)
    reply = call(f"reward web owned {uuid}")
    m = match("owned", reply)
    check("shop owned: every bought item listed", m and {"cat_hat", "halo", "cape"} <= set(m[1].split(",")), reply)
    reply = call(f"reward web balance {uuid}")
    m = match("balance", reply)
    check("shop balance after buying", m and int(m[1]) == before - 300, (before, reply))
    print(f"     (server.js compares buy replies with: {', '.join(buys) or 'n/a'})")


def ori(a, home, port, password, check, notes, record, got, r):
    mc = ori_module(home, a.mcrcon, port, password)

    def clean(reply):
        """What Ori's cleaner makes of the reply as mcrcon prints it."""
        return mc.clean_mcrcon_output((reply + "\n").encode())

    check("Ori parse_tps", re.fullmatch(r"[\d.]+ / [\d.]+ / [\d.]+", mc.parse_tps(clean(got["tps"]))), got["tps"])
    check("Ori parse_tps_values", mc.parse_tps_values(clean(got["tps"])), got["tps"])
    check("Ori parse_mspt", mc.parse_mspt(clean(got["mspt"])) != "?", got["mspt"])
    check("Ori parse_mspt_1m_stats", mc.parse_mspt_1m_stats(clean(got["perf"])) != "?", got["perf"])
    check("Ori parse_chunky_progress idle", "No active task" in mc.parse_chunky_progress(clean(got["chunky"]), 0), got["chunky"])
    check("Ori parse_bluemap_status idle", mc.parse_bluemap_status(clean(got["bluemap"]), 0) == "⏸️ Paused", got["bluemap"])
    check("Ori whitelist add success", mc.rcon_whitelist_add_succeeded(clean(got["wl"])), got["wl"])
    status = function_from(home / "discord-bot/ori_bot/status.py", "_parse_vote_webstatus", {"re": re})
    check("Ori _parse_vote_webstatus", status(clean(got["status"])), got["status"])
    check("Ori list count", re.search(r"There are (\d+) of a max", clean(r.command("list")[0])), "no count")
    for name, prefix in (("vote", "OK"), ("unvote", "OK removed")):
        check(f"Ori {name} reply starts {prefix!r}", clean(got[name]).strip().startswith(prefix), got[name])
    low = clean(got["wg"]).lower()
    check("Ori spawn approval sees no error", "error" not in low and "unknown" not in low, got["wg"])

    # A running and a queued pregeneration, as the status embed sees them
    r.command("chunky start world square 0 0 2000")
    r.command("chunky start world_nether square 0 0 32")
    time.sleep(3)
    reply = r.command("chunky progress")[0]
    record.append({"command": "chunky progress (running)", "reply": reply})
    shown = mc.parse_chunky_progress(clean(reply), 0)
    check("Ori parse_chunky_progress running", re.match(r"🔄 OW \*\*[\d.]+%\*\* ETA \d+:\d\d:\d\d$", shown), (shown, reply))
    r.command("chunky cancel")

    # The real call: mcrcon fed on stdin, as ori_bot.minecraft.rcon_cmd runs it
    for command in ("list", "tps", "mspt", "bluemap", "resetvoteadmin webstatus", "rg addmember -w world spawn Buddy"):
        out = asyncio.run(mc.rcon_cmd(command))
        record.append({"command": command, "reply": out, "caller": "ori rcon_cmd"})
        direct = clean(r.command(command)[0])
        same = lambda s: re.sub(r"[\d.]+", "N", s)
        check(f"Ori rcon_cmd {command!r} returns the reply", same(out) == same(direct), (out, direct))


def others(a, home, srv, password, check, notes):
    """The Reddit bot, mc-orchestrator's scripts and status page."""
    port = srv.local_port

    class Sub:      # the bot's ssh calls are not run; its mcrcon call is
        @staticmethod
        def run(argv, **kw):
            if argv[0] == "ssh":
                return types.SimpleNamespace(stdout="", returncode=1)
            argv = [a.mcrcon, "--password", password, "-p", str(port), "127.0.0.1"]
            return subprocess.run(argv, **kw)
    env = {"subprocess": Sub, "re": re, "Path": pathlib.Path, "MCRCON_BIN": a.mcrcon, "MC_HOST": "127.0.0.1"}
    stats = function_from(home / "reddit-bot/bot.py", "get_server_stats", env)()
    check("Reddit bot reads the player count", re.search(r"Players online right now: \d+ / \d+", stats), stats)

    env = {"socket": socket}
    check("status dashboard rcon_check", function_from(home / "mc-orchestrator/scripts/status-dashboard-gen.py", "rcon_check", env)
          ("127.0.0.1", port, "list", password), "False")

    watchdog = (home / "mc-orchestrator/scripts/mc-backend-memory-watchdog.sh").read_text()
    docs = re.findall(r"<< 'PYEOF'[^\n]*\n(.*?)\nPYEOF", watchdog, re.S)
    assert len(docs) == 2, "watchdog no longer has its two RCON snippets"
    count = subprocess.run([sys.executable, "-", str(port), password], input=docs[0], capture_output=True, text=True, timeout=30).stdout.strip()
    check("memory watchdog counts players", count.isdigit() and count != "0", count)
    save = subprocess.run([sys.executable, "-", str(port), password], input=docs[1], capture_output=True, text=True, timeout=60).stdout
    check("memory watchdog save-all", "Saved the game" in save, save)

    out = subprocess.run(["bash", str(home / "mc-orchestrator/scripts/checks/rcon.sh"), json.dumps({"host": "127.0.0.1", "port": port})],
                         env={**os.environ, "MCRCON_BIN": a.mcrcon, "RCON_PASSWORD": password}, capture_output=True, text=True, timeout=30)
    one = subprocess.run([a.mcrcon, "--password", password, "-p", str(port), "127.0.0.1"], input="list\n",
                         capture_output=True, text=True, timeout=30)
    if out.returncode and one.returncode and "players online" in one.stdout:
        notes.append(f"mc-orchestrator checks/rcon.sh reports unhealthy (exit {out.returncode}): mcrcon answers the command and then "
                     f"exits {one.returncode} at end of input, which the script reads as failure; the server's reply is fine")
    else:
        check("mc-orchestrator checks/rcon.sh healthy", out.returncode == 0, (out.returncode, out.stderr))

    # safety-monitor.sh / run-test.sh: `printf … | mcrcon … | head -1` and their greps
    def head(command):
        return subprocess.run(f"printf '%s\\n' {shlex.quote(command)} | {shlex.quote(a.mcrcon)} -p {port} 127.0.0.1 2>/dev/null | head -1",
                              shell=True, capture_output=True, text=True, env={**os.environ, "RCON_PASSWORD": password}, timeout=30).stdout
    check("safety monitor p99", re.search(r"p99=[0-9.]+", head("perfmon stats")), head("perfmon stats"))
    check("safety monitor TPS", re.search(r"[0-9]+\.[0-9]+", head("tps")), head("tps"))


def main():
    p = argparse.ArgumentParser()
    p.add_argument("mode", nargs="?", default="drive", choices=["drive", "serve"])
    p.add_argument("--bin", required=True, help="folder with hplug-runner, horizon-server, hp-client (on the server host)")
    p.add_argument("--resources", required=True, help="prepared 26.3 folder (on the server host)")
    p.add_argument("--rport", type=int, default=0, help="RCON port on the server host")
    p.add_argument("--ssh", help="run the server on this host")
    p.add_argument("--remote-tree", help="the Horizon checkout on that host")
    p.add_argument("--remote-prefix", default="", help="command put before the server on that host (a build lock)")
    p.add_argument("--start-timeout", type=int, default=180, help="seconds to wait for the server, lock wait included")
    p.add_argument("--mcrcon", help="mcrcon binary on this host")
    p.add_argument("--callers", default=str(pathlib.Path.home()), help="folder holding the callers' checkouts")
    p.add_argument("--dump")
    p.add_argument("--data", help="converted server folder to run on (on the server host)")
    p.add_argument("--expect", help="a copy of --data on this host, to check replies against")
    a = p.parse_args()
    if a.mode == "serve":
        serve(a)
        return 0
    if not a.mcrcon:
        p.error("--mcrcon is required")
    return drive(a)


if __name__ == "__main__":
    sys.exit(main())
