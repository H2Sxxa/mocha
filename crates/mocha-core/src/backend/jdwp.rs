use std::{
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    time::Duration,
};

use crate::{
    error::MochaError,
    model::{ApplyReport, BackendKind, BackendProbe, JdwpEndpoint, JvmSnapshot, PatchPackage},
};

use super::HotfixBackend;

const HANDSHAKE: &[u8; 14] = b"JDWP-Handshake";
const COMMAND_SET_VIRTUAL_MACHINE: u8 = 1;
const COMMAND_CLASSES_BY_SIGNATURE: u8 = 2;
const COMMAND_IDSIZES: u8 = 7;
const COMMAND_CAPABILITIES_NEW: u8 = 17;
const COMMAND_REDEFINE_CLASSES: u8 = 18;

pub struct JdwpBackend {
    endpoint: Option<JdwpEndpoint>,
    timeout: Duration,
}

impl JdwpBackend {
    pub fn new(endpoint: Option<JdwpEndpoint>, timeout: Duration) -> Self {
        Self { endpoint, timeout }
    }
}

impl HotfixBackend for JdwpBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Jdwp
    }

    fn probe(&self, target: &JvmSnapshot) -> BackendProbe {
        match self.endpoint.clone().or_else(|| target.jdwp.clone()) {
            Some(endpoint) => BackendProbe::available(
                self.kind(),
                format!("JDWP endpoint {endpoint} is available"),
            ),
            None => BackendProbe::unavailable(
                self.kind(),
                "no JDWP endpoint was found; start the JVM with -agentlib:jdwp=... or pass --jdwp",
            ),
        }
    }

    fn apply(
        &self,
        target: &JvmSnapshot,
        package: &PatchPackage,
    ) -> Result<ApplyReport, MochaError> {
        if package.has_stages() {
            return Err(MochaError::BackendUnavailable {
                backend: self.kind().to_string(),
                reason: "JDWP cannot execute patch stages; use the native-agent backend"
                    .to_string(),
            });
        }

        let endpoint = self
            .endpoint
            .clone()
            .or_else(|| target.jdwp.clone())
            .ok_or_else(|| MochaError::BackendUnavailable {
                backend: self.kind().to_string(),
                reason: "no JDWP endpoint was found".to_string(),
            })?;

        let mut client = JdwpClient::connect(&endpoint, self.timeout)?;
        let mut definitions = Vec::with_capacity(package.classes.len());

        for class in &package.classes {
            let signature = format!("L{};", class.internal_name);
            let matches = client.classes_by_signature(&signature)?;
            match matches.as_slice() {
                [] => {
                    return Err(MochaError::Backend {
                        backend: self.kind().to_string(),
                        reason: format!("class `{}` is not loaded", class.binary_name),
                    });
                }
                [single] => definitions.push((single.id, class.bytes.as_ref())),
                many => {
                    let statuses = many
                        .iter()
                        .map(|matched| matched.status.to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(MochaError::Backend {
                        backend: self.kind().to_string(),
                        reason: format!(
                            "class `{}` was found {} times with status [{}]; multiple class loaders are ambiguous",
                            class.binary_name,
                            many.len(),
                            statuses
                        ),
                    });
                }
            }
        }

        client.redefine_classes(&definitions)?;

        Ok(ApplyReport {
            backend: self.kind(),
            patch_id: package.id.clone(),
            applied: package
                .classes
                .iter()
                .map(|class| class.internal_name.clone())
                .collect(),
            message: format!(
                "redefined {} class(es) through JDWP at {}",
                package.classes.len(),
                endpoint
            ),
        })
    }
}

struct JdwpClient {
    stream: TcpStream,
    next_id: u32,
    reference_type_id_size: usize,
}

#[derive(Debug, Clone, Copy)]
struct ClassMatch {
    id: u64,
    status: u32,
}

impl JdwpClient {
    fn connect(endpoint: &JdwpEndpoint, timeout: Duration) -> Result<Self, MochaError> {
        let host = normalize_host(&endpoint.host);
        let mut addresses = (host.as_str(), endpoint.port)
            .to_socket_addrs()
            .map_err(|error| {
                MochaError::Jdwp(format!("failed to resolve {}: {}", endpoint, error))
            })?;
        let address = addresses.next().ok_or_else(|| {
            MochaError::Jdwp(format!("no socket address resolved for {endpoint}"))
        })?;

        let mut stream = TcpStream::connect_timeout(&address, timeout).map_err(|error| {
            MochaError::Jdwp(format!("failed to connect to {endpoint}: {error}"))
        })?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|error| MochaError::Jdwp(error.to_string()))?;
        stream
            .set_write_timeout(Some(timeout))
            .map_err(|error| MochaError::Jdwp(error.to_string()))?;

        stream.write_all(HANDSHAKE)?;
        let mut handshake = [0u8; 14];
        stream.read_exact(&mut handshake)?;
        if &handshake != HANDSHAKE {
            return Err(MochaError::Jdwp(
                "target did not return the JDWP handshake".to_string(),
            ));
        }

        let mut client = Self {
            stream,
            next_id: 1,
            reference_type_id_size: 8,
        };

        let sizes = client.id_sizes()?;
        client.reference_type_id_size = sizes;
        if !(1..=8).contains(&client.reference_type_id_size) {
            return Err(MochaError::Jdwp(format!(
                "unsupported JDWP reference type ID size {}",
                client.reference_type_id_size
            )));
        }

        if let Ok(can_redefine) = client.can_redefine_classes() {
            if !can_redefine {
                return Err(MochaError::Jdwp(
                    "target JVM does not support class redefinition".to_string(),
                ));
            }
        }

        Ok(client)
    }

    fn id_sizes(&mut self) -> Result<usize, MochaError> {
        let payload = self.command(COMMAND_SET_VIRTUAL_MACHINE, COMMAND_IDSIZES, &[])?;
        if payload.len() < 20 {
            return Err(MochaError::Jdwp(format!(
                "IDSizes returned {} bytes, expected 20",
                payload.len()
            )));
        }
        Ok(read_u32(&payload[12..16])? as usize)
    }

    fn can_redefine_classes(&mut self) -> Result<bool, MochaError> {
        let payload = self.command(COMMAND_SET_VIRTUAL_MACHINE, COMMAND_CAPABILITIES_NEW, &[])?;
        Ok(payload.get(7).is_some_and(|value| *value != 0))
    }

    fn classes_by_signature(&mut self, signature: &str) -> Result<Vec<ClassMatch>, MochaError> {
        let mut payload = Vec::new();
        write_string(&mut payload, signature);

        let reply = self.command(
            COMMAND_SET_VIRTUAL_MACHINE,
            COMMAND_CLASSES_BY_SIGNATURE,
            &payload,
        )?;
        if reply.len() < 4 {
            return Err(MochaError::Jdwp(
                "ClassesBySignature reply is truncated".to_string(),
            ));
        }

        let count = read_u32(&reply[..4])? as usize;
        let mut position = 4usize;
        let mut matches = Vec::with_capacity(count);

        for _ in 0..count {
            let type_tag = *reply.get(position).ok_or_else(|| {
                MochaError::Jdwp("ClassesBySignature reply is truncated".to_string())
            })?;
            position += 1;
            let _ = type_tag;

            let (id, consumed) = read_id(&reply[position..], self.reference_type_id_size)?;
            position += consumed;

            let status = read_u32(reply.get(position..position + 4).ok_or_else(|| {
                MochaError::Jdwp("ClassesBySignature reply is truncated".to_string())
            })?)?;
            position += 4;

            matches.push(ClassMatch { id, status });
        }

        if position != reply.len() {
            return Err(MochaError::Jdwp(format!(
                "ClassesBySignature left {} trailing byte(s)",
                reply.len() - position
            )));
        }

        Ok(matches)
    }

    fn redefine_classes(&mut self, definitions: &[(u64, &[u8])]) -> Result<(), MochaError> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&(definitions.len() as u32).to_be_bytes());

        for (class_id, class_bytes) in definitions {
            write_id(&mut payload, *class_id, self.reference_type_id_size)?;
            payload.extend_from_slice(&(class_bytes.len() as u32).to_be_bytes());
            payload.extend_from_slice(class_bytes);
        }

        self.command(
            COMMAND_SET_VIRTUAL_MACHINE,
            COMMAND_REDEFINE_CLASSES,
            &payload,
        )?;
        Ok(())
    }

    fn command(
        &mut self,
        command_set: u8,
        command: u8,
        data: &[u8],
    ) -> Result<Vec<u8>, MochaError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }

        let length = 11 + data.len();
        let mut packet = Vec::with_capacity(length);
        packet.extend_from_slice(&(length as u32).to_be_bytes());
        packet.extend_from_slice(&id.to_be_bytes());
        packet.push(0);
        packet.push(command_set);
        packet.push(command);
        packet.extend_from_slice(data);

        self.stream.write_all(&packet)?;

        let mut header = [0u8; 11];
        self.stream.read_exact(&mut header)?;
        let reply_length = read_u32(&header[..4])? as usize;
        let reply_id = read_u32(&header[4..8])?;
        let flags = header[8];
        let error = u16::from_be_bytes([header[9], header[10]]);

        if reply_length < 11 {
            return Err(MochaError::Jdwp(format!(
                "invalid JDWP reply length {reply_length}"
            )));
        }
        if flags & 0x80 == 0 {
            return Err(MochaError::Jdwp(
                "received a JDWP command packet instead of a reply".to_string(),
            ));
        }
        if reply_id != id {
            return Err(MochaError::Jdwp(format!(
                "JDWP reply ID mismatch: expected {id}, got {reply_id}"
            )));
        }

        let payload_length = reply_length - 11;
        let mut payload = vec![0u8; payload_length];
        self.stream.read_exact(&mut payload)?;

        if error != 0 {
            return Err(MochaError::Jdwp(format!(
                "{} (JDWP error {error})",
                jdwp_error_name(error)
            )));
        }

        Ok(payload)
    }
}

fn normalize_host(host: &str) -> String {
    match host.trim() {
        "" | "*" | "0.0.0.0" => "127.0.0.1".to_string(),
        "::" | "[::]" => "::1".to_string(),
        other => other
            .trim_matches(|character| character == '[' || character == ']')
            .to_string(),
    }
}

fn write_string(output: &mut Vec<u8>, value: &str) {
    output.extend_from_slice(&(value.len() as u32).to_be_bytes());
    output.extend_from_slice(value.as_bytes());
}

fn read_u32(bytes: &[u8]) -> Result<u32, MochaError> {
    if bytes.len() < 4 {
        return Err(MochaError::Jdwp("truncated u32 in JDWP packet".to_string()));
    }
    Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_id(bytes: &[u8], size: usize) -> Result<(u64, usize), MochaError> {
    if size == 0 || size > 8 {
        return Err(MochaError::Jdwp(format!("invalid JDWP ID size {size}")));
    }
    let value_bytes = bytes
        .get(..size)
        .ok_or_else(|| MochaError::Jdwp("truncated JDWP object ID".to_string()))?;
    let mut value = 0u64;
    for byte in value_bytes {
        value = (value << 8) | u64::from(*byte);
    }
    Ok((value, size))
}

fn write_id(output: &mut Vec<u8>, value: u64, size: usize) -> Result<(), MochaError> {
    if size == 0 || size > 8 {
        return Err(MochaError::Jdwp(format!("invalid JDWP ID size {size}")));
    }
    if size < 8 && value >= (1u64 << (size * 8)) {
        return Err(MochaError::Jdwp(format!(
            "object ID {value} does not fit in {size} byte(s)"
        )));
    }
    let bytes = value.to_be_bytes();
    output.extend_from_slice(&bytes[8 - size..]);
    Ok(())
}

fn jdwp_error_name(code: u16) -> &'static str {
    match code {
        0 => "NONE",
        10 => "INVALID_THREAD",
        11 => "INVALID_THREAD_GROUP",
        12 => "INVALID_PRIORITY",
        13 => "THREAD_NOT_SUSPENDED",
        14 => "THREAD_SUSPENDED",
        20 => "INVALID_OBJECT",
        21 => "INVALID_CLASS",
        22 => "CLASS_NOT_PREPARED",
        23 => "INVALID_METHODID",
        24 => "INVALID_LOCATION",
        25 => "INVALID_FIELDID",
        30 => "INVALID_FRAMEID",
        31 => "NO_MORE_FRAMES",
        32 => "OPAQUE_FRAME",
        33 => "NOT_CURRENT_FRAME",
        34 => "VM_DEAD",
        35 => "INVALID_SLOT",
        40 => "DUPLICATE",
        41 => "NOT_FOUND",
        50 => "INVALID_MONITOR",
        51 => "NOT_MONITOR_OWNER",
        52 => "INTERRUPT",
        60 => "INVALID_CLASS_FORMAT",
        61 => "CIRCULAR_CLASS_DEFINITION",
        62 => "FAILS_VERIFICATION",
        63 => "ADD_METHOD_NOT_IMPLEMENTED",
        64 => "SCHEMA_CHANGE_NOT_IMPLEMENTED",
        65 => "INVALID_TYPESTATE",
        66 => "HIERARCHY_CHANGE_NOT_IMPLEMENTED",
        67 => "DELETE_METHOD_NOT_IMPLEMENTED",
        68 => "UNSUPPORTED_VERSION",
        69 => "NAMES_DONT_MATCH",
        70 => "CLASS_MODIFIERS_CHANGE_NOT_IMPLEMENTED",
        71 => "METHOD_MODIFIERS_CHANGE_NOT_IMPLEMENTED",
        72 => "NOT_IMPLEMENTED",
        73 => "NULL_POINTER",
        74 => "ABSENT_INFORMATION",
        75 => "INVALID_EVENT_TYPE",
        100 => "INVALID_MONITOR",
        101 => "NOT_MONITOR_OWNER",
        102 => "INTERRUPT",
        103 => "INVALID_CLASS_FORMAT",
        104 => "CIRCULAR_CLASS_DEFINITION",
        105 => "FAILS_VERIFICATION",
        106 => "ADD_METHOD_NOT_IMPLEMENTED",
        107 => "SCHEMA_CHANGE_NOT_IMPLEMENTED",
        108 => "INVALID_TYPESTATE",
        109 => "HIERARCHY_CHANGE_NOT_IMPLEMENTED",
        110 => "DELETE_METHOD_NOT_IMPLEMENTED",
        111 => "UNSUPPORTED_VERSION",
        112 => "NAMES_DONT_MATCH",
        113 => "CLASS_MODIFIERS_CHANGE_NOT_IMPLEMENTED",
        114 => "METHOD_MODIFIERS_CHANGE_NOT_IMPLEMENTED",
        115 => "NOT_IMPLEMENTED",
        116 => "NULL_POINTER",
        117 => "ABSENT_INFORMATION",
        118 => "INVALID_EVENT_TYPE",
        500 => "INTERNAL",
        _ => "UNKNOWN",
    }
}
