//! Restrict the shared library surface to the checked C interface.
use crate::backend::Link;
use deox_compiler::target::Target;
use std::{fs, path::Path, process::Command};

pub fn link(
    mut cc: Command,
    target: Target,
    output: &Path,
    symbols: &[String],
    options: Link<'_>,
    net: bool,
) -> Result<(), String> {
    let name = output.file_name().ok_or("missing library name")?;
    let list = output.parent().unwrap().with_extension("def");
    let exports = if target.macos() {
        let id = Path::new("@rpath").join(name);
        cc.args(["-dynamiclib", "-Xlinker", "-install_name", "-Xlinker"])
            .arg(id)
            .args(["-Xlinker", "-exported_symbols_list", "-Xlinker"])
            .arg(&list);
        format!("_{}\n", symbols.join("\n_"))
    } else if target.windows() {
        cc.arg("-shared").arg(&list);
        format!("EXPORTS\n{}\n", symbols.join("\n"))
    } else {
        cc.args(["-shared", "-Xlinker", "--version-script", "-Xlinker"])
            .arg(&list)
            .args(["-Xlinker", "-soname", "-Xlinker"])
            .arg(name);
        format!("{{ global: {}; local: *; }};\n", symbols.join("; "))
    };
    fs::write(&list, exports).map_err(|e| e.to_string())?;
    if net && (target.macos() || target.windows()) {
        let source = list.with_extension("c");
        fs::write(&source, include_bytes!("../../../lib/net_port.c")).map_err(|e| e.to_string())?;
        cc.arg(source);
        if target.windows() {
            cc.arg("-lws2_32");
        }
    }
    options.append(&mut cc);
    if target.linux() {
        cc.args(["-ldl", "-lpthread", "-lm"]);
    }
    let status = cc
        .arg("-o")
        .arg(output)
        .status()
        .map_err(|e| format!("dynamic linker: {e}"))?;
    if !status.success() {
        return Err(format!("dynamic link failed ({status}): {cc:?}"));
    }
    Ok(())
}
