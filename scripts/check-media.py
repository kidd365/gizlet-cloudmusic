import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import wave
from pathlib import Path


QA = Path(__file__).resolve().parents[1] / "build/qa030"


class Session:
    def __init__(self, connection):
        self.connection = connection
        self.pending = b""
        self.listed = []
        self.states = []
        self.art = None
        self.current = None
        self.title = None
        self.commands = []
        self.duration = 0

    def send(self, commands):
        self.connection.sendall((commands + "\n").encode())

    def wait(self, condition):
        deadline = time.monotonic() + 7
        while time.monotonic() < deadline:
            if b"\n" not in self.pending:
                self.connection.settimeout(max(0.01, deadline-time.monotonic()))
                try:
                    data = self.connection.recv(65536)
                except TimeoutError:
                    break
                if not data:
                    raise AssertionError("Player disconnected")
                self.pending += data
                continue
            raw, self.pending = self.pending.split(b"\n", 1)
            command, _, arg = raw.decode().partition(" ")
            if command == "list-begin":
                self.listed = []
            elif command == "list-item":
                self.listed.append(arg.split("\t")[0])
            elif command == "current":
                self.current = int(arg)
            elif command == "commands":
                self.commands = arg.split()
            elif command == "title":
                self.title = arg
            elif command == "art":
                self.art = arg
            elif command == "duration":
                self.duration = float(arg)
            elif command == "state":
                status, _, position = arg.partition(" ")
                self.states.append((status, float(position or -1)))
            if condition(command, arg):
                return
        raise AssertionError((self.title, self.current, self.states[-5:], self.commands, len(self.listed)))

    def state(self, expected, title=None):
        self.wait(lambda command, arg: command == "state" and arg.split()[0] == expected and
                  (title is None or title == self.title))
        return self.states[-1][1]


def wait_for_frame(work, name):
    deadline = time.monotonic() + 6
    while not (work / name).exists():
        if time.monotonic() > deadline:
            raise AssertionError(f"Missing input marker {name}")
        time.sleep(0.015)


def exercise(work, session):
    session.state("playing", "Song-000")
    assert session.commands == ["play","pause","next","previous","seek","skipto","stop"]
    assert session.duration == 20
    assert len(session.listed) == 200
    assert session.current == 0 and session.listed[-1] == "Song-199"
    if not session.art:
        session.wait(lambda command, arg: command == "art" and bool(arg))
    assert Path(session.art).is_file()
    assert Path(session.art).is_relative_to(work / "cache")
    initial = len(session.states)
    session.send("focus off")
    wait_for_frame(work, "fn.png")
    session.send("background")
    session.wait(lambda command, arg: (command,arg) == ("background","ok"))
    session.send("volume 0.5\nother-audio on")
    wait_for_frame(work, "hidden.png")
    session.send("background")
    session.wait(lambda command, arg: (command,arg) == ("background","ok"))
    assert not any(state == "paused" for state, _ in session.states[initial:])
    session.send("skipto 199")
    session.state("playing", "Song-199")
    assert session.current == 199
    session.send("next")
    session.state("playing", "Song-200")
    assert session.current == 0 and session.listed == ["Song-200","Song-201"]
    session.send("skipto 1")
    session.state("playing", "Song-201")
    assert session.current == 1
    session.send("previous\nprevious")
    session.state("playing", "Song-199")
    assert session.current == 199 and len(session.listed) == 200
    session.send("pause")
    session.state("paused")
    session.send("seek 4.25")
    reported = session.state("paused")
    assert abs(reported - 4.25) < 0.001, f"Paused seek reported {reported}"
    session.send("play")
    session.state("playing")
    session.send("seek 8.75")
    time.sleep(0.4)
    session.send("pause\noutput")
    paused = session.state("paused")
    if paused < 8.7:
        paused = session.state("paused")
    assert 8.7 <= paused <= 10, paused
    time.sleep(0.3)
    session.send("pause")
    assert abs(session.state("paused") - paused) < 0.08
    session.send("play")
    assert session.state("playing") >= paused - 0.08
    session.send("other-audio off\nvolume 1.0\nforeground\nfocus on")
    session.wait(lambda command, arg: (command,arg) == ("foreground","ok"))
    session.send("stop")
    stopped = session.state("stopped")
    assert paused <= stopped < 11
    print("Runtime media PASS", "pages 200+2", "pause", paused, "stop", stopped)


def main():
    with tempfile.TemporaryDirectory() as temp, socket.socket(socket.AF_UNIX) as server:
        work = Path(temp)
        path = work / "ui.sock"
        server.bind(str(path))
        server.listen(1)
        server.settimeout(10)
        songs = work / "card/Music"
        songs.mkdir(parents=True)
        first = songs / "Song-000.wav"
        with wave.open(str(first), "wb") as sample:
            sample.setnchannels(2)
            sample.setsampwidth(2)
            sample.setframerate(44100)
            sample.writeframes(b"\x01\x02\x01\x02" * 44100 * 20)
        for number in range(1,202):
            (songs / f"Song-{number:03}.wav").hardlink_to(first)
        shutil.copyfile(QA / "card/Music/cover.jpg", songs / "cover.jpg")
        profile = work / "save/accounts/0"
        profile.mkdir(parents=True)
        (profile / "state.json").write_text(json.dumps({"settings":{"start":"Local"}}))
        environment = dict(os.environ, GIZLET_APP_SOCKET=str(path), CLOUDWAVE_TF2=str(work / "card"),
            GIZLET_SAVE_DIR=str(work / "save"), XDG_CACHE_HOME=str(work / "cache"), RAYUI_WINDOW="640x480",
            LIBGL_ALWAYS_SOFTWARE="1", CLOUDWAVE_AUDIO_STATS="1",
            RAYUI_SCRIPT="wait:50,a,down,a,wait:48,a,wait:6,shot:fn.png,wait:42,a,wait:6,shot:hidden.png,wait:300,quit")
        with subprocess.Popen(["xvfb-run","-a","-s","-screen 0 640x480x24",Path(sys.argv[1]).resolve()],
                              env=environment,cwd=work,stdout=subprocess.PIPE,stderr=subprocess.STDOUT) as player:
            connection, _ = server.accept()
            with connection:
                try:
                    exercise(work,Session(connection))
                finally:
                    output, _ = player.communicate(timeout=20)
                    print(output.decode(errors="replace"))
            assert player.returncode == 0
            assert b"hidden=false focused=false other_audio=false" in output
            assert b"hidden=true focused=false other_audio=true" in output
            assert b"media fixture music 0.50" in output and b"media fixture music 1.00" in output
            assert b"Audio refill misses: 0" in output
        saved = json.loads((profile / "state.json").read_text())
        assert saved["queue_index"] == 199
        assert 8700 <= saved["resume_ms"] < 11000


if __name__ == "__main__":
    main()
