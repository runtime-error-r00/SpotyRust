fn main() -> Result<(), slint_build::CompileError> {
    // Traduce il file .slint in codice Rust durante la compilazione.
    slint_build::compile("ui/main.slint")
}
