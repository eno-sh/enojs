// Embed the same launcher shipped to npm. No downloads at compile time.
#[cfg(unix)]
fn main() {
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    let err = Command::new("/bin/sh")
        .args(["-c", include_str!("eno.sh"), "eno"])
        .args(std::env::args_os().skip(1))
        .exec();
    eprintln!("eno: could not start /bin/sh: {err}");
    std::process::exit(1);
}

#[cfg(not(unix))]
compile_error!("This Eno.js launcher requires Linux or macOS. Windows v0.1.0 is experimental Wasm-only; other operating systems are coming soon.");
