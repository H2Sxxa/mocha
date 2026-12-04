use std::{ffi::OsString, path::PathBuf};

pub struct AgentReport {
    pub applied: Vec<String>,
    pub message: String,
}

pub struct AgentOptions {
    pub control: String,
    pub plugins: Vec<PathBuf>,
}

pub fn parse_options(options: &str) -> Result<AgentOptions, String> {
    let mut control = None;
    let mut plugins = Vec::new();

    for part in options.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some(value) = option_value(part, "control") {
            if control.replace(value.to_string()).is_some() {
                return Err("control endpoint was specified more than once".to_string());
            }
        } else if let Some(value) = option_value(part, "plugin") {
            for path in std::env::split_paths(&OsString::from(value)) {
                if !path.as_os_str().is_empty() && !plugins.contains(&path) {
                    plugins.push(path);
                }
            }
        } else {
            return Err(format!(
                "unknown agent option `{part}`; expected control=<endpoint> or plugin=<path>"
            ));
        }
    }

    let control = control.ok_or_else(|| {
        "expected control=<tcp://host:port/token>[,plugin=<dll-or-directory>]".to_string()
    })?;
    Ok(AgentOptions { control, plugins })
}

fn option_value<'a>(part: &'a str, key: &str) -> Option<&'a str> {
    part.strip_prefix(key)
        .and_then(|rest| rest.strip_prefix('=').or_else(|| rest.strip_prefix(':')))
        .map(str::trim)
        .filter(|value| !value.is_empty())
}
