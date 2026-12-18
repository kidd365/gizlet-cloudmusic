import argparse
import hashlib
import json
import mimetypes
import tempfile
import tomllib
import wave
import zipfile
from pathlib import Path
from urllib.parse import urlparse

from playwright.sync_api import sync_playwright


APP = Path(__file__).resolve().parents[1]


def verify(package, spec, target):
    manifest = json.loads(package.read("manifest.json"))
    for field in ["version", "id", "runtime", "background"]:
        assert manifest[field] == spec[field], field
    assert manifest["background"] == ["audio"]
    assert all(manifest[key] == value for key, value in target.items())
    checked = set()
    for line in package.read("CHECKSUMS").decode().splitlines():
        digest, name = line.split("  ", 1)
        assert hashlib.sha256(package.read(name)).hexdigest() == digest
        assert name not in checked
        checked.add(name)
    assert checked == set(package.namelist()) - {"CHECKSUMS"}
    assert not any(name.endswith(("session.json", "state.json", ".wav", ".flac", ".mp3")) for name in checked)
    if target["tier"] == "lite":
        assert package.read(target["entry"])[18:20] == b"\xb7\x00"
        assert package.getinfo(target["entry"]).external_attr >> 16 & 0o111
        assert b"encoding_rs" in package.read("licenses/rust-dependencies.txt")
        assert "pinyin.tsv" in checked


def standalone(browser, package, lang, width, height):
    with tempfile.TemporaryDirectory() as temp:
        for name in ["index.html", "player.js", "player.css", "icon.png"]:
            (Path(temp) / name).write_bytes(package.read(name))
        audio = Path(temp) / "test.wav"
        with wave.open(str(audio), "wb") as sample:
            sample.setnchannels(1)
            sample.setsampwidth(2)
            sample.setframerate(22050)
            sample.writeframes(b"\0\0" * 22050 * 30)
        page = browser.new_page(locale=lang, viewport={"width": width, "height": height})
        errors = []
        page.on("pageerror", lambda error: errors.append(str(error)))
        page.set_default_timeout(7000)
        page.goto((Path(temp) / "index.html").as_uri())

        def press(name):
            page.locator(f"button[data-action={name}]").click()

        assert "01 / 03" in page.locator("#index").inner_text()
        press("a")
        page.wait_for_selector("body.playing")
        press("x")
        assert page.locator("[data-action=x] span").inner_text() in ["One", "单曲"]
        press("r1")
        assert "02 / 03" in page.locator("#index").inner_text()
        press("l1")
        press("y")
        page.locator("li").last.click()
        assert "03 / 03" in page.locator("#index").inner_text()
        page.wait_for_selector("body.playing")
        press("a")
        page.wait_for_selector("body:not(.playing)")
        page.locator("input[type=file]").set_input_files(audio)
        page.wait_for_selector("body.playing")
        assert page.locator("h1").inner_text() == "test.wav"
        page.locator("input[type=range]").click()
        page.wait_for_function("document.getElementById('elapsed').innerText.startsWith('00:1')")
        assert not errors, errors
        page.close()
        print("Standalone PASS", lang, width, height)


def hosted(browser, package, sdk):
    page = browser.new_page(viewport={"width": 640, "height": 480})
    page.set_default_timeout(7000)
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def serve(route):
        path = urlparse(route.request.url).path
        if path == "/":
            body = b'<iframe sandbox="allow-scripts" width="640" height="480" src="/app/index.html"></iframe>'
            content_type = "text/html"
        elif path.startswith("/sdk/input/"):
            body = (sdk / Path(path).name).read_bytes()
            content_type = "text/javascript"
        elif path.startswith("/app/"):
            body = package.read(Path(path).name)
            content_type = mimetypes.guess_type(path)[0]
        else:
            errors.append(path)
            route.abort()
            return
        route.fulfill(body=body, content_type=content_type, headers={"Access-Control-Allow-Origin": "*"})

    page.route("**/*", serve)
    page.goto("https://player.test/")
    frame = page.frames[1]
    frame.wait_for_function("Boolean(globalThis.gizletInput)")
    assert frame.locator("#import").is_hidden()

    def send(bit, active=True):
        page.evaluate("""([presses,active]) => {
            const state={presses,active,buttons:0,sticks:[0,0,0,0],raw:[0,0,0,0],triggers:[0,0]};
            document.querySelector('iframe').contentWindow.postMessage({protocol:"gizlet-input/v1",state},"*");
        }""", [1 << bit, active])

    send(4)
    frame.wait_for_selector("body.playing")
    send(9)
    frame.wait_for_function("document.getElementById('index').innerText.includes('02 / 03')")
    send(7)
    frame.wait_for_selector("ol")
    send(9, False)
    frame.wait_for_selector("body:not(.playing)")
    assert frame.locator("#index").inner_text() == "02 / 03"
    assert not errors, errors
    page.close()
    print("Hosted SDK PASS · A, R, Y, focus loss, import hidden")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--sdk", type=Path, required=True, help="Folder with 1.js and the 2.1.0 SDK modules")
    sdk = parser.parse_args().sdk
    spec = tomllib.loads((APP / "gizlet.toml").read_text("utf-8"))
    for target in spec["packages"]:
        path = APP / "dist" / "{id}-{version}-{target}-{tier}.gzl".format(**spec, **target)
        with zipfile.ZipFile(path) as package:
            verify(package, spec, target)
            print(path.name, path.stat().st_size, hashlib.sha256(path.read_bytes()).hexdigest())
            if target["tier"] == "full":
                with sync_playwright() as runner:
                    chromium = runner.chromium.launch(headless=True, args=["--autoplay-policy=no-user-gesture-required"])
                    standalone(chromium, package, "en-US", 640, 480)
                    standalone(chromium, package, "zh-CN", 1024, 768)
                    hosted(chromium, package, sdk)
                    chromium.close()


if __name__ == "__main__":
    main()
