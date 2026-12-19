# 云音 · CloudWave

Avant-garde Rust NetEase Cloud Music player for Gizlet OS handhelds (R36S / R36MAX2) and Linux desktop preview.

## Features

- **Native Gizlet Background Audio (`background = ["audio"]`)**: Integrates `rayui::media::Session` (`v0.6.0`) with Runtime 1 (`v0.7.2`) so music keeps playing after returning to the Launcher home screen, displays cover art, metadata, and queue in the FN menu and Now Playing dock, responds to remote transport commands, pauses on headphone unplug/Bluetooth disconnect, and saves battery in the background by halting UI redraws while hidden.
- **VIP Account & QR Login**: Scan the official NetEase Cloud Music QR code directly on screen, unlocking Black Vinyl VIP / SVIP playback (`Standard`, `ExHigh 320k`, `Lossless FLAC`, `Hi-Res`) with automatic fallback.
- **Avant-Garde Now Playing Stage**: Responsive layout from `640×480` to `1024×768+`, spinning vinyl disc + floating album sleeve, dynamic cover-palette aura, real-time 24-band FFT spectrum / waveform / pulse visualizers, kinetic bilingual synced LRC lyrics (`lrc` + `tlyric`), interactive queue drawer, and hot comments wall.
- **Full NetEase Cloud Music Experience**:
  - **Discover**: D-pad cover shelf, Daily 30 Recommended Songs, Personal FM, Official Charts (飙升榜/热歌榜/新歌榜/原创榜), Curated Playlists.
  - **Search**: Built-in English + Pinyin Chinese D-pad keyboard, Hot Search board, search history, and LAN phone keyword push; filter by Songs, Playlists, Artists, or Albums.
  - **Library**: VIP profile hero, Liked Songs, Created & Subscribed Playlists, Music Cloud Drive, Recent Plays, and Offline LRU Audio Cache.
  - **Themes & Settings**: 4 avant-garde themes (`Crimson Pulse`, `Acid Neon`, `Vinyl Gold`, `Monolith Light`), visualizer mode switcher, sleep timer, cache size control, and bilingual UI (`简体中文` / `English`).

## Playing music

**AirPlay audio (native app)**. On the Now Playing stage, select AirPlay at the right end of the playback controls. The picker searches for up to 12 seconds. Alongside multicast browsing, it sends queries from a temporary port on each active LAN interface so speakers can reply directly. Select a speaker with A, search again, or close with B. Playback stays on the current output during discovery and connection. To disconnect, open AirPlay and select Switch to this device. If a connected receiver drops out, CloudWave pauses.

Use trusted Wi-Fi. Discovery uses mDNS (`_raop._tcp` and `_airplay._tcp`) on private or link-local IPv4 networks. The sender streams unencrypted AirPlay 1 audio (RAOP, stereo 44.1 kHz, 16-bit ALAC over UDP). Account credentials, source URLs and local paths stay on the handheld. Passwords, PIN pairing and AirPlay 2-only receivers are unsupported.

**Full lyrics**. Select the lyrics on the stage with A. Original and translated lines wrap together, and the number of surrounding verses adapts to the available height. Press Y to cycle normal, compact and roomy spacing. For very long verses, pages advance every eight seconds. Browse with up/down, press A to play from a line, and use B to follow playback again or exit.

**Local playback (native app)**. Open Library → Local music · TF2. CloudWave reads `Music` and `音乐` on the card, plus folders explicitly included in Folders. Select a song to play it. Press X on a local track for queue and playlist actions, Y to hide a version, or use left/right to page through long lists. Use Settings → Start page → TF2 for guest/offline launch without waiting for Discover. Select Continue to resume. On desktop set `CLOUDWAVE_TF2` to a test directory containing the two music folders. Gizlet's R36 disk configuration can override the default `/media/tf2`.

- Local FLAC, WAV, MP3, AAC-LC, M4A with AAC and Ogg Vorbis use the existing native audio engine. CUE subtracks are relative to their parent file. APE and WV remain unsupported in this build.
- Start → Lyrics & artwork shows the search fields and permission for the current folder. Matching is off by default. Folder approval is per volume and excludes subfolders. Automatic matching checks missing assets for the playing track. Explicit folder matching can be paused, and individual lyric and cover selections can be locked independently. In full lyrics, browse with up/down, jump with A, return to the active line with B and adjust timing in 100 ms increments with left/right.
- Start → Playback & sound controls A–B, ReplayGain, EQ, playlist crossfade, timer fade and filtering. Sleep Timer includes track end and, for sequential albums, album end. The output shown for the app is the request sent to raylib. An ALSA format is shown only when the app's own output can be inspected.
- Library → My playlists supports guest lists, pins and M3U/M3U8. Imported paths must resolve inside included folders. For a read-only card, pick the destination folder and press A to save an M3U8 in the account's `exports` folder. Copy it to the chosen card folder. X writes a new playlist directly only on writable cards. Audio files are never edited.
- Settings → Listening & backup provides this week's statistics, private sessions, export and restore preview. Move `accounts/<uid>/cloudwave-backup.json` to the corresponding account save folder on the new device. Backups omit credentials, audio, caches, temporary URLs, history, Wi-Fi profiles and folder permissions. Private mode suppresses local recording. Online services may retain their own logs.

While CloudWave is hidden or the FN menu has focus, local gamepad actions cannot control the player. Use the system media controls to pause, resume, seek, or switch tracks. Release held buttons when returning to CloudWave. Audio runs on the device callback and normally buffers 200 ms of decoded audio before starting or recovering from an interruption.

On Gizlet OS, use L/R to switch tabs, A to confirm, and B to return to the originating list. Focus the progress bar to seek in ten-second steps. Y cycles lyrics, queue, and comments. X removes a queue item with an undo action. Enable large lyrics at the bottom of Settings. Changing the default quality in Settings affects the next track. The player can switch sources in place. Source quality labels describe the incoming stream, with 44.1 kHz 16-bit stereo output to the audio API.

Sign in only with the NetEase mobile app's QR scanner. The phone companion accepts one short search query per QR code over HTTP on trusted Wi-Fi. Pairing ends after two minutes or when dismissed. Never send passwords or login credentials.

## Browser player

The Gizlet web player offers three original instrumental pieces synthesized locally. Use A for play/pause, L/R for tracks, left/right for ten-second jumps, Y for the queue, and X for repeat. The standalone extracted HTML package also lets you open local audio files. The hosted sandbox keeps the input focus on its own controller and limits network access. Account login, NetEase streaming, synced lyrics, and the OS media session require the native app.

## Commands

Run inside WSL or Linux from the repository root:

```sh
./scripts/dev.sh build    # Compile desktop binary & generate pinyin.tsv
./scripts/dev.sh run      # Launch 640x480 desktop preview (set RAYUI_WINDOW=1024x768 for 4:3)
./scripts/dev.sh test     # Run Rust unit tests
./scripts/dev.sh package  # Build handheld and browser packages in dist/
```

## Storage & Release Route

- **Release route**: GitHub (`kidd365/gizlet-cloudmusic`) via `.github/workflows/store-ci.yml` (`store-channels.yml@latest`). Pushes to `main` publish `<version>-dev.<run>` to the Store `dev` channel; tags `v<version>` publish stable releases.
- **Saves and cache**. The active session stays in `GIZLET_SAVE_DIR/session.json` (mode 0600). Since 0.2.0 each profile has its own `accounts/<uid>/state.json` and cache directory under `XDG_CACHE_HOME/cloudmusic` or `GIZLET_SAVE_DIR/cache`. Guest data uses UID 0. Existing state and cache migrate at first launch. Sign out to return to guest mode, optionally clearing the account's local history and audio.
- **Offline availability**. Only completed, eligible streams with a valid time window and intact local data can start offline. The window is limited by the service's stream expiry, up to one day. Previews do not become offline tracks. Older entries need online validation. Check Library → Cache before disconnecting.
- **Diagnostics**. Set `CLOUDWAVE_AUDIO_STATS=1` to print stream refill misses on exit. The counter records transitions from playback to rebuffering when the audio callback runs out of decoded samples. It excludes initial buffering, pauses and normal track endings. It cannot detect audio output problems downstream of the callback.
- See [VERIFICATION.md](VERIFICATION.md) for the release checklist, reproducible test commands and remaining physical-device checks. The working version in Cargo and Gizlet is the plain base version. Only the Store dev workflow assigns a dev build number.
