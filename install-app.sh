#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

command -v cargo >/dev/null || { printf '%s\n' 'Для установки нужен Rust и Cargo.' >&2; exit 1; }
cargo build --release
source_dir="${HOME}/Nexora/Source/NexoraFX"
if [[ -d .git && ! -d "$source_dir/.git" ]]; then
  mkdir -p "$(dirname "$source_dir")"
  git clone --no-hardlinks --local "$PWD" "$source_dir"
  git -C "$source_dir" remote set-url origin https://github.com/loukiz123-maker/NexoraFX.git
  git -C "$source_dir" fetch origin || true
fi
bin_dir="${HOME}/Nexora/Bin"
app_dir="${HOME}/.local/share/applications"
icon_dir="${HOME}/.local/share/icons/hicolor/scalable/apps"
mkdir -p "$bin_dir" "$app_dir" "$icon_dir"
staged_bin="$(mktemp "$bin_dir/.nexora-fx.XXXXXX")"
trap 'rm -f -- "$staged_bin"' EXIT
install -m755 target/release/nexora-fx "$staged_bin"
mv -f -- "$staged_bin" "$bin_dir/nexora-fx"
staged_bin=""
trap - EXIT
install -Dm644 assets/icon.svg "$icon_dir/nexora-fx.svg"
cat > "$app_dir/nexora-fx.desktop" <<EOF
[Desktop Entry]
Version=1.0
Type=Application
Name=NexoraFX
Name[ru]=NexoraFX
GenericName=Аудиостудия
GenericName[ru]=Аудиостудия
Comment=Аудиостудия реального времени
Comment[ru]=Аудиостудия реального времени
Exec="$bin_dir/nexora-fx"
TryExec="$bin_dir/nexora-fx"
Icon=nexora-fx
Terminal=false
StartupNotify=true
StartupWMClass=nexora-fx
DBusActivatable=false
Categories=AudioVideo;Audio;Mixer;
EOF
if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$app_dir/nexora-fx.desktop"
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$app_dir"
fi
if command -v kbuildsycoca6 >/dev/null 2>&1; then
  kbuildsycoca6 --noincremental || printf '%s\n' 'Предупреждение: KDE не обновила кэш меню автоматически.' >&2
elif command -v kbuildsycoca5 >/dev/null 2>&1; then
  kbuildsycoca5 --noincremental || printf '%s\n' 'Предупреждение: KDE не обновила кэш меню автоматически.' >&2
fi
printf 'NexoraFX установлен: %s\n' "$bin_dir/nexora-fx"
