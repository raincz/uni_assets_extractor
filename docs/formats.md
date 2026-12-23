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

## Disc images

- **What a disc is made of:** the image file (one, or one per track in a multi-`FILE` cue
  sheet), every cue sheet beside it that names it, and a CloneCD `.sub` of the same name.
  Opened by any of these, it is the same disc with the same parts.
- **Telling them apart, by content:** a raw image starts with the 12-byte sync pattern
  (`00 FF×10 00`) and is a whole number of 2,352-byte sectors; a cooked image has
  `\x01CD001` at byte 32,768 (sector 16) and is a whole number of 2,048-byte sectors; a
  cue sheet is small text whose first statement (after `REM`s) is `FILE`, `CATALOG`,
  `PERFORMER`, `TITLE`, `SONGWRITER` or `CDTEXTFILE` and which has a `TRACK`; a CloneCD
  control file starts `[CloneCD]`. GOG's `.ins` is a cue sheet under another extension.
- **Sectors:** raw Mode 1 (user data at 16, then the EDC at 2,064 and ECC), raw Mode 2 (user
  data at 24), Mode 2 in 2,336-byte sectors (at 8), cooked 2,048. Without a sheet, an image
  is one data track: raw if it has the sync pattern (Mode 1 or 2 by the header's mode byte),
  else cooked.
- **Cue sheets:** `FILE "name" BINARY` (other file types, such as `WAVE` or `MOTOROLA`, are
  refused), `TRACK nn MODE1/2352 | MODE1/2048 | MODE2/2352 | MODE2/2336 | MODE2/2048 | AUDIO`,
  `INDEX nn mm:ss:ff` (75 frames a second; positions are relative to the current `FILE`;
  index numbers appear as `01` or `1`). `PREGAP` is silence not stored in the file and
  shifts nothing. A track runs from its `INDEX 01` to the next track's `INDEX 00` (a pregap
  stored in the file, as CloneCD's cue sheets have) or `INDEX 01`; the last track of a file
  to its end. A cue sheet is preferred over a `.ccd` for the layout when both describe an
  image.
- **CloneCD:** the `.ccd` is an INI file; its `[TRACK n]` sections give `MODE=` (0 audio, 1,
  2) and `INDEX 0=` / `INDEX 1=` as sector numbers in the `.img` of the same name. The `.sub`
  (96 bytes of sub-channel data per sector) is kept with the disc and not read.
- **EDC:** a raw Mode 1 sector's bytes 0..2,064 (sync, header, data) have a CRC-32 with the
  reflected polynomial `0xD8018001`, initial value 0, no final inversion, stored
  little-endian at 2,064. Checked on every sector read; a zero field (some converters write
  one) is not checked. The ECC is not checked. Mode 2 sectors are not checked.
- **Red Book audio:** 2,352 bytes a sector, 588 stereo frames of little-endian s16 at 44,100
  Hz. Tracks are handed out as their raw sectors.
- **ISO 9660:** the primary volume descriptor at sector 16 of the first data track (`\x01CD001`), the root
  directory record at its byte 156. Directory records: length at 0, extent at 2 (LE), size
  at 10 (LE), flags at 25 (2 = directory), name length at 32, name at 33. Records never span
  sectors: a zero length byte pads to the next. Names lose the `;1` version and a trailing
  dot, and keep their case (lookups ignore it). Level 1 only: no Joliet or Rock Ridge names,
  no multi-extent files, no further sessions. Directories deeper than 16 levels are refused.
