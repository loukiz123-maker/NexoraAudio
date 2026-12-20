#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

if ! command -v pactl >/dev/null 2>&1; then
  printf '%s\n' 'Не найден pactl. Установите pipewire-pulse или pulseaudio.' >&2
  exit 1
fi
if ! command -v ffmpeg >/dev/null 2>&1; then
  printf '%s\n' 'Не найден ffmpeg. Установите пакет ffmpeg.' >&2
  exit 1
fi

if [[ -x target/release/nexora-fx ]]; then
  exec target/release/nexora-fx "$@"
fi
exec cargo run --release -- "$@"
