#!/usr/bin/env bash
# Configure and build the minimal FFmpeg the app ships.
#
# Only the pieces the Rust code actually invokes are enabled: the decoders the
# media probe accepts, the two encoders the jobs use, the filters in
# `build_audio_filter` and the video command, and the containers the output
# rules allow. Everything else is off, which is where the size goes.

set -euo pipefail

action="${1:?usage: ffmpeg-minimal.sh configure|build <src>}"
src="${2:?usage: ffmpeg-minimal.sh configure|build <src>}"

# Decoders: inputs the app accepts (see AGENTS.md supported formats).
DECODERS=(
  h264 hevc av1 wmv3 wmv2 flv mpeg4 prores mjpeg vp8 vp9
  aac mp3 flac wmav1 wmav2 wmapro ape alac pcm_s16le pcm_s24le pcm_f32le
)

# Encoders: AV1 video, MP3 and AAC audio, raw PCM for tests.
ENCODERS=(libsvtav1 libmp3lame aac pcm_s16le)

# Demuxers and muxers cover every input and the two allowed outputs.
DEMUXERS=(mov matroska avi flv mpegts asf wav flac mp3 ape ogg)
MUXERS=(mp4 matroska ipod mp3 wav)

# Filters used by the audio and video command builders.
FILTERS=(
  scale crop pad fps setpts format aformat null
  volume afftdn volumedetect aresample anull
)

# Parsers keep stream copy and probing working on the accepted inputs.
PARSERS=(h264 hevc av1 mpeg4video aac ac3 flac mpegaudio vc1)

configure() {
  cd "$src"
  ./configure \
    --enable-shared --disable-static \
    --disable-gpl --disable-nonfree \
    --disable-everything \
    --disable-doc --disable-debug --disable-programs \
    --enable-ffmpeg --enable-ffprobe \
    --enable-protocol=file --enable-protocol=pipe \
    --enable-libsvtav1 --enable-libmp3lame --enable-libdav1d \
    --enable-decoder="$(IFS=,; echo "${DECODERS[*]}")" \
    --enable-encoder="$(IFS=,; echo "${ENCODERS[*]}")" \
    --enable-demuxer="$(IFS=,; echo "${DEMUXERS[*]}")" \
    --enable-muxer="$(IFS=,; echo "${MUXERS[*]}")" \
    --enable-filter="$(IFS=,; echo "${FILTERS[*]}")" \
    --enable-parser="$(IFS=,; echo "${PARSERS[*]}")" \
    --arch=x86_64 --target-os=mingw32 --cross-prefix="" \
    --pkg-config-flags=--static
}

build_src() {
  cd "$src"
  make -j"$(nproc)"
}

case "$action" in
  configure) configure ;;
  build) build_src ;;
  *) echo "unknown action: $action" >&2; exit 2 ;;
esac
