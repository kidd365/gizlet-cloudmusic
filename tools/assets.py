import hashlib
from pathlib import Path
import sys
import unicodedata
from urllib.request import urlopen


APP = Path(__file__).resolve().parents[1]
SEED = "https://raw.githubusercontent.com/mozillazg/pinyin-data/v0.15.0/"
FILES = {
    "kHanyuPinlu.txt": "260ef08aef066ae5e798ed9933e305094d03a87a5d0bcbced6d740cb9084f2f8",
    "kMandarin_8105.txt": "1b1546f6e190c0f1cbf23e3bb436b41c3ace16f852be4daebc2c7295636628a4",
    "pinyin.txt": "6170ab4ff7c9740fe765b1d35e6d3ad43554dd02874199388db513c44dcddf9d",
    "LICENSE": "9c048697be2502a16e8bcb282d5d465a07295b2def0ffb05a269c5d39dbe1586",
}


def fetch(name):
    path = APP / "build/deps/pinyin-data-v0.15.0" / name
    expected = FILES[name]
    if path.is_file() and hashlib.sha256(path.read_bytes()).hexdigest() == expected:
        return path.read_bytes()
    with urlopen(SEED + name, timeout=30) as response:
        data = response.read(3 * 1024 * 1024)
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f"Checksum mismatch for {name}")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return data


def readings(name):
    for line in fetch(name).decode("utf-8").splitlines():
        parts = line.partition("#")[0].split(":", 1)
        if len(parts) != 2 or not parts[0].startswith("U+"):
            continue
        character = chr(int(parts[0][2:], 16))
        for value in parts[1].strip().split(","):
            value = unicodedata.normalize("NFD", value)
            value = value.replace("u\u0308", "v").replace("u:", "v")
            value = "".join(char for char in value if not unicodedata.combining(char))
            if value.isascii() and value.isalpha():
                yield value, character


def dictionary(output):
    frequent = set(readings("kHanyuPinlu.txt"))
    standard = {character for _, character in readings("kMandarin_8105.txt")}
    syllables = {}
    for syllable, character in readings("pinyin.txt"):
        ranking = 0 if (syllable, character) in frequent else 1 if character in standard else 2
        if ranking < 2 or "\u4e00" <= character <= "\u9fff":
            syllables.setdefault(syllable, {})[character] = ranking
    output.mkdir(parents=True, exist_ok=True)
    lines = []
    for syllable, candidates in sorted(syllables.items()):
        characters = sorted(candidates, key=lambda char: (candidates[char], char))
        lines.append(f"{syllable}\t{''.join(characters[:150])}\n")
    (output / "pinyin.tsv").write_text("".join(lines), encoding="utf-8", newline="\n")
    return fetch("LICENSE")


if __name__ == "__main__":
    dictionary(Path(sys.argv[1]))
