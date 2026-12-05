//! Process-tree memory sampling: the shell process plus every descendant
//! (WebView2 browser, renderer, GPU and utility processes on Windows).

use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Debug, Serialize)]
pub struct ProcMem {
    pub pid: u32,
    pub name: String,
    pub private_bytes: u64,
    pub working_set_bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct TreeMem {
    pub method: &'static str,
    pub total_private_bytes: u64,
    pub total_working_set_bytes: u64,
    pub processes: Vec<ProcMem>,
}

pub fn process_tree() -> TreeMem {
    let Ok(mut sys) = System::new() else {
        return TreeMem {
            method: "unavailable",
            total_private_bytes: 0,
            total_working_set_bytes: 0,
            processes: vec![],
        };
    };
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_memory(),
    );
    let root = Pid::from_u32(std::process::id());
    let mut members = vec![root];
    let mut changed = true;
    while changed {
        changed = false;
        for (pid, p) in sys.processes() {
            // A snapshot can contain an older process whose former parent's PID has been reused.
            if let Some(parent) = p.parent()
                && members.contains(&parent)
                && !members.contains(pid)
                && sys.process(parent).is_some_and(|parent| parent.start_time() <= p.start_time())
            {
                members.push(*pid);
                changed = true;
            }
        }
    }
    let mut processes = Vec::new();
    for pid in members {
        if let Some(p) = sys.process(pid) {
            let (private, ws) = private_and_ws(pid.as_u32()).unwrap_or((0, p.memory()));
            processes.push(ProcMem {
                pid: pid.as_u32(),
                name: p.name().to_string_lossy().into_owned(),
                private_bytes: private,
                working_set_bytes: ws,
            });
        }
    }
    TreeMem {
        method: if cfg!(windows) {
            "K32GetProcessMemoryInfo PrivateUsage/WorkingSetSize over the process tree"
        } else {
            "sysinfo resident memory over the process tree"
        },
        total_private_bytes: processes.iter().map(|p| p.private_bytes).sum(),
        total_working_set_bytes: processes.iter().map(|p| p.working_set_bytes).sum(),
        processes,
    }
}

#[cfg(windows)]
fn private_and_ws(pid: u32) -> Option<(u64, u64)> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX},
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };
    // SAFETY: plain Win32 calls with a correctly sized out-struct; handle closed below.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut c: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = K32GetProcessMemoryInfo(h, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb);
        CloseHandle(h);
        (ok != 0).then_some((c.PrivateUsage as u64, c.WorkingSetSize as u64))
    }
}

#[cfg(not(windows))]
fn private_and_ws(_pid: u32) -> Option<(u64, u64)> {
    None
}
