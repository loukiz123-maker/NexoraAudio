pkgname=nexora-fx
pkgver=0.1.0
pkgrel=1
pkgdesc='Native real-time audio enhancer and voice recording studio'
arch=('x86_64' 'aarch64')
url='https://github.com/loukiz123-maker/NexoraFX'
license=('GPL-3.0-or-later')
depends=('pipewire' 'pipewire-pulse' 'ffmpeg' 'libxkbcommon' 'fontconfig' 'alsa-lib')
makedepends=('cargo' 'rust')
optdepends=('nexora-studio: открыть обработанную запись в NexoraStudio')
source=("$pkgname-$pkgver.tar.gz::https://github.com/loukiz123-maker/NexoraFX/archive/refs/heads/main.tar.gz")
sha256sums=('SKIP')

prepare() {
  cd "$srcdir/NexoraFX-main"
  export CARGO_HOME="$srcdir/cargo-home"
  cargo fetch
}

build() {
  cd "$srcdir/NexoraFX-main"
  export CARGO_HOME="$srcdir/cargo-home"
  cargo build --release
}

package() {
  cd "$srcdir/NexoraFX-main"
  install -Dm755 target/release/nexora-fx "$pkgdir/usr/bin/nexora-fx"
  install -Dm644 assets/icon.svg "$pkgdir/usr/share/icons/hicolor/scalable/apps/nexora-fx.svg"
  install -Dm644 -t "$pkgdir/usr/share/applications" packaging/nexora-fx.desktop
}
