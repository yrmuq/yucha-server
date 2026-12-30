"""Run against the locally built server, or a fresh CI container on loopback."""
import contextlib
import hashlib
import json
from pathlib import Path
import socket
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import time
import unittest

BINARY = sys.argv.pop(1)
if not BINARY.isdigit():
    BINARY = str(Path(BINARY).resolve())
PASSWORD = "local test only"
SALT = "private integration fixture"


@contextlib.contextmanager
def server(*args, extra_env=None, cwd=None):
    version = subprocess.check_output([BINARY, "--version"], text=True)
    prefix = "YUCHA_DEV_" if "-dev." in version else "YUCHA_"
    secrets = {prefix + "PASSWORD": PASSWORD, prefix + "SALT": SALT}
    if extra_env:
        for k, v in extra_env.items():
            secrets[prefix + k] = v
    with subprocess.Popen([BINARY, "--port", "0", "--ipv4-only", "--interface-ipv4",
                           "127.0.0.1", *args], env=secrets, cwd=cwd,
                          stdout=subprocess.PIPE, text=True) as process:
        try:
            address = process.stdout.readline().strip().rsplit(":", 1)
            assert "Yucha Server" in address[0], address
            yield int(address[-1])
        finally:
            process.terminate()
            assert process.wait(timeout=10) == 0


class Client:
    def __init__(self, port):
        self.socket = socket.create_connection(("127.0.0.1", port), timeout=4)
        self.stream = self.socket.makefile("rb")

    def close(self):
        self.stream.close()
        self.socket.close()

    def send(self, **fields):
        self.socket.sendall((json.dumps(fields) + "\r\n").encode())

    def wait(self, command, key=None, condition=lambda item: True):
        end = time.monotonic() + 6
        while time.monotonic() < end:
            line = self.stream.readline(16387)
            assert line.endswith(b"\r\n") and len(line) <= 16386, line[:100]
            value = json.loads(line)
            if "Error" in value and command != "Error":
                raise AssertionError(value)
            if command in value and (not key or key in value[command]):
                msg = value[command][key] if key else value[command]
                if condition(msg):
                    return msg
        raise AssertionError((command, key))

    def hello(self, user="Mira", room="Movie", password=PASSWORD, version="1.7.6",
              nudge=False, share=True):
        self.send(Hello={"version": "1.2.255", "realversion": version, "username": user,
                         "room": {"name": room}, "password": hashlib.md5(password.encode()).hexdigest(),
                         "features": {"uiMode": "GUI", "chat": True, "yuchaNudge": nudge,
                                      "yuchaShare": share}})

    def state(self, position, paused, seek=True, ack=0):
        self.send(State={"playstate": {"position": position, "paused": paused, "doSeek": seek},
                         "ignoringOnTheFly": {"server": ack}})

    def forced(self):
        state = self.wait("State", condition=lambda v: "server" in v.get("ignoringOnTheFly", {}))
        self.send(State={"ignoringOnTheFly": {"server": state["ignoringOnTheFly"]["server"]}})
        return state["playstate"]


class Compatibility(unittest.TestCase):
    def peer(self, port):
        client = Client(port)
        self.addCleanup(client.close)
        return client

    def test_nudge_is_private_negotiated_and_rate_limited(self):
        with server() as port:
            a, b, bystander, outside, legacy = [self.peer(port) for _ in range(5)]
            for peer, name in zip((a, b, bystander, outside, legacy), "ABCDE"):
                peer.hello(name, room="Other" if peer is outside else "Movie", nudge=peer is not legacy)
                self.assertTrue(peer.wait("Hello")["features"]["yuchaNudge"])
            for name in "ADEBB":
                a.send(YuchaNudge=name)
            self.assertEqual(b.wait("YuchaNudge"), "A")
            # A List reply serves as a barrier after processing the entire burst.
            a.send(List=None)
            a.wait("List")
            bystander.send(YuchaNudge="B")
            bystander.send(List=None)
            bystander.wait("List")
            for peer in (a, b, bystander, outside, legacy):
                peer.send(List=None)
                while True:
                    message = json.loads(peer.stream.readline())
                    self.assertNotIn("YuchaNudge", message)
                    if "List" in message:
                        break

    def test_wrong_channel_secrets(self):
        version = subprocess.check_output([BINARY, "--version"], text=True)
        other = "YUCHA_" if "-dev." in version else "YUCHA_DEV_"
        rejected = subprocess.run([BINARY, "--port", "0", "--ipv4-only", "--interface-ipv4", "127.0.0.1"],
                                  capture_output=True, timeout=5, text=True, env={other + "PASSWORD": PASSWORD})
        self.assertNotEqual(rejected.returncode, 0)
        self.assertIn("YS039", rejected.stderr)
        self.assertNotIn(PASSWORD, rejected.stderr)

    def test_two_clients(self):
        port = int(BINARY) if BINARY.isdigit() else self.enterContext(server())
        a, b = self.peer(port), self.peer(port)
        a.send(TLS={"startTLS": "send"})
        self.assertEqual(a.wait("TLS", "startTLS"), "false")
        a.hello()
        self.assertEqual(a.wait("Hello")["realversion"], "1.7.6")
        self.assertEqual(a.wait("Set", "playlistChange")["files"], [])
        a.forced()
        b.hello(user="mira", version="1.6.9")
        self.assertEqual(b.wait("Hello")["username"], "mira_")
        self.assertEqual(b.wait("Set", "playlistChange")["files"], [])
        b.forced()
        file = {"name": "Чай.mkv", "size": "A1B2C3D4E5F6", "duration": 32.25,
                "yucha_youtube": {"title": "Маяк", "height": 720}}
        a.send(Set={"file": file})
        a.wait("Set", "user", lambda u: "file" in u.get("Mira", {}))
        b.send(List=None)
        users = b.wait("List")["Movie"]
        self.assertEqual(users["Mira"]["file"], file)
        a.send(Set={"ready": {"isReady": True, "username": "mira_"}})
        ready = b.wait("Set", "ready", lambda r: r["isReady"])
        self.assertEqual(ready["setBy"], "Mira")
        self.assertEqual(b.wait("Chat")["message"], "mira_ is ready")
        a.send(Chat="привет")
        self.assertEqual(b.wait("Chat")["message"], "привет")
        a.send(Set={"playlistChange": {"files": ["a.mp4", "b.mp4"]}, "playlistIndex": {"index": 1}})
        self.assertEqual(b.wait("Set", "playlistChange")["files"], ["a.mp4", "b.mp4"])
        self.assertEqual(b.wait("Set", "playlistIndex")["index"], 1)
        a.state(31.5, False)
        self.assertFalse(a.forced()["paused"])
        self.assertAlmostEqual(b.forced()["position"], 31.5, delta=0.25)
        b.state(33.25, True, seek=False)
        self.assertEqual(a.forced()["position"], 33.25)
        self.assertTrue(b.forced()["paused"])
        a.send(Set={"room": {"name": "Next"}})
        a.forced()
        a.send(List=None)
        self.assertEqual(set(a.wait("List")), {"Next", "Movie"})

    def test_controller_is_bound_to_the_room(self):
        port = self.enterContext(server("--isolate-rooms"))
        a, b = self.peer(port), self.peer(port)
        auth = {"room": "Party", "password": "BB-234-567"}
        a.hello()
        a.wait("Hello")
        a.forced()
        a.send(Set={"controllerAuth": auth})
        room = a.wait("Set", "newControlledRoom")["roomName"]
        self.assertRegex(room, r"^\+Party:[A-F0-9]{12}$")
        a.send(Set={"room": {"name": room}})
        a.forced()
        auth["room"] = room
        a.send(Set={"controllerAuth": auth})
        self.assertTrue(a.wait("Set", "controllerAuth")["success"])
        b.hello("Una", "+Other:123456789012")
        b.wait("Hello")
        b.forced()
        b.send(List=None)
        self.assertEqual(list(b.wait("List")), ["+Other:123456789012"])
        b.send(Set={"controllerAuth": auth})
        self.assertFalse(b.wait("Set", "controllerAuth")["success"])
        b.send(Set={"room": {"name": room}})
        b.forced()
        b.state(300, False)
        self.assertTrue(b.forced()["paused"])
        a.state(20, False)
        self.assertAlmostEqual(b.forced()["position"], 20, delta=.25)

    def test_credentials_and_starttls(self):
        directory = self.enterContext(tempfile.TemporaryDirectory())
        cert = str(Path(directory) / "cert.pem")
        key = str(Path(directory) / "privkey.pem")
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                        "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
                        "-out", cert, "-keyout", key], stderr=subprocess.DEVNULL, check=True)
        port = self.enterContext(server("--tls", directory, "--require-tls"))
        plain = self.peer(port)
        plain.hello()
        self.assertIn("YS014", plain.wait("Error")["message"])
        for password in ["wrong", PASSWORD]:
            conn = self.peer(port)
            conn.send(TLS={"startTLS": "send"})
            self.assertEqual(conn.wait("TLS", "startTLS"), "true")
            conn.stream.close()
            ctx = ssl.create_default_context(cafile=cert)
            conn.socket = ctx.wrap_socket(conn.socket, server_hostname="localhost")
            conn.stream = conn.socket.makefile("rb")
            conn.hello(password=password)
            if password == PASSWORD:
                self.assertEqual(conn.wait("Hello")["username"], "Mira")
            else:
                self.assertIn("YS024", conn.wait("Error")["message"])

    def test_persistence(self):
        directory = self.enterContext(tempfile.TemporaryDirectory())
        path = str(Path(directory) / "rooms.sqlite")
        with server("--rooms-db-file", path) as port:
            a = self.peer(port)
            a.hello()
            a.forced()
            a.send(Set={"playlistChange": {"files": ["a.mkv"]}, "playlistIndex": {"index": 0}})
            a.state(53, True)
            a.forced()
            a.send(Set={"room": {"name": "Other-temp"}})
            a.forced()
            a.send(Set={"playlistChange": {"files": ["temp.mkv"]}})
            a.wait("Set", "playlistChange", lambda v: v["files"])
        with contextlib.closing(sqlite3.connect(path)) as db:
            self.assertEqual(db.execute("SELECT name FROM persistent_rooms").fetchall(), [("Movie",)])
        with server("--rooms-db-file", path) as port:
            b = self.peer(port)
            b.hello()
            self.assertEqual(b.wait("Set", "playlistChange")["files"], ["a.mkv"])
            self.assertEqual(b.wait("Set", "playlistIndex")["index"], 0)
            self.assertEqual(b.forced()["position"], 53)
            b.send(Set={"playlistChange": {"files": []}})
            b.wait("Set", "playlistChange")
        with contextlib.closing(sqlite3.connect(path)) as db:
            self.assertEqual(db.execute("SELECT name FROM persistent_rooms").fetchall(), [])

    def test_join_cannot_clobber_active_room(self):
        with server() as port:
            a = self.peer(port)
            a.hello("Alice")
            a.forced()
            a.send(Set={"file": {"name": "movie.mp4", "size": 100, "duration": 600}})
            a.state(120.0, True)
            a.forced()
            b = self.peer(port)
            b.hello("Bob")
            first = b.wait("State")
            self.assertIn("server", first.get("ignoringOnTheFly", {}))
            # A stale report before acknowledging the join state must be ignored.
            b.state(0.0, False, seek=False, ack=0)
            b.send(State={"ignoringOnTheFly": {"server": first["ignoringOnTheFly"]["server"]}})
            state = a.wait("State")["playstate"]
            self.assertTrue(state["paused"])
            self.assertAlmostEqual(state["position"], 120.0, delta=0.5)

    def test_yucha_share_empty_file_and_paused_tick(self):
        with server() as port:
            a, b = self.peer(port), self.peer(port)
            a.hello("Alice", share=True)
            a.forced()
            b.hello("Bob", share=False)
            b.forced()
            b.send(List=None)
            users = b.wait("List")["Movie"]
            self.assertTrue(users["Alice"]["features"]["yuchaShare"])
            self.assertFalse(users["Bob"]["features"]["yuchaShare"])
            a.send(Set={"file": {"name": "movie.mp4", "size": 100, "duration": 600}})
            a.state(200.0, True)
            a.forced()
            b.forced()
            # Closing a video in Yucha sends an empty name and must clear the file to {}.
            b.send(Set={"file": {"name": "", "size": 0, "duration": 0}})
            cleared = a.wait("Set", "user", lambda u: "file" in u.get("Bob", {}))
            self.assertEqual(cleared["Bob"]["file"], {})
            time.sleep(1.1)
            b.state(5.0, True, seek=False)
            a.state(200.0, True, seek=False)
            state = a.wait("State")["playstate"]
            self.assertTrue(state["paused"])
            self.assertAlmostEqual(state["position"], 200.0, delta=0.5)

    def test_isolate_rooms_preserves_features_on_switch(self):
        with server("--isolate-rooms") as port:
            a, b = self.peer(port), self.peer(port)
            a.hello("Alice", room="R1", nudge=True, share=True)
            a.forced()
            b.hello("Bob", room="R2", nudge=True, share=True)
            b.forced()
            a.send(Set={"file": {"name": "film.mkv", "size": 50, "duration": 300}})
            a.wait("Set", "user", lambda u: "file" in u.get("Alice", {}))
            a.send(Set={"room": {"name": "R2"}})
            a.forced()
            joined = b.wait("Set", "user", lambda u: "event" in u.get("Alice", {}))
            self.assertTrue(joined["Alice"]["event"]["features"]["yuchaNudge"])
            self.assertTrue(joined["Alice"]["event"]["features"]["yuchaShare"])
            media = b.wait("Set", "user", lambda u: "file" in u.get("Alice", {}))
            self.assertEqual(media["Alice"]["file"]["name"], "film.mkv")

    def test_validation_sanitization_and_username_limit(self):
        with server() as port:
            a, b = self.peer(port), self.peer(port)
            a.hello("Alice")
            a.forced()
            b.hello("Bob")
            b.forced()
            a.send(Set={"file": {"name": "bad\x1b[31m\nclip.mp4", "size": -42, "duration": -99.5,
                                 "yucha_youtube": {"title": "hi\x00\x1bthere", "height": 720}}})
            ev = b.wait("Set", "user", lambda u: "file" in u.get("Alice", {}))["Alice"]["file"]
            self.assertEqual(ev["name"], "bad[31mclip.mp4")
            self.assertEqual(ev["size"], 0)
            self.assertEqual(ev["duration"], 0.0)
            self.assertEqual(ev["yucha_youtube"]["title"], "hithere")
            a.send(Chat="")
            a.send(Chat="\x00\r\n")
            a.send(Chat="ok\x1b\nmsg")
            self.assertEqual(b.wait("Chat")["message"], "okmsg")
            for bad_room in ["   ", "+prefixed"]:
                a.send(Set={"controllerAuth": {"room": bad_room, "password": "AA-111-222"}})
                self.assertFalse(a.wait("Set", "controllerAuth")["success"])
            # Empty entries in shared playlists must be rejected instead of corrupting storage.
            a.send(Set={"playlistChange": {"files": ["a.mp4", ""]}})
            self.assertEqual(a.wait("Set", "playlistChange")["files"], [])
        with server("--max-username-length", "1") as port:
            names = []
            for _ in range(10):
                c = self.peer(port)
                c.hello("a")
                names.append(c.wait("Hello")["username"])
            self.assertTrue(all(len(n) == 1 for n in names))
            extra = self.peer(port)
            extra.hello("a")
            self.assertIn("YS020", extra.wait("Error")["message"])

    def test_syncplay_db_compat_permanent_rooms_and_motd(self):
        directory = self.enterContext(tempfile.TemporaryDirectory())
        db_path = str(Path(directory) / "syncplay.sqlite")
        with contextlib.closing(sqlite3.connect(db_path)) as db:
            db.execute("CREATE TABLE persistent_rooms (name TEXT PRIMARY KEY, playlist TEXT, "
                       "playlistIndex INTEGER, position REAL, lastSavedUpdate INTEGER)")
            db.execute("INSERT INTO persistent_rooms VALUES ('Legacy', 'a.mp4', 0, NULL, 1700000000)")
            db.commit()
        perm_bad = Path(directory) / "bad.txt"
        perm_bad.write_text("Bad\tRoom\n")
        version = subprocess.check_output([BINARY, "--version"], text=True)
        prefix = "YUCHA_DEV_" if "-dev." in version else "YUCHA_"
        rejected = subprocess.run([BINARY, "--port", "0", "--ipv4-only", "--interface-ipv4", "127.0.0.1",
                                   "--permanent-rooms-file", str(perm_bad)],
                                  capture_output=True, timeout=5, text=True,
                                  env={prefix + "PASSWORD": PASSWORD, prefix + "SALT": SALT})
        self.assertIn("YS036", rejected.stderr)

        perm_ok = Path(directory) / "perm.txt"
        perm_ok.write_text("Lobby\n")
        motd_file = Path(directory) / "motd.txt"
        motd_file.write_text("Welcome $username to $room ($version)")
        stats_db = str(Path(directory) / "stats.sqlite")
        with server("--rooms-db-file", db_path, "--permanent-rooms-file", str(perm_ok),
                    "--motd-file", str(motd_file), "--stats-db-file", stats_db) as port:
            a = self.peer(port)
            a.hello("Mira", "Legacy")
            hello = a.wait("Hello")
            self.assertEqual(hello["motd"], "Welcome Mira to Legacy (1.7.6)")
            self.assertEqual(a.wait("Set", "playlistChange")["files"], ["a.mp4"])
            self.assertEqual(a.forced()["position"], 0.0)
            a.send(List=None)
            self.assertIn("Lobby", a.wait("List"))
            # Leave an active playing room right as the server shuts down; graceful close must persist it.
            a.state(42.5, False)
            a.forced()
        with contextlib.closing(sqlite3.connect(db_path)) as db:
            pos = db.execute("SELECT position FROM persistent_rooms WHERE name='Legacy'").fetchone()[0]
            self.assertGreaterEqual(pos, 42.5)

    def test_env_configuration(self):
        directory = self.enterContext(tempfile.TemporaryDirectory())
        env = {
            "MOTD": "Привет $username в $room!",
            "ISOLATE_ROOMS": "ON",
            "PERSISTENT": "on",
            "STATS": "on",
            "TLS": "OFF",
        }
        with server(extra_env=env, cwd=directory) as port:
            a, b = self.peer(port), self.peer(port)
            a.hello("Alice", "RoomA")
            hello = a.wait("Hello")
            self.assertEqual(hello["motd"], "Привет Alice в RoomA!")
            self.assertTrue(hello["features"]["isolateRooms"])
            self.assertTrue(hello["features"]["persistentRooms"])
            a.forced()
            b.hello("Bob", "RoomB")
            b.forced()
            a.send(List=None)
            self.assertEqual(list(a.wait("List")), ["RoomA"])
            a.send(Set={"playlistChange": {"files": ["clip.mp4"]}})
            a.wait("Set", "playlistChange")
        self.assertTrue((Path(directory) / "rooms.sqlite").is_file())
        self.assertTrue((Path(directory) / "stats.sqlite").is_file())
        with contextlib.closing(sqlite3.connect(str(Path(directory) / "rooms.sqlite"))) as db:
            self.assertEqual(db.execute("SELECT name FROM persistent_rooms").fetchall(), [("RoomA",)])


if __name__ == "__main__":
    unittest.main()
