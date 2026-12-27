fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_bundled_translations("lang")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("UI compiles");

    // The icon and the version that Windows shows for the program. Rendered from
    // `ui/icons/inkeeper.svg`.
    println!("cargo:rerun-if-changed=inkeeper.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        winresource::WindowsResource::new()
            .set_icon("inkeeper.ico")
            // The task manager shows this as the name.
            .set("FileDescription", "Inkeeper")
            .set("ProductName", "Inkeeper")
            .compile()
            .expect("resources compile");
    }
}
