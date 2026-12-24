//! Compiles each shader of `shaders/` to SPIR-V with `glslangValidator`, which the crate includes
//! ([ADR-0204](../../docs/adr/0204-the-shaders-in-glsl-compiled-by-glslang.md)).

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The shaders: the source, what is defined in it, and the name it is compiled to,
/// `$OUT_DIR/<name>.spv`.
const SHADERS: [(&str, Option<&str>, &str); 4] = [
    ("rects.vert", None, "rects.vert"),
    ("entry.frag", None, "buffer.frag"),
    ("entry.frag", Some("FILL"), "fill.frag"),
    ("final.frag", None, "final.frag"),
];

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    println!("cargo::rerun-if-changed=build.rs");
    for (source, define, name) in SHADERS {
        compile(source, define, &out.join(format!("{name}.spv")));
    }
}

fn compile(source: &str, define: Option<&str>, out: &Path) {
    let source = format!("shaders/{source}");
    println!("cargo::rerun-if-changed={source}");
    let output = Command::new("glslangValidator")
        .args(["-V", "--target-env", "vulkan1.3"])
        .args(define.map(|name| format!("-D{name}")))
        .arg("-o")
        .arg(out)
        .arg(&source)
        .output();
    match output {
        Ok(output) if output.status.success() => {}
        // glslang writes what is wrong to its standard output.
        Ok(output) => panic!(
            "glslangValidator refuses {source}:\n{}",
            String::from_utf8_lossy(&output.stdout)
        ),
        Err(error) => panic!(
            "cannot run glslangValidator ({error}): install glslang, or build inside `nix develop`"
        ),
    }
}
