use std::{env, fs, io};

fn main() {
    println!("cargo:rerun-if-changed=../../BUILD_NUMBER");
    println!("cargo:rerun-if-env-changed=TETHER_VERSION_CODE");
    let raw = env::var("TETHER_VERSION_CODE").unwrap_or_else(|_| {
        match fs::read_to_string("../../BUILD_NUMBER") {
            Ok(value) => value,
            Err(e) if e.kind() == io::ErrorKind::NotFound => "1".into(),
            Err(e) => panic!("无法读取 BUILD_NUMBER：{e}"),
        }
    });
    let code = raw
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .expect("TETHER_VERSION_CODE / BUILD_NUMBER 必须是正整数");
    println!("cargo:rustc-env=TETHER_COMPILED_VERSION_CODE={code}");
}
