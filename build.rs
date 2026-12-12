fn main() {
    println!("cargo:rerun-if-env-changed=GIZLET_RAYLIB_LIB");
    if std::env::var_os("CARGO_FEATURE_GIZLET_OS").is_some() {
        if let Some(directory) = std::env::var_os("GIZLET_RAYLIB_LIB") {
            println!(
                "cargo:rustc-link-search=native={}",
                directory.to_string_lossy()
            );
        }
    }
}
