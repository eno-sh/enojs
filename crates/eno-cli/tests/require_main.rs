#![cfg(all(feature = "js", feature = "node-std"))]

use std::process::Command;

#[test]
fn commonjs_require_main_points_to_entry_module() {
    let output = Command::new(env!("CARGO_BIN_EXE_eno"))
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/require_main_entry.cjs"))
        .output()
        .expect("failed to start eno");

    assert!(
        output.status.success(),
        "eno exited with {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("require.main checks passed"));
}
