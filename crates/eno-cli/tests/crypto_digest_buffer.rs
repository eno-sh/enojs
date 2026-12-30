#![cfg(all(feature = "js", feature = "node-std"))]

use std::process::Command;

#[test]
fn hash_and_hmac_digest_accept_buffer_encoding() {
    let output = Command::new(env!("CARGO_BIN_EXE_eno"))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/crypto_digest_buffer.mjs"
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
        String::from_utf8_lossy(&output.stdout).contains("crypto digest buffer checks passed"),
        "digest checks did not all complete"
    );
}
