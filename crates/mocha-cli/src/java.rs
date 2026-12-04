use std::path::{Path, PathBuf};

pub(crate) fn resolve(explicit: Option<&Path>, jcmd: Option<&Path>) -> PathBuf {
    if let Some(java) = explicit {
        return java.to_path_buf();
    }
    if let Some(jcmd) = jcmd {
        return jcmd.with_file_name(java_executable());
    }
    if let Some(home) = std::env::var_os("JAVA_HOME") {
        let candidate = PathBuf::from(home).join("bin").join(java_executable());
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(java_executable())
}

fn java_executable() -> &'static str {
    #[cfg(windows)]
    {
        "java.exe"
    }
    #[cfg(not(windows))]
    {
        "java"
    }
}
