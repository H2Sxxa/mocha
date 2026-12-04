use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let source = manifest_dir.join("java/mocha/agent/Transformer.java");
    let asm = manifest_dir.join("assets/asm/asm-9.9.jar");
    let asm_tree = manifest_dir.join("assets/asm/asm-tree-9.9.jar");

    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rerun-if-changed={}", asm.display());
    println!("cargo:rerun-if-changed={}", asm_tree.display());

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let classes = out_dir.join("asm-payload-classes");
    let asm_classes = out_dir.join("asm-payload-dependencies");
    let payload = out_dir.join("mocha-asm-agent.jar");

    std::fs::create_dir_all(&classes).expect("create transformer classes directory");
    std::fs::create_dir_all(&asm_classes).expect("create ASM classes directory");

    let javac = tool("javac");
    let jar = tool("jar");
    let classpath = env::join_paths([&asm, &asm_tree]).expect("join ASM classpath");

    run(
        Command::new(&javac)
            .arg("-source")
            .arg("8")
            .arg("-target")
            .arg("8")
            .arg("-Xlint:-options")
            .arg("-cp")
            .arg(&classpath)
            .arg("-d")
            .arg(&classes)
            .arg(&source),
        "compile ASM transformer",
    );

    extract(&jar, &asm, &asm_classes);
    extract(&jar, &asm_tree, &asm_classes);

    run(
        Command::new(&jar)
            .arg("cf")
            .arg(&payload)
            .arg("-C")
            .arg(&classes)
            .arg(".")
            .arg("-C")
            .arg(&asm_classes)
            .arg("."),
        "package ASM transformer",
    );
}

fn tool(name: &str) -> PathBuf {
    let executable = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };

    if let Some(java_home) = env::var_os("JAVA_HOME") {
        let candidate = PathBuf::from(java_home).join("bin").join(&executable);
        if candidate.is_file() {
            return candidate;
        }
    }

    PathBuf::from(executable)
}

fn extract(jar: &Path, archive: &Path, destination: &Path) {
    run(
        Command::new(jar)
            .arg("xf")
            .arg(archive)
            .current_dir(destination),
        "extract ASM classes",
    );
}

fn run(command: &mut Command, action: &str) {
    let status = command
        .status()
        .unwrap_or_else(|error| panic!("failed to {action}: {error}"));
    if !status.success() {
        panic!("failed to {action}: {status}");
    }
}
