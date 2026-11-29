//! Wii disc structures: header, partition tables, tickets, encrypted
//! partition data, FST and executable extraction.

use crate::crypto::cbc_decrypt;
use crate::reader::DiscReader;
use crate::DiscError;
use bn_common::read_be_u32;

pub const WII_MAGIC: u32 = 0x5D1C_9EA3;
pub const GC_MAGIC: u32 = 0xC233_9F3D;
pub const PARTITION_TABLE: u64 = 0x40000;
pub const CLUSTER: u64 = 0x8000;
pub const CLUSTER_DATA: u64 = 0x7C00;
pub const CLUSTER_HASHES: u64 = 0x400;

/// User-supplied decryption keys. BroadwayNative never ships keys.
#[derive(Clone, Default)]
pub struct Keys {
    /// Common key index 0.
    pub common: Option<[u8; 16]>,
    /// Korean common key (index 1).
    pub korean: Option<[u8; 16]>,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print key material.
        f.debug_struct("Keys")
            .field("common", &self.common.is_some())
            .field("korean", &self.korean.is_some())
            .finish()
    }
}

/// The disc header (first 0x100 bytes of the disc and of every partition).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscHeader {
    pub game_id: String,
    pub disc_number: u8,
    pub version: u8,
    pub title: String,
    pub wii: bool,
    pub hash_verification_disabled: bool,
    pub encryption_disabled: bool,
}

impl DiscHeader {
    pub fn parse(h: &[u8]) -> Result<Self, DiscError> {
        if h.len() < 0x100 {
            return Err(DiscError::Format("disc header truncated".into()));
        }
        let wii = read_be_u32(h, 0x18) == Some(WII_MAGIC);
        let gc = read_be_u32(h, 0x1C) == Some(GC_MAGIC);
        if !wii && !gc {
            return Err(DiscError::Format("no Wii or GameCube disc magic".into()));
        }
        let text = |b: &[u8]| {
            String::from_utf8_lossy(b.split(|&c| c == 0).next().unwrap_or(&[]))
                .trim()
                .to_string()
        };
        Ok(Self {
            game_id: text(&h[0..6]),
            disc_number: h[6],
            version: h[7],
            title: text(&h[0x20..0x60]),
            wii,
            hash_verification_disabled: h[0x60] != 0,
            encryption_disabled: h[0x61] != 0,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartitionKind {
    Data,
    Update,
    Channel,
    Other(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartitionEntry {
    pub offset: u64,
    pub kind: PartitionKind,
}

/// Reads the partition tables at 0x40000.
pub fn partitions(r: &mut dyn DiscReader) -> Result<Vec<PartitionEntry>, DiscError> {
    let groups = r.read_vec(PARTITION_TABLE, 32)?;
    let mut out = Vec::new();
    for g in 0..4 {
        let count = read_be_u32(&groups, 8 * g).unwrap_or(0) as usize;
        let table = (read_be_u32(&groups, 8 * g + 4).unwrap_or(0) as u64) << 2;
        if count > 64 {
            return Err(DiscError::Format(format!(
                "partition group {g} claims {count} partitions"
            )));
        }
        if count == 0 {
            continue;
        }
        let t = r.read_vec(table, 8 * count)?;
        for i in 0..count {
            let offset = (read_be_u32(&t, 8 * i).unwrap() as u64) << 2;
            let kind = match read_be_u32(&t, 8 * i + 4).unwrap() {
                0 => PartitionKind::Data,
                1 => PartitionKind::Update,
                2 => PartitionKind::Channel,
                k => PartitionKind::Other(k),
            };
            out.push(PartitionEntry { offset, kind });
        }
    }
    Ok(out)
}

/// An opened (decrypting) partition.
#[derive(Debug)]
pub struct Partition {
    pub entry: PartitionEntry,
    pub title_id: u64,
    data_offset: u64,
    data_size: u64,
    title_key: Option<[u8; 16]>,
    cache: Option<(u64, Vec<u8>)>,
}

impl Partition {
    /// Opens a partition; decrypts the title key with the user's common key
    /// unless the disc header says encryption is disabled.
    pub fn open(
        r: &mut dyn DiscReader,
        entry: PartitionEntry,
        header: &DiscHeader,
        keys: &Keys,
    ) -> Result<Self, DiscError> {
        let ph = r.read_vec(entry.offset, 0x2C0)?;
        let w = |o: usize| read_be_u32(&ph, o).unwrap();
        let data_offset = entry.offset + ((w(0x2B8) as u64) << 2);
        let data_size = (w(0x2BC) as u64) << 2;
        let title_id = u64::from_be_bytes(ph[0x1DC..0x1E4].try_into().unwrap());
        let title_key = if header.encryption_disabled {
            None
        } else {
            let key = match ph[0x1F1] {
                0 => keys.common.ok_or(DiscError::MissingKey("Wii common key"))?,
                1 => keys
                    .korean
                    .ok_or(DiscError::MissingKey("Korean common key"))?,
                k => {
                    return Err(DiscError::Unsupported(format!(
                        "common key index {k} (vWii/unknown)"
                    )))
                }
            };
            let mut tk: [u8; 16] = ph[0x1BF..0x1CF].try_into().unwrap();
            let mut iv = [0u8; 16];
            iv[..8].copy_from_slice(&ph[0x1DC..0x1E4]);
            cbc_decrypt(&key, &iv, &mut tk);
            Some(tk)
        };
        Ok(Self {
            entry,
            title_id,
            data_offset,
            data_size,
            title_key,
            cache: None,
        })
    }

    /// Size of the decrypted user data in bytes.
    pub fn data_size(&self) -> u64 {
        self.data_size / CLUSTER * CLUSTER_DATA
    }

    fn cluster(&mut self, r: &mut dyn DiscReader, index: u64) -> Result<&[u8], DiscError> {
        if self.cache.as_ref().map(|c| c.0) != Some(index) {
            let mut raw = r.read_vec(self.data_offset + index * CLUSTER, CLUSTER as usize)?;
            if let Some(key) = &self.title_key {
                let iv: [u8; 16] = raw[0x3D0..0x3E0].try_into().unwrap();
                cbc_decrypt(key, &iv, &mut raw[CLUSTER_HASHES as usize..]);
            }
            self.cache = Some((index, raw));
        }
        Ok(&self.cache.as_ref().unwrap().1[CLUSTER_HASHES as usize..])
    }

    /// Reads decrypted partition data. Hash-tree (H0-H3) verification is not
    /// performed yet.
    pub fn read(
        &mut self,
        r: &mut dyn DiscReader,
        mut offset: u64,
        buf: &mut [u8],
    ) -> Result<(), DiscError> {
        if offset
            .checked_add(buf.len() as u64)
            .is_none_or(|e| e > self.data_size())
        {
            return Err(DiscError::Format(format!(
                "partition read at 0x{offset:X} (+{}) out of range",
                buf.len()
            )));
        }
        let mut done = 0;
        while done < buf.len() {
            let (c, within) = (offset / CLUSTER_DATA, (offset % CLUSTER_DATA) as usize);
            let n = (CLUSTER_DATA as usize - within).min(buf.len() - done);
            let data = self.cluster(r, c)?;
            buf[done..done + n].copy_from_slice(&data[within..within + n]);
            done += n;
            offset += n as u64;
        }
        Ok(())
    }

    pub fn read_vec(
        &mut self,
        r: &mut dyn DiscReader,
        offset: u64,
        len: usize,
    ) -> Result<Vec<u8>, DiscError> {
        let mut v = vec![0; len];
        self.read(r, offset, &mut v)?;
        Ok(v)
    }
}

/// A file in the partition's file system table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FstFile {
    pub path: String,
    pub offset: u64,
    pub size: u32,
}

/// Parses an FST (Wii: file offsets are stored shifted right by 2).
pub fn parse_fst(fst: &[u8], shifted: bool) -> Result<Vec<FstFile>, DiscError> {
    let bad = |m: &str| DiscError::Format(format!("FST: {m}"));
    let total = read_be_u32(fst, 8).ok_or_else(|| bad("truncated"))? as usize;
    if total == 0 || total.checked_mul(12).is_none_or(|n| n > fst.len()) {
        return Err(bad("entry count out of range"));
    }
    let strings = &fst[12 * total..];
    let name = |off: usize| -> Result<String, DiscError> {
        let s = strings
            .get(off..)
            .ok_or_else(|| bad("name offset out of range"))?;
        Ok(String::from_utf8_lossy(s.split(|&c| c == 0).next().unwrap_or(&[])).into_owned())
    };
    let mut files = Vec::new();
    // Stack of (end index, directory path).
    let mut dirs: Vec<(usize, String)> = vec![(total, String::new())];
    let mut i = 1;
    while i < total {
        while dirs.last().is_some_and(|(end, _)| i >= *end) {
            dirs.pop();
        }
        let e = &fst[12 * i..12 * i + 12];
        let is_dir = e[0] != 0;
        let n = name(u32::from_be_bytes([0, e[1], e[2], e[3]]) as usize)?;
        let a = u32::from_be_bytes(e[4..8].try_into().unwrap());
        let b = u32::from_be_bytes(e[8..12].try_into().unwrap());
        let parent = dirs.last().map(|d| d.1.clone()).unwrap_or_default();
        let path = format!("{parent}/{n}");
        if is_dir {
            if (b as usize) <= i || b as usize > total {
                return Err(bad("directory end index out of range"));
            }
            dirs.push((b as usize, path));
        } else {
            let offset = if shifted { (a as u64) << 2 } else { a as u64 };
            files.push(FstFile {
                path,
                offset,
                size: b,
            });
        }
        i += 1;
    }
    Ok(files)
}

/// Executables of a data partition.
#[derive(Debug, Clone)]
pub struct Executables {
    pub main_dol: Vec<u8>,
    /// REL modules found in the FST: (path, bytes).
    pub rels: Vec<(String, Vec<u8>)>,
    pub files: Vec<FstFile>,
}

/// Size of a DOL from its header (end of the furthest section).
pub fn dol_size(header: &[u8]) -> Result<u64, DiscError> {
    let mut end = 0x100u64;
    for k in 0..18 {
        let off = read_be_u32(header, 4 * k)
            .ok_or_else(|| DiscError::Format("DOL header truncated".into()))?
            as u64;
        let size = read_be_u32(header, 0x90 + 4 * k).unwrap() as u64;
        if size != 0 {
            end = end.max(off + size);
        }
    }
    Ok(end)
}

/// Reads the main DOL and all `.rel` files of a data partition.
pub fn executables(
    r: &mut dyn DiscReader,
    p: &mut Partition,
    max_rel_bytes: u64,
) -> Result<Executables, DiscError> {
    let boot = p.read_vec(r, 0, 0x440)?;
    let dol_off = (read_be_u32(&boot, 0x420).unwrap() as u64) << 2;
    let fst_off = (read_be_u32(&boot, 0x424).unwrap() as u64) << 2;
    let fst_size = (read_be_u32(&boot, 0x428).unwrap() as u64) << 2;
    let dol_header = p.read_vec(r, dol_off, 0x100)?;
    let size = dol_size(&dol_header)?;
    if size > 64 << 20 {
        return Err(DiscError::Format(format!("main DOL claims {size} bytes")));
    }
    let main_dol = p.read_vec(r, dol_off, size as usize)?;
    if fst_size > 64 << 20 {
        return Err(DiscError::Format(format!("FST claims {fst_size} bytes")));
    }
    let fst = p.read_vec(r, fst_off, fst_size as usize)?;
    let files = parse_fst(&fst, true)?;
    let mut rels = Vec::new();
    let mut total = 0u64;
    for f in files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".rel"))
    {
        total += f.size as u64;
        if total > max_rel_bytes {
            return Err(DiscError::Format(format!(
                "REL files exceed the {max_rel_bytes}-byte limit"
            )));
        }
        rels.push((f.path.clone(), p.read_vec(r, f.offset, f.size as usize)?));
    }
    Ok(Executables {
        main_dol,
        rels,
        files,
    })
}
