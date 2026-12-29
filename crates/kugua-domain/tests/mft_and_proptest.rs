#![forbid(unsafe_code)]

use kugua_domain::mft_parser::{
    build_treemap_from_mft, decode_ntfs_data_runs, parse_mft_record, parse_mft_self_extents,
    NtfsBootSector, ParsedMftRecord, ATTR_DATA, ATTR_END_MARKER, ATTR_FILE_NAME, ROOT_DIR_FRN,
};
use kugua_domain::rules::{
    glob_match_ci, parse_winapp2_ini, parse_winapp2_ini_with_trust, BUILTIN_WINAPP2_INI,
};
use kugua_domain::safety::normalize_path_for_policy;
use kugua_domain::types::RiskLevel;
use proptest::prelude::*;
use std::path::Path;

fn make_synthetic_boot_sector(
    bytes_per_sector: u16,
    spc: u8,
    mft_lcn: u64,
    rec_size_pow2: i8,
) -> [u8; 512] {
    let mut b = [0u8; 512];
    b[3..11].copy_from_slice(b"NTFS    ");
    b[11..13].copy_from_slice(&bytes_per_sector.to_le_bytes());
    b[13] = spc;
    b[48..56].copy_from_slice(&mft_lcn.to_le_bytes());
    b[64] = rec_size_pow2 as u8;
    b
}

fn make_synthetic_mft_record(
    record_num: u32,
    parent_frn: u64,
    name: &str,
    is_dir: bool,
    non_resident_size: Option<(u64, u64)>,
) -> Vec<u8> {
    let mut rec = vec![0u8; 1024];
    rec[0..4].copy_from_slice(b"FILE");
    // USA offset = 48, USA count = 3 (USN + 2 sectors of 512B)
    rec[4..6].copy_from_slice(&48u16.to_le_bytes());
    rec[6..8].copy_from_slice(&3u16.to_le_bytes());
    // First attribute offset = 56
    rec[20..22].copy_from_slice(&56u16.to_le_bytes());
    let flags: u16 = 0x0001 | if is_dir { 0x0002 } else { 0 };
    rec[22..24].copy_from_slice(&flags.to_le_bytes());
    rec[24..28].copy_from_slice(&1024u32.to_le_bytes());
    rec[44..48].copy_from_slice(&record_num.to_le_bytes());

    // USA USN = [0xAA, 0x55], sector end original bytes = [0, 0]
    rec[48] = 0xAA;
    rec[49] = 0x55;
    rec[510] = 0xAA;
    rec[511] = 0x55;
    rec[1022] = 0xAA;
    rec[1023] = 0x55;

    let mut off = 56usize;

    // $FILE_NAME attribute (resident)
    let utf16: Vec<u16> = name.encode_utf16().collect();
    let val_len = 66 + utf16.len() * 2;
    let attr_len = (24 + val_len).div_ceil(8) * 8;
    rec[off..off + 4].copy_from_slice(&ATTR_FILE_NAME.to_le_bytes());
    rec[off + 4..off + 8].copy_from_slice(&(attr_len as u32).to_le_bytes());
    rec[off + 8] = 0; // resident
    rec[off + 16..off + 20].copy_from_slice(&(val_len as u32).to_le_bytes());
    rec[off + 20..off + 22].copy_from_slice(&24u16.to_le_bytes());
    let vs = off + 24;
    rec[vs..vs + 8].copy_from_slice(&parent_frn.to_le_bytes());
    rec[vs + 64] = utf16.len() as u8;
    rec[vs + 65] = 1; // Win32 namespace
    for (i, u) in utf16.iter().enumerate() {
        rec[vs + 66 + i * 2..vs + 68 + i * 2].copy_from_slice(&u.to_le_bytes());
    }
    off += attr_len;

    // Optional $DATA attribute (non-resident)
    if let Some((alloc, real)) = non_resident_size {
        let d_len = 64usize;
        rec[off..off + 4].copy_from_slice(&ATTR_DATA.to_le_bytes());
        rec[off + 4..off + 8].copy_from_slice(&(d_len as u32).to_le_bytes());
        rec[off + 8] = 1; // non-resident
        rec[off + 9] = 0; // unnamed default stream
        rec[off + 40..off + 48].copy_from_slice(&alloc.to_le_bytes());
        rec[off + 48..off + 56].copy_from_slice(&real.to_le_bytes());
        off += d_len;
    }

    rec[off..off + 4].copy_from_slice(&ATTR_END_MARKER.to_le_bytes());
    rec
}

#[test]
fn parses_ntfs_boot_sector_4kn_and_mft_treemap() {
    // 512e volume
    let boot = make_synthetic_boot_sector(512, 8, 786432, -10);
    let bpb = NtfsBootSector::parse(&boot).expect("valid NTFS boot sector");
    assert_eq!(bpb.bytes_per_sector, 512);
    assert_eq!(bpb.bytes_per_cluster, 4096);
    assert_eq!(bpb.file_record_size, 1024);
    assert_eq!(bpb.mft_start_offset_bytes, 786432 * 4096);

    // 4Kn NVMe volume: sector size = 4096, yet NTFS USA stride MUST remain 512 bytes!
    let boot_4kn = make_synthetic_boot_sector(4096, 1, 1000, -10);
    let bpb_4kn = NtfsBootSector::parse(&boot_4kn).expect("valid 4Kn NTFS boot sector");
    assert_eq!(bpb_4kn.bytes_per_sector, 4096);
    assert_eq!(bpb_4kn.bytes_per_cluster, 4096);
    assert_eq!(bpb_4kn.file_record_size, 1024);

    let root_raw = make_synthetic_mft_record(ROOT_DIR_FRN as u32, ROOT_DIR_FRN, ".", true, None);
    let models_dir_raw = make_synthetic_mft_record(100, ROOT_DIR_FRN, "models", true, None);
    let llm_file_raw = make_synthetic_mft_record(
        101,
        100,
        "llama3-8b.gguf",
        false,
        Some((4_800_000_000, 4_750_000_000)),
    );

    let recs: Vec<ParsedMftRecord> = [
        parse_mft_record(&root_raw, ROOT_DIR_FRN).unwrap(),
        parse_mft_record(&models_dir_raw, 100).unwrap(),
        parse_mft_record(&llm_file_raw, 101).unwrap(),
    ]
    .into_iter()
    .flatten()
    .collect();

    assert_eq!(recs.len(), 3);
    let tree = build_treemap_from_mft(Path::new(r"C:\"), &recs, 4, 32);
    assert_eq!(tree.size_bytes, 4_750_000_000);
    assert_eq!(tree.file_count, 1);
    assert_eq!(tree.children[0].name, "models");
    assert_eq!(tree.children[0].children[0].name, "llama3-8b.gguf");
}

#[test]
fn decodes_fragmented_mft_record0_data_runs_and_deep_tree_iteratively() {
    // Run 1: len=16 clusters (0x10), offset=+100 (0x64) -> LCN 100, len 16
    // Run 2: len=8 clusters (0x08), offset=-40 (0xD8 signed i8) -> LCN 60, len 8
    // Terminator: 0x00
    let runs = [0x11u8, 0x10, 0x64, 0x11, 0x08, 0xD8, 0x00];
    let decoded = decode_ntfs_data_runs(&runs).expect("valid NTFS data runs");
    assert_eq!(decoded.len(), 2);
    assert_eq!(decoded[0].lcn, 100);
    assert_eq!(decoded[0].cluster_count, 16);
    assert_eq!(decoded[1].lcn, 60);
    assert_eq!(decoded[1].cluster_count, 8);

    // Embed inside synthetic Record 0 non-resident $DATA attribute
    let mut rec0 = make_synthetic_mft_record(0, ROOT_DIR_FRN, "$MFT", false, None);
    let end_pos = rec0
        .windows(4)
        .position(|w| w == ATTR_END_MARKER.to_le_bytes())
        .unwrap();
    let d_len = 72usize;
    let total_mft_bytes: u64 = (16 + 8) * 4096;
    rec0[end_pos..end_pos + 4].copy_from_slice(&ATTR_DATA.to_le_bytes());
    rec0[end_pos + 4..end_pos + 8].copy_from_slice(&(d_len as u32).to_le_bytes());
    rec0[end_pos + 8] = 1; // non-resident
    rec0[end_pos + 9] = 0; // unnamed
    rec0[end_pos + 32..end_pos + 34].copy_from_slice(&64u16.to_le_bytes()); // data runs offset
    rec0[end_pos + 40..end_pos + 48].copy_from_slice(&total_mft_bytes.to_le_bytes());
    rec0[end_pos + 48..end_pos + 56].copy_from_slice(&total_mft_bytes.to_le_bytes());
    rec0[end_pos + 64..end_pos + 64 + runs.len()].copy_from_slice(&runs);
    rec0[end_pos + d_len..end_pos + d_len + 4].copy_from_slice(&ATTR_END_MARKER.to_le_bytes());

    let extents = parse_mft_self_extents(&rec0).expect("Record 0 extents");
    assert_eq!(extents.real_size_bytes, total_mft_bytes);
    assert_eq!(extents.runs.len(), 2);
    assert_eq!(extents.runs[1].lcn, 60);

    // Deep 300-level directory chain must NOT stack-overflow iterative `build_treemap_from_mft`
    let mut deep_recs = vec![ParsedMftRecord {
        record_number: ROOT_DIR_FRN,
        parent_record_number: ROOT_DIR_FRN,
        name: ".".to_string(),
        is_dir: true,
        real_size: 0,
        allocated_size: 0,
    }];
    let mut parent = ROOT_DIR_FRN;
    for i in 10u64..310u64 {
        deep_recs.push(ParsedMftRecord {
            record_number: i,
            parent_record_number: parent,
            name: format!("d{i}"),
            is_dir: true,
            real_size: 0,
            allocated_size: 0,
        });
        parent = i;
    }
    deep_recs.push(ParsedMftRecord {
        record_number: 500,
        parent_record_number: parent,
        name: "leaf.bin".to_string(),
        is_dir: false,
        real_size: 1234,
        allocated_size: 4096,
    });
    let deep_tree = build_treemap_from_mft(Path::new(r"C:\"), &deep_recs, 4, 16);
    assert_eq!(deep_tree.children[0].name, "d10");
}

#[test]
fn parses_builtin_and_untrusted_winapp2_rules_cleanly() {
    let entries = parse_winapp2_ini(BUILTIN_WINAPP2_INI);
    assert!(entries.len() >= 6);
    assert!(entries.iter().any(|e| e.name.contains("Chrome Cache")));
    assert!(entries.iter().any(|e| e.name.contains("DirectX Shader")));

    // External (untrusted) Winapp2 entries MUST be downgraded to Review & default_enabled=false
    let custom_ini = r#"
[Aggressive Custom Cache *]
Section=Applications
Default=True
DetectFile=%LOCALAPPDATA%\DemoApp\app.exe
FileKey1=%LOCALAPPDATA%\DemoApp\cache|*.tmp;*.log|RECURSE
ExcludeKey1=FILE|%LOCALAPPDATA%\DemoApp\cache|keep.log
"#;
    let untrusted = parse_winapp2_ini_with_trust(custom_ini, false);
    assert_eq!(untrusted.len(), 1);
    assert_eq!(untrusted[0].risk, RiskLevel::Review);
    assert!(!untrusted[0].default_enabled);
    assert_eq!(untrusted[0].detect_files.len(), 1);
    assert_eq!(untrusted[0].exclude_keys.len(), 1);
}

proptest! {
    #[test]
    fn winapp2_parser_never_panics_on_arbitrary_input(s in ".*") {
        let _ = parse_winapp2_ini(&s);
    }

    #[test]
    fn mft_parser_never_panics_on_random_bytes(data in prop::collection::vec(any::<u8>(), 0..2048)) {
        let _ = NtfsBootSector::parse(&data);
        let _ = parse_mft_record(&data, 42);
    }

    #[test]
    fn path_normalizer_and_glob_never_panic(a in ".*", b in ".*") {
        let _ = normalize_path_for_policy(&a);
        let _ = glob_match_ci(&a, &b);
    }
}
