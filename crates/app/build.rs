fn main() -> Result<(), slint_build::CompileError> {
    // Traduce il file .slint in codice Rust durante la compilazione. Stile fisso,
    // così l'aspetto è lo stesso su Windows e Ubuntu.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/main.slint", config)?;
    // Icona dell'exe in Esplora file e nella barra. Serve rc.exe del Windows SDK.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/oxide.ico");
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/oxide.ico");
        if let Err(e) = resource.compile() {
            panic!("icona dell'exe: {e}");
        }
    }
    Ok(())
}
