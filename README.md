# 云音 · CloudWave

Avant-garde Rust NetEase Cloud Music player for Gizlet OS handhelds (R36S / R36MAX2) and Linux desktop preview.

## Features

- **Native Gizlet Background Audio (`background = ["audio"]`)**: Integrates `rayui::media::Session` (`v0.6.0`) with Runtime 1 (`v0.7.2`) so music keeps playing after returning to the Launcher home screen, displays cover art, metadata, and queue in the FN menu and Now Playing dock, responds to remote transport commands, pauses on headphone unplug/Bluetooth disconnect, and saves battery in the background by halting UI redraws while hidden.
- **VIP Account & QR Login**: Scan the official NetEase Cloud Music QR code directly on screen (or push a cookie via the built-in LAN phone companion), unlocking Black Vinyl VIP / SVIP playback (`Standard`, `ExHigh 320k`, `Lossless FLAC`, `Hi-Res`) with automatic fallback.
- **Avant-Garde Now Playing Stage**: Responsive layout from `640×480` to `1024×768+`, spinning vinyl disc + floating album sleeve, dynamic cover-palette aura, real-time 24-band FFT spectrum / waveform / pulse visualizers, kinetic bilingual synced LRC lyrics (`lrc` + `tlyric`), interactive queue drawer, and hot comments wall.
- **Full NetEase Cloud Music Experience**:
  - **Discover**: 3D Coverflow carousel, Daily 30 Recommended Songs, Personal FM, Official Charts (飙升榜/热歌榜/新歌榜/原创榜), Curated Playlists.
  - **Search**: Built-in English + Pinyin Chinese D-pad keyboard, Hot Search board, search history, and LAN phone keyword push; filter by Songs, Playlists, Artists, or Albums.
  - **Library**: VIP profile hero, Liked Songs, Created & Subscribed Playlists, Music Cloud Drive, Recent Plays, and Offline LRU Audio Cache.
  - **Themes & Settings**: 4 avant-garde themes (`Crimson Pulse`, `Acid Neon`, `Vinyl Gold`, `Monolith Light`), visualizer mode switcher, sleep timer, cache size control, and bilingual UI (`简体中文` / `English`).

## Why No Browser (`wasm32-unknown-emscripten`) Package?

CloudWave requires native Rust TLS networking (`ureq` + `rustls`), NetEase EAPI/WEAPI cryptography with custom `Cookie` / `User-Agent` headers blocked by browser CORS, direct CDN audio streaming with on-disk progressive caching, a LAN companion HTTP server (`tiny_http`), and Gizlet Runtime 1's native background audio session (`rayui::media`), so it ships exclusively for Gizlet OS (`aarch64-unknown-linux-gnu`).

## Commands

Run inside WSL or Linux from the repository root:

```sh
./scripts/dev.sh build    # Compile desktop binary & generate pinyin.tsv
./scripts/dev.sh run      # Launch 640x480 desktop preview (set RAYUI_WINDOW=1024x768 for 4:3)
./scripts/dev.sh test     # Run Rust unit tests
./scripts/dev.sh package  # Cross-compile aarch64-unknown-linux-gnu & build .gzl in dist/
```

## Storage & Release Route

- **Release route**: GitHub (`kidd365/gizlet-cloudmusic`) via `.github/workflows/store-ci.yml` (`store-channels.yml@latest`). Pushes to `main` publish `<version>-dev.<run>` to the Store `dev` channel; tags `v<version>` publish stable releases.
- **Saves & Cache**: Account session (`session.json`, mode `0600`) and playback state (`state.json`) live in `GIZLET_SAVE_DIR`; cover art and LRU audio cache live in `XDG_CACHE_HOME/cloudmusic` (or `GIZLET_SAVE_DIR/cache`).
