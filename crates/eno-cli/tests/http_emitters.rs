#![cfg(all(feature = "js", feature = "node-std"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn http_and_stream_emitters_preserve_prototypes_and_listeners() {
    let output = Command::new(env!("CARGO_BIN_EXE_eno"))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/http_emitters.mjs"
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
        String::from_utf8_lossy(&output.stdout).contains("HTTP and stream emitter checks passed"),
        "fixture did not reach its assertions"
    );
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn fs_write_sync_overloads_match_expected_results() {
    let output = Command::new(env!("CARGO_BIN_EXE_eno"))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fs_write_sync.mjs"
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
        String::from_utf8_lossy(&output.stdout).contains("fs.writeSync checks passed"),
        "fixture did not reach its assertions"
    );
}

#[test]
fn http_server_emitters_are_isolated_across_keep_alive_requests() {
    let mut server = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_eno"))
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/http_server_emitters.mjs"
            ))
            .stdout(Stdio::piped())
            .spawn()
            .expect("failed to start test server"),
    );
    let stdout = server.0.stdout.take().expect("server stdout is missing");
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = send.send(result.map(|_| line));
    });
    let ready = receive
        .recv_timeout(Duration::from_secs(20))
        .expect("server did not become ready")
        .expect("failed to read server startup message");
    let port: u16 = ready
        .trim()
        .strip_prefix("READY ")
        .expect("unexpected server startup message")
        .parse()
        .expect("server returned an invalid port");

    for connection in 0..2 {
        let stream = TcpStream::connect(("127.0.0.1", port)).expect("server connection failed");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut reader = BufReader::new(stream);

        for request in 0..2 {
            let body = format!("message-{connection}-{request}");
            write!(
                reader.get_mut(),
                "POST /echo HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            )
            .expect("request write failed");

            let mut line = String::new();
            reader
                .read_line(&mut line)
                .expect("missing response status");
            assert!(
                line.starts_with("HTTP/1.1 200"),
                "unexpected response: {line}"
            );
            let mut content_length = None;
            loop {
                line.clear();
                let bytes_read = reader
                    .read_line(&mut line)
                    .expect("missing response headers");
                assert!(
                    bytes_read > 0,
                    "server closed before sending response headers"
                );
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        content_length = Some(value.trim().parse::<usize>().unwrap());
                    }
                }
            }
            let mut payload = vec![0; content_length.expect("missing content-length")];
            reader
                .read_exact(&mut payload)
                .expect("incomplete response body");
            let json: serde_json::Value = serde_json::from_slice(&payload).expect("invalid JSON");
            assert_eq!(
                json,
                serde_json::json!({
                    "calls": {"request": 1, "response": 1, "socket": 1, "finish": 0},
                    "isolated": true,
                    "method": "POST",
                    "body": body,
                })
            );
        }
    }

    let stream = TcpStream::connect(("127.0.0.1", port)).expect("late-end connection failed");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    write!(
        reader.get_mut(),
        "GET /late-end HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    )
    .expect("late-end request write failed");
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .expect("missing late-end response status");
    assert!(
        line.starts_with("HTTP/1.1 200"),
        "unexpected late-end response: {line}"
    );
    let mut content_length = None;
    loop {
        line.clear();
        let bytes_read = reader
            .read_line(&mut line)
            .expect("missing late-end response headers");
        assert!(
            bytes_read > 0,
            "server closed before late-end response headers"
        );
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = Some(value.trim().parse::<usize>().unwrap());
            }
        }
    }
    let mut payload = vec![0; content_length.expect("missing late-end content-length")];
    reader
        .read_exact(&mut payload)
        .expect("incomplete late-end response body");
    assert_eq!(payload, b"late-end");
}
