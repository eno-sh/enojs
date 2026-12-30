#![cfg(all(feature = "js", feature = "node-std"))]

use std::process::Command;

#[test]
fn process_cpu_usage_returns_microsecond_counters_and_deltas() {
    let output = Command::new(env!("CARGO_BIN_EXE_eno"))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/process_cpu_usage.mjs"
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
        String::from_utf8_lossy(&output.stdout).contains("process cpuUsage checks passed"),
        "cpuUsage checks did not complete\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
