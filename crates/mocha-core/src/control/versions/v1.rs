use std::{
    io::{self, BufRead, Read, Write},
    path::PathBuf,
};

use serde::{Deserialize, Serialize};

use crate::model::PatchFile;

pub const PROTOCOL: &str = "mocha-control/v1";

const MAX_LINE: usize = 4096;
const MAX_PATH: usize = 1 << 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlResult {
    pub status: String,
    pub applied: Vec<String>,
    pub message: String,
    pub error: String,
}

impl ControlResult {
    pub fn success(applied: Vec<String>, message: String) -> Self {
        Self {
            status: "ok".to_string(),
            applied,
            message,
            error: String::new(),
        }
    }

    pub fn failure(error: impl Into<String>) -> Self {
        Self {
            status: "error".to_string(),
            applied: Vec::new(),
            message: String::new(),
            error: error.into(),
        }
    }

    pub fn is_success(&self) -> bool {
        self.status == "ok"
    }

    pub fn non_empty_message(&self) -> Option<&str> {
        (!self.message.is_empty()).then_some(self.message.as_str())
    }

    pub fn non_empty_error(&self) -> Option<&str> {
        (!self.error.is_empty()).then_some(self.error.as_str())
    }
}

pub fn write_handshake(writer: &mut impl Write, token: &str) -> io::Result<()> {
    writeln!(writer, "{PROTOCOL} {token}")?;
    writer.flush()
}

pub fn read_handshake(reader: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    let read = reader.read_line(&mut line)?;
    if read == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "control handshake is missing",
        ));
    }
    if line.len() > MAX_LINE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "control handshake is too long",
        ));
    }
    let line = line.trim_end_matches(['\r', '\n']);
    let (protocol, token) = line
        .split_once(' ')
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid handshake"))?;
    if protocol != PROTOCOL {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported control protocol `{protocol}`"),
        ));
    }
    Ok(token.to_string())
}

pub fn write_package(writer: &mut impl Write, files: &[PatchFile]) -> io::Result<()> {
    writer.write_all(&(files.len() as u32).to_be_bytes())?;
    for file in files {
        let path = file.relative.to_string_lossy();
        let path = path.as_bytes();
        if path.len() > MAX_PATH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "patch file path is too long",
            ));
        }
        writer.write_all(&(path.len() as u32).to_be_bytes())?;
        writer.write_all(path)?;
        writer.write_all(&(file.bytes.len() as u64).to_be_bytes())?;
        writer.write_all(&file.bytes)?;
    }
    writer.flush()
}

pub fn read_package(reader: &mut impl Read) -> io::Result<Vec<PatchFile>> {
    let count = read_u32(reader)? as usize;
    let mut files = Vec::with_capacity(count);
    for _ in 0..count {
        let path_len = read_u32(reader)? as usize;
        if path_len == 0 || path_len > MAX_PATH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid patch file path length",
            ));
        }
        let mut path = vec![0u8; path_len];
        reader.read_exact(&mut path)?;
        let path = String::from_utf8(path).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("patch file path is not UTF-8: {error}"),
            )
        })?;
        let relative = validate_relative(PathBuf::from(path))?;

        let data_len = read_u64(reader)?;
        let data_len = usize::try_from(data_len)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "patch file is too large"))?;
        let mut bytes = vec![0u8; data_len];
        reader.read_exact(&mut bytes)?;
        files.push(PatchFile {
            relative,
            bytes: bytes.into(),
        });
    }
    Ok(files)
}

pub fn write_result(writer: &mut impl Write, result: &ControlResult) -> io::Result<()> {
    let bytes = serde_json::to_vec(result)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    writer.write_all(&(bytes.len() as u32).to_be_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

pub fn read_result(reader: &mut impl Read) -> io::Result<ControlResult> {
    let len = read_u32(reader)? as usize;
    let mut bytes = vec![0u8; len];
    reader.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))
}

fn validate_relative(path: PathBuf) -> io::Result<PathBuf> {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "patch file path must be relative",
        ));
    }
    if path.components().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "patch file path must not escape the package directory",
        ));
    }
    Ok(path)
}

fn read_u32(reader: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0u8; 4];
    reader.read_exact(&mut bytes)?;
    Ok(u32::from_be_bytes(bytes))
}

fn read_u64(reader: &mut impl Read) -> io::Result<u64> {
    let mut bytes = [0u8; 8];
    reader.read_exact(&mut bytes)?;
    Ok(u64::from_be_bytes(bytes))
}
