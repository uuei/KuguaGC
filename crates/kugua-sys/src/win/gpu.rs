//! Hardened singleton NVIDIA NVML loader for tracking local LLM / ComfyUI GPU VRAM per PID.
//! - Loads strictly via `LoadLibraryExW(..., LOAD_LIBRARY_SEARCH_SYSTEM32)` to defeat DLL hijacking LPE!
//! - Initializes once in a `OnceLock` singleton with RAII `nvmlShutdown` on Drop and a 3s TTL cache
//!   (eliminates repeated LoadLibrary/nvmlInit overhead and GPU D3 wakeups).
//! - Properly resizes & retries on `NVML_ERROR_INSUFFICIENT_SIZE`, supports `_v2` fallback, skips `pid == 0`.

use crate::win::handles::{to_wide_null, OwnedHModule};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

type NvmlReturn = u32;
type NvmlDevice = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct NvmlProcessInfoV2 {
    pid: u32,
    used_gpu_memory: u64,
    gpu_instance_id: u32,
    compute_instance_id: u32,
}

#[repr(C)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

type NvmlInitFn = unsafe extern "C" fn() -> NvmlReturn;
type NvmlShutdownFn = unsafe extern "C" fn() -> NvmlReturn;
type NvmlDeviceGetCountFn = unsafe extern "C" fn(*mut u32) -> NvmlReturn;
type NvmlDeviceGetHandleByIndexFn = unsafe extern "C" fn(u32, *mut NvmlDevice) -> NvmlReturn;
type NvmlDeviceGetMemoryInfoFn = unsafe extern "C" fn(NvmlDevice, *mut NvmlMemory) -> NvmlReturn;
type NvmlDeviceGetProcsFn =
    unsafe extern "C" fn(NvmlDevice, *mut u32, *mut NvmlProcessInfoV2) -> NvmlReturn;

const NVML_SUCCESS: NvmlReturn = 0;
const NVML_ERROR_INSUFFICIENT_SIZE: NvmlReturn = 7;
const CACHE_TTL: Duration = Duration::from_secs(3);

struct NvmlClient {
    _lib: OwnedHModule,
    shutdown: NvmlShutdownFn,
    device_count: NvmlDeviceGetCountFn,
    device_handle: NvmlDeviceGetHandleByIndexFn,
    device_memory: Option<NvmlDeviceGetMemoryInfoFn>,
    compute_procs: Option<NvmlDeviceGetProcsFn>,
    graphics_procs: Option<NvmlDeviceGetProcsFn>,
    last_pid_map: (Option<Instant>, HashMap<u32, u64>),
    last_total_used: (Option<Instant>, u64),
}

// SAFETY: All NVML calls are serialized behind `Mutex<NvmlClient>`.
unsafe impl Send for NvmlClient {}

impl Drop for NvmlClient {
    fn drop(&mut self) {
        // SAFETY: Always invoke nvmlShutdown before OwnedHModule frees nvml.dll.
        unsafe {
            let _ = (self.shutdown)();
        }
    }
}

static NVML_SINGLETON: OnceLock<Option<Mutex<NvmlClient>>> = OnceLock::new();

fn nvml_client() -> Option<&'static Mutex<NvmlClient>> {
    NVML_SINGLETON
        .get_or_init(|| {
            let name = to_wide_null("nvml.dll");
            // SAFETY: LOAD_LIBRARY_SEARCH_SYSTEM32 restricts search exclusively to System32,
            // completely eliminating CWD/PATH DLL hijacking in LocalSystem service context!
            let h = unsafe {
                LoadLibraryExW(name.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32)
            };
            if h.is_null() {
                return None;
            }
            let lib = OwnedHModule(h);

            // SAFETY: Resolving documented NVIDIA NVML C exports from System32\nvml.dll.
            unsafe {
                let init_raw = GetProcAddress(lib.0, c"nvmlInit_v2".as_ptr().cast())?;
                let shutdown_raw = GetProcAddress(lib.0, c"nvmlShutdown".as_ptr().cast())?;
                let count_raw = GetProcAddress(lib.0, c"nvmlDeviceGetCount_v2".as_ptr().cast())?;
                let handle_raw =
                    GetProcAddress(lib.0, c"nvmlDeviceGetHandleByIndex_v2".as_ptr().cast())?;
                let mem_raw = GetProcAddress(lib.0, c"nvmlDeviceGetMemoryInfo".as_ptr().cast());
                let compute_raw = GetProcAddress(
                    lib.0,
                    c"nvmlDeviceGetComputeRunningProcesses_v3".as_ptr().cast(),
                )
                .or_else(|| {
                    GetProcAddress(
                        lib.0,
                        c"nvmlDeviceGetComputeRunningProcesses_v2".as_ptr().cast(),
                    )
                });
                let graphics_raw = GetProcAddress(
                    lib.0,
                    c"nvmlDeviceGetGraphicsRunningProcesses_v3".as_ptr().cast(),
                )
                .or_else(|| {
                    GetProcAddress(
                        lib.0,
                        c"nvmlDeviceGetGraphicsRunningProcesses_v2".as_ptr().cast(),
                    )
                });

                type RawFarProc = unsafe extern "system" fn() -> isize;
                let init = core::mem::transmute::<RawFarProc, NvmlInitFn>(init_raw);
                if init() != NVML_SUCCESS {
                    return None;
                }

                Some(Mutex::new(NvmlClient {
                    _lib: lib,
                    shutdown: core::mem::transmute::<RawFarProc, NvmlShutdownFn>(shutdown_raw),
                    device_count: core::mem::transmute::<RawFarProc, NvmlDeviceGetCountFn>(
                        count_raw,
                    ),
                    device_handle: core::mem::transmute::<RawFarProc, NvmlDeviceGetHandleByIndexFn>(
                        handle_raw,
                    ),
                    device_memory: mem_raw
                        .map(|f| core::mem::transmute::<RawFarProc, NvmlDeviceGetMemoryInfoFn>(f)),
                    compute_procs: compute_raw
                        .map(|f| core::mem::transmute::<RawFarProc, NvmlDeviceGetProcsFn>(f)),
                    graphics_procs: graphics_raw
                        .map(|f| core::mem::transmute::<RawFarProc, NvmlDeviceGetProcsFn>(f)),
                    last_pid_map: (None, HashMap::new()),
                    last_total_used: (None, 0),
                }))
            }
        })
        .as_ref()
}

pub fn query_per_pid_vram_map() -> HashMap<u32, u64> {
    let Some(lock) = nvml_client() else {
        return HashMap::new();
    };
    let Ok(mut client) = lock.lock() else {
        return HashMap::new();
    };
    let now = Instant::now();
    if let (Some(ts), ref cached) = client.last_pid_map {
        if now.saturating_duration_since(ts) < CACHE_TTL {
            return cached.clone();
        }
    }

    let mut map: HashMap<u32, u64> = HashMap::new();
    let mut dev_count: u32 = 0;
    // SAFETY: Serialized NVML call inside Mutex with initialized session.
    if unsafe { (client.device_count)(&mut dev_count) } == NVML_SUCCESS {
        for idx in 0..dev_count {
            let mut dev: NvmlDevice = ptr::null_mut();
            if unsafe { (client.device_handle)(idx, &mut dev) } != NVML_SUCCESS || dev.is_null() {
                continue;
            }
            let mut dev_pid_max: HashMap<u32, u64> = HashMap::new();
            for fn_opt in [client.compute_procs, client.graphics_procs] {
                let Some(f) = fn_opt else { continue };
                let mut count: u32 = 64;
                let mut infos = vec![
                    NvmlProcessInfoV2 {
                        pid: 0,
                        used_gpu_memory: 0,
                        gpu_instance_id: 0,
                        compute_instance_id: 0,
                    };
                    count as usize
                ];
                let mut rc = unsafe { f(dev, &mut count, infos.as_mut_ptr()) };
                if rc == NVML_ERROR_INSUFFICIENT_SIZE && count > 0 {
                    let cap = (count as usize).min(1024);
                    infos.resize(
                        cap,
                        NvmlProcessInfoV2 {
                            pid: 0,
                            used_gpu_memory: 0,
                            gpu_instance_id: 0,
                            compute_instance_id: 0,
                        },
                    );
                    count = cap as u32;
                    rc = unsafe { f(dev, &mut count, infos.as_mut_ptr()) };
                }
                if rc == NVML_SUCCESS {
                    let valid = (count as usize).min(infos.len());
                    for info in &infos[..valid] {
                        if info.pid == 0 || info.used_gpu_memory == u64::MAX {
                            continue;
                        }
                        // Avoid double-counting a dual compute+graphics context on the same GPU
                        let entry = dev_pid_max.entry(info.pid).or_insert(0);
                        *entry = (*entry).max(info.used_gpu_memory);
                    }
                }
            }
            for (pid, mem) in dev_pid_max {
                let total = map.entry(pid).or_insert(0);
                *total = total.saturating_add(mem);
            }
        }
    }

    client.last_pid_map = (Some(now), map.clone());
    map
}

pub fn query_total_vram_used() -> u64 {
    let Some(lock) = nvml_client() else {
        return 0;
    };
    let Ok(mut client) = lock.lock() else {
        return 0;
    };
    let now = Instant::now();
    if let (Some(ts), cached) = client.last_total_used {
        if now.saturating_duration_since(ts) < CACHE_TTL {
            return cached;
        }
    }

    let Some(mem_fn) = client.device_memory else {
        return 0;
    };
    let mut total_used = 0u64;
    let mut dev_count: u32 = 0;
    if unsafe { (client.device_count)(&mut dev_count) } == NVML_SUCCESS {
        for idx in 0..dev_count {
            let mut dev: NvmlDevice = ptr::null_mut();
            if unsafe { (client.device_handle)(idx, &mut dev) } == NVML_SUCCESS && !dev.is_null() {
                let mut mem = NvmlMemory {
                    total: 0,
                    free: 0,
                    used: 0,
                };
                if unsafe { mem_fn(dev, &mut mem) } == NVML_SUCCESS {
                    total_used = total_used.saturating_add(mem.used);
                }
            }
        }
    }

    client.last_total_used = (Some(now), total_used);
    total_used
}
