//! Process memory sampling for benchmarks (peak resident / private bytes).

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct MemorySample {
    /// Peak working set (Windows) / max RSS (Unix), bytes.
    pub peak_resident_bytes: u64,
    /// Current private bytes (Windows PagefileUsage) / current RSS (Linux), bytes.
    pub current_private_bytes: u64,
    pub method: &'static str,
}

#[cfg(windows)]
pub fn sample() -> MemorySample {
    use windows_sys::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let mut c: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: valid pseudo-handle and correctly sized out-struct.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    MemorySample {
        peak_resident_bytes: c.PeakWorkingSetSize as u64,
        current_private_bytes: c.PagefileUsage as u64,
        method: "K32GetProcessMemoryInfo (PeakWorkingSetSize, PagefileUsage)",
    }
}

#[cfg(unix)]
pub fn sample() -> MemorySample {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: getrusage writes into the provided struct.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    let peak = if cfg!(target_os = "macos") { ru.ru_maxrss as u64 } else { ru.ru_maxrss as u64 * 1024 };
    MemorySample { peak_resident_bytes: peak, current_private_bytes: 0, method: "getrusage ru_maxrss" }
}
