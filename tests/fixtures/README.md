# Тестовые фикстуры

Все файлы — свободные лицензии (CC0), используются только в тестах.

| Файл | Источник | Лицензия | Что проверяем |
|---|---|---|---|
| `mono44k.flac` | [ietf-wg-cellar/flac-test-files](https://github.com/ietf-wg-cellar/flac-test-files), `subset/60 - mono audio.flac` | CC0-1.0 | декодер FLAC, моно → стерео |
| `meandr90.mp3` | [lieff/minimp3](https://github.com/lieff/minimp3), `vectors/performance/MEANDR90.mp3` | CC0-1.0 | декодер MP3 |
| `crowd.ogg` | [mdn/webaudio-examples](https://github.com/mdn/webaudio-examples), `voice-change-o-matic/audio/concert-crowd.ogg` | CC0-1.0 | декодер OGG Vorbis |
| `flac-test-files-LICENSE.txt` | лицензия ietf-wg-cellar/flac-test-files | CC0-1.0 | — |

WAV-фикстуры генерируются в тестах (`tests/common/mod.rs`), битые/пустые файлы
создаются на лету — в репозиторий они не попадают.
