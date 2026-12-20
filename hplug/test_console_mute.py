#!/usr/bin/env python3
"""Who answers mute, unmute and tempban on the console (RCON), with a player online:
the mute plugin's /mute and /unmute replace Horizon's, its /unmute also lifts a chat-filter
mute (answering once), and /tempmute and /tempban stay Horizon's.

After `hp build`: python3 hplug/test_console_mute.py"""
import os, pathlib, queue, secrets, signal, subprocess, sys, tempfile, threading, time
from importlib.machinery import SourceFileLoader

HERE = pathlib.Path(__file__).resolve().parent
sys.dont_write_bytecode = True
hp = SourceFileLoader("hp", str(HERE / "hp")).load_module()
sys.path.insert(0, str(HERE.parent / "scripts"))
from rcon_e2e import Rcon, free_port

CLIENT = " ; ".join([
    "await You have been muted", "chat one while muted", "expect You are muted and cannot send messages.",
    "await You have been unmuted", "clear-chat", "chat free-one", "expect free-one",
    "await go-two", "chat two while tempmuted", "expect-none two while tempmuted",
    "await go-three", "chat free-three", "expect free-three", "wait 2"])

def main():
    failed = []
    def check(label, ok, detail=""):
        print(f"{'PASS' if ok else 'FAIL'} {label}" + ("" if ok else f": {detail!r}"), flush=True)
        if not ok: failed.append(label)

    port, rport, password = str(free_port()), free_port(), secrets.token_hex(16)
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="hp-console-mute-"))
    server_bin = hp.init_server(tmp, port)
    (tmp / "config/hplug").mkdir(parents=True, exist_ok=True)
    for name, text in [("horizonsauth", '{"enabled": false}'), ("mapvideo", '{"intro_enabled": false}'),
                       ("skins", '{"auto_by_name": false}')]:
        (tmp / f"config/hplug/{name}.json").write_text(text)
    toml = (tmp / "server.toml").read_text()
    rcon = f'enable-rcon = true\n"rcon.port" = {rport}\n"rcon.password" = "{password}"\n'
    (tmp / "server.toml").write_text(toml.replace("\n[properties]\n", "\n[properties]\n" + rcon, 1))
    log = tmp / "server.log"
    out = open(log, "w")
    server = subprocess.Popen(["nice", "-n", "19", server_bin, "run", "--dir", str(tmp)], stdout=out,
                              stderr=subprocess.STDOUT, start_new_session=True)
    client = None
    try:
        hp.wait_ready(log, server)
        client = subprocess.Popen([str(hp.TARGET / "hp-client"), "--server", f"127.0.0.1:{port}", "--name", "Tester",
                                   "--script", CLIENT], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        lines, seen = queue.Queue(), []
        threading.Thread(target=lambda: [lines.put(l) for l in client.stdout] and None, daemon=True).start()
        def client_says(text, secs=60):
            while not any(text in l for l in seen):
                try: seen.append(lines.get(timeout=secs))
                except queue.Empty: return False
            return True

        hp.wait_ready(log, server)
        deadline = time.time() + 60
        while "Tester joined the game" not in log.read_text(errors="replace") and time.time() < deadline:
            time.sleep(0.2)
        console = Rcon(rport, password)
        def run(command): return console.command(command)[0]

        reply = run("mute Tester")
        check("console /mute is the plugin's", "Muted Tester." in reply, reply)
        check("the plugin's mute holds the player", client_says('PASS expect "You are muted'), seen[-6:])
        reply = run("unmute Tester")
        check("console /unmute is the plugin's", "Unmuted Tester." in reply and "not muted" not in reply, reply)
        check("the player talks again", client_says('PASS expect "free-one"'), seen[-6:])
        reply = run("unmute Tester")
        check("/unmute with nothing to lift says so", "Tester is not muted." in reply, reply)

        reply = run("tempmute Tester 1h")
        check("/tempmute stays Horizon's", "Muted Tester for" in reply, reply)
        run("say go-two")
        check("the filter's mute holds the player", client_says('PASS expect-none "two while tempmuted"'), seen[-6:])
        reply = run("unmute Tester")
        check("/unmute lifts the filter's mute and answers once",
              reply.count("Unmuted Tester") == 1 and "not muted" not in reply, reply)
        reply = run("mutelist")
        check("the filter holds no mute", "Tester" not in reply, reply)
        run("say go-three")
        check("the player talks after the filter mute is lifted", client_says('PASS expect "free-three"'), seen[-6:])

        reply = run("tempban Victim 1h griefing")
        check("/tempban stays Horizon's", "Victim" in reply and "Unknown" not in reply, reply)
        reply = run("tempbanlist")
        check("/tempbanlist lists it", "Victim" in reply, reply)
        try: check("the client script passed", client.wait(60) == 0, seen[-6:])
        except subprocess.TimeoutExpired: check("the client script passed", False, "timed out")
    finally:
        if client and client.poll() is None: client.kill(); client.wait()
        for sig in (signal.SIGTERM, signal.SIGKILL):
            try: os.killpg(server.pid, sig)
            except ProcessLookupError: break
            try: server.wait(20)
            except subprocess.TimeoutExpired: pass
        out.close()
    print(f"[{'FAIL' if failed else 'PASS'}] console mute   (server log: {log})")
    sys.exit(1 if failed else 0)

if __name__ == "__main__":
    main()
