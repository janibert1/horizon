#!/usr/bin/env python3
"""`rcon_e2e.stop_server` leaves no engine behind: the engine runs in its own process group."""
import pathlib, subprocess, sys, tempfile, time, unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import rcon_e2e

# Both ignore SIGTERM, as a supervisor and an engine stuck in a save would outlast the wait.
STUCK = "import signal, time; signal.signal(signal.SIGTERM, signal.SIG_IGN); print('up', flush=True); time.sleep(60)"
SUPERVISOR = f"""
import signal, subprocess, sys, time
signal.signal(signal.SIGTERM, signal.SIG_IGN)
engine = subprocess.Popen([sys.executable, "-c", {STUCK!r}], process_group=0, stdout=subprocess.PIPE)
engine.stdout.readline()
print(engine.pid, flush=True)
time.sleep(60)
"""


class Teardown(unittest.TestCase):
    def test_a_stuck_engine_is_ended_before_its_folder_goes(self):
        srv = pathlib.Path(tempfile.mkdtemp())
        server = subprocess.Popen([sys.executable, "-c", SUPERVISOR], stdout=subprocess.PIPE, text=True, start_new_session=True)
        engine = int(server.stdout.readline())
        try:
            self.assertTrue(rcon_e2e.stop_server(server, srv, grace=1))
            time.sleep(0.2)
            self.assertFalse(rcon_e2e.group_runs(engine), "the engine is still running")
            self.assertFalse(srv.exists())
        finally:
            if rcon_e2e.group_runs(engine):
                rcon_e2e.os.killpg(engine, 9)
            server.stdout.close()


if __name__ == "__main__":
    unittest.main()
