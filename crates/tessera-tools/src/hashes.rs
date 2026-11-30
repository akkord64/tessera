//! File hashes: MD5, SHA-1/224/256/384/512, CRC32 and BLAKE3, all in one read pass.
use sha1::Sha1;
use sha2::{Digest, Sha224, Sha256, Sha384, Sha512};
use std::{fs::File, io::{self, Read}, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Algo {
    Md5,
    Sha1,
    Sha224,
    Sha256,
    Sha384,
    Sha512,
    Crc32,
    Blake3,
}

impl Algo {
    pub const ALL: [Algo; 8] =
        [Algo::Md5, Algo::Sha1, Algo::Sha224, Algo::Sha256, Algo::Sha384, Algo::Sha512, Algo::Crc32, Algo::Blake3];

    pub fn name(self) -> &'static str {
        match self {
            Algo::Md5 => "MD5",
            Algo::Sha1 => "SHA-1",
            Algo::Sha224 => "SHA-224",
            Algo::Sha256 => "SHA-256",
            Algo::Sha384 => "SHA-384",
            Algo::Sha512 => "SHA-512",
            Algo::Crc32 => "CRC32",
            Algo::Blake3 => "BLAKE3",
        }
    }
}

enum H {
    Md5(md5::Md5),
    Sha1(Sha1),
    Sha224(Sha224),
    Sha256(Sha256),
    Sha384(Sha384),
    Sha512(Sha512),
    Crc(crc32fast::Hasher),
    B3(blake3::Hasher),
}

fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

impl H {
    fn new(a: Algo) -> Self {
        match a {
            Algo::Md5 => H::Md5(md5::Md5::new()),
            Algo::Sha1 => H::Sha1(Sha1::new()),
            Algo::Sha224 => H::Sha224(Sha224::new()),
            Algo::Sha256 => H::Sha256(Sha256::new()),
            Algo::Sha384 => H::Sha384(Sha384::new()),
            Algo::Sha512 => H::Sha512(Sha512::new()),
            Algo::Crc32 => H::Crc(crc32fast::Hasher::new()),
            Algo::Blake3 => H::B3(blake3::Hasher::new()),
        }
    }
    fn update(&mut self, b: &[u8]) {
        match self {
            H::Md5(h) => h.update(b),
            H::Sha1(h) => h.update(b),
            H::Sha224(h) => h.update(b),
            H::Sha256(h) => h.update(b),
            H::Sha384(h) => h.update(b),
            H::Sha512(h) => h.update(b),
            H::Crc(h) => h.update(b),
            H::B3(h) => {
                h.update(b);
            }
        }
    }
    fn finish(self) -> String {
        match self {
            H::Md5(h) => hex(h.finalize()),
            H::Sha1(h) => hex(h.finalize()),
            H::Sha224(h) => hex(h.finalize()),
            H::Sha256(h) => hex(h.finalize()),
            H::Sha384(h) => hex(h.finalize()),
            H::Sha512(h) => hex(h.finalize()),
            H::Crc(h) => format!("{:08x}", h.finalize()),
            H::B3(h) => h.finalize().to_hex().to_string(),
        }
    }
}

/// Hashes a file with every requested algorithm in a single read.
pub fn hash_file(path: &Path, algos: &[Algo]) -> io::Result<Vec<(Algo, String)>> {
    let mut f = File::open(path)?;
    let mut hs: Vec<(Algo, H)> = algos.iter().map(|a| (*a, H::new(*a))).collect();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for (_, h) in hs.iter_mut() {
            h.update(&buf[..n]);
        }
    }
    Ok(hs.into_iter().map(|(a, h)| (a, h.finish())).collect())
}

/// Compares a file's hash to a pasted expected value, ignoring case and surrounding space.
/// The algorithm is picked by the expected value's length (8, 32, 40, 56, 64, 96 or 128 hex).
pub fn verify(path: &Path, expected: &str) -> io::Result<Option<(Algo, bool)>> {
    let want = expected.trim().to_lowercase();
    let algo = match want.len() {
        8 => Algo::Crc32,
        32 => Algo::Md5,
        40 => Algo::Sha1,
        56 => Algo::Sha224,
        64 => Algo::Sha256, // BLAKE3 is also 64; SHA-256 is far more common, try both below
        96 => Algo::Sha384,
        128 => Algo::Sha512,
        _ => return Ok(None),
    };
    let got = hash_file(path, &[algo])?;
    if got[0].1 == want {
        return Ok(Some((algo, true)));
    }
    if want.len() == 64 {
        let b3 = hash_file(path, &[Algo::Blake3])?;
        if b3[0].1 == want {
            return Ok(Some((Algo::Blake3, true)));
        }
    }
    Ok(Some((algo, false)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors_for_abc() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("abc");
        std::fs::write(&p, b"abc").unwrap();
        let got: std::collections::HashMap<_, _> = hash_file(&p, &Algo::ALL).unwrap().into_iter().collect();
        assert_eq!(got[&Algo::Md5], "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(got[&Algo::Sha1], "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(got[&Algo::Sha256], "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(got[&Algo::Crc32], "352441c2");
        assert_eq!(
            got[&Algo::Blake3],
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
        assert!(got[&Algo::Sha512].starts_with("ddaf35a193617aba"));
    }

    #[test]
    fn verify_picks_algorithm_by_length_and_detects_mismatch() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("abc");
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(verify(&p, " 900150983CD24FB0D6963F7D28E17F72 ").unwrap(), Some((Algo::Md5, true)));
        assert_eq!(verify(&p, "00000000").unwrap(), Some((Algo::Crc32, false)));
        assert_eq!(
            verify(&p, "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85").unwrap(),
            Some((Algo::Blake3, true))
        );
        assert_eq!(verify(&p, "xyz").unwrap(), None);
    }
}
