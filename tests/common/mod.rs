//! Общие помощники для интеграционных тестов: генерация WAV и т.д.
#![allow(dead_code)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Путь к каталогу тестовых фикстур.
pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

/// Записывает WAV (PCM 16 бит, interleaved).
pub fn write_wav_i16(path: &Path, sample_rate: u32, channels: u16, samples: &[i16]) {
    let data_len = (samples.len() * 2) as u32;
    let byte_rate = sample_rate * channels as u32 * 2;
    let block_align = channels * 2;
    let mut f = fs::File::create(path).expect("создание wav");
    f.write_all(b"RIFF").unwrap();
    f.write_all(&(36 + data_len).to_le_bytes()).unwrap();
    f.write_all(b"WAVE").unwrap();
    f.write_all(b"fmt ").unwrap();
    f.write_all(&16u32.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
    f.write_all(&channels.to_le_bytes()).unwrap();
    f.write_all(&sample_rate.to_le_bytes()).unwrap();
    f.write_all(&byte_rate.to_le_bytes()).unwrap();
    f.write_all(&block_align.to_le_bytes()).unwrap();
    f.write_all(&16u16.to_le_bytes()).unwrap(); // bits
    f.write_all(b"data").unwrap();
    f.write_all(&data_len.to_le_bytes()).unwrap();
    for &s in samples {
        f.write_all(&s.to_le_bytes()).unwrap();
    }
}

/// Синусоида: моно или стерео (interleaved), 16 бит.
pub fn sine_i16(freq: f64, secs: f64, sample_rate: u32, channels: u16, amp: f64) -> Vec<i16> {
    let n = (secs * sample_rate as f64) as usize;
    let mut out = Vec::with_capacity(n * channels as usize);
    for i in 0..n {
        let v = (amp
            * (2.0 * std::f64::consts::PI * freq * i as f64 / sample_rate as f64).sin()
            * 32767.0) as i16;
        for _ in 0..channels {
            out.push(v);
        }
    }
    out
}

/// Временный каталог для теста (в /tmp, удаляется при drop).
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "nexoraaudio-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ---------------------------------------------------------------------------
// Мини-парсер WAV для проверки экспорта
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct WavFile {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits: u16,
    pub is_float: bool,
    pub data: Vec<u8>,
}

impl WavFile {
    pub fn frames(&self) -> usize {
        let bps = (self.bits / 8) as usize;
        if bps == 0 || self.channels == 0 {
            return 0;
        }
        self.data.len() / (bps * self.channels as usize)
    }

    /// Декодирует все сэмплы в f32 (interleaved).
    pub fn samples_f32(&self) -> Vec<f32> {
        let mut out = Vec::new();
        match (self.is_float, self.bits) {
            (false, 16) => {
                for c in self.data.chunks_exact(2) {
                    out.push(i16::from_le_bytes([c[0], c[1]]) as f32 / 32767.0);
                }
            }
            (false, 24) => {
                for c in self.data.chunks_exact(3) {
                    let mut v = i32::from_le_bytes([c[0], c[1], c[2], 0]);
                    if v & 0x80_0000 != 0 {
                        v |= !0xFF_FFFF; // знаковое расширение 24→32
                    }
                    out.push(v as f32 / 8_388_607.0);
                }
            }
            (false, 32) => {
                for c in self.data.chunks_exact(4) {
                    out.push(i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / 2_147_483_647.0);
                }
            }
            (true, 32) => {
                for c in self.data.chunks_exact(4) {
                    out.push(f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
                }
            }
            _ => panic!(
                "неподдерживаемый формат в тесте: float={} bits={}",
                self.is_float, self.bits
            ),
        }
        out
    }
}

/// Читает WAV: заголовок + данные (любые стандартные чанки).
pub fn read_wav(path: &std::path::Path) -> WavFile {
    let raw = std::fs::read(path).expect("чтение wav");
    assert_eq!(&raw[0..4], b"RIFF", "нет RIFF");
    assert_eq!(&raw[8..12], b"WAVE", "нет WAVE");
    let mut pos = 12usize;
    let mut sample_rate = 0u32;
    let mut channels = 0u16;
    let mut bits = 0u16;
    let mut is_float = false;
    let mut data = Vec::new();
    while pos + 8 <= raw.len() {
        let id = &raw[pos..pos + 4];
        let size =
            u32::from_le_bytes([raw[pos + 4], raw[pos + 5], raw[pos + 6], raw[pos + 7]]) as usize;
        let body = pos + 8;
        match id {
            b"fmt " => {
                let tag = u16::from_le_bytes([raw[body], raw[body + 1]]);
                channels = u16::from_le_bytes([raw[body + 2], raw[body + 3]]);
                sample_rate = u32::from_le_bytes([
                    raw[body + 4],
                    raw[body + 5],
                    raw[body + 6],
                    raw[body + 7],
                ]);
                bits = u16::from_le_bytes([raw[body + 14], raw[body + 15]]);
                is_float = tag == 3;
                assert!(tag == 1 || tag == 3, "неожиданный тег формата {tag}");
            }
            b"data" => {
                data = raw[body..(body + size).min(raw.len())].to_vec();
            }
            _ => {}
        }
        pos = body + size + (size & 1); // чанки выравниваются по чётности
    }
    assert!(sample_rate > 0 && channels > 0, "битый fmt");
    WavFile {
        sample_rate,
        channels,
        bits,
        is_float,
        data,
    }
}
