fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var_os("CARGO_FEATURE_DESKTOP").is_some()
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "rsterm");
        res.set(
            "FileDescription",
            "Native cross-platform SSH & SFTP desktop client",
        );
        res.set("InternalName", "rsterm");
        res.set("OriginalFilename", "rsterm.exe");
        res.compile().expect("failed to compile Windows resources");
    }
}
