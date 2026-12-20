#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

for tool in cargo ffmpeg ffprobe ffplay; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    printf 'Не найден %s. Установите Rust/Cargo и пакет ffmpeg.\n' "$tool" >&2
    exit 1
  fi
done

cargo build --release
bin_dir="${HOME}/.local/bin"
app_dir="${HOME}/.local/share/applications"
icon_dir="${HOME}/.local/share/icons/hicolor/scalable/apps"
mkdir -p "$bin_dir" "$app_dir" "$icon_dir"
staged_bin="$(mktemp "$bin_dir/.nexora-audio.XXXXXX")"
trap 'rm -f -- "$staged_bin"' EXIT
install -m755 target/release/nexora-audio "$staged_bin"
mv -f -- "$staged_bin" "$bin_dir/nexora-audio"
staged_bin=""
trap - EXIT
install -Dm644 assets/icon.svg "$icon_dir/nexora-audio.svg"
# User confirmed removing these legacy app launch artifacts. Never touch recordings, settings, or source trees.
legacy_candidates=(
  "${HOME}/Nexora/Bin/nexora-fx"
  "${HOME}/.local/bin/nexora-fx"
  "${HOME}/.local/share/applications/nexora-fx.desktop"
  "${HOME}/.local/share/icons/hicolor/scalable/apps/nexora-fx.svg"
)
legacy_found=()
for legacy_path in "${legacy_candidates[@]}"; do
  if [[ -e "$legacy_path" || -L "$legacy_path" ]]; then
    legacy_found+=("$legacy_path")
  fi
done
if ((${#legacy_found[@]})); then
  printf '%s\n' 'Удаляю ранее подтверждённые файлы запуска NexoraFX:'
  printf '  %s\n' "${legacy_found[@]}"
  rm -f -- "${legacy_found[@]}"
fi
cat > "$app_dir/nexora-audio.desktop" <<EOF
[Desktop Entry]
Version=1.0
Type=Application
Name=NexoraAudio
Name[ru]=NexoraAudio
GenericName=Audio Editor
GenericName[ru]=Аудиоредактор
Comment=Non-destructive editor for audio recordings
Comment[ru]=Неразрушающий редактор готовых аудиозаписей
Exec="$bin_dir/nexora-audio" %f
TryExec="$bin_dir/nexora-audio"
Icon=nexora-audio
Terminal=false
StartupNotify=true
StartupWMClass=nexora-audio
DBusActivatable=false
Categories=AudioVideo;Audio;
MimeType=audio/wav;audio/x-wav;audio/flac;audio/mpeg;audio/ogg;audio/opus;audio/mp4;audio/aac;audio/aiff;
EOF

if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$app_dir/nexora-audio.desktop"
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$app_dir"
fi
if command -v kbuildsycoca6 >/dev/null 2>&1; then
  kbuildsycoca6 --noincremental || printf '%s\n' 'Предупреждение: KDE не обновила кэш меню автоматически.' >&2
elif command -v kbuildsycoca5 >/dev/null 2>&1; then
  kbuildsycoca5 --noincremental || printf '%s\n' 'Предупреждение: KDE не обновила кэш меню автоматически.' >&2
fi
printf 'NexoraAudio установлен: %s/nexora-audio\n' "$bin_dir"
