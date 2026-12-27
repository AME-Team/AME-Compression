#!/usr/bin/env bash
# Configure and build the minimal FFmpeg the app ships.
#
# Only the pieces the Rust code actually invokes are enabled: the decoders the
# media probe accepts, the two encoders the jobs use, the filters in
# `build_audio_filter` and the video command, and the containers the output
# rules allow. Everything else is off, which is where the size goes.

set -euo pipefail
shopt -s inherit_errexit

action="${1:?usage: ffmpeg-minimal.sh configure|build <src>}"
src="${2:?usage: ffmpeg-minimal.sh configure|build <src>}"

# Decoders: inputs the app accepts (see AGENTS.md supported formats).
DECODERS=(
    h264 hevc libdav1d wmv3 wmv2 flv mpeg4 prores mjpeg vp8 vp9
    aac mp3 mp2 ac3 eac3 opus vorbis flac wmav1 wmav2 wmapro ape alac
    pcm_s16le pcm_s24le pcm_f32le
)

# Encoders: AV1 video, MP3 and AAC audio, raw PCM for tests.
ENCODERS=(libsvtav1 libmp3lame aac pcm_s16le)

# Demuxers and muxers cover every input and the allowed outputs. `null` is not
# optional: the two-pass first run and the volume probe write to `-f null -`.
DEMUXERS=(mov matroska avi flv mpegts asf wav flac mp3 ape ogg)
MUXERS=(mp4 matroska ipod mp3 wav null)

# Filters used by the audio and video command builders. The rotation filters
# are inserted for phone footage that carries a rotation flag.
FILTERS=(
    scale crop pad fps setpts format aformat null
    transpose hflip vflip
    volume afftdn volumedetect aresample anull
)

# Parsers keep stream copy and probing working on the accepted inputs.
PARSERS=(h264 hevc av1 mpeg4video aac ac3 flac mpegaudio vc1)

# Joins an array with commas, the form the configure flags expect.
join_list() {
    local IFS=,
    echo "$*"
}

configure() {
    local decoders encoders demuxers muxers filters parsers
    decoders=$(join_list "${DECODERS[@]}")
    encoders=$(join_list "${ENCODERS[@]}")
    demuxers=$(join_list "${DEMUXERS[@]}")
    muxers=$(join_list "${MUXERS[@]}")
    filters=$(join_list "${FILTERS[@]}")
    parsers=$(join_list "${PARSERS[@]}")

    cd "${src}"
    ./configure \
        --enable-shared --disable-static \
        --disable-gpl --disable-nonfree \
        --disable-everything \
        --disable-avdevice \
        --disable-doc --disable-debug --disable-programs \
        --enable-ffmpeg --enable-ffprobe \
        --enable-protocol=file --enable-protocol=pipe \
        --enable-libsvtav1 --enable-libmp3lame --enable-libdav1d \
        --enable-decoder="${decoders}" \
        --enable-encoder="${encoders}" \
        --enable-demuxer="${demuxers}" \
        --enable-muxer="${muxers}" \
        --enable-filter="${filters}" \
        --enable-parser="${parsers}" \
        --arch=x86_64 --target-os=mingw32 --cross-prefix=""
}

build_src() {
    local parallel
    parallel=$(nproc)
    cd "${src}"
    make -j"${parallel}"
}

case "${action}" in
configure) configure ;;
build) build_src ;;
*)
    echo "unknown action: ${action}" >&2; exit 2
    ;;
esac
