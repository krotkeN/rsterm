use std::{fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for path in [
        "src/lib.rs",
        "src/session.rs",
        "src/grid.rs",
        "src/vault_crud.rs",
        "src/sftp.rs",
        "src/tunnels.rs",
        "src/sync.rs",
        "src/keychain.rs",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?);
    let output = manifest.join("../../ui-avalonia/src/Rsterm.Core/Interop/NativeMethods.g.cs");
    let generated = PathBuf::from(std::env::var("OUT_DIR")?).join("NativeMethods.g.cs");
    csbindgen::Builder::default()
        .input_extern_file(manifest.join("src/lib.rs"))
        .input_extern_file(manifest.join("src/session.rs"))
        .input_extern_file(manifest.join("src/grid.rs"))
        .input_extern_file(manifest.join("src/vault_crud.rs"))
        .input_extern_file(manifest.join("src/sftp.rs"))
        .input_extern_file(manifest.join("src/tunnels.rs"))
        .input_extern_file(manifest.join("src/sync.rs"))
        .input_extern_file(manifest.join("src/keychain.rs"))
        .csharp_dll_name("rsterm_ffi")
        .csharp_namespace("Rsterm.Core.Interop")
        .generate_csharp_file(&generated)?;

    let contents = fs::read(generated)?;
    if fs::read(&output).ok().as_deref() != Some(&contents) {
        fs::create_dir_all(output.parent().expect("binding output directory"))?;
        fs::write(output, contents)?;
    }
    Ok(())
}
