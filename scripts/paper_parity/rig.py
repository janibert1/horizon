#!/usr/bin/env python3
"""Paper and Horizon side by side: start both on loopback, drive both with the same RCON commands.
Run on the Mac mini from the rig folder (bin/, paper/paper.jar)."""
import glob, os, pathlib, re, shutil, socket, struct, subprocess, sys, time, hashlib

RIG = pathlib.Path(os.environ.get('RIG', str(pathlib.Path(__file__).resolve().parent / 'rig')))
BIN = RIG / 'bin'
RES = os.environ.get('HP_RESOURCES', str(pathlib.Path(__file__).resolve().parents[2] / '.local/horizon-client/26.3'))
PW = 'paritytest'

class Rcon:
    def __init__(self, port):
        self.s = socket.create_connection(('127.0.0.1', port), timeout=60)
        self._send(3, PW)
        if self._recv()[0] == -1: raise RuntimeError('rcon login refused')
    def _send(self, kind, body):
        p = struct.pack('<ii', 7, kind) + body.encode() + b'\0\0'
        self.s.sendall(struct.pack('<i', len(p)) + p)
    def _exact(self, n):
        b = b''
        while len(b) < n:
            d = self.s.recv(n - len(b))
            if not d: raise ConnectionError('rcon closed')
            b += d
        return b
    def _recv(self):
        n = struct.unpack('<i', self._exact(4))[0]
        p = self._exact(n)
        return struct.unpack('<i', p[:4])[0], p[8:-2].decode('utf-8', 'replace')
    def __call__(self, cmd):
        self._send(2, cmd)
        return re.sub('§.', '', self._recv()[1])

def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0)); return s.getsockname()[1]

def offline_uuid(name):
    d = bytearray(hashlib.md5(('OfflinePlayer:' + name).encode()).digest())
    d[6] = d[6] & 0x0F | 0x30; d[8] = d[8] & 0x3F | 0x80
    h = d.hex(); return f'{h[:8]}-{h[8:12]}-{h[12:16]}-{h[16:20]}-{h[20:]}'

PROPS = {'enable-rcon': 'true', 'rcon.password': PW, 'spawn-protection': '0', 'allow-flight': 'true',
         'level-type': 'minecraft:flat', 'generate-structures': 'false', 'pause-when-empty-seconds': '-1'}
OPS = ['Tester', 'Actor', 'Other']

class Server:
    def __init__(self, kind, name='run', props=None):
        self.kind, self.dir = kind, RIG / 'work' / f'{name}-{kind}'
        shutil.rmtree(self.dir, ignore_errors=True); self.dir.mkdir(parents=True)
        self.port, self.rport = free_port(), free_port()
        p = dict(PROPS, **{'rcon.port': str(self.rport)}, **(props or {}))
        self.log = open(self.dir / 'server.log', 'w')
        if kind == 'paper':
            p.update({'server-ip': '127.0.0.1', 'server-port': str(self.port), 'online-mode': 'false', 'level-seed': '12345',
                      'difficulty': 'hard', 'gamemode': 'survival', 'view-distance': '8', 'simulation-distance': '8'})
            (self.dir / 'server.properties').write_text(''.join(f'{k}={v}\n' for k, v in p.items()))
            (self.dir / 'eula.txt').write_text('eula=true\n')
            (self.dir / 'bukkit.yml').write_text('settings:\n  connection-throttle: -1\n')
            (self.dir / 'plugins/bStats').mkdir(parents=True)
            (self.dir / 'plugins/bStats/config.yml').write_text('enabled: false\n')
            import json
            (self.dir / 'ops.json').write_text(json.dumps([{'uuid': offline_uuid(n), 'name': n, 'level': 4} for n in OPS]))
            for n in ('cache', 'libraries', 'versions'):
                (RIG / 'paper/shared' / n).mkdir(parents=True, exist_ok=True)
                (self.dir / n).symlink_to(RIG / 'paper/shared' / n)
            cmd = [os.environ.get('JAVA', 'java'), '-Xms1200m', '-Xmx1200m', '-Duser.timezone=UTC', '-jar', str(RIG / 'paper/paper.jar'), '--nogui']
        else:
            hs = str(BIN / 'horizon-server')
            r = subprocess.run([hs, 'init', '--eula', '--world', 'world', '--seed', '12345', '--port', str(self.port),
                                '--no-whitelist', '--offline', '--op', 'Tester', '--op', 'Actor', '--op', 'Other', '--yes'],
                               cwd=self.dir, capture_output=True, text=True)
            if r.returncode: raise RuntimeError('init: ' + r.stdout + r.stderr)
            t = (self.dir / 'server.toml').read_text()
            engine = BIN / ('hplug-runner' if kind == 'horizon' else 'horizon-plain')
            for pat, rep in [(r'^(path = )""', f'\\1"{engine}"'), (r'^(resources = )""', f'\\1"{RES}"'),
                             (r'^bind = ""( +# listen)', r'bind = "127.0.0.1"\1'), (r'(\[panel\]\nbind = )".*?"', r'\1""'),
                             (r'^(difficulty = )"easy"', r'\1"hard"'), (r'^(view_distance = )10', r'\g<1>8'),
                             (r'^(simulation_distance = )10', r'\g<1>8'), (r'^(every = )"6h"', r'\1"0"')]:
                t = re.sub(pat, rep, t, flags=re.M)
            extra = ''.join(f'"{k}" = "{v}"\n' for k, v in p.items())
            t = t.replace('\n[properties]\n', '\n[properties]\n' + extra, 1)
            (self.dir / 'server.toml').write_text(t)
            if kind == 'horizon':   # as `hp test`: no login freeze, intro lock or Mojang lookups for the test players
                c = self.dir / 'config/hplug'; c.mkdir(parents=True)
                (c / 'horizonsauth.json').write_text('{"enabled": false}')
                (c / 'mapvideo.json').write_text('{"intro_enabled": false}')
                (c / 'skins.json').write_text('{"auto_by_name": false}')
            cmd = [hs, 'run', '--dir', str(self.dir)]
        self.proc = subprocess.Popen(['nice', '-n', '19'] + cmd, cwd=self.dir, stdout=self.log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
        self.rcon = None
        self.clients = []

    def wait(self, secs=240):
        t0 = time.time()
        while time.time() - t0 < secs:
            if self.proc.poll() is not None: raise RuntimeError(f'{self.kind} exited; see {self.dir}/server.log')
            txt = (self.dir / 'server.log').read_text(errors='replace')
            if 'Done (' in txt:
                try: self.rcon = Rcon(self.rport); return self
                except OSError: pass
            time.sleep(0.5)
        raise RuntimeError(f'{self.kind} not ready; see {self.dir}/server.log')

    def __call__(self, cmd):
        return self.rcon(cmd)

    def gametime(self):
        r = self('time query gametime')
        m = re.findall(r'\d+', r)
        if not m: raise RuntimeError('gametime: ' + r)
        return int(m[-1])

    def step(self, n=1):
        """n ticks of a frozen world."""
        if n <= 0: return
        g = self.gametime()
        if 20 < n <= 200:   # sprinting can overshoot by a tick: short waits are stepped exactly
            while n > 0: self.step(min(n, 20)); n -= 20
            return
        self(f'tick step {n}' if n <= 20 else f'tick sprint {n}')
        t0 = time.time()
        while self.gametime() < g + n:
            if time.time() - t0 > 240: raise RuntimeError(f'{self.kind}: step {n} stuck')
            time.sleep(0.005 if n <= 20 else 0.1)

    def client(self, name, script):
        p = subprocess.Popen([str(BIN / 'hp-client'), '--server', f'127.0.0.1:{self.port}', '--name', name, '--script', script],
                             stdout=open(self.dir / f'client-{name}-{len(self.clients)}.log', 'w'), stderr=subprocess.STDOUT)
        self.clients.append(p)
        return p

    def online(self, name, secs=30):
        t0 = time.time()
        while time.time() - t0 < secs:
            if 'passed' in self(f'execute if entity @a[name={name}]'): return True
            time.sleep(0.2)
        raise RuntimeError(f'{self.kind}: {name} did not join')

    def stop(self):
        for c in self.clients:
            if c.poll() is None: c.kill()
        try: self('stop')
        except Exception: pass
        try: self.proc.wait(40)
        except subprocess.TimeoutExpired:
            self.proc.kill(); self.proc.wait()
        subprocess.run(['pkill', '-9', '-f', str(self.dir)])   # an engine its supervisor left behind
