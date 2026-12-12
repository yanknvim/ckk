fn main() {
    println!("cargo:rerun-if-changed=csrc/zenz_llama.c");
    println!("cargo:rerun-if-env-changed=LIBLLAMA_INCLUDE_DIR");
    println!("cargo:rerun-if-env-changed=LIBLLAMA_LIB_DIR");
    println!("cargo:rerun-if-env-changed=LIBGGML_INCLUDE_DIR");
    println!("cargo:rerun-if-env-changed=LIBGGML_LIB_DIR");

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
            if let Ok(ggml_inc) = std::env::var("LIBGGML_INCLUDE_DIR") {
                build.include(&ggml_inc);
            }
            if let Ok(ggml_lib) = std::env::var("LIBGGML_LIB_DIR") {
                println!("cargo:rustc-link-search=native={ggml_lib}");
            }
            println!("cargo:rustc-link-lib=dylib=llama");
            println!("cargo:rustc-link-lib=dylib=ggml");
            println!("cargo:rustc-link-lib=dylib=ggml-base");
        } else if let Ok(lib) = pkg_config::Config::new().probe("llama") {
            for inc in lib.include_paths {
                build.include(inc);
            }
            // Homebrew splits ggml into a separate package whose include/lib dirs are not
            // listed in llama.pc; probe ggml as well when available.
            if let Ok(ggml) = pkg_config::Config::new().probe("ggml") {
                for inc in ggml.include_paths {
                    build.include(inc);
                }
            }
        } else {
            // Fallback to Homebrew prefixes on macOS and standard system paths.
            #[cfg(target_os = "macos")]
            {
                for prefix in ["/opt/homebrew", "/usr/local"] {
                    let llama_inc = format!("{prefix}/opt/llama.cpp/include");
                    let llama_lib = format!("{prefix}/opt/llama.cpp/lib");
                    let ggml_inc = format!("{prefix}/opt/ggml/include");
                    let ggml_lib = format!("{prefix}/opt/ggml/lib");
                    if std::path::Path::new(&llama_inc).exists() {
                        build.include(&llama_inc);
                    }
                    if std::path::Path::new(&llama_lib).exists() {
                        println!("cargo:rustc-link-search=native={llama_lib}");
                    }
                    if std::path::Path::new(&ggml_inc).exists() {
                        build.include(&ggml_inc);
                    }
                    if std::path::Path::new(&ggml_lib).exists() {
                        println!("cargo:rustc-link-search=native={ggml_lib}");
                    }
                }
            }
            println!("cargo:rustc-link-lib=dylib=llama");
            println!("cargo:rustc-link-lib=dylib=ggml");
            println!("cargo:rustc-link-lib=dylib=ggml-base");
        }

        build.compile("ckk_zenz_llama");
    }
}
