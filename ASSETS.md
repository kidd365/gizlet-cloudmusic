# Third-Party Assets & Licenses

- **Gizlet Shared Fonts (`DroidSansFallback`, `Inter`, `Space Grotesk`)**: Bundled in Gizlet OS Runtime 1 (`GIZLET_FONT_DIR`) and used via `rayui`. License notices are kept under `licenses/fonts/`.
- **mozillazg/pinyin-data (`v0.15.0`)**: Downloaded and compiled by `tools/assets.py` into `pinyin.tsv` for handheld Chinese Pinyin input. Licensed under MIT (`licenses/pinyin-data-MIT.txt` in `.gzl` packages).
- **Store Icon & Cover Art (`store/icon.png`, `store/cover.png`)**: Original artwork created for CloudWave (MIT).
- **Rust Crate Dependencies**: Pure-Rust crates compiled via Cargo (`Cargo.lock`), with generated license catalog and texts bundled in `.gzl` packages at `licenses/rust-dependencies.txt`.
