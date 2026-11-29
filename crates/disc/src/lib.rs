//! # bn-disc
//!
//! Wii disc image access for the AOT build pipeline.
//!
//! | Feature | Status |
//! |---------|--------|
//! | ISO (raw 1:1 images) | implemented |
//! | WBFS (single-file backups) | implemented (tested with synthetic images) |
//! | Disc header, partition tables, ticket title-key decryption | implemented |
//! | AES-128-CBC partition decryption (user-supplied common key) | implemented |
//! | Unencrypted images (header byte 0x61) | implemented |
//! | FST parsing, main DOL and REL extraction | implemented |
//! | H0-H3 hash-tree verification | **not implemented** |
//! | RVZ, WIA, CISO, GCZ, NKit | **not supported** (convert to ISO with an existing tool) |
//! | GameCube discs | **not supported** |
//!
//! Keys are never bundled; the user supplies their console's common key.

pub mod crypto;
pub mod reader;
pub mod synthetic;
pub mod wbfs;
pub mod wii;

pub use reader::{DiscReader, FileReader, MemReader};
pub use wii::{DiscHeader, Executables, Keys, Partition, PartitionKind};

use std::fmt;
use std::path::Path;

#[derive(Debug)]
pub enum DiscError {
    Io(std::io::Error),
    Format(String),
    Unsupported(String),
    MissingKey(&'static str),
}

impl fmt::Display for DiscError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiscError::Io(e) => write!(f, "I/O error: {e}"),
            DiscError::Format(m) => write!(f, "invalid disc image: {m}"),
            DiscError::Unsupported(m) => write!(f, "unsupported: {m}"),
            DiscError::MissingKey(k) => write!(
                f,
                "the {k} is required to decrypt this disc (set system.common_key)"
            ),
        }
    }
}

impl std::error::Error for DiscError {}

impl From<std::io::Error> for DiscError {
    fn from(e: std::io::Error) -> Self {
        DiscError::Io(e)
    }
}

/// Container format of an image file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Iso,
    Wbfs,
}

/// Detects the container format from the first bytes of a file.
pub fn detect(head: &[u8]) -> Result<ImageFormat, DiscError> {
    if head.len() >= 4 && &head[..4] == b"WBFS" {
        return Ok(ImageFormat::Wbfs);
    }
    for (magic, name) in [
        (&b"RVZ\x01"[..], "RVZ"),
        (b"WIA\x01", "WIA"),
        (b"CISO", "CISO"),
        (b"\x01\xC0\x0B\xB1", "GCZ"),
    ] {
        if head.len() >= 4 && &head[..4] == magic {
            return Err(DiscError::Unsupported(format!(
                "{name} images; convert to ISO with an existing tool (e.g. `dolphin-tool convert`) first"
            )));
        }
    }
    let h = DiscHeader::parse(head)?;
    if !h.wii {
        return Err(DiscError::Unsupported("GameCube discs".into()));
    }
    Ok(ImageFormat::Iso)
}

/// Opens an image file as a logical disc.
pub fn open(path: &Path) -> Result<Box<dyn DiscReader>, DiscError> {
    let mut f = FileReader::open(path)?;
    let head = f.read_vec(0, 0x100.min(f.size() as usize))?;
    Ok(match detect(&head)? {
        ImageFormat::Iso => Box::new(f),
        ImageFormat::Wbfs => Box::new(wbfs::WbfsReader::new(f, 0)?),
    })
}

/// Everything the build pipeline needs from a game disc.
#[derive(Debug, Clone)]
pub struct GameDisc {
    pub header: DiscHeader,
    pub title_id: u64,
    pub executables: Executables,
}

/// Reads header, data partition, main DOL and RELs of a disc.
pub fn read_game(r: &mut dyn DiscReader, keys: &Keys) -> Result<GameDisc, DiscError> {
    let header = DiscHeader::parse(&r.read_vec(0, 0x100)?)?;
    if !header.wii {
        return Err(DiscError::Unsupported("GameCube discs".into()));
    }
    let parts = wii::partitions(r)?;
    let entry = parts
        .into_iter()
        .find(|p| p.kind == PartitionKind::Data)
        .ok_or_else(|| DiscError::Format("no data partition".into()))?;
    let mut p = Partition::open(r, entry, &header, keys)?;
    let inner = DiscHeader::parse(&p.read_vec(r, 0, 0x100)?).map_err(|_| {
        DiscError::Format("data partition header is invalid (wrong common key?)".into())
    })?;
    if inner.game_id != header.game_id {
        return Err(DiscError::Format(format!(
            "partition game ID {:?} does not match disc {:?} (wrong common key?)",
            inner.game_id, header.game_id
        )));
    }
    let executables = wii::executables(r, &mut p, 256 << 20)?;
    Ok(GameDisc {
        header,
        title_id: p.title_id,
        executables,
    })
}

/// Reads a 16-byte key file.
pub fn read_key_file(path: &Path) -> Result<[u8; 16], DiscError> {
    let b = std::fs::read(path)?;
    b.as_slice().try_into().map_err(|_| {
        DiscError::Format(format!(
            "{} must contain exactly 16 bytes (found {})",
            path.display(),
            b.len()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::synthetic::SyntheticDisc;
    use super::*;

    const FAKE_COMMON: [u8; 16] = *b"not-a-real-key!!";

    fn disc(key: Option<[u8; 16]>) -> Vec<u8> {
        let dol = bn_loaders::dol::Dol::build(
            &[(0x8000_3100, &[0x4E, 0x80, 0x00, 0x20])],
            &[],
            0x8000_3100,
            (0, 0),
        );
        let dol: &'static [u8] = Box::leak(dol.into_boxed_slice());
        SyntheticDisc {
            game_id: "RBNE01",
            title: "BroadwayNative Test Disc",
            main_dol: dol,
            files: vec![("module.rel", b"RELDATA!"), ("readme.txt", b"hello")],
            common_key: key,
            title_key: *b"0123456789abcdef",
            title_id: 0x0001_0000_5242_4E45,
        }
        .build()
    }

    #[test]
    fn reads_encrypted_disc() {
        let mut r = MemReader(disc(Some(FAKE_COMMON)));
        let keys = Keys {
            common: Some(FAKE_COMMON),
            korean: None,
        };
        let g = read_game(&mut r, &keys).unwrap();
        assert_eq!(g.header.game_id, "RBNE01");
        assert_eq!(g.header.title, "BroadwayNative Test Disc");
        assert_eq!(g.title_id, 0x0001_0000_5242_4E45);
        let dol = bn_loaders::dol::Dol::parse(&g.executables.main_dol).unwrap();
        assert_eq!(dol.entry, 0x8000_3100);
        assert_eq!(
            g.executables.rels,
            vec![("/module.rel".to_string(), b"RELDATA!".to_vec())]
        );
        assert_eq!(g.executables.files.len(), 2);
    }

    #[test]
    fn missing_or_wrong_key_is_an_error() {
        let img = disc(Some(FAKE_COMMON));
        let e = read_game(&mut MemReader(img.clone()), &Keys::default()).unwrap_err();
        assert!(matches!(e, DiscError::MissingKey(_)));
        let wrong = Keys {
            common: Some([9; 16]),
            korean: None,
        };
        assert!(read_game(&mut MemReader(img), &wrong).is_err());
    }

    #[test]
    fn reads_unencrypted_disc_and_wbfs() {
        let img = disc(None);
        let g = read_game(&mut MemReader(img.clone()), &Keys::default()).unwrap();
        assert_eq!(g.executables.rels.len(), 1);
        let packed = wbfs::pack(&img);
        assert_eq!(detect(&packed).unwrap(), ImageFormat::Wbfs);
        let mut w = wbfs::WbfsReader::new(MemReader(packed), 0).unwrap();
        let g2 = read_game(&mut w, &Keys::default()).unwrap();
        assert_eq!(g2.executables.main_dol, g.executables.main_dol);
    }

    #[test]
    fn detects_unsupported_formats() {
        assert!(matches!(
            detect(b"RVZ\x01rest of the header......"),
            Err(DiscError::Unsupported(_))
        ));
        let mut gc = vec![0u8; 0x100];
        gc[0x1C..0x20].copy_from_slice(&wii::GC_MAGIC.to_be_bytes());
        assert!(matches!(detect(&gc), Err(DiscError::Unsupported(_))));
        assert!(matches!(detect(&[0u8; 0x100]), Err(DiscError::Format(_))));
    }

    #[test]
    fn debug_never_prints_keys() {
        let k = Keys {
            common: Some(FAKE_COMMON),
            korean: None,
        };
        assert!(!format!("{k:?}").contains("not-a-real"));
    }
}
