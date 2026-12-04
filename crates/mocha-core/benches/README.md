# Core benchmarks

Run the Rust-side microbenchmarks with:

```powershell
cargo bench -p mocha-core
```

The harness is deliberately dependency-free. Each case calibrates its own
iteration count, runs one warmup pass, then reports the median and best
nanoseconds per operation over 11 samples.

Cases:

- `classfile/parse/*`: synthetic class files with different member counts.
- `patch/load/100x4k`: package discovery, hashing, and classfile parsing.
- `patch/from-files/100x4k`: the same work without disk reads, as used by the
  in-memory agent control path.
- `control/write+read/100x4k`: current control framing, including file copies.
- `control/scan-borrowed/100x4k`: borrowed framing scan, the lower bound if
  control payloads are never copied into owned buffers.
- `sha256/*`: package hashing cost.

The gap between `write+read` and `scan-borrowed` is the maximum win available
from zero-copy framing alone. The real hot path is still the JNI boundary in
`ClassFileLoadHook`; benchmark that at JVM level before adding `zerocopy`,
`bytes`, or direct buffers.

## Current read

Sample output from a Windows development machine, release profile:

```text
classfile/parse/minimal          median     568 ns/op
classfile/parse/100f-500m        median    1981 ns/op
patch/load/100x4k                median 4676125 ns/op
patch/from-files/100x4k          median  457148 ns/op
control/write+read/100x4k        median   36573 ns/op
control/scan-borrowed/100x4k     median     230 ns/op
sha256/4k                        median    2927 ns/op
sha256/64k                       median   26960 ns/op
```

`patch/load` still pays for filesystem discovery and reads; `from-files` is the
agent-side path now that staging is gone. The remaining cost is mostly SHA-256
plus classfile parsing, so a zero-copy crate would not move it much. Copying the
control payload costs tens of microseconds, while loading 100 classes from disk
costs milliseconds.

The ASM JNI boundary is still unmeasured here. Add a JVM-level apply benchmark
before changing JNI transports. The class lookup change (one signature scan per
apply instead of one scan per target) is an algorithmic win that this Rust-only
benchmark cannot capture.
