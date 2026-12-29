pub mod disk;
pub mod etw;
pub mod gpu;
pub mod handles;
pub mod memory;
pub mod pipe;
pub mod process;
pub mod service;
pub mod update;

use kugua_domain::types::{
    DiskTreemapNode, EcoQoSAction, EcoQoSOriginalState, FileLockHolder, MemoryAreas,
    MemorySnapshot, ProcessIdentity, ProcessInfo, StorageSenseItem, SystemHal,
};
use std::path::Path;

#[derive(Debug, Default)]
pub struct WindowsSystemHal {
    elevated: bool,
}

impl WindowsSystemHal {
    pub fn new() -> Self {
        let elevated = handles::is_current_process_elevated();
        if elevated {
            // Least-privilege: enable only memory-list & quota privileges (NOT permanent SeDebugPrivilege).
            let _ = handles::enable_privilege("SeProfileSingleProcessPrivilege");
            let _ = handles::enable_privilege("SeIncreaseQuotaPrivilege");
        }
        Self { elevated }
    }
}

impl SystemHal for WindowsSystemHal {
    fn is_elevated(&self) -> bool {
        self.elevated
    }

    fn current_pid(&self) -> u32 {
        std::process::id()
    }

    fn query_memory(&self) -> anyhow::Result<MemorySnapshot> {
        memory::query_memory_snapshot()
    }

    fn list_processes(&self) -> anyhow::Result<Vec<ProcessInfo>> {
        let vram_map = gpu::query_per_pid_vram_map();
        process::enumerate_processes(&vram_map)
    }

    fn query_process_identity(&self, pid: u32) -> anyhow::Result<Option<ProcessIdentity>> {
        process::query_process_identity(pid)
    }

    fn foreground_pid(&self) -> Option<u32> {
        process::get_foreground_pid()
    }

    fn trim_process_working_set(&self, identity: &ProcessIdentity) -> anyhow::Result<u64> {
        memory::trim_process_working_set(identity)
    }

    fn purge_system_memory(&self, areas: MemoryAreas) -> anyhow::Result<()> {
        memory::purge_system_memory(areas)
    }

    fn set_process_eco_qos(
        &self,
        identity: &ProcessIdentity,
        action: EcoQoSAction,
    ) -> anyhow::Result<EcoQoSOriginalState> {
        process::set_process_eco_qos(identity, action)
    }

    fn suspend_process(&self, identity: &ProcessIdentity) -> anyhow::Result<()> {
        process::suspend_or_resume_process(identity, true)
    }

    fn resume_process(&self, identity: &ProcessIdentity) -> anyhow::Result<()> {
        process::suspend_or_resume_process(identity, false)
    }

    fn terminate_process(
        &self,
        identity: &ProcessIdentity,
        graceful_first: bool,
        grace_wait_ms: u64,
    ) -> anyhow::Result<()> {
        process::terminate_process_verified(identity, graceful_first, grace_wait_ms)
    }

    fn is_reparse_or_symlink(&self, path: &Path) -> anyhow::Result<bool> {
        disk::is_reparse_or_symlink(path)
    }

    fn canonicalize_final_path(&self, path: &Path) -> anyhow::Result<Option<std::path::PathBuf>> {
        disk::canonicalize_final_path(path)
    }

    fn move_to_recycle_bin(&self, path: &Path) -> anyhow::Result<()> {
        disk::move_to_recycle_bin(path)
    }

    fn permanent_delete(&self, path: &Path) -> anyhow::Result<()> {
        disk::permanent_delete_safe(path)
    }

    fn find_file_locks(&self, path: &Path) -> anyhow::Result<Vec<FileLockHolder>> {
        disk::find_file_locks(path)
    }

    fn scan_volume_mft(&self, volume_root: &Path) -> anyhow::Result<Option<DiskTreemapNode>> {
        disk::scan_volume_mft_cancellable(volume_root, None)
    }

    fn scan_volume_mft_cancellable(
        &self,
        volume_root: &Path,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> anyhow::Result<Option<DiskTreemapNode>> {
        disk::scan_volume_mft_cancellable(volume_root, cancel)
    }

    fn list_local_drives(&self) -> Vec<kugua_domain::types::DriveInfo> {
        disk::list_local_drives()
    }

    fn list_storage_sense_handlers(&self) -> anyhow::Result<Vec<StorageSenseItem>> {
        disk::list_storage_sense_handlers()
    }

    fn run_storage_sense_handler(&self, handler_id: &str) -> anyhow::Result<u64> {
        disk::run_storage_sense_handler(handler_id)
    }

    fn query_total_gpu_vram_used(&self) -> u64 {
        gpu::query_total_vram_used()
    }

    fn ensure_secure_service_data_dir(&self, dir: &Path) -> anyhow::Result<()> {
        handles::ensure_secure_service_data_dir(dir)
    }
}
