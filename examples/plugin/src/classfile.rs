pub(super) fn patch_service(input: &[u8]) -> Result<Vec<u8>, String> {
    if input.len() < 10 || &input[..4] != b"\xCA\xFE\xBA\xBE" {
        return Err("target is not a class file".to_string());
    }
    let mut reader = Reader::new(input, 8);
    let constant_pool_count = reader.read_u16()? as usize;
    let mut utf8 = vec![None; constant_pool_count];
    let mut index = 1;
    while index < constant_pool_count {
        let tag = reader.read_u8()?;
        match tag {
            1 => {
                let length = reader.read_u16()? as usize;
                let bytes = reader.take(length)?;
                utf8[index] = Some(String::from_utf8_lossy(bytes).into_owned());
            }
            3 | 4 => reader.skip(4)?,
            5 | 6 => {
                reader.skip(8)?;
                index += 1;
            }
            7 | 8 | 16 | 19 | 20 => reader.skip(2)?,
            9 | 10 | 11 | 12 | 17 | 18 => reader.skip(4)?,
            15 => reader.skip(3)?,
            other => return Err(format!("unsupported constant pool tag {other}")),
        }
        index += 1;
    }

    reader.skip(6)?;
    let interfaces = reader.read_u16()? as usize;
    reader.skip(
        interfaces
            .checked_mul(2)
            .ok_or("interface table overflow")?,
    )?;
    let fields = reader.read_u16()? as usize;
    skip_members(&mut reader, fields)?;

    let methods = reader.read_u16()? as usize;
    let mut output = input.to_vec();
    let mut patched = false;
    for _ in 0..methods {
        reader.skip(2)?;
        let name_index = reader.read_u16()? as usize;
        let descriptor_index = reader.read_u16()? as usize;
        let name = utf8
            .get(name_index)
            .and_then(Option::as_deref)
            .unwrap_or("");
        let descriptor = utf8
            .get(descriptor_index)
            .and_then(Option::as_deref)
            .unwrap_or("");
        let attributes = reader.read_u16()? as usize;
        for _ in 0..attributes {
            let attribute_name_index = reader.read_u16()? as usize;
            let attribute_length = reader.read_u32()? as usize;
            let attribute_start = reader.pos;
            let attribute_end = checked_end(attribute_start, attribute_length, input.len())?;
            let attribute_name = utf8
                .get(attribute_name_index)
                .and_then(Option::as_deref)
                .unwrap_or("");
            if attribute_name == "Code" && name == "value" && descriptor == "()I" {
                if attribute_length < 8 {
                    return Err("Code attribute is truncated".to_string());
                }
                let code_length = be_u32(input, attribute_start + 4)?;
                let code_start = attribute_start + 8;
                let code_end = checked_end(code_start, code_length, attribute_end)?;
                if let Some(position) = output[code_start..code_end]
                    .windows(2)
                    .position(|window| window == [0x04, 0xAC])
                {
                    output[code_start + position] = 0x05;
                    patched = true;
                }
            }
            reader.pos = attribute_end;
        }
    }

    if patched {
        Ok(output)
    } else {
        Err("com.example.Service.value() has no iconst_1/ireturn pair".to_string())
    }
}

fn skip_members(reader: &mut Reader<'_>, count: usize) -> Result<(), String> {
    for _ in 0..count {
        reader.skip(6)?;
        let attributes = reader.read_u16()? as usize;
        for _ in 0..attributes {
            reader.skip(2)?;
            let length = reader.read_u32()? as usize;
            reader.skip(length)?;
        }
    }
    Ok(())
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8], pos: usize) -> Self {
        Self { bytes, pos }
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        let byte = *self
            .bytes
            .get(self.pos)
            .ok_or_else(|| "class file is truncated".to_string())?;
        self.pos += 1;
        Ok(byte)
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], String> {
        let end = checked_end(self.pos, length, self.bytes.len())?;
        let bytes = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    fn skip(&mut self, length: usize) -> Result<(), String> {
        self.take(length).map(|_| ())
    }
}

fn checked_end(start: usize, length: usize, limit: usize) -> Result<usize, String> {
    let end = start
        .checked_add(length)
        .ok_or_else(|| "class file offset overflow".to_string())?;
    if end > limit {
        return Err("class file is truncated".to_string());
    }
    Ok(end)
}

fn be_u32(bytes: &[u8], offset: usize) -> Result<usize, String> {
    checked_end(offset, 4, bytes.len())?;
    Ok(u32::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]) as usize)
}
