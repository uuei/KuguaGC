//! Pure-Rust `#![forbid(unsafe_code)]` NTFS Boot Sector, Record 0 `$DATA` data-run
//! decoder, USA Fixup verifier (always 512-byte stride, 4Kn-safe), and iterative post-order
//! `$MFT` treemap builder.

use crate::types::DiskTreemapNode;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const NTFS_OEM_ID: &[u8; 8] = b"NTFS    ";
pub const FILE_RECORD_SIGNATURE: &[u8; 4] = b"FILE";
pub const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
pub const ATTR_FILE_NAME: u32 = 0x30;
pub const ATTR_DATA: u32 = 0x80;
pub const ATTR_END_MARKER: u32 = 0xFFFF_FFFF;
pub const ROOT_DIR_FRN: u64 = 5;
/// NTFS Update Sequence Array stride is ALWAYS 512 bytes even on 4Kn (4096-byte sector) drives.
pub const USA_STRIDE: usize = 512;
const HARD_MAX_DEPTH: usize = 128;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum MftParseError {
    #[error("boot sector buffer too small (expected >= 512 bytes, got {0})")]
    BootSectorTooSmall(usize),
    #[error("volume is not NTFS (invalid OEM ID)")]
    NotNtfs,
    #[error("invalid NTFS geometry: bytes_per_sector={0}, sectors_per_cluster={1}")]
    InvalidGeometry(u16, u8),
    #[error("MFT record truncated, overflowed, or corrupted")]
    CorruptedRecord,
    #[error("MFT Record 0 uses $ATTRIBUTE_LIST; falling back to parallel directory scan")]
    FragmentedAttributeListUnsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NtfsBootSector {
    pub bytes_per_sector: u16,
    pub sectors_per_cluster: u32,
    pub bytes_per_cluster: u32,
    pub mft_start_lcn: u64,
    pub mft_start_offset_bytes: u64,
    pub file_record_size: usize,
}

impl NtfsBootSector {
    pub fn parse(buf: &[u8]) -> Result<Self, MftParseError> {
        if buf.len() < 512 {
            return Err(MftParseError::BootSectorTooSmall(buf.len()));
        }
        if &buf[3..11] != NTFS_OEM_ID {
            return Err(MftParseError::NotNtfs);
        }
        let bytes_per_sector = u16::from_le_bytes([buf[11], buf[12]]);
        let spc_raw = buf[13];
        if bytes_per_sector < 512 || !bytes_per_sector.is_power_of_two() || spc_raw == 0 {
            return Err(MftParseError::InvalidGeometry(bytes_per_sector, spc_raw));
        }

        // Windows 10/11 supports large clusters (128 KiB..2 MiB) encoded as negative i8 (0xF4..=0xFF).
        let sectors_per_cluster: u32 = if spc_raw >= 0x80 {
            let exp = 256u32 - u32::from(spc_raw);
            if exp > 16 {
                return Err(MftParseError::InvalidGeometry(bytes_per_sector, spc_raw));
            }
            1u32 << exp
        } else if spc_raw.is_power_of_two() {
            u32::from(spc_raw)
        } else {
            return Err(MftParseError::InvalidGeometry(bytes_per_sector, spc_raw));
        };

        let bytes_per_cluster = u32::from(bytes_per_sector)
            .checked_mul(sectors_per_cluster)
            .ok_or(MftParseError::CorruptedRecord)?;

        let mft_start_lcn = u64::from_le_bytes([
            buf[48], buf[49], buf[50], buf[51], buf[52], buf[53], buf[54], buf[55],
        ]);
        let clusters_per_record_raw = buf[64] as i8;
        let file_record_size = if clusters_per_record_raw < 0 {
            // Use `unsigned_abs()` so `-128i8` never panics in debug mode!
            let shift = u32::from(clusters_per_record_raw.unsigned_abs());
            if shift > 16 {
                return Err(MftParseError::CorruptedRecord);
            }
            1usize << shift
        } else if clusters_per_record_raw > 0 {
            (clusters_per_record_raw as usize)
                .checked_mul(bytes_per_cluster as usize)
                .ok_or(MftParseError::CorruptedRecord)?
        } else {
            return Err(MftParseError::CorruptedRecord);
        };

        if !(512..=65536).contains(&file_record_size) || file_record_size % USA_STRIDE != 0 {
            return Err(MftParseError::CorruptedRecord);
        }

        let mft_start_offset_bytes = mft_start_lcn
            .checked_mul(u64::from(bytes_per_cluster))
            .filter(|&off| off <= i64::MAX as u64)
            .ok_or(MftParseError::CorruptedRecord)?;

        Ok(Self {
            bytes_per_sector,
            sectors_per_cluster,
            bytes_per_cluster,
            mft_start_lcn,
            mft_start_offset_bytes,
            file_record_size,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MftDataRun {
    pub lcn: u64,
    pub cluster_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MftSelfExtents {
    pub real_size_bytes: u64,
    pub runs: Vec<MftDataRun>,
}

/// Parses Record 0 (`$MFT` itself) to obtain its true byte length and all fragmented cluster runs.
/// Handles fragmented `$MFT` volumes cleanly; returns `FragmentedAttributeListUnsupported` if
/// Record 0 spills into `$ATTRIBUTE_LIST` so caller safely falls back to parallel scanning.
pub fn parse_mft_self_extents(raw_record0: &[u8]) -> Result<MftSelfExtents, MftParseError> {
    if raw_record0.len() < 512 || &raw_record0[0..4] != FILE_RECORD_SIGNATURE {
        return Err(MftParseError::CorruptedRecord);
    }
    let mut buf = raw_record0.to_vec();
    apply_usa_fixups(&mut buf)?;

    let first_attr_offset = u16::from_le_bytes([buf[20], buf[21]]) as usize;
    let bytes_used =
        (u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]) as usize).min(buf.len());
    if first_attr_offset < 42 || first_attr_offset >= bytes_used {
        return Err(MftParseError::CorruptedRecord);
    }

    let mut offset = first_attr_offset;
    while offset + 8 <= bytes_used {
        let attr_type = u32::from_le_bytes([
            buf[offset],
            buf[offset + 1],
            buf[offset + 2],
            buf[offset + 3],
        ]);
        if attr_type == ATTR_END_MARKER {
            break;
        }
        let attr_len = u32::from_le_bytes([
            buf[offset + 4],
            buf[offset + 5],
            buf[offset + 6],
            buf[offset + 7],
        ]) as usize;
        if attr_len < 16 || offset.saturating_add(attr_len) > bytes_used {
            break;
        }
        if attr_type == ATTR_ATTRIBUTE_LIST {
            return Err(MftParseError::FragmentedAttributeListUnsupported);
        }
        let non_resident = buf[offset + 8];
        let name_len = buf[offset + 9];
        if attr_type == ATTR_DATA && name_len == 0 && non_resident == 1 && attr_len >= 64 {
            let run_offset = u16::from_le_bytes([buf[offset + 32], buf[offset + 33]]) as usize;
            let real_size = u64::from_le_bytes([
                buf[offset + 48],
                buf[offset + 49],
                buf[offset + 50],
                buf[offset + 51],
                buf[offset + 52],
                buf[offset + 53],
                buf[offset + 54],
                buf[offset + 55],
            ]);
            let run_start = offset.saturating_add(run_offset);
            let run_end = offset.saturating_add(attr_len);
            if run_offset < 64 || run_start >= run_end {
                return Err(MftParseError::CorruptedRecord);
            }
            let runs = decode_ntfs_data_runs(&buf[run_start..run_end])?;
            return Ok(MftSelfExtents {
                real_size_bytes: real_size,
                runs,
            });
        }
        offset = offset.saturating_add(attr_len);
    }
    Err(MftParseError::CorruptedRecord)
}

pub fn decode_ntfs_data_runs(bytes: &[u8]) -> Result<Vec<MftDataRun>, MftParseError> {
    let mut runs = Vec::new();
    let mut idx = 0usize;
    let mut prev_lcn: i64 = 0;

    while idx < bytes.len() {
        let header = bytes[idx];
        idx += 1;
        if header == 0 {
            break;
        }
        let len_size = (header & 0x0F) as usize;
        let off_size = ((header >> 4) & 0x0F) as usize;
        if len_size == 0 || len_size > 8 || off_size > 8 || idx + len_size + off_size > bytes.len()
        {
            return Err(MftParseError::CorruptedRecord);
        }

        let mut cluster_count: u64 = 0;
        for i in 0..len_size {
            cluster_count |= u64::from(bytes[idx + i]) << (i * 8);
        }
        idx += len_size;

        if off_size == 0 {
            // Sparse runs inside $MFT itself are anomalous and would skew linear record indices;
            // bail out so the caller seamlessly falls back to parallel directory scanning.
            return Err(MftParseError::CorruptedRecord);
        }
        let mut raw_delta: u64 = 0;
        for i in 0..off_size {
            raw_delta |= u64::from(bytes[idx + i]) << (i * 8);
        }
        idx += off_size;

        // Sign-extend `off_size`-byte signed little-endian delta
        let sign_bit = 1u64 << (off_size * 8 - 1);
        let delta: i64 = if (raw_delta & sign_bit) != 0 && off_size < 8 {
            let mask = !((1u64 << (off_size * 8)) - 1);
            (raw_delta | mask) as i64
        } else {
            raw_delta as i64
        };

        let next_lcn = prev_lcn
            .checked_add(delta)
            .ok_or(MftParseError::CorruptedRecord)?;
        if next_lcn < 0 || cluster_count == 0 {
            return Err(MftParseError::CorruptedRecord);
        }
        prev_lcn = next_lcn;
        runs.push(MftDataRun {
            lcn: next_lcn as u64,
            cluster_count,
        });
    }
    Ok(runs)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMftRecord {
    pub record_number: u64,
    pub parent_record_number: u64,
    pub name: String,
    pub is_dir: bool,
    pub real_size: u64,
    pub allocated_size: u64,
}

/// Applies the NTFS Update Sequence Array (USA) fixups using the fixed 512-byte NTFS USA stride.
pub fn apply_usa_fixups(record: &mut [u8]) -> Result<(), MftParseError> {
    if record.len() < USA_STRIDE || record.len() % USA_STRIDE != 0 {
        return Err(MftParseError::CorruptedRecord);
    }
    let usa_offset = u16::from_le_bytes([record[4], record[5]]) as usize;
    let usa_count = u16::from_le_bytes([record[6], record[7]]) as usize;
    let expected_sectors = record.len() / USA_STRIDE;
    if usa_offset < 42 || usa_count < 1 + expected_sectors {
        return Err(MftParseError::CorruptedRecord);
    }
    let usa_end = usa_offset.saturating_add(usa_count.saturating_mul(2));
    if usa_end > record.len() {
        return Err(MftParseError::CorruptedRecord);
    }
    let usn = [record[usa_offset], record[usa_offset + 1]];
    for sector_idx in 1..=expected_sectors {
        let sector_end = sector_idx * USA_STRIDE;
        let fixup_pos = usa_offset + sector_idx * 2;
        if record[sector_end - 2] != usn[0] || record[sector_end - 1] != usn[1] {
            return Err(MftParseError::CorruptedRecord);
        }
        record[sector_end - 2] = record[fixup_pos];
        record[sector_end - 1] = record[fixup_pos + 1];
    }
    Ok(())
}

/// Zero-allocation-per-record wrapper reusing a caller-owned scratch buffer.
pub fn parse_mft_record_with_scratch(
    raw: &[u8],
    fallback_record_number: u64,
    scratch: &mut Vec<u8>,
) -> Result<Option<ParsedMftRecord>, MftParseError> {
    if raw.len() < USA_STRIDE {
        return Err(MftParseError::CorruptedRecord);
    }
    if &raw[0..4] != FILE_RECORD_SIGNATURE {
        return Ok(None);
    }

    scratch.clear();
    scratch.extend_from_slice(raw);
    apply_usa_fixups(scratch)?;

    let buf = scratch.as_slice();
    let flags = u16::from_le_bytes([buf[22], buf[23]]);
    let in_use = (flags & 0x0001) != 0;
    if !in_use {
        return Ok(None);
    }
    let is_dir = (flags & 0x0002) != 0;

    let base_ref = u64::from_le_bytes([
        buf[32], buf[33], buf[34], buf[35], buf[36], buf[37], buf[38], buf[39],
    ]) & 0x0000_FFFF_FFFF_FFFF;
    if base_ref != 0 {
        return Ok(None);
    }

    let first_attr_offset = u16::from_le_bytes([buf[20], buf[21]]) as usize;
    let bytes_used =
        (u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]) as usize).min(buf.len());
    if first_attr_offset < 42 || first_attr_offset >= bytes_used {
        return Ok(None);
    }

    // NTFS 3.1+ stores 32-bit record number at offset 44..48 ONLY when header >= 48 bytes.
    let record_number = if first_attr_offset >= 48 {
        let embedded = u32::from_le_bytes([buf[44], buf[45], buf[46], buf[47]]) as u64;
        if embedded == 0 && fallback_record_number != 0 {
            fallback_record_number
        } else {
            embedded
        }
    } else {
        fallback_record_number
    };

    let mut offset = first_attr_offset;
    let mut best_name: Option<(u8, u64, String)> = None;
    let mut real_size: u64 = 0;
    let mut allocated_size: u64 = 0;

    while offset + 8 <= bytes_used {
        let attr_type = u32::from_le_bytes([
            buf[offset],
            buf[offset + 1],
            buf[offset + 2],
            buf[offset + 3],
        ]);
        if attr_type == ATTR_END_MARKER {
            break;
        }
        let attr_len = u32::from_le_bytes([
            buf[offset + 4],
            buf[offset + 5],
            buf[offset + 6],
            buf[offset + 7],
        ]) as usize;
        if attr_len < 16 || offset.saturating_add(attr_len) > bytes_used {
            break;
        }
        let non_resident = buf[offset + 8];
        let name_len = buf[offset + 9];

        match attr_type {
            ATTR_FILE_NAME if non_resident == 0 && attr_len >= 24 => {
                let val_len = u32::from_le_bytes([
                    buf[offset + 16],
                    buf[offset + 17],
                    buf[offset + 18],
                    buf[offset + 19],
                ]) as usize;
                let val_off = u16::from_le_bytes([buf[offset + 20], buf[offset + 21]]) as usize;
                let start = offset.saturating_add(val_off);
                let end = start.saturating_add(val_len);
                if val_len >= 66 && end <= offset + attr_len {
                    let parent_frn = u64::from_le_bytes([
                        buf[start],
                        buf[start + 1],
                        buf[start + 2],
                        buf[start + 3],
                        buf[start + 4],
                        buf[start + 5],
                        buf[start + 6],
                        buf[start + 7],
                    ]) & 0x0000_FFFF_FFFF_FFFF;
                    let fname_chars = buf[start + 64] as usize;
                    let namespace = buf[start + 65];
                    let name_start = start + 66;
                    let name_end = name_start.saturating_add(fname_chars.saturating_mul(2));
                    if name_end <= end {
                        let utf16: Vec<u16> = buf[name_start..name_end]
                            .chunks_exact(2)
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .collect();
                        let decoded = String::from_utf16_lossy(&utf16);
                        let rank = match namespace {
                            1 | 3 => 3,
                            0 => 2,
                            _ => 1,
                        };
                        if best_name
                            .as_ref()
                            .map(|(r, _, _)| rank > *r)
                            .unwrap_or(true)
                        {
                            best_name = Some((rank, parent_frn, decoded));
                        }
                    }
                }
            }
            ATTR_DATA if name_len == 0 => {
                if non_resident == 0 && attr_len >= 20 {
                    let val_len = u32::from_le_bytes([
                        buf[offset + 16],
                        buf[offset + 17],
                        buf[offset + 18],
                        buf[offset + 19],
                    ]) as u64;
                    real_size = real_size.saturating_add(val_len);
                    allocated_size = allocated_size.saturating_add(val_len);
                } else if non_resident == 1 && attr_len >= 56 {
                    // Only count initial extent (lowest_vcn == 0) which carries total stream sizes.
                    let lowest_vcn = u64::from_le_bytes([
                        buf[offset + 16],
                        buf[offset + 17],
                        buf[offset + 18],
                        buf[offset + 19],
                        buf[offset + 20],
                        buf[offset + 21],
                        buf[offset + 22],
                        buf[offset + 23],
                    ]);
                    if lowest_vcn == 0 {
                        let alloc = u64::from_le_bytes([
                            buf[offset + 40],
                            buf[offset + 41],
                            buf[offset + 42],
                            buf[offset + 43],
                            buf[offset + 44],
                            buf[offset + 45],
                            buf[offset + 46],
                            buf[offset + 47],
                        ]);
                        let real = u64::from_le_bytes([
                            buf[offset + 48],
                            buf[offset + 49],
                            buf[offset + 50],
                            buf[offset + 51],
                            buf[offset + 52],
                            buf[offset + 53],
                            buf[offset + 54],
                            buf[offset + 55],
                        ]);
                        allocated_size = allocated_size.saturating_add(alloc);
                        real_size = real_size.saturating_add(real);
                    }
                }
            }
            _ => {}
        }

        offset = offset.saturating_add(attr_len);
    }

    let Some((_, parent_record_number, name)) = best_name else {
        return Ok(None);
    };
    if record_number < 16 && record_number != ROOT_DIR_FRN {
        return Ok(None);
    }

    Ok(Some(ParsedMftRecord {
        record_number,
        parent_record_number,
        name,
        is_dir,
        real_size,
        allocated_size,
    }))
}

pub fn parse_mft_record(
    raw: &[u8],
    fallback_record_number: u64,
) -> Result<Option<ParsedMftRecord>, MftParseError> {
    let mut scratch = Vec::with_capacity(raw.len());
    parse_mft_record_with_scratch(raw, fallback_record_number, &mut scratch)
}

/// Iterative post-order treemap builder with hard depth cap (zero stack overflow on deep NTFS trees).
pub fn build_treemap_from_mft(
    volume_root: &Path,
    records: &[ParsedMftRecord],
    max_depth: usize,
    max_children_per_dir: usize,
) -> DiskTreemapNode {
    let mut by_frn: HashMap<u64, &ParsedMftRecord> = HashMap::with_capacity(records.len());
    let mut children_map: HashMap<u64, Vec<u64>> = HashMap::new();

    for rec in records {
        if by_frn.insert(rec.record_number, rec).is_none()
            && rec.record_number != ROOT_DIR_FRN
            && rec.parent_record_number != rec.record_number
        {
            children_map
                .entry(rec.parent_record_number)
                .or_default()
                .push(rec.record_number);
        }
    }

    enum Frame {
        Enter {
            frn: u64,
            path: PathBuf,
            depth: usize,
        },
        Exit {
            name: String,
            path: PathBuf,
            depth: usize,
            child_count: usize,
        },
    }

    let mut stack: Vec<Frame> = Vec::with_capacity(256);
    let mut results: Vec<DiskTreemapNode> = Vec::with_capacity(256);
    let mut visited: HashSet<u64> = HashSet::with_capacity(records.len());

    stack.push(Frame::Enter {
        frn: ROOT_DIR_FRN,
        path: volume_root.to_path_buf(),
        depth: 0,
    });

    while let Some(frame) = stack.pop() {
        match frame {
            Frame::Enter { frn, path, depth } => {
                if depth > HARD_MAX_DEPTH || !visited.insert(frn) {
                    results.push(DiskTreemapNode {
                        name: path.to_string_lossy().into_owned(),
                        path,
                        size_bytes: 0,
                        allocated_bytes: 0,
                        file_count: 0,
                        is_dir: true,
                        children: Vec::new(),
                    });
                    continue;
                }

                let Some(&rec) = by_frn.get(&frn) else {
                    results.push(DiskTreemapNode {
                        name: path.to_string_lossy().into_owned(),
                        path,
                        size_bytes: 0,
                        allocated_bytes: 0,
                        file_count: 0,
                        is_dir: true,
                        children: Vec::new(),
                    });
                    continue;
                };

                if !rec.is_dir {
                    results.push(DiskTreemapNode {
                        name: rec.name.clone(),
                        path,
                        size_bytes: rec.real_size,
                        allocated_bytes: rec.allocated_size,
                        file_count: 1,
                        is_dir: false,
                        children: Vec::new(),
                    });
                    continue;
                }

                let kids: Vec<u64> = children_map
                    .get(&frn)
                    .map(|v| {
                        v.iter()
                            .copied()
                            .filter(|k| by_frn.contains_key(k))
                            .collect()
                    })
                    .unwrap_or_default();

                let name = if frn == ROOT_DIR_FRN {
                    path.to_string_lossy().into_owned()
                } else {
                    rec.name.clone()
                };

                stack.push(Frame::Exit {
                    name,
                    path: path.clone(),
                    depth,
                    child_count: kids.len(),
                });

                for kid_frn in kids.into_iter().rev() {
                    let kid_rec = by_frn[&kid_frn];
                    stack.push(Frame::Enter {
                        frn: kid_frn,
                        path: path.join(&kid_rec.name),
                        depth: depth + 1,
                    });
                }
            }
            Frame::Exit {
                name,
                path,
                depth,
                child_count,
            } => {
                let start = results.len().saturating_sub(child_count);
                let drained: Vec<DiskTreemapNode> = results.drain(start..).collect();
                let mut total_size = 0u64;
                let mut total_alloc = 0u64;
                let mut total_files = 0u64;
                let mut kept = Vec::new();
                for child in drained {
                    total_size = total_size.saturating_add(child.size_bytes);
                    total_alloc = total_alloc.saturating_add(child.allocated_bytes);
                    total_files = total_files.saturating_add(child.file_count);
                    if depth < max_depth {
                        kept.push(child);
                    }
                }
                kept.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
                kept.truncate(max_children_per_dir);

                results.push(DiskTreemapNode {
                    name,
                    path,
                    size_bytes: total_size,
                    allocated_bytes: total_alloc,
                    file_count: total_files,
                    is_dir: true,
                    children: kept,
                });
            }
        }
    }

    results.pop().unwrap_or_else(|| DiskTreemapNode {
        name: volume_root.to_string_lossy().into_owned(),
        path: volume_root.to_path_buf(),
        size_bytes: 0,
        allocated_bytes: 0,
        file_count: 0,
        is_dir: true,
        children: Vec::new(),
    })
}
