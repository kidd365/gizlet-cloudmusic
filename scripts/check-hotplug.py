import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import time
import wave
from pathlib import Path

APP = Path(__file__).resolve().parents[1]
BINARY = Path(os.getenv("CARGO_TARGET_DIR", APP / "target")).resolve() / "debug/gizlet-cloudmusic"
QA = APP / "build/qa030"


def make_card(root, sample):
    directory = root / "音乐/现场"
    directory.mkdir(parents=True)
    path = directory / "同名曲.wav"
    with wave.open(str(path), "wb") as audio:
        audio.setnchannels(2)
        audio.setsampwidth(2)
        audio.setframerate(44100)
        audio.writeframes(sample * 44100 * 18)
    path.with_suffix(".lrc").write_text("[00:00.00]第一行\n[00:02.00]第二行\n", encoding="gbk")
    return path


def run(work, steps, on_marker=None, timeout=35, size="640x480"):
    environment = dict(
        os.environ, CLOUDWAVE_TF2=str(work / "slot"), GIZLET_SAVE_DIR=str(work / "profile"),
        XDG_CACHE_HOME=str(work / "cache"), RAYUI_WINDOW=size,
        LIBGL_ALWAYS_SOFTWARE="1", CLOUDWAVE_AUDIO_STATS="1",
        RAYUI_SCRIPT=steps + ",quit", GIZLET_LANG="zh-CN",
    )
    with subprocess.Popen(
        ["xvfb-run", "-a", "-s", f"-screen 0 {size}x24", BINARY],
        env=environment, cwd=work, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    ) as player:
        if on_marker:
            deadline = time.monotonic() + 25
            for name, action in on_marker:
                marker = work / (name + ".png")
                while not marker.exists():
                    if player.poll() is not None or time.monotonic() > deadline:
                        raise AssertionError(f"Missing screenshot {name}")
                    time.sleep(0.01)
                action()
        output, _ = player.communicate(timeout=timeout)
        assert player.returncode == 0, output.decode(errors="replace")
        assert b"Audio refill misses: 0" in output, output.decode(errors="replace")
    return json.loads((work / "profile/accounts/0/state.json").read_text())


def digest(path):
    return hashlib.sha256(path.read_bytes()).digest()


def exercise(work):
    profile = work / "profile/accounts/0"
    profile.mkdir(parents=True)
    (profile / "state.json").write_text(json.dumps({"settings": {"start": "Local"}}))
    slot, first, second = work / "slot", work / "first", work / "second"
    song = make_card(first, b"\x01\x02\x01\x02")
    other = make_card(second, b"\x04\x03\x04\x03")
    original, replacement = digest(song), digest(other)
    state = run(work, "wait:30,shot:no-card.png,wait:55,shot:empty.png,wait:50", [
        ("no-card", lambda: slot.mkdir()),
        ("empty", slot.rmdir),
    ])
    assert not state["queue"]
    first.rename(slot)
    state = run(work, "wait:45,a,wait:12,a,wait:70,shot:playing.png,wait:68,shot:removed.png,"
                      "wait:68,a,wait:40,shot:wrong-card.png,wait:40", [
        ("playing", lambda: slot.rename(first)),
        ("removed", lambda: second.rename(slot)),
    ])
    song_id = state["queue"][0]["id"]
    position = state["resume_ms"]
    assert 300 < position < 6500, position
    assert state["library"]["positions"][str(song_id)] == position
    assert len(state["recent_tracks"]) == 1
    assert state["recent_tracks"][0]["id"] == song_id
    assert len(state["library"]["added"]) == 2, state["library"]["added"]
    slot.rename(second)
    first.rename(slot)
    restored = run(work, "wait:45,a,wait:50,shot:restored.png,wait:8,a,wait:8")
    assert restored["queue"][0]["id"] == song_id
    assert position + 300 < restored["resume_ms"] < position + 5500, restored["resume_ms"]
    slot.rename(first)
    assert original == digest(song) and replacement == digest(other)
    QA.mkdir(parents=True, exist_ok=True)
    for image in work.glob("*.png"):
        shutil.copyfile(image, QA / image.name)
    print("Hotplug PASS, original position", position, "ms, after one press", restored["resume_ms"], "ms")


def navigation(work):
    profile = work / "profile/accounts/0"
    profile.mkdir(parents=True)
    (profile / "state.json").write_text(json.dumps({"settings": {"start": "Local"}}))
    song = make_card(work / "slot", b"\x01\x02\x01\x02")
    for number in range(9999):
        song.with_name(f"{number:05d} - 这是一首包含足够多汉字的超长歌名，用于验证只有焦点行滚动.wav").hardlink_to(song)
    start = time.monotonic()
    state = run(work, "wait:160,shot:large-home.png,a,wait:15,down,right,wait:16,"
                      "shot:large-page.png,a,wait:60,shot:large-player.png,a,wait:10", timeout=75)
    for name in ["large-home.png", "large-page.png", "large-player.png"]:
        shutil.copyfile(work / name, QA / name)
    print("Library size", len(state["library"]["added"]), "queue", len(state["queue"]),
          "index", state["queue_index"], "elapsed", round(time.monotonic()-start, 2))
    assert len(state["library"]["added"]) == len(state["queue"]) == 10000
    assert 10 <= state["queue_index"] < 20
    assert state["resume_ms"] > 0


def controls(work):
    profile = work / "profile/accounts/0"
    profile.mkdir(parents=True)
    (profile / "state.json").write_text(json.dumps({"settings": {"start": "Local"}}))
    song = make_card(work / "slot", b"\x01\x02\x01\x02")
    song.with_suffix(".lrc").write_text("[00:00.00]开头\n[00:10.00]跳转目标\n[00:16.00]末尾\n")
    state = run(work, "wait:40,a,wait:8,a,wait:12,start,a,wait:10,a,wait:8,r,right,"
                      "shot:lyrics-target.png,a,wait:16,shot:lyrics-jump.png,b,wait:6,b,a,wait:6")
    for name in ["lyrics-target.png", "lyrics-jump.png"]:
        shutil.copyfile(work / name, QA / name)
    print("Lyric seek", state["resume_ms"], "offsets", list(state["library"]["matches"]["offsets"].values()))
    assert 10100 < state["resume_ms"] < 15000
    assert list(state["library"]["matches"]["offsets"].values()) == [100]
    state = run(work, "wait:38,a,wait:8,start,down,a,wait:9,a,wait:32,a,wait:60,"
                      "shot:loop.png,b,a,wait:6")
    shutil.copyfile(work / "loop.png", QA / "loop.png")
    print("Loop checkpoint",state["resume_ms"])
    assert 10100 < state["resume_ms"] < 17700


def stop_after(work):
    profile = work / "profile/accounts/0"
    profile.mkdir(parents=True)
    (profile / "state.json").write_text(json.dumps({"settings": {"start": "Local", "sound": {"fade_timer": True}}}))
    slot = work / "slot/Music"
    slot.mkdir(parents=True)
    shutil.copyfile(QA / "card/Music/tone.flac", slot / "01.flac")
    shutil.copyfile(QA / "card/Music/tone.wav", slot / "02.wav")
    state = run(work, "wait:45,a,wait:10,a,wait:12,start,down,down,down,down,down,down,a,"
                      "down,down,down,down,shot:stop-option.png,a,wait:240,shot:stop-result.png")
    for name in ["stop-option.png", "stop-result.png"]:
        shutil.copyfile(work / name, QA / name)
    print("Stop after track", state["queue_index"], state["resume_ms"], state["library"]["week"]["millis"])
    assert state["queue_index"] == 0 and state["resume_ms"] == 0
    assert 4500 < state["library"]["week"]["millis"] < 5100
    assert len(state["recent_tracks"]) == 1


def private_session(work):
    profile = work / "profile/accounts/0"
    profile.mkdir(parents=True)
    state_path = profile / "state.json"
    state_path.write_text(json.dumps({"settings": {"start": "Local", "large_ui": True,
        "lyric_layout": 2, "translation_first": True, "power": 2}}))
    song = make_card(work / "slot", b"\x01\x02\x01\x02")
    shutil.copyfile(song, song.with_name("额外歌曲.wav"))
    state = run(work, "wait:42,a,wait:10,a,wait:28,a,wait:10")
    song_id = str(state["queue"][0]["id"])
    state["library"]["matches"]["versions"][song_id] = {"lyrics": 789, "lyrics_locked": True}
    state_path.write_text(json.dumps(state))
    cache = work / "cache/cloudmusic/accounts/0/matches"
    cache.mkdir(parents=True, exist_ok=True)
    lines = [{"time_ms": index * 1800, "text": f"Line {index} · Looking out across the evening sky",
              "trans": f"译文 {index} · 今晚的天色渐暗，远处的星光映在窗前"} for index in range(9)]
    (cache / "lyrics-789.json").write_text(json.dumps(lines))
    for size in ["640x480", "1024x768"]:
        previous = run(work, "wait:35,a,wait:10,start,a,a,wait:6,r,r,r,shot:full.png,"
                             "b,b,b,r,wait:6,shot:settings.png," + "up," * 9 +
                             "a,wait:6,shot:weekly.png,a,wait:6,shot:private.png,b,"
                             "l,wait:12,right,a,wait:45,shot:private-play.png", size=size)
        for name in ["full", "weekly", "private", "settings", "private-play"]:
            shutil.copyfile(work / f"{name}.png", QA / f"{name}-{size}.png")
        print("Privacy", size, previous["queue_index"], previous["resume_ms"], previous["library"]["week"]["millis"])
        assert previous["queue_index"] == 0
        assert len(previous["recent_tracks"]) == 1
        assert previous["queue"][1]["id"] != previous["recent_tracks"][0]["id"]
        assert str(previous["queue"][1]["id"]) not in previous["library"]["last_heard"]
        assert "private" not in previous
        assert "789" in json.dumps(previous["library"]["matches"])
        state_path.write_text(json.dumps(state))


if __name__ == "__main__":
    import sys
    QA.mkdir(parents=True, exist_ok=True)
    for scenario in [exercise, navigation, controls, stop_after, private_session]:
        if len(sys.argv) == 1 or scenario.__name__ in sys.argv[1:]:
            with tempfile.TemporaryDirectory() as workspace:
                scenario(Path(workspace))
