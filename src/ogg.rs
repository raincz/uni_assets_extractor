//! Ogg Vorbis files, as far as a disc's audio track needs them: what the file is, how long it
//! plays, and its pages' CRCs checked as it is copied. Nothing is decoded: the file is handed
//! over as it is (docs/design.md: the data as stored).
//!
//! **Pages.** `OggS`, version 0, flags, the granule position (for Vorbis, the samples played
//! by the end of the page, little-endian i64), serial, sequence, CRC-32 (polynomial
//! 0x04C11DB7, not reflected, computed with the field zeroed), the segment count, the
//! segment table, then the body (the segments' sizes summed). The first page holds the Vorbis
//! identification header: `\x01vorbis`, version, channels, sample rate.

/// The largest page: a 27-byte header, 255 segment sizes, 255 segments of 255 bytes.
pub(crate) const PAGE_MAX: usize = 27 + 255 + 255 * 255;

/// Whether `head` starts an Ogg file.
pub(crate) fn looks_like(head: &[u8]) -> bool {
    head.starts_with(b"OggS")
}

/// A page's header at the start of `b`: (header length with the segment table, body length).
pub(crate) fn page(b: &[u8]) -> Option<(usize, usize)> {
    if b.len() < 27 || &b[..4] != b"OggS" || b[4] != 0 {
        return None;
    }
    let segments = usize::from(b[26]);
    let table = b.get(27..27 + segments)?;
    Some((27 + segments, table.iter().map(|&n| usize::from(n)).sum()))
}

/// The sample rate of the Vorbis stream whose first page starts `head`; why not, when not.
pub(crate) fn vorbis_rate(head: &[u8]) -> Result<u32, String> {
    let (hl, _) = page(head).ok_or("not an Ogg file")?;
    let id = head.get(hl..hl + 16).ok_or("the Ogg file is truncated")?;
    if &id[..7] != b"\x01vorbis" {
        return Err("an Ogg file that is not Vorbis (only Ogg Vorbis audio is read)".into());
    }
    let rate = u32::from_le_bytes(id[12..16].try_into().unwrap());
    if rate == 0 {
        return Err("the Ogg Vorbis header gives no sample rate".into());
    }
    Ok(rate)
}

/// The samples played by the end of the stream: the granule position of the last whole page
/// in `tail` (the file's last bytes).
pub(crate) fn last_granule(tail: &[u8]) -> Option<u64> {
    let mut found = None;
    let mut at = 0;
    while let Some(k) = tail[at..].windows(4).position(|w| w == b"OggS") {
        let start = at + k;
        if let Some((hl, bl)) = page(&tail[start..])
            && start + hl + bl <= tail.len()
        {
            let g = i64::from_le_bytes(tail[start + 6..start + 14].try_into().unwrap());
            if g >= 0 {
                found = Some(g as u64);
            }
        }
        at = start + 1;
    }
    found
}

/// Whether a whole page (header, table and body) carries the right CRC.
pub(crate) fn crc_ok(page: &[u8]) -> bool {
    let stored = u32::from_le_bytes(page[22..26].try_into().unwrap());
    let mut crc = 0u32;
    for (i, &b) in page.iter().enumerate() {
        let b = if (22..26).contains(&i) { 0 } else { b };
        crc = (crc << 8) ^ TABLE[((crc >> 24) as u8 ^ b) as usize];
    }
    crc == stored
}

const TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u32) << 24;
        let mut k = 0;
        while k < 8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ 0x04C1_1DB7
            } else {
                c << 1
            };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
};

#[cfg(test)]
mod tests {
    use super::*;

    /// A page with `body`, its CRC set.
    pub(crate) fn make_page(granule: i64, sequence: u32, body: &[u8]) -> Vec<u8> {
        let mut segs = vec![255u8; body.len() / 255];
        segs.push((body.len() % 255) as u8);
        let mut p = b"OggS\0\0".to_vec();
        p.extend(granule.to_le_bytes());
        p.extend(1u32.to_le_bytes());
        p.extend(sequence.to_le_bytes());
        p.extend([0; 4]);
        p.push(segs.len() as u8);
        p.extend(&segs);
        p.extend(body);
        let mut crc = 0u32;
        for &b in &p {
            crc = (crc << 8) ^ TABLE[((crc >> 24) as u8 ^ b) as usize];
        }
        p[22..26].copy_from_slice(&crc.to_le_bytes());
        p
    }

    #[test]
    fn pages_rate_length_crc() {
        let mut id = b"\x01vorbis".to_vec();
        id.extend(0u32.to_le_bytes());
        id.push(2);
        id.extend(44100u32.to_le_bytes());
        id.extend([0; 14]);
        let first = make_page(0, 0, &id);
        let last = make_page(441_000, 1, &[7; 600]);
        assert!(crc_ok(&first) && crc_ok(&last));
        assert_eq!(page(&last), Some((27 + 3, 600)));
        assert_eq!(vorbis_rate(&first), Ok(44100));
        let file = [first.clone(), last.clone()].concat();
        assert_eq!(last_granule(&file), Some(441_000));
        // A torn last page does not count.
        assert_eq!(last_granule(&file[..file.len() - 1]), Some(0));
        let mut bad = last.clone();
        bad[40] ^= 1;
        assert!(!crc_ok(&bad));
        assert!(vorbis_rate(&last).is_err());
    }
}
