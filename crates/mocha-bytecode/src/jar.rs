use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    path::Path,
};

use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use thiserror::Error;

use crate::{BuildError, ClassBuilder};

const LOCAL_FILE_HEADER_SIG: u32 = 0x0403_4b50;
const CENTRAL_DIR_HEADER_SIG: u32 = 0x0201_4b50;
const END_OF_CENTRAL_DIR_SIG: u32 = 0x0605_4b50;
const METHOD_STORE: u16 = 0;
const METHOD_DEFLATE: u16 = 8;
const MANIFEST_PATH: &str = "META-INF/MANIFEST.MF";
const VERSIONS_PREFIX: &str = "META-INF/versions/";

/// Errors produced when reading, transforming, or writing a `.jar` archive.
#[derive(Debug, Error)]
pub enum JarError {
    #[error("failed to build classfile: {0}")]
    Build(#[from] BuildError),
    #[error("failed to build classfile `{class}`: {source}")]
    BuildClass {
        class: String,
        #[source]
        source: BuildError,
    },
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("invalid JAR/ZIP archive: {0}")]
    InvalidArchive(String),
    #[error(
        "unsupported ZIP compression method {0} on entry `{1}` (use uncompressed/stored JAR entries)"
    )]
    UnsupportedCompression(u16, String),
    #[error("class transform failed for `{class}`: {message}")]
    Transform { class: String, message: String },
}

/// ZIP compression method for an entry in a `.jar` archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompressionMethod {
    /// Uncompressed ZIP Store (`method = 0`).
    #[default]
    Stored,
    /// Raw Deflate compression (`method = 8`), automatically falling back to
    /// [`Self::Stored`] if compression does not shrink the entry.
    Deflated,
}

#[derive(Debug, Clone)]
struct JarEntry {
    bytes: Vec<u8>,
    compression: CompressionMethod,
}

/// Pure-Rust builder and offline patcher for standard JVM `.jar` archives.
///
/// Writes deterministic `.jar` files (supporting both ZIP Store and Deflate
/// compression per entry) compatible with `java -jar`, `java -cp`, and
/// `javac -cp` across JDK 8–25 without requiring `jar` or `javac` on the host
/// machine.
#[derive(Debug, Clone, Default)]
pub struct JarBuilder {
    entries: BTreeMap<String, JarEntry>,
    manifest_attrs: BTreeMap<String, String>,
}

impl JarBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses an existing `.jar` archive (Stored or Deflated entries) from memory.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, JarError> {
        let entries = read_zip_entries(bytes)?;
        Ok(Self {
            entries,
            manifest_attrs: BTreeMap::new(),
        })
    }

    /// Reads an existing `.jar` archive from disk.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, JarError> {
        let bytes = fs::read(path)?;
        Self::from_bytes(&bytes)
    }

    /// Sets `Main-Class` in `META-INF/MANIFEST.MF` (accepts both `a/b/Main` and `a.b.Main`).
    pub fn main_class(mut self, class: impl AsRef<str>) -> Self {
        self.manifest_attrs
            .insert("Main-Class".to_string(), class.as_ref().replace('/', "."));
        self
    }

    /// Adds or overrides an attribute in `META-INF/MANIFEST.MF`.
    pub fn manifest_attr(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.manifest_attrs.insert(key.into(), value.into());
        self
    }

    /// Marks this JAR as a Multi-Release JAR (`Multi-Release: true` in `META-INF/MANIFEST.MF`).
    pub fn multi_release(self) -> Self {
        self.manifest_attr("Multi-Release", "true")
    }

    /// Inserts or replaces an arbitrary archive entry (forward-slash relative path)
    /// using [`CompressionMethod::Stored`].
    pub fn add_entry(self, path: impl Into<String>, bytes: Vec<u8>) -> Self {
        self.add_entry_with_compression(path, bytes, CompressionMethod::Stored)
    }

    /// Inserts or replaces an arbitrary archive entry using [`CompressionMethod::Deflated`].
    pub fn add_entry_deflated(self, path: impl Into<String>, bytes: Vec<u8>) -> Self {
        self.add_entry_with_compression(path, bytes, CompressionMethod::Deflated)
    }

    /// Inserts or replaces an arbitrary archive entry with an explicit [`CompressionMethod`].
    ///
    /// When `path` is `META-INF/MANIFEST.MF` and the archive already contains a manifest
    /// with non-default attributes, the incoming manifest's attributes are merged on top
    /// of the existing manifest (incoming attributes win on conflict) instead of silently
    /// discarding previously generated attributes.
    pub fn add_entry_with_compression(
        mut self,
        path: impl Into<String>,
        bytes: Vec<u8>,
        compression: CompressionMethod,
    ) -> Self {
        let normalized = path.into().replace('\\', "/");
        if normalized == MANIFEST_PATH {
            return self.merge_manifest_entry(bytes, compression);
        }
        self.entries
            .insert(normalized, JarEntry { bytes, compression });
        self
    }

    fn merge_manifest_entry(mut self, bytes: Vec<u8>, compression: CompressionMethod) -> Self {
        let merged_bytes = match self.entries.get(MANIFEST_PATH) {
            Some(existing) => match (
                ParsedManifest::parse(&existing.bytes),
                ParsedManifest::parse(&bytes),
            ) {
                (Some(mut base), Some(incoming)) if !base.is_minimal_default() => {
                    base.merge_from(incoming);
                    base.render()
                }
                _ => bytes,
            },
            None => bytes,
        };
        self.entries.insert(
            MANIFEST_PATH.to_string(),
            JarEntry {
                bytes: merged_bytes,
                compression,
            },
        );
        self
    }

    /// Returns `true` if the archive contains any Multi-Release versioned entry
    /// under `META-INF/versions/`.
    pub fn has_versioned_entries(&self) -> bool {
        self.entries
            .keys()
            .any(|path| path.starts_with(VERSIONS_PREFIX) && !path.ends_with('/'))
    }

    /// Compiles a [`ClassBuilder`] and inserts it at `<internal_name>.class`.
    pub fn add_class(mut self, class: ClassBuilder) -> Result<Self, JarError> {
        let internal_name = class.name().replace('.', "/");
        let bytes = class.build().map_err(|source| JarError::BuildClass {
            class: internal_name.clone(),
            source,
        })?;
        self.entries.insert(
            format!("{internal_name}.class"),
            JarEntry {
                bytes,
                compression: CompressionMethod::Stored,
            },
        );
        Ok(self)
    }

    /// Compiles a [`ClassBuilder`] and inserts it into a Multi-Release JAR entry at
    /// `META-INF/versions/<java_version>/<internal_name>.class`, automatically setting
    /// `Multi-Release: true` in `META-INF/MANIFEST.MF`.
    pub fn add_versioned_class(
        mut self,
        java_version: u16,
        class: ClassBuilder,
    ) -> Result<Self, JarError> {
        let internal_name = class.name().replace('.', "/");
        let bytes = class.build().map_err(|source| JarError::BuildClass {
            class: internal_name.clone(),
            source,
        })?;
        self = self.multi_release();
        self.entries.insert(
            format!("META-INF/versions/{java_version}/{internal_name}.class"),
            JarEntry {
                bytes,
                compression: CompressionMethod::Stored,
            },
        );
        Ok(self)
    }

    /// Inserts raw `.class` bytes into a Multi-Release JAR entry at
    /// `META-INF/versions/<java_version>/<internal_name>.class`, automatically setting
    /// `Multi-Release: true` in `META-INF/MANIFEST.MF`.
    pub fn add_versioned_class_bytes(
        mut self,
        java_version: u16,
        internal_name: &str,
        bytes: Vec<u8>,
    ) -> Self {
        let path = format!(
            "META-INF/versions/{java_version}/{}.class",
            internal_name.replace('.', "/")
        );
        self = self.multi_release();
        self.entries.insert(
            path,
            JarEntry {
                bytes,
                compression: CompressionMethod::Stored,
            },
        );
        self
    }

    /// Inserts raw `.class` bytes at `<internal_name>.class`.
    pub fn add_class_bytes(mut self, internal_name: &str, bytes: Vec<u8>) -> Self {
        let path = format!("{}.class", internal_name.replace('.', "/"));
        self.entries.insert(
            path,
            JarEntry {
                bytes,
                compression: CompressionMethod::Stored,
            },
        );
        self
    }

    /// Returns the raw bytes of an entry if present.
    pub fn entry(&self, path: &str) -> Option<&[u8]> {
        self.entries.get(path).map(|entry| entry.bytes.as_slice())
    }

    /// Iterates over all `(path, bytes)` entries in deterministic sorted order.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.entries
            .iter()
            .map(|(path, entry)| (path.as_str(), entry.bytes.as_slice()))
    }

    /// Visits every `.class` entry in the archive, replacing entries for which
    /// `transform` returns `Ok(Some(new_bytes))`. Returns the number of
    /// modified classes.
    pub fn transform_classes<F>(&mut self, mut transform: F) -> Result<usize, JarError>
    where
        F: FnMut(&str, &[u8]) -> Result<Option<Vec<u8>>, String>,
    {
        let class_paths = self
            .entries
            .keys()
            .filter(|path| path.ends_with(".class"))
            .cloned()
            .collect::<Vec<_>>();
        let mut modified = 0usize;
        for path in class_paths {
            let internal_name = path.trim_end_matches(".class");
            let current = self.entries.get(&path).expect("key came from map");
            let compression = current.compression;
            match transform(internal_name, &current.bytes) {
                Ok(Some(updated)) => {
                    self.entries.insert(
                        path,
                        JarEntry {
                            bytes: updated,
                            compression,
                        },
                    );
                    modified += 1;
                }
                Ok(None) => {}
                Err(message) => {
                    return Err(JarError::Transform {
                        class: internal_name.to_string(),
                        message,
                    });
                }
            }
        }
        Ok(modified)
    }

    /// Serializes the archive into standard `.jar` bytes.
    pub fn build_bytes(&self) -> Result<Vec<u8>, JarError> {
        let mut final_entries = self.entries.clone();
        let needs_multi_release = self.has_versioned_entries();
        let existing_manifest = final_entries
            .get(MANIFEST_PATH)
            .map(|entry| entry.bytes.as_slice());
        let existing_has_multi_release = existing_manifest
            .and_then(ParsedManifest::parse)
            .is_some_and(|manifest| {
                manifest
                    .get_attr("Multi-Release")
                    .is_some_and(|value| value.eq_ignore_ascii_case("true"))
            });

        let must_write_manifest = existing_manifest.is_none()
            || !self.manifest_attrs.is_empty()
            || (needs_multi_release && !existing_has_multi_release);

        if must_write_manifest {
            let mut manifest = existing_manifest
                .and_then(ParsedManifest::parse)
                .unwrap_or_default();
            for (key, value) in &self.manifest_attrs {
                manifest.set_attr(key, value);
            }
            if needs_multi_release {
                manifest.set_attr("Multi-Release", "true");
            }
            let compression = final_entries
                .get(MANIFEST_PATH)
                .map(|entry| entry.compression)
                .unwrap_or(CompressionMethod::Stored);
            final_entries.insert(
                MANIFEST_PATH.to_string(),
                JarEntry {
                    bytes: manifest.render(),
                    compression,
                },
            );
        }
        write_zip_entries(&final_entries)
    }

    /// Writes the serialized `.jar` to `path`, creating parent directories as needed.
    pub fn write(&self, path: impl AsRef<Path>) -> Result<(), JarError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let bytes = self.build_bytes()?;
        fs::write(path, bytes)?;
        Ok(())
    }
}

fn write_zip_entries(entries: &BTreeMap<String, JarEntry>) -> Result<Vec<u8>, JarError> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    let count = u16::try_from(entries.len())
        .map_err(|_| JarError::InvalidArchive("too many entries for ZIP32".to_string()))?;

    // Place META-INF/MANIFEST.MF first per JAR specification convention.
    let mut ordered: Vec<(&String, &JarEntry)> = Vec::with_capacity(entries.len());
    if let Some((k, v)) = entries.get_key_value(MANIFEST_PATH) {
        ordered.push((k, v));
    }
    for (k, v) in entries {
        if k != MANIFEST_PATH {
            ordered.push((k, v));
        }
    }

    for (name, entry) in ordered {
        let data = &entry.bytes;
        let name_bytes = name.as_bytes();
        let name_len = u16::try_from(name_bytes.len())
            .map_err(|_| JarError::InvalidArchive(format!("entry name too long: {name}")))?;
        let uncomp_len = u32::try_from(data.len())
            .map_err(|_| JarError::InvalidArchive(format!("entry exceeds 4 GiB: {name}")))?;
        let local_offset = u32::try_from(out.len())
            .map_err(|_| JarError::InvalidArchive("archive exceeds 4 GiB".to_string()))?;
        let crc = crc32(data);

        let compressed_buf: Vec<u8>;
        let (method, payload): (u16, &[u8]) = match entry.compression {
            CompressionMethod::Stored => (METHOD_STORE, data.as_slice()),
            CompressionMethod::Deflated => {
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(data)?;
                compressed_buf = encoder.finish()?;
                if compressed_buf.len() < data.len() {
                    (METHOD_DEFLATE, compressed_buf.as_slice())
                } else {
                    (METHOD_STORE, data.as_slice())
                }
            }
        };
        let comp_len = u32::try_from(payload.len())
            .map_err(|_| JarError::InvalidArchive(format!("entry exceeds 4 GiB: {name}")))?;

        // Local file header
        out.extend_from_slice(&LOCAL_FILE_HEADER_SIG.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed: 2.0
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&comp_len.to_le_bytes());
        out.extend_from_slice(&uncomp_len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(payload);

        // Central directory header
        central.extend_from_slice(&CENTRAL_DIR_HEADER_SIG.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes()); // flags
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central.extend_from_slice(&0u16.to_le_bytes()); // mod date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&comp_len.to_le_bytes());
        central.extend_from_slice(&uncomp_len.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk number
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let cd_offset = u32::try_from(out.len())
        .map_err(|_| JarError::InvalidArchive("archive exceeds 4 GiB".to_string()))?;
    let cd_size = u32::try_from(central.len())
        .map_err(|_| JarError::InvalidArchive("central directory exceeds 4 GiB".to_string()))?;
    out.extend_from_slice(&central);

    // End of central directory record
    out.extend_from_slice(&END_OF_CENTRAL_DIR_SIG.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk number
    out.extend_from_slice(&0u16.to_le_bytes()); // start disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len

    Ok(out)
}

fn read_zip_entries(bytes: &[u8]) -> Result<BTreeMap<String, JarEntry>, JarError> {
    if bytes.len() < 22 {
        return Err(JarError::InvalidArchive(
            "file is too small to be a ZIP".to_string(),
        ));
    }
    let search_start = bytes.len().saturating_sub(22 + 65_535);
    let eocd_pos = (search_start..=bytes.len() - 22)
        .rev()
        .find(|&pos| read_u32(bytes, pos) == Some(END_OF_CENTRAL_DIR_SIG))
        .ok_or_else(|| {
            JarError::InvalidArchive("missing end-of-central-directory record".to_string())
        })?;

    let entry_count = read_u16(bytes, eocd_pos + 10)
        .ok_or_else(|| JarError::InvalidArchive("truncated EOCD".to_string()))?
        as usize;
    let cd_offset = read_u32(bytes, eocd_pos + 16)
        .ok_or_else(|| JarError::InvalidArchive("truncated EOCD".to_string()))?
        as usize;

    let mut entries = BTreeMap::new();
    let mut cursor = cd_offset;
    for _ in 0..entry_count {
        if read_u32(bytes, cursor) != Some(CENTRAL_DIR_HEADER_SIG) {
            return Err(JarError::InvalidArchive(
                "invalid central directory signature".to_string(),
            ));
        }
        let method = read_u16(bytes, cursor + 10)
            .ok_or_else(|| JarError::InvalidArchive("truncated central directory".to_string()))?;
        let comp_size = read_u32(bytes, cursor + 20)
            .ok_or_else(|| JarError::InvalidArchive("truncated central directory".to_string()))?
            as usize;
        let name_len = read_u16(bytes, cursor + 28)
            .ok_or_else(|| JarError::InvalidArchive("truncated central directory".to_string()))?
            as usize;
        let extra_len = read_u16(bytes, cursor + 30)
            .ok_or_else(|| JarError::InvalidArchive("truncated central directory".to_string()))?
            as usize;
        let comment_len = read_u16(bytes, cursor + 32)
            .ok_or_else(|| JarError::InvalidArchive("truncated central directory".to_string()))?
            as usize;
        let local_offset = read_u32(bytes, cursor + 42)
            .ok_or_else(|| JarError::InvalidArchive("truncated central directory".to_string()))?
            as usize;

        let name_start = cursor + 46;
        let name_end = name_start + name_len;
        let name_bytes = bytes
            .get(name_start..name_end)
            .ok_or_else(|| JarError::InvalidArchive("truncated entry name".to_string()))?;
        let name = std::str::from_utf8(name_bytes)
            .map_err(|_| JarError::InvalidArchive("entry name is not valid UTF-8".to_string()))?
            .to_string();

        cursor = name_end + extra_len + comment_len;

        if name.ends_with('/') {
            continue;
        }
        if method != METHOD_STORE && method != METHOD_DEFLATE {
            return Err(JarError::UnsupportedCompression(method, name));
        }
        if read_u32(bytes, local_offset) != Some(LOCAL_FILE_HEADER_SIG) {
            return Err(JarError::InvalidArchive(format!(
                "invalid local header for `{name}`"
            )));
        }
        let local_name_len = read_u16(bytes, local_offset + 26)
            .ok_or_else(|| JarError::InvalidArchive("truncated local header".to_string()))?
            as usize;
        let local_extra_len = read_u16(bytes, local_offset + 28)
            .ok_or_else(|| JarError::InvalidArchive("truncated local header".to_string()))?
            as usize;
        let data_start = local_offset + 30 + local_name_len + local_extra_len;
        let data_end = data_start + comp_size;
        let raw_data = bytes.get(data_start..data_end).ok_or_else(|| {
            JarError::InvalidArchive(format!("truncated entry data for `{name}`"))
        })?;
        let (data, compression) = if method == METHOD_DEFLATE {
            let mut decoder = DeflateDecoder::new(raw_data);
            let mut inflated = Vec::new();
            decoder.read_to_end(&mut inflated).map_err(|error| {
                JarError::InvalidArchive(format!("failed to inflate `{name}`: {error}"))
            })?;
            (inflated, CompressionMethod::Deflated)
        } else {
            (raw_data.to_vec(), CompressionMethod::Stored)
        };
        entries.insert(
            name,
            JarEntry {
                bytes: data,
                compression,
            },
        );
    }

    Ok(entries)
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice: [u8; 2] = bytes.get(offset..offset + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(slice))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(slice))
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedManifest {
    version: String,
    attrs: Vec<(String, String)>,
    extra_sections: Option<String>,
}

impl Default for ParsedManifest {
    fn default() -> Self {
        Self {
            version: "1.0".to_string(),
            attrs: Vec::new(),
            extra_sections: None,
        }
    }
}

impl ParsedManifest {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?;
        let normalized = text
            .strip_prefix('\u{feff}')
            .unwrap_or(text)
            .replace("\r\n", "\n")
            .replace('\r', "\n");

        let mut main_lines: Vec<String> = Vec::new();
        let mut rest_lines: Vec<&str> = Vec::new();
        let mut in_main = true;

        for line in normalized.split('\n') {
            if in_main {
                if line.is_empty() {
                    if !main_lines.is_empty() {
                        in_main = false;
                    }
                } else if let Some(continuation) = line.strip_prefix(' ') {
                    if let Some(last) = main_lines.last_mut() {
                        last.push_str(continuation);
                    }
                } else {
                    main_lines.push(line.to_string());
                }
            } else {
                rest_lines.push(line);
            }
        }

        let mut manifest = Self::default();
        for line in main_lines {
            let Some((raw_key, raw_value)) = line.split_once(':') else {
                continue;
            };
            let key = raw_key.trim();
            if key.is_empty() {
                continue;
            }
            manifest.set_attr(key, raw_value.trim());
        }

        let start = rest_lines.iter().position(|line| !line.is_empty());
        let end = rest_lines.iter().rposition(|line| !line.is_empty());
        if let (Some(start), Some(end)) = (start, end) {
            manifest.extra_sections = Some(rest_lines[start..=end].join("\r\n"));
        }

        Some(manifest)
    }

    fn is_minimal_default(&self) -> bool {
        self.version == "1.0" && self.attrs.is_empty() && self.extra_sections.is_none()
    }

    fn get_attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    fn set_attr(&mut self, key: &str, value: &str) {
        if key.eq_ignore_ascii_case("Manifest-Version") {
            self.version = value.to_string();
            return;
        }
        if let Some(existing) = self
            .attrs
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
        {
            existing.0 = key.to_string();
            existing.1 = value.to_string();
        } else {
            self.attrs.push((key.to_string(), value.to_string()));
        }
    }

    fn merge_from(&mut self, incoming: Self) {
        if incoming.version != "1.0" {
            self.version = incoming.version;
        }
        for (key, value) in incoming.attrs {
            self.set_attr(&key, &value);
        }
        if let Some(extra) = incoming.extra_sections {
            match &mut self.extra_sections {
                Some(existing) => {
                    existing.push_str("\r\n\r\n");
                    existing.push_str(&extra);
                }
                None => self.extra_sections = Some(extra),
            }
        }
    }

    fn render(&self) -> Vec<u8> {
        let mut out = format!("Manifest-Version: {}\r\n", self.version);
        for (key, value) in &self.attrs {
            out.push_str(key);
            out.push_str(": ");
            out.push_str(value);
            out.push_str("\r\n");
        }
        out.push_str("\r\n");
        if let Some(extra) = &self.extra_sections {
            out.push_str(extra);
            if !extra.ends_with("\r\n\r\n") {
                if extra.ends_with("\r\n") {
                    out.push_str("\r\n");
                } else {
                    out.push_str("\r\n\r\n");
                }
            }
        }
        out.into_bytes()
    }
}
