//! `uniextract`: look into retail media, write manifests for them, and check and read a
//! game's data with one.
//!
//! ```text
//! Exploring (no manifest needed):
//!   uniextract info <MEDIUM>          what it is: kind, details, its files and their hashes,
//!                                     tracks, entries, the media nested in it
//!   uniextract tree <MEDIUM>          the media nested in it, as a scan sees them
//!   uniextract list <MEDIUM>          its entries (and a disc's tracks)
//!   uniextract extract <MEDIUM> <DIR> [--unpack]
//!                                     every entry, written under DIR (`--unpack`: packed
//!                                     ones unpacked, where a magic names the packer)
//!   uniextract track <MEDIUM> <N>     a disc's track N to standard output (audio: 16-bit
//!                                     stereo PCM at 44,100 Hz)
//!   uniextract describe <MEDIUM> <ID> [--files <GLOB>]... [--container-only]
//!                                     the medium as one manifest entry (TOML)
//!   uniextract draft <PATH>... [--files <GLOB>]... [--container-only] [--markers]
//!                                     a first manifest for copies in hand: every path and
//!                                     every medium nested in them, `holds` filled in, one
//!                                     set with an alternative per path
//!
//! With a manifest (docs/manifest.md):
//!   uniextract scan <MANIFEST.toml> <PATH>
//!   uniextract status|verify <MANIFEST.toml> <STORE>
//!   uniextract import <MANIFEST.toml> <STORE> <PATH> [--replace]
//!   uniextract view <MANIFEST.toml> <PATH>|--store <STORE> <SET> [<FILE>]
//! ```
//!
//! `view` scans PATH as one candidate, as `scan` does; `--store` reads STORE as `status` does
//! (each entry of the folder a candidate), so media stored in its sub-folders are found.
//!
//! MEDIUM: a GOG or other Inno installer, a disc image (any of its parts: the image, a `.cue`,
//! `.ins` or `.ccd`), an Amiga disk (ADF), a floppy disk (`.st`, `.msa`, PC `.img`), or a
//! folder; then `--in <ENTRY>` opens an entry of it as a medium in turn (repeatable), and
//! `--as <KIND>` opens the last one as that kind, skipping detection (installer, disc, amiga,
//! floppy, folder): for what detection refuses, and to hear why.

use std::path::Path;
use std::process::ExitCode;
use uni_assets_extractor::manifest::{self, DescribeOptions, DraftOptions, KnownMedium};
use uni_assets_extractor::{
    Encoding, Kind, Manifest, MatchedBy, Medium, Progress, Quiet, Report, Store, View,
};

const USAGE: &str = "usage: uniextract info|tree|list <MEDIUM>
       uniextract extract <MEDIUM> <DIR> [--unpack]
       uniextract track <MEDIUM> <N>
       uniextract describe <MEDIUM> <ID> [--files <GLOB>]... [--container-only]
       uniextract draft <PATH>... [--files <GLOB>]... [--container-only] [--markers]
       uniextract scan <MANIFEST.toml> <PATH>
       uniextract status|verify <MANIFEST.toml> <STORE>
       uniextract import <MANIFEST.toml> <STORE> <PATH> [--replace]
       uniextract view <MANIFEST.toml> <PATH>|--store <STORE> <SET> [<FILE>]
MEDIUM: <PATH> [--in <ENTRY>]... [--as installer|disc|amiga|floppy|folder]";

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

/// Open MEDIUM: a path, `--in ENTRY`s, and `--as KIND` for the last one. Returns the medium
/// and the arguments left.
fn open(args: &[String]) -> Result<(Medium, &[String]), String> {
    let (path, mut rest) = args.split_first().ok_or(USAGE)?;
    let mut steps: Vec<&str> = Vec::new();
    let mut kind: Option<Kind> = None;
    loop {
        match rest {
            [flag, entry, tail @ ..] if flag == "--in" && kind.is_none() => {
                steps.push(entry);
                rest = tail;
            }
            [flag, k, tail @ ..] if flag == "--as" => {
                kind = Some(
                    k.parse()
                        .map_err(|e: uni_assets_extractor::Error| e.to_string())?,
                );
                rest = tail;
            }
            _ => break,
        }
    }
    let last = steps.len();
    let as_kind = |n: usize| if n == last { kind } else { None };
    let mut m = match as_kind(0) {
        Some(k) => Medium::open_as(Path::new(path), k),
        None => Medium::open(Path::new(path)),
    }
    .map_err(|e| format!("{path}: {e}"))?;
    for (n, entry) in steps.iter().enumerate() {
        m = match as_kind(n + 1) {
            Some(k) => m.open_nested_as(entry, k),
            None => m.open_nested(entry),
        }
        .map_err(|e| format!("{} → {entry}: {e}", m.name()))?;
    }
    Ok((m, rest))
}

fn load(manifest: &str) -> Result<Manifest, String> {
    let text = std::fs::read_to_string(manifest).map_err(|e| format!("{manifest}: {e}"))?;
    Manifest::from_toml(&text).map_err(|e| format!("{manifest}: {e}"))
}

/// `--files GLOB`s, `--container-only` and `--markers` out of `args`; the rest returned.
fn describe_flags(args: &[String]) -> Result<(DraftOptions, Vec<&String>), String> {
    let mut opts = DraftOptions::default();
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--files" => opts.describe.files.push(it.next().ok_or(USAGE)?.clone()),
            "--container-only" => opts.describe.container_only = true,
            "--markers" => opts.markers = 3,
            _ => rest.push(a),
        }
    }
    Ok((opts, rest))
}

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

/// One line about a medium: kind, entries, tracks.
fn summary(m: &Medium) -> String {
    let mut s = format!("{}, {} entries", m.kind().label(), m.entries().len());
    let tracks = m.tracks();
    let audio = tracks.iter().filter(|t| t.audio).count();
    match (tracks.len(), audio) {
        (0, _) => {}
        (1, 0) => s += ", data track only",
        (n, a) => s += &format!(", {n} tracks ({a} audio)"),
    }
    s
}

fn info(m: &Medium) -> Result<(), String> {
    println!("{}", m.name());
    println!("  kind: {}", m.kind().label());
    for (what, value) in m.details() {
        println!("  {what}: {value}");
    }
    if let Some(id) = m.gog_product_id() {
        println!("  GOG product: {id}");
    }
    let total: u64 = m.entries().iter().map(|e| e.size).sum();
    println!("  entries: {} ({})", m.entries().len(), mib(total));
    let pieces = m.container_hashes(&mut Quiet).map_err(|e| e.to_string())?;
    if !pieces.is_empty() {
        println!("  made of:");
        for (name, size, d) in pieces {
            println!("    {size:>12}  sha256 {}  {name}", d.sha256);
        }
    }
    let tracks = m.tracks();
    if !tracks.is_empty() {
        println!("  tracks:");
        for t in tracks {
            let kind = match (t.audio, t.encoding) {
                (false, _) => "data",
                (true, Encoding::Ogg) => "ogg",
                (true, _) => "audio",
            };
            let secs = t.sectors as f64 / 75.0;
            println!(
                "    {:>2}  {kind:<5}  {:>7} sectors  {:>3}:{:04.1}",
                t.number,
                t.sectors,
                (secs / 60.0) as u32,
                secs % 60.0
            );
        }
    }
    let mut nested = m.nested().peekable();
    if nested.peek().is_some() {
        println!("  nested:");
        for (path, r) in nested {
            match r {
                Ok(child) => println!("    {path}  ({})", summary(&child)),
                Err(e) => println!("    {path}  (cannot open: {e})"),
            }
        }
    }
    Ok(())
}

fn tree(m: &Medium, label: &str, depth: usize) {
    println!("{}{label}  ({})", "  ".repeat(depth), summary(m));
    if depth >= 4 {
        return;
    }
    for (path, r) in m.nested() {
        match r {
            Ok(child) => tree(&child, &path, depth + 1),
            Err(e) => println!("{}{path}  (cannot open: {e})", "  ".repeat(depth + 1)),
        }
    }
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
        ("view", [manifest, rest @ ..]) => {
            let manifest = load(manifest)?;
            let (view, file) = match rest {
                [flag, store, set, file @ ..] if flag == "--store" => {
                    let mut s = Store::open(Path::new(store), &manifest)
                        .map_err(|e| format!("{store}: {e}"))?;
                    (s.view(set).map_err(|e| format!("{store}: {e}"))?, file)
                }
                [path, set, file @ ..] => {
                    let report = uni_assets_extractor::scan(Path::new(path), &manifest)
                        .map_err(|e| format!("{path}: {e}"))?;
                    let view =
                        View::open(&manifest, &report, set).map_err(|e| format!("{path}: {e}"))?;
                    (view, file)
                }
                _ => return Err(USAGE.into()),
            };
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
                    view.extract(f, &mut out, &mut Quiet)
                        .map_err(|e| format!("{f}: {e}"))?;
                    out.flush().map_err(|e| e.to_string())?;
                }
                _ => return Err(USAGE.into()),
            }
            return Ok(());
        }
        ("draft", args) => {
            let (opts, paths) = describe_flags(args)?;
            if paths.is_empty() {
                return Err(USAGE.into());
            }
            let paths: Vec<&Path> = paths.iter().map(|p| Path::new(p.as_str())).collect();
            let d = manifest::draft(&paths, &opts).map_err(|e| e.to_string())?;
            for n in &d.notes {
                eprintln!("note: {n}");
            }
            print!("{}", d.manifest.to_toml());
            return Ok(());
        }
        _ => {}
    }
    let (m, rest) = open(rest)?;
    match (cmd.as_str(), rest) {
        ("info", []) => info(&m),
        ("tree", []) => {
            tree(&m, m.name(), 0);
            Ok(())
        }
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
        ("extract", [dir, flag]) if flag == "--unpack" => {
            let mut unpacked = 0;
            for e in m.entries() {
                let data = m
                    .read(&e.path)
                    .map_err(|err| format!("{}: {err}", e.path))?;
                let out = match uni_assets_extractor::pack::unpack(&data) {
                    Ok(Some((_, out))) => {
                        unpacked += 1;
                        out
                    }
                    Ok(None) => data,
                    Err(err) => return Err(format!("{}: {err}", e.path)),
                };
                let dest = Path::new(dir).join(&e.path);
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
                }
                std::fs::write(&dest, out).map_err(|err| format!("{}: {err}", dest.display()))?;
            }
            println!(
                "{} files into {dir}, {unpacked} of them unpacked",
                m.entries().len()
            );
            Ok(())
        }
        ("track", [n]) => {
            use std::io::Write;
            let n: u32 = n.parse().map_err(|_| USAGE.to_owned())?;
            let mut out = std::io::stdout().lock();
            m.extract_track(n, &mut out, &mut Quiet)
                .map_err(|e| e.to_string())?;
            out.flush().map_err(|e| e.to_string())?;
            Ok(())
        }
        ("describe", [id, flags @ ..]) => {
            let (opts, extra) = describe_flags(flags)?;
            if !extra.is_empty() {
                return Err(USAGE.into());
            }
            let opts: &DescribeOptions = &opts.describe;
            let km = KnownMedium::describe_with(id, &m, opts).map_err(|e| e.to_string())?;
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
