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
# Remove only the known NexoraFX launch artifacts; keep user recordings and source projects untouched.
rm -f -- "${HOME}/Nexora/Bin/nexora-fx" "${HOME}/.local/bin/nexora-fx" \
  "${HOME}/.local/share/applications/nexora-fx.desktop" \
  "${HOME}/.local/share/icons/hicolor/scalable/apps/nexora-fx.svg"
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
