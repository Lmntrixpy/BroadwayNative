//! Builder for synthetic Wii disc images (tests and tool demos only).
//!
//! The images follow the real on-disc layout but contain only data supplied
//! by the caller, encrypted with a caller-supplied (fake) common key.

use crate::crypto::cbc_encrypt;
use crate::wii::{CLUSTER, CLUSTER_DATA, CLUSTER_HASHES, PARTITION_TABLE, WII_MAGIC};

/// Description of a synthetic single-partition Wii disc.
#[derive(Debug, Clone)]
pub struct SyntheticDisc<'a> {
    pub game_id: &'a str,
    pub title: &'a str,
    pub main_dol: &'a [u8],
    /// Extra files in the root directory: (name, bytes).
    pub files: Vec<(&'a str, &'a [u8])>,
    /// `None` builds an image with encryption disabled (header byte 0x61).
    pub common_key: Option<[u8; 16]>,
    pub title_key: [u8; 16],
    pub title_id: u64,
}

fn put32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_be_bytes());
}

impl SyntheticDisc<'_> {
    pub fn build(&self) -> Vec<u8> {
        let mut header = vec![0u8; 0x440];
        header[..6].copy_from_slice(&self.game_id.as_bytes()[..6]);
        put32(&mut header, 0x18, WII_MAGIC);
        let t = self.title.as_bytes();
        header[0x20..0x20 + t.len().min(63)].copy_from_slice(&t[..t.len().min(63)]);
        if self.common_key.is_none() {
            header[0x60] = 1;
            header[0x61] = 1;
        }

        // Partition user data: boot header, DOL, FST, files.
        let mut data = header.clone();
        let align = |v: &mut Vec<u8>| v.resize(v.len().div_ceil(0x40) * 0x40, 0);
        align(&mut data);
        let dol_off = data.len();
        data.extend_from_slice(self.main_dol);
        align(&mut data);
        let mut file_offs = Vec::new();
        for (_, bytes) in &self.files {
            file_offs.push(data.len());
            data.extend_from_slice(bytes);
            align(&mut data);
        }
        let mut names = Vec::new();
        let mut fst = vec![0u8; 12 * (1 + self.files.len())];
        fst[0] = 1;
        put32(&mut fst, 8, 1 + self.files.len() as u32);
        for (i, (name, bytes)) in self.files.iter().enumerate() {
            let e = 12 * (i + 1);
            let no = names.len() as u32;
            fst[e + 1..e + 4].copy_from_slice(&no.to_be_bytes()[1..]);
            put32(&mut fst, e + 4, (file_offs[i] >> 2) as u32);
            put32(&mut fst, e + 8, bytes.len() as u32);
            names.extend_from_slice(name.as_bytes());
            names.push(0);
        }
        fst.extend_from_slice(&names);
        let fst_off = data.len();
        data.extend_from_slice(&fst);
        put32(&mut data, 0x420, (dol_off >> 2) as u32);
        put32(&mut data, 0x424, (fst_off >> 2) as u32);
        put32(&mut data, 0x428, (fst.len().div_ceil(4)) as u32);
        data.resize(
            data.len().div_ceil(CLUSTER_DATA as usize) * CLUSTER_DATA as usize,
            0,
        );

        // Encrypt into clusters.
        let mut clusters = Vec::new();
        for chunk in data.chunks(CLUSTER_DATA as usize) {
            let mut c = vec![0u8; CLUSTER as usize];
            // Fake hash area; bytes 0x3D0..0x3E0 serve as the data IV.
            for (i, b) in c[..CLUSTER_HASHES as usize].iter_mut().enumerate() {
                *b = (i as u8)
                    .wrapping_mul(31)
                    .wrapping_add(clusters.len() as u8);
            }
            c[CLUSTER_HASHES as usize..].copy_from_slice(chunk);
            if self.common_key.is_some() {
                let iv: [u8; 16] = c[0x3D0..0x3E0].try_into().unwrap();
                cbc_encrypt(&self.title_key, &iv, &mut c[CLUSTER_HASHES as usize..]);
            }
            clusters.extend_from_slice(&c);
        }

        // Disc: header, partition table, partition (header + data at +0x20000).
        let part_off = 0x50000usize;
        let data_rel = 0x20000usize;
        let mut disc = vec![0u8; part_off + data_rel];
        disc[..0x440].copy_from_slice(&header);
        put32(&mut disc, PARTITION_TABLE as usize, 1);
        put32(
            &mut disc,
            PARTITION_TABLE as usize + 4,
            ((PARTITION_TABLE as usize + 0x20) >> 2) as u32,
        );
        put32(
            &mut disc,
            PARTITION_TABLE as usize + 0x20,
            (part_off >> 2) as u32,
        );
        put32(&mut disc, PARTITION_TABLE as usize + 0x24, 0);
        // Ticket: encrypted title key, title ID, common key index 0.
        let mut tk = self.title_key;
        disc[part_off + 0x1DC..part_off + 0x1E4].copy_from_slice(&self.title_id.to_be_bytes());
        if let Some(ck) = &self.common_key {
            let mut iv = [0u8; 16];
            iv[..8].copy_from_slice(&self.title_id.to_be_bytes());
            cbc_encrypt(ck, &iv, &mut tk);
        }
        disc[part_off + 0x1BF..part_off + 0x1CF].copy_from_slice(&tk);
        put32(&mut disc, part_off + 0x2B8, (data_rel >> 2) as u32);
        put32(&mut disc, part_off + 0x2BC, (clusters.len() >> 2) as u32);
        disc.extend_from_slice(&clusters);
        disc
    }
}
