//! NexoraAudio — точка входа.
//!
//! Подкоманды:
//! - `nexoraaudio [файл]`      — запуск приложения (или открытие проекта);
//! - `nexoraaudio --probe F`   — декодировать файл F и напечатать свойства
//!   источника (удобно для диагностики форматов);
//! - `nexoraaudio --version`, `--help`.

use nexoraaudio::decode::MediaError;
use nexoraaudio::media::{import_file, ImportPhase, PROJECT_SAMPLE_RATE};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

fn print_help() {
    println!("NexoraAudio — локальный аудиоредактор для Linux");
    println!();
    println!("Использование:");
    println!("  nexoraaudio                 запустить интерфейс");
    println!("  nexoraaudio <проект.json>   открыть проект");
    println!("  nexoraaudio --probe <файл>  показать свойства аудиофайла");
    println!("  nexoraaudio --version       показать версию");
    println!("  nexoraaudio --help          эту справку");
}

fn probe(path: &Path) -> Result<(), MediaError> {
    let cancel = AtomicBool::new(false);
    let mut last = String::new();
    let out = import_file(path, PROJECT_SAMPLE_RATE, &cancel, &mut |phase| {
        let text = match phase {
            ImportPhase::Decoding(p) if p.is_nan() => "декодирование…".to_string(),
            ImportPhase::Decoding(p) => format!("декодирование… {p:.0}%"),
            ImportPhase::Processing => "приведение к частоте проекта…".to_string(),
            ImportPhase::SavingCache => "сохранение кэша волновой формы…".to_string(),
        };
        if text != last {
            eprintln!("{text}");
            last = text;
        }
    })?;
    let i = &out.info;
    println!("Файл:        {}", i.path.display());
    println!("Формат:      {}", i.format.label());
    println!("Частота:     {} Гц (исходная)", i.sample_rate);
    println!("Каналы:      {}", i.channels);
    println!("Длительность:{:8.3} с", i.duration_secs());
    println!("Кадров:      {}", i.frames);
    println!("Размер:      {} Б", i.file_size);
    println!(
        "Проект:      {} Гц, {} канал(ов)",
        out.buffer.sample_rate, out.buffer.channels
    );
    println!("Кадров в проекте: {}", out.buffer.frames);
    println!(
        "Пиков из кэша:    {}",
        if out.from_cache {
            "да"
        } else {
            "нет (рассчитаны)"
        }
    );
    if let Some(w) = &out.warning {
        println!("Предупреждение: {w}");
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        // Запуск интерфейса.
        if let Err(e) = nexoraaudio::gui::run(None) {
            eprintln!("NexoraAudio: {e}");
            std::process::exit(1);
        }
        return;
    }
    let arg = args[0].as_str();
    match arg {
        "--version" | "-V" => {
            println!("nexoraaudio {}", env!("CARGO_PKG_VERSION"));
        }
        "--help" | "-h" => print_help(),
        "--probe" => {
            if args.len() < 2 {
                eprintln!("Укажите файл: nexoraaudio --probe <файл>");
                std::process::exit(2);
            }
            if let Err(e) = probe(Path::new(&args[1])) {
                eprintln!("Ошибка: {e}");
                std::process::exit(1);
            }
        }
        _ => {
            // Открытие проекта в интерфейсе.
            if let Err(e) = nexoraaudio::gui::run(Some(PathBuf::from(arg))) {
                eprintln!("NexoraAudio: {e}");
                std::process::exit(1);
            }
        }
    }
}
