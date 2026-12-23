//! ByteKiller decruncher (no magic: a length header, an XOR checksum and the unpacked size
//! at the end). From one of the two ports this crate merges.

use super::{PackError as Error, PackResult as Result, be32};

struct Bits<'a> {
    d: &'a [u8],
    p: usize,
    lo: usize,
    buf: u32,
    chk: u32,
}

impl Bits<'_> {
    fn long(&mut self) -> Result<u32> {
        if self.p < self.lo + 4 {
            return Err(Error::Corrupt("bytekiller: bitstream ran into header"));
        }
        self.p -= 4;
        let v = u32::from_be_bytes(self.d[self.p..self.p + 4].try_into().unwrap());
        self.chk ^= v;
        Ok(v)
    }
    fn bit(&mut self) -> Result<u32> {
        let c = self.buf & 1;
        self.buf >>= 1;
        if self.buf != 0 {
            return Ok(c);
        }
        let v = self.long()?;
        self.buf = (v >> 1) | 0x8000_0000;
        Ok(v & 1)
    }
    fn bits(&mut self, n: u32) -> Result<u32> {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | self.bit()?;
        }
        Ok(v)
    }
}

/// Packed length stored in the header (the file may be longer, e.g. fixed-size map slots).
pub fn packed_len(data: &[u8]) -> Result<usize> {
    Ok(be32(data, 0)? as usize)
}

/// Heuristic: does `data` look like a ByteKiller stream with a self-consistent header?
pub fn looks_packed(data: &[u8]) -> bool {
    match packed_len(data) {
        Ok(p) if (16..=data.len()).contains(&p) && p % 4 == 0 => be32(data, p - 4)
            .map(|u| u as usize >= p && u < 0x0100_0000)
            .unwrap_or(false),
        _ => false,
    }
}

/// Decrunch a file with the `u32 packed_len` header; verifies the XOR checksum.
pub fn decode(data: &[u8]) -> Result<Vec<u8>> {
    let end = packed_len(data)?;
    if end > data.len() || end < 16 {
        return Err(Error::Truncated("bytekiller: packed length exceeds file"));
    }
    decode_stream(data, 4, end)
}

/// Decrunch a headerless stream occupying `data[start..end]` (trailer at the end), as used
/// inside `sprites.pak` chunks.
pub fn decode_stream(data: &[u8], start: usize, end: usize) -> Result<Vec<u8>> {
    if end > data.len() || end < start + 12 {
        return Err(Error::Truncated("bytekiller: stream too short"));
    }
    let ulen = be32(data, end - 4)? as usize;
    let chk = be32(data, end - 8)?;
    let mut r = Bits {
        d: data,
        p: end - 8,
        lo: start,
        buf: 0,
        chk,
    };
    r.buf = r.long()?;
    let mut out = vec![0u8; ulen];
    let mut pos = ulen;
    let lit = |r: &mut Bits, out: &mut [u8], pos: &mut usize, n: usize| -> Result<()> {
        for _ in 0..n {
            *pos = pos
                .checked_sub(1)
                .ok_or(Error::Corrupt("bytekiller: literal overflow"))?;
            out[*pos] = r.bits(8)? as u8;
        }
        Ok(())
    };
    while pos > 0 {
        let (n, off) = if r.bit()? == 0 {
            if r.bit()? == 0 {
                let n = r.bits(3)? as usize + 1;
                lit(&mut r, &mut out, &mut pos, n)?;
                continue;
            }
            (2, r.bits(8)? as usize)
        } else {
            match r.bits(2)? {
                3 => {
                    let n = r.bits(8)? as usize + 9;
                    lit(&mut r, &mut out, &mut pos, n)?;
                    continue;
                }
                2 => {
                    let n = r.bits(8)? as usize + 1;
                    (n, r.bits(12)? as usize)
                }
                t => (t as usize + 3, r.bits(9 + t)? as usize),
            }
        };
        for _ in 0..n {
            pos = pos
                .checked_sub(1)
                .ok_or(Error::Corrupt("bytekiller: match overflow"))?;
            out[pos] = *out
                .get(pos + off)
                .ok_or(Error::Corrupt("bytekiller: bad offset"))?;
        }
    }
    if r.chk != 0 {
        return Err(Error::Checksum(r.chk));
    }
    Ok(out)
}
