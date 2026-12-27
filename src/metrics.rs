use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct MemorySnapshot {
    pub working_set_mb: u64,
    pub private_mb: u64,
    pub process_count: usize,
}

#[cfg(windows)]
pub fn measure_process_tree() -> MemorySnapshot {
    use std::collections::{HashMap, HashSet};
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
    };

    let root_pid = std::process::id();
    let mut children_map: HashMap<u32, Vec<u32>> = HashMap::new();

    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return MemorySnapshot {
                working_set_mb: 0,
                private_mb: 0,
                process_count: 1,
            };
        }

        let mut entry: PROCESSENTRY32W = zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;

        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                children_map
                    .entry(entry.th32ParentProcessID)
                    .or_default()
                    .push(entry.th32ProcessID);
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }

    // BFS from our own PID to collect all WebView2 child/descendant processes.
    let mut tree_pids = HashSet::new();
    let mut stack = vec![root_pid];
    while let Some(pid) = stack.pop() {
        if tree_pids.insert(pid) {
            if let Some(kids) = children_map.get(&pid) {
                for &k in kids {
                    stack.push(k);
                }
            }
        }
    }

    let mut total_ws: u64 = 0;
    let mut total_private: u64 = 0;

    for &pid in &tree_pids {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
            if !handle.is_null() {
                let mut pmc: PROCESS_MEMORY_COUNTERS_EX = zeroed();
                pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
                let ok = K32GetProcessMemoryInfo(
                    handle,
                    &mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX as *mut _,
                    size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                );
                if ok != 0 {
                    total_ws += pmc.WorkingSetSize as u64;
                    total_private += pmc.PrivateUsage as u64;
                }
                CloseHandle(handle);
            }
        }
    }

    MemorySnapshot {
        working_set_mb: total_ws / (1024 * 1024),
        private_mb: total_private / (1024 * 1024),
        process_count: tree_pids.len(),
    }
}

#[cfg(not(windows))]
pub fn measure_process_tree() -> MemorySnapshot {
    MemorySnapshot {
        working_set_mb: 0,
        private_mb: 0,
        process_count: 1,
    }
}
