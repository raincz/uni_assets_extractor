# Manifest and media API (draft)

Status: proposal, not built. It will change as the two ports adopt it.

## What the two ports do today, and what they share

Both ports, independently:

- **Identify media by content.** One by marker files (a known path inside a CD image) and a
  GOG product id; the other by content hashes of the disk's files ("content id"), with a
  table of known dumps (pristine, flawed with a reason, or unknown).
- **Give verdicts with notes that do not block.** "This is the widely shipped rip whose
  audio tracks are damaged", "this data disk holds a played game's state", "not a known
  dump; it may be damaged".
- **Know roles.** Program disk and data disk; CD image plus cue sheet; CD image plus an
  installed overlay folder.
- **Have alternatives in an order of preference.** A GOG install beats a retail CD dump
  beats a hard-disk-only copy.
- **Read through layers.** An installed folder over a CD image, with a sub-folder of the
  image as the root and folder aliases (`CDATA/` stands for `DATA/`); lookups ignore case.
- **Import safely.** Copy into a staging folder, check it reads back as the same thing,
  swap into place; byte progress, cancellation, player-facing errors (disk full).

None of that is game knowledge except the tables. The tables become the manifest; the rest
moves here.

## Concepts

**Medium** (the crate's): anything that holds files: a GOG or plain Inno installer (with its
`.bin` slices), a disc image (cue/bin, CloneCD, ISO), an ADF, an Atari ST disk, a folder.
Opened by content, not by extension; companions are found (the slices beside an EXE, the
image a cue sheet names). A medium lists entries (path, size, any hashes it carries for free,
like GOG's MD5s), reads and streams them, and opens an entry that is itself a medium (the CD
image inside an installer). A disc image also lists its audio tracks.

**Known medium** (the game's): one dump or release of one disc, disk or file set, as the
game knows it: an id, a title, a verdict, and how to recognise it.

**Set** (the game's): what the game needs to run: alternatives, in order of preference,
each a list of roles, each role filled by one of some known media. Optional roles (an intro
disk, the audio tracks) can be marked so.

**View** (the crate's, described by the game): the files of a satisfied set under one
namespace: each known medium is mounted at a path, optionally from a sub-folder of it and
with folder aliases; earlier mounts shadow later ones; lookups ignore case.

**Store** (the crate's): the game's data folder, holding media exactly as the player handed
them over.

## Identity: the container first, the content behind it

A known medium is recognised two ways, and the manifest can give both:

- **By its container**: the hash of the whole file (the installer EXE and each of its
  slices, the disc image, the disk image). An exact match says which release this is
  without looking inside, and verifies it in one pass. A known medium can list several
  **variants**: containers that all work but differ slightly (GOG repacks with new build
  numbers, dumps of the same disk that differ in slack or a pregap), each with its own note
  if it needs one.
- **By its content**: the hashes of the files it holds. This says what is expected inside,
  and recognises what no listed container matches: a repack not yet in the manifest, an
  installed folder, the medium nested inside another (a GOG installer holds *CD, GOG rip*:
  `game.gog` with its cue sheet). Such a match reports the medium as recognised by content,
  container unknown, so a game can accept it and its maintainers can add the variant.

The container check is the fast, exact path; the content check is the fallback and the
description of what the medium must hold.

Recognition can also be partial: **markers** (paths that only this product has) give
"looks like this product, not a known release", so a game can still accept an unknown dump
with a warning, as one port does today.

Hashes: SHA-256 by default; MD5, SHA-1 and CRC32 accepted too, so GOG's own MD5s can be used
without rehashing and dump databases (Redump, TOSEC) could be read later. A hash may cover a
byte range of a file or track (one port recognises a damaged rip by the first 64 sectors of
an audio track).

## The manifest

Data first: Rust values, so a game can build it in code; a TOML (or JSON) form for games
that keep it as a data file, behind a feature. Roughly:

```toml
[[medium]]
id = "installer-gog"
title = "GOG offline installer"
verdict = "good"
variants = [
  { files = ["setup_game_1.0_(28044).exe"], sha256 = ["…"] },
  { files = ["setup_game_1.1_(31337).exe", "setup_game_1.1_(31337)-1.bin"], sha256 = ["…", "…"],
    note = "a later repack; same game files" },
]
holds = ["cd-gog"]        # what must be inside, checked by content

[[medium]]
id = "cd-gog"
title = "CD image, GOG release"
verdict = "good"
variants = [{ sha256 = ["…"] }]
files = [
  { path = "LEVELS/LEVELS.DAT", sha256 = "…" },
  { path = "DATA/PAL0-0.DAT",   sha256 = "…" },
]

[[medium]]
id = "cd-retail-damaged-audio"
title = "Retail CD dump, damaged audio"
verdict = { usable = "the first seconds of the audio tracks are damaged" }
files = [{ path = "LEVELS/LEVELS.DAT", sha256 = "…" }]
tracks = [{ track = 3, sectors = "0..64", sha256 = "…" }]

[[medium]]
id = "cd-unknown"
title = "Unknown CD release"
verdict = { unknown = "not a known release; it may be damaged" }
markers = ["LEVELS/LEVELS.DAT", "DATA/PAL0-0.DAT"]

[[set]]
id = "game"
alternatives = [
  { cd = ["cd-gog", "cd-retail-damaged-audio", "cd-unknown"] },
]

[set.view]
mounts = [{ role = "cd", at = "", from = "" }]
```

Not every check fits in data (one port's content id skips the unused tail of packed
files). A manifest built in code can carry a probe: a function given the opened medium that
returns a verdict or nothing. Data where possible, code where not.

## Calls

- `scan(path, &manifest) -> Report`: open what the player pointed at (file or folder,
  recursing into nested media), recognise known media in it. The report lists each medium
  found with its verdict and notes, damaged entries (checksum failures), what each set still
  lacks, and which stored files an import would copy.
- `Store::open(dir, &manifest)` then `store.status() -> Status`: per set, satisfied or not,
  by which alternative, with verdicts and notes, or what is missing. Fast: the store keeps a
  small index (path, size, modification time, hashes, recognised ids) and trusts it while
  size and time match; files dropped in by hand are scanned on the next call.
- `store.verify(progress)`: the full check: every hash, every checksum the media carry.
- `store.import(&report, choice, progress)`: copy the chosen media in as they are (the EXE
  and its slices, the cue and its image, the disks), staged, read back, swapped in; then the
  index is updated. Stored names are the originals under a folder per known medium, unless
  the manifest names them.
- `store.view(set) -> View`: `read(path)`, `open(path) -> impl Read`, `exists`, `list`,
  and for disc images their audio tracks as PCM.

Which alternative to use when several are satisfied is the set's order of preference unless
the game asks for another; combining pieces from several copies stays the game's.

## Build order

1. `Medium` over what reads today (GOG installer, folder), with nested media. Done
   2026-12-23; nested media are read into memory for now (fine for an installer in a
   folder, heavy for a 400 MB disc image in an installer: revisit with M3).
2. Manifest types, `scan` and the report.
3. `Store`: index, status, verify, import.
4. `View`: mounts, shadowing, aliases, case-insensitive lookup.
5. Disc images (roadmap M3) as further medium kinds; one port can adopt the whole API then,
   as both its games run from CD images. ADF and Atari ST (M5) for the other port.
