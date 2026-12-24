# Design

## What it is for

Game ports keep having to ingest the player's original media, and each one has re-solved
the same problems: GOG's Inno installers (the files hidden under hash names in zlib parts),
optical disc images, Amiga and Atari disk images and their packers. This crate is where that
work goes once, so a new port takes it and starts on the game itself.

The rule it serves: **the player hands over what they bought, as it came.** A GOG installer
is ingested as the EXE, a CD as its image; nobody is asked to install, mount or convert
anything first.

## Principles

- **No game knowledge.** It returns files by install-relative name. Which files a game keeps,
  and what they mean, is the caller's.
- **Only what a game needs.** A format (a medium kind, a file system, a packer) enters when
  one of the games served needs it, and only if it is not specific to one game. A game's own
  disk layout or archive stays in the game; the crate hands it the raw image
  (`Medium::disk_image`). This keeps the crate from growing a routine per format ever made.
- **Identification is a hook.** Telling a game or a release apart (good dump, flawed dump,
  unknown) works from hashes the game supplies; the crate offers the hashing and the lookup,
  not a database.
- **Readers are an implementation detail.** Games see this crate's API only, never the
  third-party crates behind it. A reader can be a facade over another crate, a patched or
  upstreamed fork, or our own code, and change from one to another without games noticing.
- **Pure Rust, in process.** No external tools, any platform. Dependencies are small and
  widely used.
- **Verify everything the medium can verify.** GOG records an MD5 per part and per file,
  Inno its own checksums, disc images their EDC. A damaged download is reported in words a
  player understands (`Error::Damaged`), never imported silently.
- **Streaming for large media.** Installers and disc images run to gigabytes: extraction
  streams to a writer with byte progress and cancellation (`Progress`). Reading a whole
  medium into memory is fine for parsing indexes, not as the only way to get at the data.
- **The data as stored.** What a medium keeps encoded for the game (an Ogg audio track, a
  game's own packed images or sounds) is handed over as it is, with what it takes to use it
  (its encoding, its length), never decoded here: a game seldom keeps assets raw, and
  decoding here only for the engine to compress again would lose quality. The engine decodes
  and recodes as it sees fit. Undoing the layers a game never saw (an installer's zlib parts
  and LZMA chunks, a disc's sector framing) is still this crate's: that is reaching the data,
  not changing it.
- **Errors for players.** Error texts describe the player's file ("the installer may be
  damaged", "keeps its data in separate setup-N.bin files"), not the reader's internals.

## The original medium is what a game keeps

A game stores the player's media **as bought**: the GOG EXE (with its `.bin` slices), the
disc image, the set of ADF or `.st` files. It never stores an unpacked copy as its game data.
Unpacking on import loses the thing that can be checked against a known release, and ties the
game's data folder to one reader's output. Files are read out of the medium when the game
needs them, through this crate.

Accepted kinds of media: a GOG installer, an unpacked or installed folder (a retail disc's
files or an old install, checked as its own known file set), disc images, Amiga ADF sets
(several disks), Atari ST disks. Media can nest: a CD image inside an installer is a medium
in turn.

## Games declare what they need

A game describes its media as data, not as code: a manifest (or the same thing built in
code) listing the known releases and their pieces, each piece identified by its content
hashes, never by file name. For each piece the manifest says what it is (game, platform,
release, disk role) and how good it is (good dump, known flaw, unusable). From that the
crate offers:

- **Validation of a candidate**: the player points at a file or folder; the crate opens it,
  finds the media in it (nested ones too) and says which known pieces it holds, which are
  damaged, and what is still missing.
- **Presence and integrity**: at startup, "do we have a usable set in the data folder?",
  answered from the manifest and the stored media, with the checks the media themselves
  carry (GOG MD5s, disc EDC) as well as the manifest's hashes.
- **Unified access**: once a set is accepted, files are read by name through one interface,
  whatever medium holds them.

So a game's importer becomes: ask the crate whether the set is complete; if not, validate
what the player offers and copy accepted media in as they are, or tell the player what is
needed. Combining pieces from several copies (one disk from here, one from there) stays the
game's decision; the crate reports, the game chooses.

The interface will change as the two ports adopt it. It is expected to settle once both use
it for everything, not before.

## The shape of the API

Today: `Medium::open(path)` takes a file or a folder and tells by content what it is (a GOG
installer, another Inno installer, a disc image by any of its parts, an Amiga disk, a floppy
disk, a folder). Every medium answers the same calls: `kind()`, `entries()` (path, size, the MD5 the medium records if any), `entry(path)`, `read(path)`,
`extract(path, writer, progress)`, `extract_all(dir, keep, progress)`, `files()` (the files on
disk it is made of, what an import copies), and `open_nested(path)` for an entry that is a
medium in turn; a disc image adds `tracks()` and `read_track`/`extract_track`, an Amiga or
floppy disk `disk_image()` (the raw image, for a game's own disk format). Packed files:
`pack::unpack` (RNC, Pack-Ice) and `pack::unpack_as` (also ByteKiller). For
exploring: `open_as(path, kind)` (detection skipped), `nested()` (the media inside, as a scan
opens them), `details()` (layout, sector format, Inno version and the like) and
`container_hashes()`. Lookups ignore case and slash style. The readers behind the kinds are
private modules.

Over the media: the game's `Manifest` (known media, sets), `scan(path, &manifest) ->
Report`, and the `Store` (the game's data folder: quick `status()` from its index, full
`verify()`, `import()` of media as they are) and the `View` (a satisfied set's media as one
tree: mounts, shadowing, folder aliases; `View::medium(id)` for a mounted disc's tracks)
are built (docs/manifest.md).

## Where it comes from

The GOG reader merges two working ports' readers, which had converged on the same code;
one added streaming, progress, cancellation and the product id. The disc images, ISO 9660
and Red Book track ranges come from both ports' readers; the packers from each port (RNC from
one, Pack-Ice and ByteKiller from the other). The AmigaDOS and FAT readers are this crate's
own: neither port needed them (their disks use their own formats), the explorer and future
games do.
