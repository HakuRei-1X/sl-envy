use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=assets/sl-envy.res");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let resource = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("assets/sl-envy.res");
    let object = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        resource
    } else {
        let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("sl-envy-icon.o");
        let compiler = env::var_os("WINDRES").unwrap_or_else(|| "x86_64-w64-mingw32-windres".into());
        let status = Command::new(compiler).arg("-J").arg("res").arg("-i").arg(resource)
            .arg("-O").arg("coff").arg("-o").arg(&output).status().expect("run Windows resource compiler");
        assert!(status.success(), "could not compile the Sl-Envy icon resource");
        output
    };
    println!("cargo:rustc-link-arg-bin=sl-envy-native={}",object.display());
}
