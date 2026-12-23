# UniAssetExtractor

Read the files out of retail game media, in Rust, with no game knowledge.

A game port (a modern rebuild of an old game that needs the player's original data) gives
it what the player owns and gets back the files by name:

- **GOG offline installers** read straight from the `setup_*.exe`. The player never runs the
  installer: no Windows, no Wine, no `innoextract`.
- **Disc images**: CloneCD (`.ccd/.img/.sub`), CUE/BIN (one file or one per track), plain
  ISOs, raw or cooked sectors; the ISO 9660 files of the data track, and the audio tracks as
  PCM. GOG itself ships some games as a disc image inside the installer: it opens in place.
- **Amiga and floppy disks**: ADF (AmigaDOS OFS/FFS), Atari ST `.st` and `.msa`, PC floppy
  images (FAT12/16); a disk in a game's own format hands over its raw image.
- **Packed files**: RNC ProPack, Pack-Ice, ByteKiller (`pack`).

What the files mean is the game's business. Telling which game or release a medium is
belongs to the game too: it supplies a manifest of its known media, by hashes, and the
crate checks candidates and the stored media against it.

## Status

| Medium | State |
|---|---|
| GOG installer, single EXE | works: every part and file MD5-checked, streaming, progress and cancel |
| GOG installer + `setup-N.bin` | not yet (milestone M2) |
| Plain Inno installer (no GOG hooks) | listed and extracted through `innospect`, untested |
| Folder (installed game, copied disc) | works |
| Disc images (cue/bin, CloneCD, ISO, GOG's `.gog` + `.ins`) | works: ISO 9660 files, tracks as PCM, every raw sector's EDC checked |
| Amiga disks (ADF) | works: AmigaDOS OFS/FFS files with every checksum; raw image otherwise |
| Floppy disks (`.st`, `.msa`, PC) | works: FAT12/16 files; raw image and geometry otherwise |
| Packers (RNC, Pack-Ice, ByteKiller) | works: checksums checked |

## Use

```rust
use uni_assets_extractor::Medium;

// An installer EXE, another Inno installer, or a folder: told apart by content.
let m = Medium::open("setup_game_1.0_(12345).exe".as_ref())?;
println!("{} (GOG product {:?})", m.kind().label(), m.gog_product_id());
for e in m.entries() {
    println!("{} ({} bytes)", e.path, e.size);
}
let exe = m.read("GAME/GAME.EXE")?; // case and slash style ignored; checksums verified
```

An entry that is itself a medium (an installer in a folder) opens with `m.open_nested(path)`.

Which release a candidate is, the game declares in a manifest of its known media and the
sets it can run from ([docs/manifest.md](docs/manifest.md)):

```rust
let manifest = uni_assets_extractor::Manifest::from_toml(include_str!("media.toml"))?;
let report = uni_assets_extractor::scan("/path/the/player/picked".as_ref(), &manifest)?;
let mut store = uni_assets_extractor::Store::open("gamedata".as_ref(), &manifest)?;
if !store.status()?.sets[0].satisfied() {
    // offer an import: the media are copied in as they are, checked, then swapped in
    store.import(&report, &[0], false, &mut uni_assets_extractor::Quiet)?;
}
let view = store.view("game")?; // the set's media as one tree, as the manifest mounts them
let pal = view.read("DATA/PAL0-0.DAT")?;
```

Command line (`uniextract`; MEDIUM is a path, then `--in <ENTRY>` to step into a nested
medium, and `--as installer|disc|amiga|floppy|folder` to skip detection):

- Exploring, no manifest needed: `info <MEDIUM>` (what it is: kind, layout, its files and
  their hashes, tracks, nested media), `tree <MEDIUM>` (the nesting), `list`, `extract
  <MEDIUM> <DIR> [--unpack]`, `track <MEDIUM> <N>` (a disc's track to standard output).
- Writing a manifest: `describe <MEDIUM> <ID>` (one medium as a manifest entry), `draft
  <PATH>...` (every path and what is nested in it, `holds` filled in, one set; it reads at
  once). Both take `--files <GLOB>` and `--container-only`; `draft` also `--markers`.
- With a manifest: `scan <MANIFEST> <PATH>`, `status|verify <MANIFEST> <STORE>`, `import
  <MANIFEST> <STORE> <PATH> [--replace]`, `view <MANIFEST> <PATH> <SET> [<FILE>]`.

## Tests

`cargo test`. The tests against real media read them from the folder named by
`UNI_ASSETS_SAMPLES` and skip what is missing; retail media is never committed.

## Docs

- [docs/design.md](docs/design.md): what it is for, the principles, the API's shape.
- [docs/manifest.md](docs/manifest.md): the manifest and media API: games declare their media (partly built).
- [docs/formats.md](docs/formats.md): the media formats as this crate reads them.
- [docs/roadmap.md](docs/roadmap.md): milestones and open decisions.

## Licence

GPL-3.0-or-later; see [LICENSE](LICENSE).
