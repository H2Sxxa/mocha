use std::{ffi::OsString, path::PathBuf};

pub struct AgentOptions {
    pub control: Option<String>,
    pub patch: Option<PathBuf>,
    pub plugins: Vec<PathBuf>,
}

pub fn parse_options(options: &str) -> Result<AgentOptions, String> {
    let mut control = None;
    let mut patch = None;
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
        } else if let Some(value) = option_value(part, "patch") {
            if patch.replace(PathBuf::from(value)).is_some() {
                return Err("patch path was specified more than once".to_string());
            }
        } else if let Some(value) = option_value(part, "plugin") {
            for path in std::env::split_paths(&OsString::from(value)) {
                if !path.as_os_str().is_empty() && !plugins.contains(&path) {
                    plugins.push(path);
                }
            }
        } else {
            return Err(format!(
                "unknown agent option `{part}`; expected control=<endpoint>, patch=<path>, or plugin=<path>"
            ));
        }
    }

    if control.is_some() && patch.is_some() {
        return Err("cannot specify both `control` and `patch` agent options".to_string());
    }
    if control.is_none() && patch.is_none() && plugins.is_empty() {
        return Err(
            "expected at least one of control=<endpoint>, patch=<path>, or plugin=<dll-or-directory>"
                .to_string(),
        );
    }

    Ok(AgentOptions {
        control,
        patch,
        plugins,
    })
}

fn option_value<'a>(part: &'a str, key: &str) -> Option<&'a str> {
    part.strip_prefix(key)
        .and_then(|rest| rest.strip_prefix('=').or_else(|| rest.strip_prefix(':')))
        .map(str::trim)
        .filter(|value| !value.is_empty())
}
