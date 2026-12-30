#![cfg(all(feature = "js", feature = "node-std", unix))]

use std::process::Command;

#[test]
fn promise_readlink_preserves_target_encoding_and_errors() {
    let output = Command::new(env!("CARGO_BIN_EXE_eno"))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fs_readlink.mjs"
        ))
        .output()
        .expect("failed to start eno");

    assert!(
        output.status.success(),
        "eno exited with {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("fs.promises.readlink checks passed"),
        "readlink checks did not all complete"
    );
}
