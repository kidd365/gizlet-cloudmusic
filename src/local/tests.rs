use super::*;
use crate::audio::decoder::DecoderHandle;
use std::time::{Duration, Instant};

fn scratch() -> PathBuf {
    let root = std::env::temp_dir().join(format!("cw-test-{}", getrandom::u64().unwrap()));
    fs::create_dir_all(root.join("Music")).unwrap();
    root
}

#[test]
fn empty_removal_swap_and_path_boundaries() {
    assert_eq!(
        configured_mount("emmc=/media/sys\ntf2=/media/MUSIC-2"),
        Some("/media/MUSIC-2".into())
    );
    assert_eq!(configured_mount("tf2=/media/../etc"), None);
    let root = scratch();
    let settings = Preferences::default();
    let first = Card::detect(&root).unwrap();
    assert!(scan(&first, &settings).unwrap().tracks.is_empty());
    fs::create_dir_all(root.join("Music/Games")).unwrap();
    fs::write(root.join("Music/Games/effect.wav"), b"game").unwrap();
    let relative = PathBuf::from("Music/演唱者 - 歌名 (Live).mp3");
    fs::write(root.join(&relative), b"bad").unwrap();
    std::os::unix::fs::symlink("/etc", root.join("Music/external")).unwrap();
    let library = scan(&first, &settings).unwrap();
    assert_eq!(library.tracks.len(), 1);
    let track = &library.tracks[0];
    assert_eq!(track.artists, "演唱者");
    assert_eq!(track.name, "歌名 (Live)");
    let mut file = *track.local.clone().unwrap();
    assert_eq!(file.issue, Some(Issue::Damaged));
    assert_eq!(first.resolve(&file, &settings), Ok(root.join(&relative)));
    for unsafe_path in ["Music/../other", "/etc/passwd", "Music/external/passwd"] {
        file.path = unsafe_path.into();
        assert_eq!(first.resolve(&file, &settings), Err(Issue::Denied));
    }
    let backup = root.with_extension("old");
    fs::rename(&root, &backup).unwrap();
    assert!(scan(&first, &settings).is_err());
    fs::create_dir_all(root.join("Music")).unwrap();
    fs::write(root.join(&relative), b"second").unwrap();
    let second = Card::detect(&root).unwrap();
    assert_ne!(first, second);
    assert_ne!(track.id, scan(&second, &settings).unwrap().tracks[0].id);
    assert_eq!(
        second.resolve(track.local.as_ref().unwrap(), &settings),
        Err(Issue::Missing)
    );
    fs::remove_dir_all(&root).unwrap();
    fs::rename(backup, &root).unwrap();
    assert_eq!(Card::detect(&root).unwrap(), first);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn gbk_sidecar_cover_fallback_and_legacy_state() {
    let root = scratch();
    let path = root.join("Music/中文.flac");
    fs::write(
        path.with_extension("lrc"),
        encoding_rs::GBK.encode("[00:01.50]歌词").0,
    )
    .unwrap();
    fs::write(path.with_extension("jpg"), b"corrupt").unwrap();
    image::RgbImage::new(30, 30)
        .save(path.with_file_name("folder.png"))
        .unwrap();
    let (lines, cover) = assets(&path, &FileTrack::default(), &root.join("cache"));
    assert_eq!(lines[0].text, "歌词");
    assert_eq!(lines[0].time_ms, 1500);
    assert!(cover.unwrap().is_file());
    assert_eq!(lyrics("第一行\n第二行").len(), 2);
    let state:crate::store::AppStateFile=serde_json::from_str(r#"{"queue":[{"id":1,"name":"old","artists":"a","artist_id":0,"album":"","album_id":0,"cover_url":"","duration_ms":100,"fee":0}]}"#).unwrap();
    assert!(state.queue[0].local.is_none());
    fs::remove_dir_all(root).unwrap();
}

fn drain(handle: &DecoderHandle) -> usize {
    let mut buffer = std::collections::VecDeque::with_capacity(8192);
    let start = Instant::now();
    let mut count = 0;
    let mut peak = 0;
    loop {
        assert!(start.elapsed() < Duration::from_secs(8), "decoder timeout");
        assert_eq!(*handle.status.error.lock().unwrap(), None);
        let eof = handle.ring.try_refill(&mut buffer, 0);
        count += buffer.len() / 2;
        peak = buffer
            .drain(..)
            .map(i16::unsigned_abs)
            .max()
            .unwrap_or_default()
            .max(peak);
        if eof {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(peak > 100);
    count
}

#[test]
#[ignore = "Run with the FFmpeg fixtures from scripts/check-formats.sh"]
fn six_formats() {
    let card = Card::detect(Path::new("build/qa030/card")).unwrap();
    for ext in ["flac", "mp3", "wav", "aac", "m4a", "ogg"] {
        let track = inspect(&card, format!("Music/tone.{ext}").into());
        let file = track.local.as_ref().unwrap();
        println!(
            "{ext} {} ms {:?} {} {}",
            track.duration_ms, file.issue, track.name, track.artists
        );
        assert_eq!(file.issue, None);
        assert!(track.duration_ms.abs_diff(5000) < 250);
        let path = card.root.join(&file.path);
        if ext == "flac" {
            let isolated = scratch();
            let audio = isolated.join("Music/tone.flac");
            fs::copy(&path, &audio).unwrap();
            fs::copy(
                path.with_file_name("cover.jpg"),
                audio.with_file_name("cover.jpg"),
            )
            .unwrap();
            let (lines, cover) = assets(&audio, file, &isolated.join("art"));
            assert_eq!(lines[0].text, "embedded");
            assert!(cover.is_some());
            fs::write(audio.with_extension("lrc"), "[00:01.00]同名歌词").unwrap();
            assert_eq!(
                assets(&audio, file, &isolated.join("art")).0[0].text,
                "同名歌词"
            );
            fs::remove_dir_all(&isolated).unwrap();
            assert_eq!(file.track_gain, Some(-400));
            assert_eq!(file.number, 2);
        }
        let handle = DecoderHandle::file(path, file, track.duration_secs(), 0.);
        for seek in [0., 3., 1.] {
            if seek > 0. {
                handle.ring.seek(seek);
            }
            let frames = drain(&handle);
            println!("seek {seek} : {frames} frames");
            assert!(frames.abs_diff(((5. - seek) * 44100.) as usize) < 4500);
        }
    }
    let card = Card::detect(Path::new("build/qa030")).unwrap();
    assert_eq!(
        inspect(&card, "alac.m4a".into()).local.unwrap().issue,
        Some(Issue::Unsupported)
    );
    for name in ["01.ape", "01.wv"] {
        if card.root.join(name).is_file() {
            assert_eq!(
                inspect(&card, name.into()).local.unwrap().issue,
                Some(Issue::Unsupported)
            );
        }
    }
}

#[test]
#[ignore = "Red embedded cover and blue sidecar from scripts/check-formats.sh"]
fn embedded_image_sidecar_and_folder_order() {
    let root = scratch();
    let card = Card::detect(&root).unwrap();
    let path = root.join("Music/track.flac");
    let cache = root.join("cache");
    let source = Path::new("build/qa030/card/Music");
    fs::copy("build/qa030/picture.flac", &path).unwrap();
    fs::copy(source.join("cover.jpg"), path.with_extension("jpg")).unwrap();
    let pixel = || {
        let file = inspect(&card, "Music/track.flac".into()).local.unwrap();
        let art = assets(&path, &file, &cache).1.unwrap();
        image::open(art).unwrap().to_rgb8().get_pixel(0, 0).0
    };
    assert!(pixel()[0] > 240);
    fs::copy(source.join("tone.flac"), &path).unwrap();
    let green = image::RgbImage::from_pixel(32, 32, image::Rgb([0, 255, 0]));
    green.save(path.with_file_name("cover.jpg")).unwrap();
    assert!(pixel()[2] > 240);
    fs::remove_file(path.with_extension("jpg")).unwrap();
    assert!(pixel()[1] > 240);
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "Generated 16-bit and 24-bit WAV files from scripts/check-formats.sh"]
fn source_rate_and_depth_through_output() {
    let card = Card::detect(Path::new("build/qa030")).unwrap();
    for (rate, depth) in [(44100, 16), (48000, 24), (96000, 24)] {
        let track = inspect(&card, format!("{rate}.wav").into());
        let file = track.local.as_ref().unwrap();
        assert_eq!(file.sample_rate, rate);
        assert_eq!(file.bits, depth);
        let decoder =
            DecoderHandle::file(card.root.join(&file.path), file, track.duration_secs(), 0.);
        let frames = drain(&decoder);
        println!("{rate}/{depth} -> {frames} frames at 44100/16");
        assert_eq!(frames, 44100);
    }
}

#[test]
#[ignore = "Uses the generated five-second FLAC"]
fn cue_boundaries_and_replay() {
    let root = scratch();
    let path = root.join("Music/show.flac");
    fs::copy("build/qa030/card/Music/tone.flac", &path).unwrap();
    let cue = path.with_extension("cue");
    fs::write(&cue,"PERFORMER \"Various\"\nTITLE \"Show\"\nFILE \"show.flac\" WAVE\nTRACK 01 AUDIO\nTITLE \"First\"\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nTITLE \"Second\"\nINDEX 01 00:02:00").unwrap();
    let card = Card::detect(&root).unwrap();
    let tracks = scan(&card, &Preferences::default()).unwrap().tracks;
    assert_eq!(tracks.len(), 2);
    for (index, frames) in [(0, 88200), (1, 132300)] {
        let track = &tracks[index];
        let handle = DecoderHandle::file(
            path.clone(),
            track.local.as_ref().unwrap(),
            track.duration_secs(),
            0.,
        );
        assert_eq!(drain(&handle), frames);
        handle.ring.seek(1.);
        assert_eq!(drain(&handle), frames - 44100);
        handle.ring.seek(0.);
        assert_eq!(drain(&handle), frames);
    }
    fs::write(
        cue,
        "FILE \"show.flac\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:12:00",
    )
    .unwrap();
    assert_eq!(
        scan(&card, &Preferences::default()).unwrap().tracks.len(),
        1
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn ten_thousand_tracks_and_album_order() {
    use browse::{Filter, Group};
    let root = scratch();
    let card = Card::detect(&root).unwrap();
    let sample = inspect(&card, "Music/周杰伦 - 现场.mp3".into());
    let mut tracks = Vec::new();
    for index in 0..10000 {
        let mut song = sample.clone();
        let file = song.local.as_mut().unwrap();
        file.disc = 2 - index / 5000;
        file.number = 5000 - index % 5000;
        song.id = u64::from(index);
        tracks.push(song);
    }
    let mut prefs = Preferences::default();
    let start = Instant::now();
    let group = Group::Albums.groups(&tracks, &prefs);
    let sorted = Filter::Album(group[0].0.clone()).select(&tracks, &prefs, None);
    assert_eq!(sorted[0].id, 9999);
    assert_eq!(sorted[5000].id, 4999);
    prefs.hidden.insert(10);
    assert_eq!(Group::Versions.groups(&tracks, &prefs)[0].1, 9999);
    if let Ok(dict) = crate::Dictionary::load() {
        assert_eq!(
            Filter::Query("zjl".into())
                .select(&tracks, &prefs, Some(&dict))
                .len(),
            9999
        );
    }
    println!("10000 tracks {:?}", start.elapsed());
    fs::remove_dir_all(root).unwrap();
}
