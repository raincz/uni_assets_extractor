//! Pack-Ice decruncher (the old `Ice!` variant, and `ICE!` 2.4).
//! From one of the two ports this crate merges.

use super::{PackError as Error, PackResult as Result, be32};

struct Variant {
    /// Bit-buffer width in bytes.
    width: usize,
    short2: (u32, i32),
    long2: (u32, i32),
    /// Offset classes indexed by selector (1, 0, -1) -> [2], [1], [0].
    offs: [(u32, i32); 3],
}

const OLD: Variant = Variant {
    width: 4,
    short2: (6, 0),
    long2: (9, 0x40),
    offs: [(12, 0x120), (5, 0), (8, 0x20)],
};
const V24: Variant = Variant {
    width: 1,
    short2: (6, -1),
    long2: (9, 0x3f),
    offs: [(12, 0x11f), (5, -1), (8, 0x1f)],
};

/// Literal-run classes, tried from the last entry backwards: (all-ones value, bits, add).
const DIREKT: [(u32, u32, usize); 5] = [
    (0x7fff, 15, 269),
    (0xff, 8, 14),
    (7, 3, 7),
    (3, 2, 4),
    (3, 2, 1),
];

struct Bits<'a> {
    d: &'a [u8],
    p: usize,
    width: usize,
    buf: u32,
    top: u32,
    mask: u32,
}

impl<'a> Bits<'a> {
    fn new(d: &'a [u8], end: usize, width: usize) -> Result<Self> {
        let bitsz = 8 * width as u32;
        let mask = if bitsz == 32 {
            u32::MAX
        } else {
            (1 << bitsz) - 1
        };
        let mut b = Bits {
            d,
            p: end,
            width,
            buf: 0,
            top: bitsz - 1,
            mask,
        };
        b.buf = b.word()?;
        Ok(b)
    }
    fn word(&mut self) -> Result<u32> {
        if self.p < 12 + self.width {
            return Err(Error::Corrupt("ice: bitstream ran into header"));
        }
        self.p -= self.width;
        Ok(self.d[self.p..self.p + self.width]
            .iter()
            .fold(0u32, |a, &b| (a << 8) | b as u32))
    }
    fn bit(&mut self) -> Result<u32> {
        let c = (self.buf >> self.top) & 1;
        self.buf = (self.buf << 1) & self.mask;
        if self.buf != 0 {
            return Ok(c);
        }
        let nb = self.word()?;
        self.buf = ((nb << 1) | c) & self.mask; // addx: old carry becomes the sentinel
        Ok((nb >> self.top) & 1)
    }
    fn bits(&mut self, n: u32) -> Result<u32> {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | self.bit()?;
        }
        Ok(v)
    }
    fn byte(&mut self) -> Result<u8> {
        if self.p <= 12 {
            return Err(Error::Corrupt("ice: literal ran into header"));
        }
        self.p -= 1;
        Ok(self.d[self.p])
    }
}

/// True if `data` starts with a Pack-Ice header.
pub fn is_ice(data: &[u8]) -> bool {
    data.len() >= 12 && (&data[..4] == b"Ice!" || &data[..4] == b"ICE!")
}

/// Decrunch a Pack-Ice stream. Trailing bytes past the packed length (e.g. 0x1A padding) are ignored.
pub fn decode(data: &[u8]) -> Result<Vec<u8>> {
    let v = match data.get(..4) {
        Some(b"Ice!") => &OLD,
        Some(b"ICE!") => &V24,
        _ => return Err(Error::BadMagic { expected: "Ice!" }),
    };
    let plen = be32(data, 4)? as usize;
    let ulen = be32(data, 8)? as usize;
    if plen > data.len() || plen < 12 {
        return Err(Error::Truncated("ice: packed length exceeds file"));
    }
    let mut br = Bits::new(data, plen, v.width)?;
    let mut out = vec![0u8; ulen];
    let mut pos = ulen;
    loop {
        if br.bit()? == 1 {
            let mut n = 0usize;
            if br.bit()? == 1 {
                for i in (0..5).rev() {
                    let (mx, nb, add) = DIREKT[i];
                    let x = br.bits(nb)?;
                    n = x as usize + add;
                    if x != mx || i == 0 {
                        break;
                    }
                }
                // n already includes `add`
            }
            for _ in 0..=n {
                pos = pos
                    .checked_sub(1)
                    .ok_or(Error::Corrupt("ice: literal overflow"))?;
                out[pos] = br.byte()?;
            }
        }
        if pos == 0 {
            break;
        }
        let mut sel: i32 = 3;
        while sel >= 0 && br.bit()? == 1 {
            sel -= 1;
        }
        let (lb, base) = match sel {
            3 => (0, 0),
            2 => (0, 1),
            1 => (1, 2),
            0 => (2, 4),
            _ => (10, 8),
        };
        let len = base + br.bits(lb)? as i32;
        let off: i32 = if len == 0 {
            let (nb, add) = if br.bit()? == 1 { v.long2 } else { v.short2 };
            br.bits(nb)? as i32 + add
        } else {
            let mut e: i32 = 1;
            while e >= 0 && br.bit()? == 1 {
                e -= 1;
            }
            let (nb, add) = v.offs[(e + 1) as usize];
            let o = br.bits(nb)? as i32 + add;
            if o < 0 { o - len } else { o }
        };
        let mut src = pos as i64 + 2 + len as i64 + off as i64;
        for _ in 0..len + 2 {
            src -= 1;
            pos = pos
                .checked_sub(1)
                .ok_or(Error::Corrupt("ice: match overflow"))?;
            let s = usize::try_from(src)
                .ok()
                .filter(|&s| s < ulen)
                .ok_or(Error::Corrupt("ice: bad offset"))?;
            out[pos] = out[s];
        }
    }
    if br.bit()? == 1 {
        unpicture(&mut out);
    }
    Ok(out)
}

/// Undo Pack-Ice "picture" mode: the last 32000 bytes were bit-transposed in groups of 4 words.
fn unpicture(buf: &mut [u8]) {
    if buf.len() < 32000 {
        return;
    }
    let mut a3 = buf.len();
    for _ in 0..4000 {
        let mut d = [0u16; 4];
        for _ in 0..4 {
            a3 -= 2;
            let mut w = u16::from_be_bytes([buf[a3], buf[a3 + 1]]);
            for _ in 0..4 {
                for dk in d.iter_mut() {
                    *dk = (*dk << 1) | (w >> 15);
                    w <<= 1;
                }
            }
        }
        for (k, dk) in d.iter().enumerate() {
            buf[a3 + 2 * k..a3 + 2 * k + 2].copy_from_slice(&dk.to_be_bytes());
        }
    }
}
