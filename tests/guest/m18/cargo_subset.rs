//! Exercise Cargo platform parsing and target matching with no filesystem writes.
use cargo_platform::Platform;

fn main() {
    let linux: Platform = "x86_64-unknown-linux-musl".parse().unwrap();
    assert!(linux.matches("x86_64-unknown-linux-musl", &[]));
    assert!(!linux.matches("x86_64-pc-windows-msvc", &[]));
    assert!("cfg(".parse::<Platform>().is_err());
    println!("cargo subset ok");
}
