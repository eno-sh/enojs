#![cfg(all(feature = "js", feature = "node-std", unix))]

use std::process::Command;

#[test]
fn fork_exchanges_json_and_advanced_messages() {
    let output = Command::new(env!("CARGO_BIN_EXE_eno"))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/child_process_fork.mjs"
        ))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/child_process_fork_child.cjs"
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
        String::from_utf8_lossy(&output.stdout).contains("fork IPC checks passed"),
        "fork checks did not all complete\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
