//! `uniextract`: look into and unpack retail media from the command line.
//!
//! usage: uniextract list <MEDIUM> [--in <ENTRY>]...
//!        uniextract extract <MEDIUM> [--in <ENTRY>]... <DIR>
//!        uniextract describe <MEDIUM> [--in <ENTRY>]... <ID>
//!        uniextract track <MEDIUM> [--in <ENTRY>]... <N>
//!        uniextract scan <MANIFEST.toml> <PATH>
//!        uniextract status|verify <MANIFEST.toml> <STORE>
//!        uniextract import <MANIFEST.toml> <STORE> <PATH> [--replace]
//!        uniextract view <MANIFEST.toml> <PATH> <SET> [<FILE>]
//!
//! MEDIUM: a GOG offline installer (`setup_*.exe`), another Inno installer, a disc image (any
//! of its parts: the image, a `.cue`, `.ins` or `.ccd`), or a folder. `track` writes a disc's
//! track N to standard output (raw sectors: for audio, 16-bit stereo PCM at 44,100 Hz).
//! `--in ENTRY` opens an entry of it as a medium in turn (an installer in a folder), and can
//! repeat. `describe` prints the medium as a manifest entry (TOML) under the id given, for a
//! game's maintainer to trim; `scan` reports what PATH holds against a manifest
//! (docs/manifest.md). `status` and `verify` report what a game's data folder (STORE) holds,
//! quickly or with every hash and checksum; `import` copies every usable medium PATH holds
//! into STORE as it is (the outermost, when one holds another). `view` lists set SET's files
//! as one tree over what PATH holds (a store, or any candidate), with the medium each comes
//! from, or writes FILE from it to standard output.

use std::path::Path;
use std::process::ExitCode;
use uni_assets_extractor::manifest::KnownMedium;
use uni_assets_extractor::{Manifest, MatchedBy, Medium, Progress, Report, Store, View};

const USAGE: &str = "usage: uniextract list <MEDIUM> [--in <ENTRY>]...
       uniextract extract <MEDIUM> [--in <ENTRY>]... <DIR>
       uniextract describe <MEDIUM> [--in <ENTRY>]... <ID>
       uniextract track <MEDIUM> [--in <ENTRY>]... <N>
       uniextract scan <MANIFEST.toml> <PATH>
       uniextract status|verify <MANIFEST.toml> <STORE>
       uniextract import <MANIFEST.toml> <STORE> <PATH> [--replace]
       uniextract view <MANIFEST.toml> <PATH> <SET> [<FILE>]";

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

/// Open MEDIUM and follow `--in ENTRY`s; returns the medium and the arguments left.
fn open(args: &[String]) -> Result<(Medium, &[String]), String> {
    let (medium, mut rest) = args.split_first().ok_or(USAGE)?;
    let mut m = Medium::open(Path::new(medium)).map_err(|e| format!("{medium}: {e}"))?;
    while let [flag, entry, tail @ ..] = rest
        && flag == "--in"
    {
        m = m
            .open_nested(entry)
            .map_err(|e| format!("{} → {entry}: {e}", m.name()))?;
        rest = tail;
    }
    Ok((m, rest))
}

fn print_report(r: &Report) {
    for f in &r.found {
        let by = match f.by {
            MatchedBy::Container { variant } => format!("container, variant {}", variant + 1),
            MatchedBy::Content => "content (container not a listed variant)".into(),
            MatchedBy::Resembles => "resembles only".into(),
        };
        println!("found {} ({}): {}", f.id, f.title, f.location());
        println!("  {} by {by}; verdict {:?}", f.kind.label(), f.verdict);
        for n in &f.notes {
            println!("  note: {n}");
        }
        for p in &f.problems {
            println!("  problem: {p}");
        }
    }
    for u in &r.unrecognised {
        let kind = u
            .kind
            .map_or("not a medium this version reads", |k| k.label());
        println!("unrecognised ({kind}): {}", u.at.join(" → "));
        for p in &u.problems {
            println!("  problem: {p}");
        }
    }
    for s in &r.sets {
        match s.chosen {
            Some(a) => {
                println!("set {}: satisfied (alternative {})", s.id, a + 1);
                for role in &s.alternatives[a].roles {
                    if let Some(i) = role.filled {
                        println!("  {}: {}", role.role, r.found[i].id);
                    }
                }
            }
            None => {
                println!("set {}: not satisfied", s.id);
                for (n, alt) in s.alternatives.iter().enumerate() {
                    let missing: Vec<&str> = alt
                        .roles
                        .iter()
                        .filter(|r| !r.optional && r.filled.is_none())
                        .map(|r| r.role.as_str())
                        .collect();
                    println!("  alternative {}: missing {}", n + 1, missing.join(", "));
                }
            }
        }
    }
}

fn load(manifest: &str) -> Result<Manifest, String> {
    let text = std::fs::read_to_string(manifest).map_err(|e| format!("{manifest}: {e}"))?;
    Manifest::from_toml(&text).map_err(|e| format!("{manifest}: {e}"))
}

/// The usable media found, the outermost only where several share the same files.
fn importable(r: &Report) -> Vec<usize> {
    let mut picks: Vec<usize> = Vec::new();
    for (i, f) in r.found.iter().enumerate() {
        if !f.usable() {
            continue;
        }
        match picks.iter().position(|&p| r.found[p].files == f.files) {
            Some(k) if f.at.len() < r.found[picks[k]].at.len() => picks[k] = i,
            Some(_) => {}
            None => picks.push(i),
        }
    }
    picks
}

fn run(args: &[String]) -> Result<(), String> {
    let (cmd, rest) = args.split_first().ok_or(USAGE)?;
    match (cmd.as_str(), rest) {
        ("scan", [manifest, path]) => {
            let report = uni_assets_extractor::scan(Path::new(path), &load(manifest)?)
                .map_err(|e| format!("{path}: {e}"))?;
            print_report(&report);
            return Ok(());
        }
        ("status" | "verify", [manifest, store]) => {
            let mut s =
                Store::open(Path::new(store), &load(manifest)?).map_err(|e| e.to_string())?;
            let report = if cmd == "status" {
                s.status()
            } else {
                s.verify(&mut Dots { last: 0 })
            }
            .map_err(|e| e.to_string())?;
            if cmd == "verify" {
                eprintln!();
            }
            print_report(&report);
            return Ok(());
        }
        ("import", [manifest, store, path, flags @ ..]) => {
            let replace = match flags {
                [] => false,
                [f] if f == "--replace" => true,
                _ => return Err(USAGE.into()),
            };
            let manifest = load(manifest)?;
            let report = uni_assets_extractor::scan(Path::new(path), &manifest)
                .map_err(|e| format!("{path}: {e}"))?;
            let picks = importable(&report);
            if picks.is_empty() {
                print_report(&report);
                return Err(format!("{path}: nothing usable to import"));
            }
            for &i in &picks {
                eprintln!(
                    "importing {} from {}",
                    report.found[i].id,
                    report.found[i].location()
                );
            }
            let mut s = Store::open(Path::new(store), &manifest).map_err(|e| e.to_string())?;
            let status = s
                .import(&report, &picks, replace, &mut Dots { last: 0 })
                .map_err(|e| e.to_string())?;
            eprintln!();
            print_report(&status);
            return Ok(());
        }
        ("view", [manifest, path, set, file @ ..]) => {
            let manifest = load(manifest)?;
            let report = uni_assets_extractor::scan(Path::new(path), &manifest)
                .map_err(|e| format!("{path}: {e}"))?;
            let view = View::open(&manifest, &report, set).map_err(|e| format!("{path}: {e}"))?;
            match file {
                [] => {
                    for (p, size) in view.list() {
                        let from = view.locate(&p).map(|l| format!("{}: {}", l.medium, l.path));
                        println!("{size:>12}  {p}  ({})", from.unwrap_or_default());
                    }
                }
                [f] => {
                    use std::io::Write;
                    let mut out = std::io::stdout().lock();
                    view.extract(f, &mut out, &mut uni_assets_extractor::Quiet)
                        .map_err(|e| format!("{f}: {e}"))?;
                    out.flush().map_err(|e| e.to_string())?;
                }
                _ => return Err(USAGE.into()),
            }
            return Ok(());
        }
        _ => {}
    }
    let (m, rest) = open(rest)?;
    match (cmd.as_str(), rest) {
        ("list", []) => {
            println!("# {} ({})", m.name(), m.kind().label());
            if let Some(id) = m.gog_product_id() {
                println!("# GOG product {id}");
            }
            for t in m.tracks() {
                let kind = if t.audio { "audio" } else { "data" };
                println!("# track {} {kind}, {} sectors", t.number, t.sectors);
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
        ("track", [n]) => {
            use std::io::Write;
            let n: u32 = n.parse().map_err(|_| USAGE.to_owned())?;
            let mut out = std::io::stdout().lock();
            m.extract_track(n, &mut out, &mut uni_assets_extractor::Quiet)
                .map_err(|e| e.to_string())?;
            out.flush().map_err(|e| e.to_string())?;
            Ok(())
        }
        ("describe", [id]) => {
            let km = KnownMedium::describe(id, &m).map_err(|e| e.to_string())?;
            let manifest = Manifest {
                media: vec![km],
                sets: Vec::new(),
            };
            print!("{}", manifest.to_toml());
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    // Output piped into `head` and the like: stop quietly when the reader goes away.
    std::panic::set_hook(Box::new(|info| {
        let msg = info.to_string();
        if msg.contains("Broken pipe") {
            std::process::exit(0);
        }
        eprintln!("{msg}");
    }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
