#![forbid(unsafe_code)]
//! `kugua-domain`: OS-agnostic domain logic, safety invariants, rule parsers,
//! AI shadow-process lineage & scoring, memory/EcoQoS policies, NTFS MFT binary parser,
//! and crash-safe audit journal for KuguaGC by uuei.

pub mod audit;
pub mod config;
pub mod disk;
pub mod governor;
pub mod i18n;
pub mod lineage;
pub mod memory;
pub mod mft_parser;
pub mod rules;
pub mod safety;
pub mod types;
pub mod update;

pub const APP_NAME: &str = "KuguaGC";
pub const APP_AUTHOR: &str = "uuei";
pub const SERVICE_NAME: &str = "KuguaGCService";
pub const NAMED_PIPE_PATH: &str = r"\\.\pipe\kugua-gc-ipc";
pub const CLI_BIN_NAME: &str = "kugua-gc";
