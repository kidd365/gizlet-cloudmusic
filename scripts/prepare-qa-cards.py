import argparse
import hashlib
import os
import shutil
import subprocess
import tempfile
import zipfile
from pathlib import Path


APP = Path(__file__).resolve().parents[1]
QA = APP / "build/qa030"
FFMPEG = os.getenv("FFMPEG", "ffmpeg")


def ffmpeg(*args, **options):
    return subprocess.run([FFMPEG, "-nostdin", "-v", "error", *args], check=True, **options)


def tone(path, rate, bits, hz, duration=18):
    ffmpeg("-f", "lavfi", "-i", f"sine=frequency={hz}:sample_rate={rate}:duration={duration}",
           "-ac", "2", "-c:a", f"pcm_s{bits}le", path)


def fingerprint(path):
    return ffmpeg("-protocol_whitelist", "file", "-i", path,
                  "-f", "chromaprint", "-", stdout=subprocess.PIPE).stdout


def write_cards(root, ape):
    first = root / "A/Music/CloudWave-QA"
    second = root / "B/Music/CloudWave-QA"
    first.mkdir(parents=True)
    second.mkdir(parents=True)
    for folder, pitch, card in [(first, 440, "A"), (second, 660, "B")]:
        tone(folder / "00 - 换卡.wav", 44100, 16, pitch)
        (folder / "00 - 换卡.lrc").write_bytes(
            f"[00:00.00]测试卡 {card}\n[00:06.00]第六秒\n[00:12.00]第十二秒\n".encode("gbk"))
    assert (first / "00 - 换卡.wav").read_bytes() != (second / "00 - 换卡.wav").read_bytes()
    for ext in ["aac", "m4a", "mp3", "flac", "ogg", "wav"]:
        shutil.copyfile(QA / f"card/Music/tone.{ext}", first / f"01 - 格式.{ext}")
    shutil.copyfile(QA / "picture.flac", first / "02 - 内嵌图.flac")
    shutil.copyfile(QA / "card/Music/cover.jpg", first / "cover.jpg")
    tone(first / "03 - 48k-24bit.wav", 48000, 24, 523)
    tone(first / "04 - 96k-24bit.wav", 96000, 24, 523)
    ffmpeg("-f", "lavfi", "-i", "sine=frequency=330:sample_rate=44100:duration=30",
           "-ac", "2", "-c:a", "flac", first / "05 - 整轨.flac")
    (first / "05 - 整轨.cue").write_text(
        'PERFORMER "CloudWave"\nTITLE "连续测试"\nFILE "05 - 整轨.flac" WAVE\n'
        ' TRACK 01 AUDIO\n TITLE "前十秒"\n INDEX 01 00:00:00\n'
        ' TRACK 02 AUDIO\n TITLE "中十秒"\n INDEX 01 00:10:00\n'
        ' TRACK 03 AUDIO\n TITLE "后十秒"\n INDEX 01 00:20:00\n', encoding="utf-8")
    (first / "QA.m3u8").write_text(
        "#EXTM3U\n00 - 换卡.wav\n01 - 格式.mp3\n03 - 48k-24bit.wav\nmissing.wav\n", encoding="utf-8")
    private = first / "私人录音"
    private.mkdir()
    generated = private / "01.wav"
    signal = r"aevalsrc=0.14*sin(2*PI*(360+110*floor(mod(t\,4)))*t)+0.05*sin(2*PI*220*t):s=44100:d=60"
    ffmpeg("-f", "lavfi", "-i", signal, "-ac", "2", "-c:a", "pcm_s16le", generated)
    ffmpeg("-i", generated, "-c:a", "flac", private / "01.flac")
    ffmpeg("-i", generated, "-af", "asetrate=48510,aresample=44100", private / "02.flac")
    original = fingerprint(generated)
    assert original and original == fingerprint(private / "01.flac")
    assert original != fingerprint(private / "02.flac")
    process = subprocess.Popen([FFMPEG, "-nostdin", "-v", "error", "-progress", "pipe:1",
                                "-protocol_whitelist", "file", "-re", "-i", generated,
                                "-f", "chromaprint", "-"], stdout=subprocess.PIPE)
    try:
        assert process.stdout.readline().startswith(b"bitrate=")
    finally:
        process.terminate()
        process.communicate(timeout=6)
    assert process.returncode != 0
    print("Offline fingerprint comparison and cancellation PASS")
    errors = first / "异常与兼容"
    errors.mkdir()
    ffmpeg("-i", generated, "-c:a", "wavpack", errors / "01.wv")
    if ape:
        shutil.copyfile(ape, errors / "01.ape")
    generated.unlink()
    shutil.copyfile(QA / "alac.m4a", errors / "unsupported.m4a")
    (errors / "damaged.mp3").write_bytes(b"CloudWave damaged audio fixture")
    excluded = first / "Games"
    excluded.mkdir()
    tone(excluded / "不应收录.wav", 44100, 16, 880, 1)
    (root / "使用说明.txt").write_text(
        "这是合成测试音频。先调低音量。请使用空白测试卡，保留已有文件。\n"
        "将 A、B 中的 Music 目录分别复制到两张卡的根目录。无需格式化。\n"
        "A 卡首曲为 440 Hz，B 卡同路径为 660 Hz。拔插后确认卡名与歌词，插回 A 卡应按一次继续。\n"
        "A 卡另有六种格式、内嵌封面、48 和 96 kHz、三段各十秒的 CUE 整轨。QA.m3u8 应导入三首并报告 missing.wav。\n"
        "Games 下的音效不应出现。私人录音子目录默认不联网。异常与兼容中故意包含损坏和不支持的文件。\n",
        encoding="utf-8")
    files = sorted(path for path in root.rglob("*") if path.is_file())
    digests = {path.relative_to(root).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest() for path in files}
    archive = QA / "CloudWave-TF2-QA.zip"
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as package:
        for path in files:
            package.write(path, path.relative_to(root).as_posix())
        package.writestr("SHA256SUMS", "".join(f"{value}  {name}\n" for name, value in digests.items()))
    with zipfile.ZipFile(archive) as package:
        assert package.testzip() is None
        assert all(hashlib.sha256(package.read(name)).hexdigest() == digest for name, digest in digests.items())
    print(len(files), "verified files", archive, archive.stat().st_size)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--ape", type=Path, help="Optional locally generated APE fixture")
    with tempfile.TemporaryDirectory() as temp:
        write_cards(Path(temp), parser.parse_args().ape)
