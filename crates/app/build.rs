fn main() -> Result<(), slint_build::CompileError> {
    // Traduce il file .slint in codice Rust durante la compilazione. Stile fisso,
    // così l'aspetto è lo stesso su Windows e Ubuntu.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/main.slint", config)
}
