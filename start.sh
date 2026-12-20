#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

for tool in ffmpeg ffprobe ffplay; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    printf 'Не найден %s. Установите пакет ffmpeg.\n' "$tool" >&2
    exit 1
  fi
done

if [[ -x target/release/nexora-audio ]]; then
  exec target/release/nexora-audio "$@"
fi
exec cargo run --release -- "$@"
