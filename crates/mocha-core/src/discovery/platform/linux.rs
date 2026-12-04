use std::path::PathBuf;

use crate::error::MochaError;

pub(crate) fn enumerate_java_processes() -> Result<Vec<u32>, MochaError> {
    let mut pids = Vec::new();

    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };

        let executable_is_java = std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .and_then(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_string)
            })
            .is_some_and(|name| name.starts_with("java"));
        let comm_is_java = std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .is_ok_and(|comm| comm.trim() == "java");

        if executable_is_java || comm_is_java {
            pids.push(pid);
        }
    }

    Ok(pids)
}

pub(crate) fn process_executable(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}
