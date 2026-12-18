#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -n ${FFMPEG:-} ]]; then
    ffmpeg() { "$FFMPEG" "$@"; }
elif ! command -v ffmpeg >/dev/null && command -v ffmpeg.exe >/dev/null; then
    ffmpeg() { ffmpeg.exe "$@"; }
fi
music=build/qa030/card/Music
mkdir -p "$music"
for ext in flac wav mp3 aac m4a ogg wv; do
    ffmpeg -nostdin -v error -f lavfi -i 'sine=frequency=540:sample_rate=48000:duration=5' -ac 2 \
        -metadata 'title=Sample live' -metadata 'artist=Artist' -metadata 'track=2/8' -metadata 'disc=1/2' \
        -metadata 'lyrics=embedded' -metadata 'REPLAYGAIN_TRACK_GAIN=-4 dB' -y "$music/tone.$ext"
done
ffmpeg -nostdin -v error -f lavfi -i 'color=c=blue:s=64x64' -frames:v 1 -y "$music/cover.jpg"
ffmpeg -nostdin -v error -i "$music/tone.wav" -c:a alac -y build/qa030/alac.m4a
ffmpeg -nostdin -v error -f lavfi -i 'color=c=red:s=64x64' -frames:v 1 -y build/qa030/inside.png
ffmpeg -nostdin -v error -i "$music/tone.flac" -i build/qa030/inside.png -map 0:a -map 1:v -c copy -disposition:v:0 attached_pic -y build/qa030/picture.flac
for rate in 44100 48000 96000; do
    depth=24
    if [[ $rate == 44100 ]]; then depth=16; fi
    ffmpeg -nostdin -v error -f lavfi -i "sine=frequency=440:duration=1:sample_rate=$rate" -ac 2 -c:a "pcm_s${depth}le" -y "build/qa030/$rate.wav"
done
printf '%s\n' '[00:00.00]第一句测试云音' '[00:01.00]第二句从这里听' '[00:02.00]第三句' '[00:03.00]第四句' '[00:04.00]收尾' > "$music/tone.lrc"
./scripts/dev.sh test local:: -- --include-ignored --nocapture
