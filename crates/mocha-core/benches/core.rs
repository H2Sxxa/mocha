use std::{
    fs,
    hint::black_box,
    io::Cursor,
    time::{Duration, Instant},
};

use mocha_core::{
    classfile::parse_class_file,
    control::{read_package, write_package},
    model::{PatchFile, PatchPackage},
    patch::sha256_hex,
};

const SAMPLES: usize = 11;
const TARGET: Duration = Duration::from_millis(50);
const MAX_ITERS: u64 = 1 << 30;

fn main() {
    let minimal = synthetic_class("bench/Minimal", 0, 0, 0);
    let large = synthetic_class("bench/Large", 100, 500, 0);

    bench("classfile/parse/minimal", || {
        black_box(parse_class_file(black_box(&minimal)).unwrap());
    });
    bench("classfile/parse/100f-500m", || {
        black_box(parse_class_file(black_box(&large)).unwrap());
    });

    let patch_dir = package_fixture(100, 4096);
    bench("patch/load/100x4k", || {
        black_box(PatchPackage::load(black_box(patch_dir.path()), None).unwrap());
    });

    let files = patch_files(100, 4096);
    bench("patch/from-files/100x4k", || {
        black_box(PatchPackage::from_files(None, black_box(files.clone())).unwrap());
    });

    bench("control/write+read/100x4k", || {
        let mut buffer = Vec::new();
        write_package(&mut buffer, black_box(&files)).unwrap();
        let mut cursor = Cursor::new(buffer);
        black_box(read_package(&mut cursor).unwrap());
    });

    let encoded = {
        let mut buffer = Vec::new();
        write_package(&mut buffer, &files).unwrap();
        buffer
    };
    bench("control/scan-borrowed/100x4k", || {
        black_box(scan_package_borrowed(black_box(&encoded)).unwrap());
    });

    let data_4k = vec![0xA5u8; 4096];
    let data_64k = vec![0xA5u8; 64 * 1024];
    bench("sha256/4k", || {
        black_box(sha256_hex(black_box(&data_4k)));
    });
    bench("sha256/64k", || {
        black_box(sha256_hex(black_box(&data_64k)));
    });
}

fn bench(name: &str, mut operation: impl FnMut()) {
    let mut iterations = 1u64;
    loop {
        let elapsed = time_iterations(&mut operation, iterations);
        if elapsed >= TARGET || iterations >= MAX_ITERS {
            break;
        }
        iterations = (iterations * 2).min(MAX_ITERS);
    }

    let _ = time_iterations(&mut operation, iterations);

    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let elapsed = time_iterations(&mut operation, iterations);
        samples.push(elapsed.as_secs_f64() / iterations as f64);
    }
    samples.sort_by(|left, right| left.total_cmp(right));

    let median = samples[SAMPLES / 2] * 1e9;
    let best = samples[0] * 1e9;
    println!(
        "{name:<32} median {median:>10.2} ns/op   best {best:>10.2} ns/op   iters={iterations}"
    );
}

fn time_iterations(operation: &mut impl FnMut(), iterations: u64) -> Duration {
    let start = Instant::now();
    for _ in 0..iterations {
        operation();
    }
    start.elapsed()
}

fn package_fixture(count: usize, padding: usize) -> tempfile::TempDir {
    let directory = tempfile::tempdir().expect("create benchmark package");
    for index in 0..count {
        let name = format!("bench/Sample{index}");
        let bytes = synthetic_class(&name, 1, 1, padding);
        fs::write(directory.path().join(format!("Sample{index}.class")), bytes)
            .expect("write benchmark class");
    }
    directory
}

fn patch_files(count: usize, size: usize) -> Vec<PatchFile> {
    (0..count)
        .map(|index| PatchFile {
            relative: format!("Sample{index}.class").into(),
            bytes: synthetic_class(&format!("bench/Sample{index}"), 1, 1, size).into(),
        })
        .collect()
}

fn scan_package_borrowed(bytes: &[u8]) -> Result<(), String> {
    let mut offset = 0usize;
    let count = take_u32(bytes, &mut offset)? as usize;
    for _ in 0..count {
        let path_len = take_u32(bytes, &mut offset)? as usize;
        let path = take(bytes, &mut offset, path_len)?;
        let data_len = take_u64(bytes, &mut offset)? as usize;
        let data = take(bytes, &mut offset, data_len)?;
        black_box(path);
        black_box(data);
    }
    Ok(())
}

fn take_u32(bytes: &[u8], offset: &mut usize) -> Result<u32, String> {
    let raw = take(bytes, offset, 4)?;
    Ok(u32::from_be_bytes(
        raw.try_into().map_err(|_| "invalid u32")?,
    ))
}

fn take_u64(bytes: &[u8], offset: &mut usize) -> Result<u64, String> {
    let raw = take(bytes, offset, 8)?;
    Ok(u64::from_be_bytes(
        raw.try_into().map_err(|_| "invalid u64")?,
    ))
}

fn take<'a>(bytes: &'a [u8], offset: &mut usize, length: usize) -> Result<&'a [u8], String> {
    let end = offset
        .checked_add(length)
        .ok_or_else(|| "benchmark offset overflow".to_string())?;
    let slice = bytes
        .get(*offset..end)
        .ok_or_else(|| "truncated benchmark buffer".to_string())?;
    *offset = end;
    Ok(slice)
}

fn synthetic_class(name: &str, fields: u16, methods: u16, padding: usize) -> Vec<u8> {
    let mut output = Vec::with_capacity(256 + padding);

    push_u32(&mut output, 0xCAFE_BABE);
    push_u16(&mut output, 0);
    push_u16(&mut output, 52);

    push_u16(&mut output, 10);
    push_utf8(&mut output, name);
    push_class(&mut output, 1);
    push_utf8(&mut output, "java/lang/Object");
    push_class(&mut output, 3);
    push_utf8(&mut output, "m");
    push_utf8(&mut output, "()V");
    push_utf8(&mut output, "f");
    push_utf8(&mut output, "I");
    push_utf8(&mut output, "bench");

    push_u16(&mut output, 0x0021);
    push_u16(&mut output, 2);
    push_u16(&mut output, 4);
    push_u16(&mut output, 0);

    push_u16(&mut output, fields);
    for _ in 0..fields {
        push_u16(&mut output, 0x0001);
        push_u16(&mut output, 7);
        push_u16(&mut output, 8);
        push_u16(&mut output, 0);
    }

    push_u16(&mut output, methods);
    for _ in 0..methods {
        push_u16(&mut output, 0x0001);
        push_u16(&mut output, 5);
        push_u16(&mut output, 6);
        push_u16(&mut output, 0);
    }

    push_u16(&mut output, 1);
    push_u16(&mut output, 9);
    push_u32(&mut output, padding as u32);
    output.resize(output.len() + padding, 0);
    output
}

fn push_class(output: &mut Vec<u8>, name_index: u16) {
    output.push(7);
    push_u16(output, name_index);
}

fn push_utf8(output: &mut Vec<u8>, value: &str) {
    output.push(1);
    push_u16(output, value.len() as u16);
    output.extend_from_slice(value.as_bytes());
}

fn push_u16(output: &mut Vec<u8>, value: u16) {
    output.extend_from_slice(&value.to_be_bytes());
}

fn push_u32(output: &mut Vec<u8>, value: u32) {
    output.extend_from_slice(&value.to_be_bytes());
}
