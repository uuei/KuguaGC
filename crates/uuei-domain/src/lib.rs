#![forbid(unsafe_code)]
//! `uuei-domain`: OS-agnostic domain logic, safety invariants, rule parsers,
//! AI shadow-process lineage & scoring, memory/EcoQoS policies, NTFS MFT binary parser,
//! and crash-safe audit journal for UueiPulse by uuei.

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

pub const APP_NAME: &str = "UueiPulse";
pub const APP_AUTHOR: &str = "uuei";
pub const SERVICE_NAME: &str = "UueiPulseService";
pub const NAMED_PIPE_PATH: &str = r"\\.\pipe\uuei-pulse-ipc";
pub const CLI_BIN_NAME: &str = "uuei-pulse";
