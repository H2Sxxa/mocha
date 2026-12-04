use std::fmt;

const MAGIC: u32 = 0xCAFE_BABE;

/// Returns whether `descriptor` is a valid JVM method descriptor.
///
/// This validates the shape only; it does not resolve object types.
pub fn is_valid_method_descriptor(descriptor: &str) -> bool {
    let bytes = descriptor.as_bytes();
    let mut index = 0;

    if bytes.first() != Some(&b'(') {
        return false;
    }
    index += 1;

    while index < bytes.len() && bytes[index] != b')' {
        if !consume_field_type(bytes, &mut index) {
            return false;
        }
    }
    if bytes.get(index) != Some(&b')') {
        return false;
    }
    index += 1;

    if bytes.get(index) == Some(&b'V') {
        index += 1;
    } else if !consume_field_type(bytes, &mut index) {
        return false;
    }

    index == bytes.len()
}

fn consume_field_type(bytes: &[u8], index: &mut usize) -> bool {
    match bytes.get(*index) {
        Some(b'B' | b'C' | b'D' | b'F' | b'I' | b'J' | b'S' | b'Z') => {
            *index += 1;
            true
        }
        Some(b'L') => {
            let start = *index + 1;
            let mut cursor = start;
            while let Some(byte) = bytes.get(cursor) {
                if *byte == b';' {
                    if cursor == start {
                        return false;
                    }
                    *index = cursor + 1;
                    return true;
                }
                cursor += 1;
            }
            false
        }
        Some(b'[') => {
            *index += 1;
            consume_field_type(bytes, index)
        }
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberInfo {
    pub name: String,
    pub descriptor: String,
    pub access_flags: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassFileInfo {
    pub internal_name: String,
    pub major_version: u16,
    pub minor_version: u16,
    pub access_flags: u16,
    pub super_class_name: Option<String>,
    pub interfaces: Vec<String>,
    pub fields: Vec<MemberInfo>,
    pub methods: Vec<MemberInfo>,
    pub field_count: usize,
    pub method_count: usize,
}

impl fmt::Display for ClassFileInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} (major={}, fields={}, methods={})",
            self.internal_name, self.major_version, self.field_count, self.method_count
        )
    }
}

/// Lightweight superclass/interface metadata parsed without scanning fields,
/// methods, or attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassHierarchyInfo {
    pub internal_name: String,
    pub super_class_name: Option<String>,
    pub interfaces: Vec<String>,
}

#[derive(Debug, Clone)]
enum CpEntry {
    Utf8(String),
    Class(u16),
}

struct ParsedHeader {
    major_version: u16,
    minor_version: u16,
    access_flags: u16,
    constant_pool: Vec<Option<CpEntry>>,
    internal_name: String,
    super_class_name: Option<String>,
    interfaces: Vec<String>,
}

fn parse_header(reader: &mut Reader<'_>) -> Result<ParsedHeader, String> {
    if reader.u4()? != MAGIC {
        return Err("missing 0xCAFEBABE magic".to_string());
    }

    let minor_version = reader.u2()?;
    let major_version = reader.u2()?;
    let constant_pool_count = reader.u2()? as usize;
    if constant_pool_count == 0 {
        return Err("constant_pool_count is zero".to_string());
    }

    let mut constant_pool = vec![None; constant_pool_count];
    let mut index = 1usize;
    while index < constant_pool_count {
        let tag = reader.u1()?;
        match tag {
            1 => {
                let length = reader.u2()? as usize;
                let raw = reader.take(length)?;
                constant_pool[index] = Some(CpEntry::Utf8(decode_modified_utf8(raw)?));
            }
            3 | 4 => reader.skip(4)?,
            5 | 6 => {
                reader.skip(8)?;
                index += 1;
            }
            7 => constant_pool[index] = Some(CpEntry::Class(reader.u2()?)),
            8 | 16 | 19 | 20 => reader.skip(2)?,
            9 | 10 | 11 | 12 | 17 | 18 => reader.skip(4)?,
            15 => reader.skip(3)?,
            other => {
                return Err(format!(
                    "unsupported constant pool tag {other} at index {index}"
                ));
            }
        }
        index += 1;
    }

    let access_flags = reader.u2()?;
    let this_class = reader.u2()? as usize;
    let super_class = reader.u2()? as usize;

    let internal_name = constant_pool_class_name(&constant_pool, this_class)?;
    let super_class_name = if super_class == 0 {
        None
    } else {
        Some(constant_pool_class_name(&constant_pool, super_class)?)
    };

    let interface_count = reader.u2()? as usize;
    let mut interfaces = Vec::with_capacity(interface_count);
    for _ in 0..interface_count {
        let index = reader.u2()? as usize;
        interfaces.push(constant_pool_class_name(&constant_pool, index)?);
    }

    Ok(ParsedHeader {
        major_version,
        minor_version,
        access_flags,
        constant_pool,
        internal_name,
        super_class_name,
        interfaces,
    })
}

/// Parses only the classfile header (`internal_name`, `super_class_name`,
/// `interfaces`), skipping all fields, methods, and attributes.
pub fn parse_class_hierarchy(bytes: &[u8]) -> Result<ClassHierarchyInfo, String> {
    let mut reader = Reader::new(bytes);
    let header = parse_header(&mut reader)?;
    Ok(ClassHierarchyInfo {
        internal_name: header.internal_name,
        super_class_name: header.super_class_name,
        interfaces: header.interfaces,
    })
}

pub fn parse_class_file(bytes: &[u8]) -> Result<ClassFileInfo, String> {
    let mut reader = Reader::new(bytes);
    let header = parse_header(&mut reader)?;

    let fields = parse_members(&mut reader, &header.constant_pool)?;
    let methods = parse_members(&mut reader, &header.constant_pool)?;
    skip_attributes(&mut reader)?;

    if !reader.is_empty() {
        return Err(format!(
            "{} trailing byte(s) after the class file",
            reader.remaining()
        ));
    }

    Ok(ClassFileInfo {
        internal_name: header.internal_name,
        major_version: header.major_version,
        minor_version: header.minor_version,
        access_flags: header.access_flags,
        super_class_name: header.super_class_name,
        field_count: fields.len(),
        method_count: methods.len(),
        interfaces: header.interfaces,
        fields,
        methods,
    })
}

fn parse_members(
    reader: &mut Reader<'_>,
    constant_pool: &[Option<CpEntry>],
) -> Result<Vec<MemberInfo>, String> {
    let count = reader.u2()? as usize;
    let mut members = Vec::with_capacity(count);
    for _ in 0..count {
        let access_flags = reader.u2()?;
        let name_index = reader.u2()? as usize;
        let descriptor_index = reader.u2()? as usize;
        members.push(MemberInfo {
            name: constant_pool_utf8(constant_pool, name_index)?,
            descriptor: constant_pool_utf8(constant_pool, descriptor_index)?,
            access_flags,
        });
        skip_attributes(reader)?;
    }
    Ok(members)
}

fn skip_attributes(reader: &mut Reader<'_>) -> Result<(), String> {
    let count = reader.u2()? as usize;
    for _ in 0..count {
        reader.skip(2)?;
        let length = reader.u4()? as usize;
        reader.skip(length)?;
    }
    Ok(())
}

fn constant_pool_class_name(
    constant_pool: &[Option<CpEntry>],
    class_index: usize,
) -> Result<String, String> {
    let name_index = match constant_pool.get(class_index).and_then(Option::as_ref) {
        Some(CpEntry::Class(name_index)) => *name_index as usize,
        _ => return Err(format!("class index {class_index} is not a CONSTANT_Class")),
    };

    match constant_pool.get(name_index).and_then(Option::as_ref) {
        Some(CpEntry::Utf8(name)) => Ok(name.clone()),
        _ => Err(format!(
            "constant pool index {name_index} is not a CONSTANT_Utf8"
        )),
    }
}

fn constant_pool_utf8(constant_pool: &[Option<CpEntry>], index: usize) -> Result<String, String> {
    match constant_pool.get(index).and_then(Option::as_ref) {
        Some(CpEntry::Utf8(value)) => Ok(value.clone()),
        _ => Err(format!(
            "constant pool index {index} is not a CONSTANT_Utf8"
        )),
    }
}

fn decode_modified_utf8(bytes: &[u8]) -> Result<String, String> {
    let mut units = Vec::with_capacity(bytes.len());
    let mut index = 0usize;

    while index < bytes.len() {
        let first = bytes[index];
        if first & 0x80 == 0 {
            if first == 0 {
                return Err("NUL byte in modified UTF-8 string".to_string());
            }
            units.push(first as u16);
            index += 1;
        } else if first & 0xE0 == 0xC0 {
            let second = *bytes
                .get(index + 1)
                .ok_or_else(|| "truncated two-byte modified UTF-8 sequence".to_string())?;
            if second & 0xC0 != 0x80 {
                return Err("invalid two-byte modified UTF-8 sequence".to_string());
            }
            units.push((((first & 0x1F) as u16) << 6) | ((second & 0x3F) as u16));
            index += 2;
        } else if first & 0xF0 == 0xE0 {
            let second = *bytes
                .get(index + 1)
                .ok_or_else(|| "truncated three-byte modified UTF-8 sequence".to_string())?;
            let third = *bytes
                .get(index + 2)
                .ok_or_else(|| "truncated three-byte modified UTF-8 sequence".to_string())?;
            if second & 0xC0 != 0x80 || third & 0xC0 != 0x80 {
                return Err("invalid three-byte modified UTF-8 sequence".to_string());
            }
            units.push(
                (((first & 0x0F) as u16) << 12)
                    | (((second & 0x3F) as u16) << 6)
                    | ((third & 0x3F) as u16),
            );
            index += 3;
        } else if first & 0xF8 == 0xF0 {
            let second = *bytes
                .get(index + 1)
                .ok_or_else(|| "truncated four-byte UTF-8 sequence".to_string())?;
            let third = *bytes
                .get(index + 2)
                .ok_or_else(|| "truncated four-byte UTF-8 sequence".to_string())?;
            let fourth = *bytes
                .get(index + 3)
                .ok_or_else(|| "truncated four-byte UTF-8 sequence".to_string())?;
            if second & 0xC0 != 0x80 || third & 0xC0 != 0x80 || fourth & 0xC0 != 0x80 {
                return Err("invalid four-byte UTF-8 sequence".to_string());
            }
            let code_point = (((first & 0x07) as u32) << 18)
                | (((second & 0x3F) as u32) << 12)
                | (((third & 0x3F) as u32) << 6)
                | ((fourth & 0x3F) as u32);
            let ch = char::from_u32(code_point)
                .ok_or_else(|| "invalid Unicode scalar in modified UTF-8".to_string())?;
            let mut encoded = [0u16; 2];
            units.extend_from_slice(ch.encode_utf16(&mut encoded));
            index += 4;
        } else {
            return Err("invalid modified UTF-8 leading byte".to_string());
        }
    }

    String::from_utf16(&units)
        .map_err(|_| "unpaired UTF-16 surrogate in modified UTF-8".to_string())
}

struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn is_empty(&self) -> bool {
        self.position == self.data.len()
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.position)
    }

    fn u1(&mut self) -> Result<u8, String> {
        let byte = *self
            .data
            .get(self.position)
            .ok_or_else(|| "unexpected end of class file".to_string())?;
        self.position += 1;
        Ok(byte)
    }

    fn u2(&mut self) -> Result<u16, String> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u4(&mut self) -> Result<u32, String> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], String> {
        let end = self
            .position
            .checked_add(length)
            .ok_or_else(|| "class file offset overflow".to_string())?;
        let bytes = self
            .data
            .get(self.position..end)
            .ok_or_else(|| "unexpected end of class file".to_string())?;
        self.position = end;
        Ok(bytes)
    }

    fn skip(&mut self, length: usize) -> Result<(), String> {
        self.take(length).map(|_| ())
    }
}
