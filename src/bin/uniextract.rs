//! `uniextract`: look into and unpack retail media from the command line.
//!
//! usage: uniextract list <MEDIUM> [--in <ENTRY>]...
//!        uniextract extract <MEDIUM> [--in <ENTRY>]... <DIR>
//!
//! MEDIUM: a GOG offline installer (`setup_*.exe`), another Inno installer, or a folder.
//! `--in ENTRY` opens an entry of it as a medium in turn (an installer in a folder), and can
//! repeat. More kinds follow (docs/roadmap.md).

use std::path::Path;
use std::process::ExitCode;
use uni_assets_extractor::{Medium, Progress};

const USAGE: &str = "usage: uniextract list <MEDIUM> [--in <ENTRY>]...\n       \
                     uniextract extract <MEDIUM> [--in <ENTRY>]... <DIR>";

struct Dots {
    last: u64,
}

impl Progress for Dots {
    fn report(&mut self, done: u64, total: u64) {
        let pct = done * 100 / total.max(1);
        if pct >= self.last + 10 {
            self.last = pct;
            eprint!("{pct}% ");
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let (cmd, rest) = args.split_first().ok_or(USAGE)?;
    let (medium, mut rest) = rest.split_first().ok_or(USAGE)?;
    let mut m = Medium::open(Path::new(medium)).map_err(|e| format!("{medium}: {e}"))?;
    while let [flag, entry, tail @ ..] = rest
        && flag == "--in"
    {
        m = m
            .open_nested(entry)
            .map_err(|e| format!("{} → {entry}: {e}", m.name()))?;
        rest = tail;
    }
    match (cmd.as_str(), rest) {
        ("list", []) => {
            println!("# {} ({})", m.name(), m.kind().label());
            if let Some(id) = m.gog_product_id() {
                println!("# GOG product {id}");
            }
            for e in m.entries() {
                println!("{:>12}  {}", e.size, e.path);
            }
            Ok(())
        }
        ("extract", [dir]) => {
            let written = m
                .extract_all(Path::new(dir), &|_| true, &mut Dots { last: 0 })
                .map_err(|e| e.to_string())?;
            eprintln!();
            println!("{} files into {dir}", written.len());
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
