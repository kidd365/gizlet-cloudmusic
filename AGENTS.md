# 云音 · CloudWave

Avant-garde Rust NetEase Cloud Music client for Gizlet OS handhelds (`640×480` R36S, `1024×768` R36MAX2, desktop preview) using `rayui` `v0.6.0`, pure-Rust `symphonia` decoding, and native Runtime 1 background audio (`background = ["audio"]`). Setup, features, and controls are documented in [README.md](README.md).

## Commands

Run from the repository root. `./scripts/dev.sh test` must pass before each commit, and `./scripts/dev.sh package` must succeed after changing build/packaging/assets/`gizlet.toml`.

| Command | Does |
| --- | --- |
| `./scripts/dev.sh run` | Builds and launches desktop preview (`RAYUI_WINDOW=640x480` default) |
| `./scripts/dev.sh build` | Compiles host binary and generates `pinyin.tsv` |
| `./scripts/dev.sh test` | Runs Rust unit tests (`cargo test --locked`) |
| `./scripts/dev.sh package` | Builds the Runtime 1 handheld and sandboxed web player packages in `dist/` |

## Gizlet Rules

- `gizlet.toml` defines Store metadata; `tools/package.py` copies `background` (`["audio"]`) and metadata into `manifest.json` inside every `.gzl`. Keep `id` (`io.github.kidd365.cloudmusic`), `packages`, and save layout compatible.
- Release route: GitHub (`kidd365/gizlet-cloudmusic`) through `.github/workflows/store-ci.yml`. Every push to `main` publishes `<version>-dev.<run>` to the `dev` channel; tagging `v<version>` on `main` publishes stable. Keep `version` plain without `-` or `+`.
- Read all input through `rayui` (`v0.6.0` / `gizlet-device-input` `v2.1.0`), lay out dynamically from `rayui::viewport()`, and keep `rayui::media::Session` synchronized with playback state, cover path, queue list, and transport commands.
- Keep persistent saves under `GIZLET_SAVE_DIR` (`session.json` mode `0600`, `accounts/<uid>/state.json`) and per-account caches under `XDG_CACHE_HOME` (fallback `GIZLET_SAVE_DIR/cache`). Never write to the package directory.
- Use Gizlet's hosted input SDK for the browser player. Keep online account features on handheld and the LAN companion limited to one paired search.
- Ship only redistributable code/assets; record third-party assets in `ASSETS.md` and keep font/dictionary notices under `licenses/`.
