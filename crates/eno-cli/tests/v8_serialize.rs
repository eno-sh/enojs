#![cfg(all(feature = "js", feature = "node-std"))]

use std::process::Command;

#[test]
fn v8_serialization_round_trips_structured_values() {
    let output = Command::new(env!("CARGO_BIN_EXE_eno"))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/v8_serialize.mjs"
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
        String::from_utf8_lossy(&output.stdout)
            .contains("v8 structured serialization checks passed"),
        "serialization checks did not all complete"
    );
}
