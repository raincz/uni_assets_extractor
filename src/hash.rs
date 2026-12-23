//! The hashes a manifest names, computed in one pass.

use md5::{Digest, Md5};
use sha2::Sha256;
use std::io::Write;

/// Every hash a manifest can name, of one file (lowercase hex).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digests {
    pub md5: String,
    pub sha256: String,
}

/// A writer that only hashes what goes through it.
#[derive(Default)]
pub(crate) struct Hasher {
    md5: Md5,
    sha256: Sha256,
    pub len: u64,
}

impl Hasher {
    pub fn finish(self) -> Digests {
        Digests {
            md5: crate::hex(&self.md5.finalize()),
            sha256: crate::hex(&self.sha256.finalize()),
        }
    }
}

impl Write for Hasher {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.md5.update(buf);
        self.sha256.update(buf);
        self.len += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
