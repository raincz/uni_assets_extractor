# Roadmap

## M1: GOG installers from the EXE (done 2026-12-23)
- `gog::Installer`: entries, product id, read, streaming extract with progress and cancel,
  extract-all; every part and file MD5 and size checked.
- Plain Inno installers (no GOG hooks): listed by `{app}` destination, extracted through
  `innospect`. Untested on a real one.
- Tested on three GOG installers (one Amiga-era game, two DOS games; 25–56 files each, one
  holding a 400 MB CD image).

## M2: the rest of Inno Setup
- **External slices** (`setup-1.bin`, …): read the slice files beside the EXE (each starts
  with a slice header; chunks may span slices), so the larger GOG releases work. The main
  reason other readers fail on some GOG releases.
- **Compressed chunks** (LZMA, LZMA2, zlib, bzip2) and the x86 call filter, without relying
  on `innospect`'s single-method decompression; needed for non-GOG installers and for any
  GOG release that compresses its chunks.
- Old Inno versions GOG used years ago, once a sample turns up.
- How the Inno side is done is an internal matter, hidden behind this crate's API: keep
  using `innospect` where it works, work around it where it does not (chunk reading already
  is ours, as it decompresses every chunk with the installer's method, wrongly for GOG's
  stored chunks), offer fixes upstream, and replace pieces with our own reader when that is
  better. Games never see which.

## M3: disc images (done 2026-12-23)
- A disc is its image file(s), the cue sheets beside it that name it and a CloneCD `.sub`;
  opened by any of them. Cue sheets (single or multi-`FILE`), GOG's `.ins`, CloneCD `.ccd`;
  raw Mode 1, raw Mode 2, 2,336-byte Mode 2 and cooked sectors; no sheet: one data track.
- ISO 9660 level 1 file access on the first data track, every raw Mode 1 sector's EDC
  checked.
- Tracks listed; any track out as its raw sectors (audio: PCM) to a writer.
- Audio tracks in files of their own (2026-12-24, for Shadows over Riva's GOG release: `FILE
  "Music\Track02.OGG" MP3`): Ogg Vorbis handed over as the file it is (`Encoding::Ogg`), not
  decoded; its length from its last page, every page's CRC checked. `FILE` paths keep their
  folders (the name alone beside the sheet as a fallback), and an import keeps them.
- A disc inside an installer opens as a medium of its own, finding its cue sheet inside the
  installer too.
- Tested on three dumps of one disc (CloneCD, cooked ISO, GOG's raw image with `.ins`), the
  GOG installer holding the raw image, and a disc made in the test (multi-`FILE` sheet,
  stored pregap, damaged sector, missing image).
- Not yet, until a game needs it: Joliet and Rock Ridge names, multi-session discs, Mode 2
  Form 2 files, audio files other than Ogg Vorbis (WAVE, FLAC, MP3) and `MOTOROLA` images in
  cue sheets. (Hashing a track, or a range of
  one, is in the manifest since: see docs/manifest.md, "Partial content".)

## Open problems
- **Media are held in memory, and it is getting heavier.** Three costs add up while a
  medium is open: an installer EXE is read whole (1.4 GB for Wizardry 8); a medium nested
  in another (a disc image in an installer) is read whole too (400 MB for one port's disc);
  and a plain Inno installer keeps every solid chunk `innospect` decompresses (Wizardry 7:
  820 MiB peak, EXE included). Both current ports read their media only while baking their
  own assets, so this costs memory once per bake, acceptable so far; the next series' larger
  releases make it the most pressing open problem. The way out: read files on demand rather
  than whole (the EXE, then random access into an installer's parts, or a temporary file for
  a nested image), and let go of decompressed chunks once a scan or extraction is done.

## M4: one entry point (done 2026-12-23)
- `Medium::open(path)` over every kind, nested media, and over them the game's manifest,
  `scan`, the `Store` (status from an index, verify, import) and the `View`: the four-step
  build order in docs/manifest.md. What is left of it rides with other milestones: the EXE
  finding its `.bin` slices (M2), and whatever the two ports ask for as they adopt it.

## M5: Amiga and Atari ST, packers (done 2026-12-23)
- Amiga disks (ADF, double and high density): AmigaDOS OFS and FFS files, every header and
  OFS data block checksum checked; a disk in a game's own format opens with no entries and
  hands over its raw image (`Medium::disk_image`).
- Floppy disks with 512-byte sectors: Atari ST `.st`, `.msa` (unpacked), PC images; FAT12
  and FAT16 files; otherwise the raw image, the geometry guessed from the size.
- Packers (`pack`): RNC ProPack, Pack-Ice, ByteKiller; RNC and Pack-Ice told by their magic,
  ByteKiller only when asked (its checksum tells a wrong guess).
- Tested on disks and archives made in the tests, the real Shadowlands Amiga and Atari ST
  dumps (an empty AmigaDOS file system on the program disk; the game's own format
  elsewhere), and all three packers on the real files of the two games.
- Stays in the games: their own disk layouts (one port's `DOS2` file table and its Atari
  block order), their archives and content formats (IFF, MOD, the games' own).

## What gets in
A format enters only when one of the games this crate serves needs it, and only if it is
not specific to one game. Nothing speculative: no PowerPacker, Imploder, DMS, IPF or
extended ADF until a game asks; then the same rule decides.

If a game wants its own disk format's files as entries (for markers, content matches and
views), the way in is a hook through which the game supplies the layout as code, not the
format itself. Built when a game asks for it.

## Publishing
- Licence: GPL-3.0-or-later (decided 2026-12-23).
- Public repository, then crates.io when the API has settled (after M4).
