fn main() {
    println!("cargo:rerun-if-changed=csrc/zenz_llama.c");
    println!("cargo:rerun-if-env-changed=LIBLLAMA_INCLUDE_DIR");
    println!("cargo:rerun-if-env-changed=LIBLLAMA_LIB_DIR");

    #[cfg(feature = "llama")]
    {
        let mut build = cc::Build::new();
        build
            .file("csrc/zenz_llama.c")
            .opt_level(3)
            .flag_if_supported("-Wno-deprecated-declarations")
            .flag_if_supported("-Wno-unused-parameter");

        if let (Ok(inc), Ok(lib)) = (
            std::env::var("LIBLLAMA_INCLUDE_DIR"),
            std::env::var("LIBLLAMA_LIB_DIR"),
        ) {
            build.include(&inc);
            println!("cargo:rustc-link-search=native={lib}");
            println!("cargo:rustc-link-lib=dylib=llama");
            println!("cargo:rustc-link-lib=dylib=ggml");
            println!("cargo:rustc-link-lib=dylib=ggml-base");
        } else if let Ok(lib) = pkg_config::Config::new().probe("llama") {
            for inc in lib.include_paths {
                build.include(inc);
            }
        } else {
            // Fallback to standard system paths
            println!("cargo:rustc-link-lib=dylib=llama");
            println!("cargo:rustc-link-lib=dylib=ggml");
            println!("cargo:rustc-link-lib=dylib=ggml-base");
        }

        build.compile("ckk_zenz_llama");
    }
}
