import argparse
import os
import subprocess
import tempfile
import time
from pathlib import Path


FFMPEG = os.getenv("FFMPEG", "ffmpeg")


def run(*arguments):
    subprocess.run([FFMPEG, "-nostdin", "-v", "error", *arguments], check=True)


def measure(source, position, duration):
    args = [FFMPEG, "-nostdin", "-v", "error", "-threads", "1",
            "-ss", str(position), "-i", source]
    if duration is not None:
        args.extend(["-t", str(duration)])
    args.extend(["-c:a", "pcm_s16le", "-f", "hash", "-hash", "sha256", "-"])
    result = subprocess.run(["/usr/bin/time", "-f", "%e %U %S %M", *args],
                            capture_output=True, check=True, text=True)
    print(source.suffix, position, duration, result.stderr.strip(), result.stdout.strip(), flush=True)
    return result.stdout.strip()


def first_audio(source):
    start = time.monotonic()
    with subprocess.Popen([FFMPEG, "-nostdin", "-v", "error", "-threads", "1",
                           "-i", source, "-frames:a", "1", "-c:a", "pcm_s16le", "-f", "s16le", "-"],
                          stdout=subprocess.PIPE) as player:
        data = player.stdout.read(4096)
        elapsed = (time.monotonic() - start) * 1000
        assert len(data) == 4096 and any(data)
        player.communicate(timeout=8)
        assert player.returncode == 0
    print(source.suffix, "first 1024 stereo frames", round(elapsed, 1), "ms", flush=True)


def exercise(work, encoder):
    wav = work / "side.wav"
    ape = work / "side.ape"
    wv = work / "side.wv"
    signal = r"aevalsrc=0.13*sin(2*PI*(300+floor(mod(t\,823)))*t)+0.04*sin(2*PI*116*t):s=44100:d=1800"
    run("-f", "lavfi", "-i", signal, "-ac", "2", "-c:a", "pcm_s16le", wav)
    run("-i", wav, "-c:a", "wavpack", wv)
    subprocess.run([encoder, wav, ape, "-c2000"], stdout=subprocess.DEVNULL,
                   stderr=subprocess.PIPE, check=True)
    print("format, start sec, length sec, wall sec, user sec, system sec, max RSS KiB, PCM digest")
    for source in [ape, wv]:
        first_audio(source)
    for position, duration in [(931.25, 1), (0, None)]:
        reference = measure(wav, position, duration)
        for source in [ape, wv]:
            assert measure(source, position, duration) == reference
    print("Lossless reference decode and seek PASS")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--mac", required=True, type=Path, help="Monkey's Audio console binary")
    with tempfile.TemporaryDirectory() as directory:
        exercise(Path(directory), parser.parse_args().mac.resolve())
