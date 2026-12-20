pkgname=nexora-audio
pkgver=0.1.0
pkgrel=1
pkgdesc='Non-destructive audio editor for KDE Plasma'
arch=('x86_64' 'aarch64')
url='https://github.com/loukiz123-maker/NexoraAudio'
license=('GPL-3.0-or-later')
depends=('ffmpeg' 'libxkbcommon' 'fontconfig' 'alsa-lib')
makedepends=('cargo' 'rust' 'pkgconf')
source=("$pkgname-$pkgver.tar.gz::https://github.com/loukiz123-maker/NexoraAudio/archive/refs/heads/main.tar.gz")
sha256sums=('SKIP')

prepare() {
  cd "$srcdir/NexoraAudio-main"
  export CARGO_HOME="$srcdir/cargo-home"
  cargo fetch
}

build() {
  cd "$srcdir/NexoraAudio-main"
  export CARGO_HOME="$srcdir/cargo-home"
  cargo build --release
}

package() {
  cd "$srcdir/NexoraAudio-main"
  install -Dm755 target/release/nexora-audio "$pkgdir/usr/bin/nexora-audio"
  install -Dm644 assets/icon.svg "$pkgdir/usr/share/icons/hicolor/scalable/apps/nexora-audio.svg"
  install -Dm644 packaging/nexora-audio.desktop "$pkgdir/usr/share/applications/nexora-audio.desktop"
}
