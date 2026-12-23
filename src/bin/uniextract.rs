//! `uniextract`: look into and unpack retail media from the command line.
//!
//! usage: uniextract list <MEDIUM>
//!        uniextract extract <MEDIUM> <DIR>
//!
//! MEDIUM: a GOG offline installer (`setup_*.exe`). More kinds follow (docs/roadmap.md).

use std::path::Path;
use std::process::ExitCode;
use uni_assets_extractor::{Progress, gog};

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
    let usage = "usage: uniextract list <MEDIUM> | uniextract extract <MEDIUM> <DIR>";
    let (cmd, medium) = match args {
        [c, m, ..] => (c.as_str(), Path::new(m)),
        _ => return Err(usage.into()),
    };
    let data = std::fs::read(medium).map_err(|e| format!("{}: {e}", medium.display()))?;
    let inst = gog::Installer::parse(&data).map_err(|e| format!("{}: {e}", medium.display()))?;
    match (cmd, args.get(2)) {
        ("list", None) => {
            if let Some(id) = inst.product_id() {
                println!("# GOG product {id}");
            }
            for e in inst.entries() {
                println!("{:>12}  {}", e.size, e.path);
            }
            Ok(())
        }
        ("extract", Some(dir)) => {
            let written = inst
                .extract_all(Path::new(dir), &|_| true, &mut Dots { last: 0 })
                .map_err(|e| e.to_string())?;
            eprintln!();
            println!("{} files into {dir}", written.len());
            Ok(())
        }
        _ => Err(usage.into()),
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
