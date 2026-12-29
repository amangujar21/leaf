#![windows_subsystem = "windows"]
mod book;
mod convert;
mod device;
mod editor;
mod library;
mod reader;
mod search;
mod server;
mod ui;
use anyhow::{Context, Result};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

fn ext(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}
fn run(start: Instant) -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let path = |i: usize| args.get(i).map(Path::new).context("Expected a file path");
    match args.first().and_then(|s| s.to_str()) {
        None => ui::run(start, false)?,
        Some("--edit") => editor::run(
            path(1)?.into(),
            match args
                .get(2)
                .context("Missing book ID")?
                .to_string_lossy()
                .as_ref()
            {
                "-" => serde_json::from_reader(std::io::stdin().lock())?,
                id => vec![id.parse()?],
            },
            None,
        )?,
        Some("--add") => editor::run(path(1)?.into(), vec![], Some(path(2)?.into()))?,
        Some("--version") => println!("Leaf {}", env!("CARGO_PKG_VERSION")),
        Some("--bench-library") => ui::run(start, true)?,
        Some("--bench-reader") => reader::run(Some(path(1)?), start, true)?,
        Some("--ready") => reader::run(None, start, false)?,
        Some("--bench-ready") => reader::run(None, start, true)?,
        Some("--scan-reader") => reader::scan()?,
        Some("--scan") => {
            let books = library::load()?;
            let mut good = 0;
            for row in &books {
                if ext(&row.path) == "epub" {
                    match book::Book::open(&row.path).and_then(|mut b| b.read(&b.spine[0].clone()))
                    {
                        Ok(_) => good += 1,
                        Err(e) => eprintln!("{}: {e:#}", row.id),
                    }
                }
            }
            println!(
                "{good} first chapters read from {} library files in {:?}",
                books.len(),
                start.elapsed()
            );
        }
        Some("--settings") => convert::settings::show()?,
        Some("server") => {
            let mut bind = "127.0.0.1".to_string();
            let mut port = 8080u16;
            let mut i = 1;
            while i < args.len() {
                match args[i].to_str() {
                    Some("--port") if i + 1 < args.len() => {
                        port = args[i + 1]
                            .to_str()
                            .context("Invalid port")?
                            .parse()
                            .context("Invalid port number")?;
                        i += 2;
                    }
                    Some("--bind") if i + 1 < args.len() => {
                        bind = args[i + 1].to_string_lossy().into_owned();
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            server::run_blocking(library::root()?, &bind, port)?;
        }
        Some("sync") => {
            anyhow::ensure!(args.len() > 2, "Usage: sync EXISTING_DIRECTORY BOOK...");
            let books: Vec<_> = args[2..].iter().map(PathBuf::from).collect();
            let (success, report) = device::run(path(1)?, &books);
            println!("{report}");
            anyhow::ensure!(success, "{report}");
        }
        Some("batch") => {
            let directory = path(1)?;
            let format = args
                .get(2)
                .and_then(|s| s.to_str())
                .context("Expected output format")?
                .trim_start_matches('.');
            anyhow::ensure!(
                directory.is_dir()
                    && !format.is_empty()
                    && format.chars().all(|c| c.is_ascii_alphanumeric())
                    && args.len() > 3,
                "Usage: batch EXISTING_DIRECTORY FORMAT INPUT..."
            );
            let jobs = args[3..]
                .iter()
                .map(|s| {
                    let src = PathBuf::from(s);
                    let dest = directory
                        .join(src.file_name().context("Expected a filename")?)
                        .with_extension(format);
                    Ok((src, dest))
                })
                .collect::<Result<Vec<_>>>()?;
            let saved =
                convert::batch_with(&convert::settings::Settings::load()?, &jobs, |p, e| {
                    eprintln!("{} - {e:#}", p.display())
                });
            println!("Converted {saved} of {}", jobs.len());
            anyhow::ensure!(saved == jobs.len(), "One or more conversions failed");
        }
        Some("convert") => {
            let engine =
                convert::configured(path(1)?, path(2)?, &convert::settings::Settings::load()?)?;
            println!("{engine} conversion in {:?}", start.elapsed())
        }
        Some(_) => {
            let p = path(usize::from(args[0] == "open"))?;
            reader::run(Some(p), start, false)?;
        }
    }
    Ok(())
}
fn main() {
    let start = Instant::now();
    if let Err(e) = run(start) {
        eprintln!("{e:#}");
        if std::env::args_os().len() == 1
            || std::env::args_os().nth(1).is_some_and(|a| {
                a == "--settings"
                    || a == "--edit"
                    || a == "--add"
                    || a == "--ready"
                    || a == "open"
                    || Path::new(&a).exists()
            })
        {
            ui::message(&format!("{e:#}"))
        }
        std::process::exit(1)
    }
}
#[cfg(test)]
mod tests;
