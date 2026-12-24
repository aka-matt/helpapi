//! Exercise the actual CLI against a loopback HTTP peer, including error bodies.
use std::{
    io::{Read, Write},
    net::TcpListener,
    process::{Command, Output},
    time::{Duration, Instant},
};

fn exchange(args: &[&str], status: &str) -> (Output, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!(
        "http://{}/items/42?lang=zh&x=2",
        listener.local_addr().unwrap()
    );
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Length: 7\r\nSet-Cookie: private-token\r\nConnection: close\r\n\r\n<test/>"
    );
    let peer = std::thread::spawn(move || {
        let start = Instant::now();
        let mut stream = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && start.elapsed() < Duration::from_secs(5) =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("{e}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut data = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let n = stream.read(&mut buf).unwrap();
            assert_ne!(n, 0);
            data.extend_from_slice(&buf[..n]);
            if let Some((head, body)) = String::from_utf8_lossy(&data).split_once("\r\n\r\n") {
                let size = head
                    .lines()
                    .filter_map(|line| line.strip_prefix("content-length: "))
                    .next()
                    .unwrap_or("0")
                    .parse::<usize>()
                    .unwrap();
                if body.len() >= size {
                    break;
                }
            }
        }
        stream.write_all(response.as_bytes()).unwrap();
        String::from_utf8(data).unwrap()
    });
    let out = Command::new(env!("CARGO_BIN_EXE_mock-api"))
        .args(["send", &url])
        .args(args)
        .output()
        .unwrap();
    (out, peer.join().unwrap())
}

#[test]
fn sends_query_headers_and_json() {
    let (out, raw) = exchange(
        &[
            "-X",
            "PATCH",
            "-H",
            "X-Test: one",
            "-H",
            "X-Other: two",
            "-d",
            r#"{"id":42}"#,
        ],
        "201 Created",
    );
    assert!(out.status.success());
    assert!(raw.starts_with("PATCH /items/42?lang=zh&x=2 HTTP/1.1"));
    assert!(raw.contains("x-test: one") && raw.contains("x-other: two"));
    assert!(raw.contains("content-type: application/json"));
    assert!(raw.ends_with(r#"{"id":42}"#));
    assert_eq!(out.stdout, b"<test/>");
    let info = String::from_utf8(out.stderr).unwrap();
    assert!(info.contains("HTTP 201") && !info.contains("private-token"));
}

#[test]
fn soap_headers_and_fault_body() {
    for v in ["1.1", "1.2"] {
        let file = if v == "1.1" {
            "../../examples/soap11.xml"
        } else {
            "../../examples/soap12.xml"
        };
        let (out, raw) = exchange(
            &["--soap", v, "--action", "urn:Greet", "--body-file", file],
            "500 Fault",
        );
        assert!(raw.starts_with("POST "));
        assert!(raw.ends_with(&std::fs::read_to_string(file).unwrap()));
        if v == "1.1" {
            assert!(raw.contains("content-type: text/xml; charset=utf-8"));
            assert!(raw.contains("soapaction: \"urn:Greet\""));
        } else {
            assert!(raw.contains(
                "content-type: application/soap+xml; charset=utf-8; action=\"urn:Greet\""
            ));
            assert!(!raw.contains("soapaction:"));
        }
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(out.stdout, b"<test/>");
    }
}

#[test]
fn invalid_requests_fail_without_printing_secrets() {
    for args in [
        vec!["--soap", "1.1"],
        vec!["--action", "foo"],
        vec!["-H", "Authorization: secret\nx: injected"],
        vec!["--timeout-ms", "0"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_mock-api"))
            .args(["send", "http://localhost:1"])
            .args(args)
            .output()
            .unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(!out.status.success() && err.contains("Request failed") && !err.contains("secret"));
    }
}
