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

## M3: disc images
- CUE/BIN and CloneCD `.ccd/.img/.sub`; cooked and raw Mode 1 sectors; Mode 2 when a sample
  needs it.
- ISO 9660 file access (level 1 first; Joliet and Rock Ridge only if a game needs them).
- Red Book audio tracks out as PCM, so a port can render them to its own format.
- Nested media: a disc image inside an installer opens as a medium of its own.

## M4: one entry point
- `open(path)` → a `Medium`: kind, file tree, nested media, hashes. Accepts the EXE (finding
  its `.bin` files), a `.cue`/`.ccd`/`.iso`, an installed folder.
- The game's manifest of known media (pieces by content hash → game, platform, release,
  disk role, verdict); from it: validate a candidate, check presence and integrity of the
  stored set, read files by name across media. See design.md, "Games declare what they
  need". Built alongside the two ports adopting it.

## M5: Amiga and Atari ST
- ADF (OFS and FFS, standard sectors), Atari ST `.st` (FAT12).
- Common packers: Pack-Ice, ByteKiller, PowerPacker, Imploder, RNC ProPack.
- IFF containers (ILBM, 8SVX, ANIM) as building blocks; possibly a ProTracker MOD renderer.
- Non-standard or copy-protected disk formats (IPF, DMS) only for a game that needs them.

## Publishing
- Licence: GPL-3.0-or-later (decided 2026-12-23).
- Public repository, then crates.io when the API has settled (after M4).
