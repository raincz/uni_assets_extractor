# Media formats

The formats as this crate reads them. Only what the code relies on, with the reason where it
isn't obvious.

## Inno Setup (GOG offline installers)

- **Parsing:** `innospect` 0.2.0 reads the headers, the file entries (`source`,
  `destination`, the script-hook conditions), the data entries (`file_location_for`) and the
  offset table.
- **Payload location:** `offset_table().offset_setup1` ≠ 0: the chunks are appended to the
  EXE. 0: they are in external slice files `setup-1.bin`, `setup-2.bin`, … beside it, which
  `innospect` 0.2.0 refuses (`Error::ExternalSlice`).
- **A chunk:** at `offset_setup1 + start_offset`: the magic `zlb\x1a`, then the chunk
  (`chunk_compressed_size` bytes). A file is `original_size` bytes at `chunk_sub_offset`
  inside the chunk. Flags say whether the chunk is compressed (`ChunkCompressed`, LZMA or
  zlib by the installer's setting), encrypted, or run through the x86 call filter.
- **GOG stores its chunks uncompressed,** because its parts are zlib already, but
  `innospect` 0.2.0 decompresses every chunk with the installer's method regardless and
  fails. So an uncompressed, unencrypted, unfiltered single-slice chunk is sliced directly.
- **GOG's file layout:** each game file is split into parts of up to 10 MiB, each part
  zlib-compressed and stored under an MD5-hash name in `{tmp}`. The first part's
  `BeforeInstall` hook is `before_install('<file md5>', '<install path>', <part count>)`;
  every part's `AfterInstall` hook is `after_install('<part md5>', <stored size>, <real
  size>)`. The other parts follow the first directly, with no `BeforeInstall`.
  `before_install_dependency(…)` entries are GOG's shared runtimes and redistributables,
  never game data, and are skipped. Not every bundled runtime uses it: some installers
  ship DOSBox as ordinary files (`DOSBox/…`), listed like the game's own; a game's manifest
  names the files it needs, so they do no harm. Hook arguments are Pascal literals: `''` is
  a quote.
- **Product id:** the installer installs `goggame-<id>.info` (and `.ico`); `<id>` is GOG's
  product number, the cheapest way to tell which game an installer is.

## Disc images (planned)

- **Sectors:** cooked 2048-byte (`.iso`) or raw 2352-byte (Mode 1: 16-byte sync and header,
  2048 user bytes at offset 16, EDC/ECC after). CloneCD `.img` and most `.bin` dumps are raw.
- **CUE sheets:** `FILE`, `TRACK nn MODE1/2352 | AUDIO`, `INDEX 01 mm:ss:ff` (75 frames a
  second). `INDEX` positions are file-absolute; a `PREGAP` is silence not stored in the file
  and shifts nothing. A track runs to the next track's `INDEX 01`, the last to the end.
- **CloneCD:** `.ccd` (an INI of sessions and track entries), `.img` (raw sectors), `.sub`
  (subchannel data, 96 bytes per sector, ignored for file access).
- **Red Book audio:** 588 stereo frames of little-endian s16 at 44100 Hz per 2352-byte
  sector.
- **ISO 9660:** the primary volume descriptor at sector 16 (`\x01CD001`), the root directory
  record in it; directory records hold extent, size and the name (`;1` version suffix).
