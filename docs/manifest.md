# Manifest and media API (draft)

Status: partly built (see "Build order"). It will change as the two ports adopt it.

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
description of what the medium must hold. A container match is not the end of a scan: the
media nested in it are still looked for and recognised in turn, so a view can mount the
disc image inside an installer known by its hash.

Recognition can also be partial: **markers** (paths that only this product has), or some
but not all of the expected files, give "resembles this medium, not a known copy", with
what differs listed. A resemblance never fills a role on its own; the report shows it, and
a game that wants to accept unknown dumps with a warning (as one port does today) decides
so itself.

Hashes: SHA-256 and MD5 today (MD5 so GOG's own records answer a check without unpacking
the file). Later, if needed: SHA-1 and CRC32 for dump databases (Redump, TOSEC), and hashes
of a byte range of a file or audio track (one port recognises a damaged rip by the first
64 sectors of a track).

## The manifest

Plain data (`src/manifest.rs`): Rust values a game can build in code, serde-derived so any
format loads it; `Manifest::from_toml` for TOML. In TOML:

```toml
[[medium]]
id = "installer-gog"
title = "GOG offline installer"
kind = "gog-installer"             # only a medium of this kind is matched against it
holds = ["cd-gog"]                 # must be nested inside, checked by content
store = { file = "GOG-Game.exe" }   # how an import names it (default: as found)

[[medium.variant]]                 # one container that is this medium
files = [{ path = "setup_game_1.0_(28044).exe", size = 300567928, sha256 = "…" }]

[[medium.variant]]                 # another that works too
note = "a later repack; same game files"
files = [
  { path = "setup_game_1.1_(31337).exe", size = 1048576, sha256 = "…" },
  { path = "setup_game_1.1_(31337)-1.bin", size = 299999999, sha256 = "…" },
]

[[medium]]
id = "cd-gog"
title = "CD image, GOG release"
files = [                          # what must be inside, by path (case ignored)
  { path = "LEVELS/LEVELS.DAT", size = 123456, sha256 = "…" },
  { path = "DATA/PAL0-0.DAT", size = 768, md5 = "…" },
]

[[medium]]
id = "cd-retail"
title = "Retail CD dump"
kind = "disc-image"
verdict = { flawed = "the first seconds of the audio tracks are damaged" }
files = [
  { path = "LEVELS/LEVELS.DAT", size = 123456, sha256 = "…" },
  { track = 3, range = [0, 150528], sha256 = "…" },   # the first 64 sectors of track 3
]
markers = ["LEVELS/LEVELS.DAT", "DATA/PAL0-0.DAT"]

[[set]]
id = "game"
[[set.alternative]]                # in order of preference
roles = [
  { role = "cd", media = ["installer-gog", "cd-gog", "cd-retail"] },
  { role = "install", media = ["installed-copy"], optional = true },
]

[[set.mount]]                      # the view: earlier mounts shadow later ones
role = "install"
from = "GAME/NETHERW"              # a folder of the medium (default: its root)
at = ""                            # where it shows in the view (default: the root)
aliases = [{ at = "DATA", from = "CDATA" }]   # view DATA/… is CDATA/… here, tried first

[[set.mount]]
medium = "cd-gog"                  # a known medium found anywhere: nested in a role's
                                   # medium (the installer's disc image) is preferred
```

Kinds: `gog-installer`, `inno-installer`, `folder`, `disc-image`, `amiga-disk`,
`floppy-disk`. A known medium with a kind is matched only by a medium of that kind, before
anything else is looked at: an installer and the folder it installed hold the same files,
and only the kind tells them apart. Leave it out only for a medium that may come as any kind.

Stored names: a medium that is a single file (an installer without slices, a disk image,
an ISO without a cue sheet) is stored as it is, directly in the store under its original
name; `store.file` gives it another name. A medium of several files, or a folder, goes in
its store folder, `store.folder` (default: its id; two media cannot share one), keeping
their names, as they name each other. Naming a `store.folder` puts a single-file medium in
that folder too.

Partial content: a check covers one thing, and optionally only some bytes of it. The thing
is an entry by `path`, any entry of a `size` (no path), a disc's `track` (what reading it gives:
its raw sectors, for Red Book audio the PCM, or the Ogg file an audio track is kept in) or a disk's raw `image` (an Amiga or floppy disk with no file system the
crate reads). `range = [offset, length]` hashes only those bytes, for the parts a game uses
where the rest may differ between good copies: the unused tail of fixed-size slots, a
damaged stretch of one rip, the blocks a game's own loader reads. Still hashes, never
similarity: a copy is recognised when every check passes. A known medium can be described by
parts alone. A check names at most one of a path, a track and the image; a container
variant's files name a size and no track, image or range.

Hashes: a description records both MD5 and SHA-256 of every file, so the same file has the
same entry whichever medium it came from. A check passes when every hash named matches; a
quick check of a file whose medium records an MD5 (a GOG installer) compares that record
only, a thorough one (`Store::verify`) reads the bytes and checks every hash named.

Verdicts: `"good"` (the default), `{ flawed = "…" }` (usable, tell the player),
`{ unusable = "…" }` (known, never fills a role). A file without a `path` is found anywhere
by size and hash. Roles can be `optional = true`. A mount names one role or one known
medium; a mount with nothing to show (an optional role left empty) is skipped. A set with
no mounts shows every role of the chosen alternative at the root, in role order.

## Writing a manifest

Nobody writes hashes by hand. Against copies in hand, with no manifest yet:

1. `uniextract info <PATH>` and `uniextract tree <PATH>`: what each copy is and what is
   nested in it (`--in` steps inside, `--as` forces a kind detection refuses and says why it
   does not fit).
2. `uniextract draft <PATH>... > media.toml`: every path given and every medium nested in
   it described (`manifest::draft`, `KnownMedium::describe_with`): its kind, the container
   as one variant, every entry as an expected file (MD5 and SHA-256), a disc's audio tracks
   (not its data track: its raw bytes differ between a raw and a cooked dump of the same
   disc, which the file checks already recognise), a disk's raw image when it has no file
   system the crate reads, `holds` from the nesting, one set `game` with an alternative per
   path. A container met twice (a disc image both in an installer and in the folder it
   installed) is described once, every parent holding it; differing companion files make
   another variant of it. `--files <GLOB>` keeps only matching entries (for every medium described; `*` and
   `?` within a folder, `**` across), `--container-only` none, `--markers` suggests up to
   three marker paths per medium (its largest entries no other drafted medium has).
3. The draft reads at once (`uniextract view media.toml <PATH> game`): enough to explore a
   copy's data from a local, uncommitted manifest. `uniextract view media.toml --store
   <STORE> game` reads a store the way `Store` does (each of its entries a candidate), where
   a plain PATH is scanned as one medium and media stored as folders in it are not found.
4. For the game's real manifest: merge copies of one disc into one medium with several
   variants, trim the expected files to what the game reads (narrowing checks to the
   ranges it reads where good copies differ elsewhere), write verdicts and notes, name
   the roles, add mounts.

Not every check fits in data (one port's content id skips the unused tail of packed
files). A manifest built in code could carry a probe: a function given the opened medium
that returns a verdict or nothing. Not built until a game needs it.

## Calls

- `scan(path, &manifest) -> Report` (built): open what the player pointed at (file or
  folder, following nested media four levels deep), recognise known media in it. The
  report lists each known medium found (where, how: container, content or resemblance,
  verdict, notes, what differs, and the files on disk an import would copy), the media met
  that match nothing known (with why, if they could not be read), and every set: the first
  satisfied alternative and which found medium fills each role, or what each alternative
  lacks. A medium matched by its container is not looked into.
- `Store::open(dir, &manifest)` (built): the game's data folder. Every top-level item in
  it (file or folder) is a candidate, recognised by content, so media dropped in by hand
  count; items starting with `.` are the crate's own and never candidates.
- `store.status() -> Report` (built): what the store holds and which sets it satisfies,
  quickly. The index (`.uniextract-index.toml`) keeps each candidate's scan result, keyed by
  its files' paths, sizes and modification times and by the manifest's hash; only changed
  candidates are scanned again, and a new manifest (a game update) rescans everything once.
- `store.verify(progress) -> Report` (built): every candidate scanned again, thoroughly:
  every expected file hashed from its bytes, not from the checksums a medium records, so
  the medium's own checks (GOG's part and file MD5s) run too. A container matched exactly
  is proven by its hash already. Damage found lands in `Found::problems` (such a medium
  fills no role) and stays in the index until the files change.
- `store.import(&report, &chosen, replace, progress) -> Report` (built): copy the chosen
  found media in as they are (`Found::files`: the EXE, a folder's tree; later an EXE and its
  slices, a cue sheet and its image): a single file directly into the store under its own
  name, anything else to `<store>/<medium id>/` (or the folder the manifest names),
  original names kept unless the manifest names a single-file medium's file. Each is
  staged in a `.import-…/` folder, must scan back as the same medium recognised the same
  way, and only then replaces what was there under that name (`Error::Exists` unless
  `replace`). Byte
  progress, cancellation, a player-worded message when the disk is full. Returns the new
  status. A medium found nested inside another is stored as its outermost files under its
  own id; a game should import the outer medium when the manifest knows it. The store folder
  and, for a single-file medium, the file name can be given in the manifest (`store`).
- `store.view(set) -> View`, or `View::open(&manifest, &report, set)` over any scan
  (built): the chosen alternative's media, mounted as the set says, as one tree.
  `read(path)`, `extract(path, writer, progress)`, `exists`, `size`, `list()` (every path
  once, under its view name), `locate(path)` (which medium and entry answers). Lookups
  ignore case and slash style. Each mounted medium is opened from its outermost file
  (`Found::open`). Later: a disc image's audio tracks as PCM.

Which alternative to use when several are satisfied is the set's order of preference unless
the game asks for another; combining pieces from several copies stays the game's.

## Build order

1. `Medium` over what reads today (GOG installer, folder), with nested media. Done
   2026-12-23; nested media are read into memory for now (fine for an installer in a
   folder, heavy for a 400 MB disc image in an installer: revisit with M3).
2. Manifest types, `scan` and the report. Done 2026-12-23.
3. `Store`: index, status, verify, import. Done 2026-12-23.
4. `View`: mounts, shadowing, aliases, case-insensitive lookup. Done 2026-12-23.
5. Disc images (roadmap M3) as further medium kinds. Done 2026-12-23: one port can adopt the
   whole API now, as both its games run from CD images. Amiga and floppy disks (M5) for the
   other port: done 2026-12-23.
