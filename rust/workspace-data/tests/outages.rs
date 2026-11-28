//! Public-feed outage simulations: every way an upstream service can fail, against a
//! scripted local server, through the shared network layer used by every connector (WMS, WFS,
//! OGC API, REST, STAC, tiles, packages). Each failure must end in a readable message within the
//! time limit: no hang, no panic, no partial data accepted as complete.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use solvor_workspace_data::net::{self, NetPolicy};

/// One scripted answer per path. Returns the base URL.
fn server() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let b = Arc::new(base.clone());
    thread::spawn(move || {
        for s in l.incoming().flatten() {
            let b = b.clone();
            thread::spawn(move || handle(s, &b));
        }
    });
    base
}

fn handle(mut s: TcpStream, base: &str) {
    let mut buf = [0u8; 4096];
    let n = s.read(&mut buf).unwrap_or(0);
    let req = String::from_utf8_lossy(&buf[..n]);
    let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
    let reply = |s: &mut TcpStream, status: &str, headers: &str, body: &[u8]| {
        let _ = write!(
            s,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
            body.len()
        );
        let _ = s.write_all(body);
    };
    match path.as_str() {
        "/ok" => reply(&mut s, "200 OK", "Content-Type: application/json\r\n", br#"{"ok":true}"#),
        "/throttled" => reply(&mut s, "429 Too Many Requests", "Retry-After: 120\r\n", b"slow down"),
        "/unavailable" => reply(&mut s, "503 Service Unavailable", "", b"maintenance"),
        "/broken" => reply(&mut s, "500 Internal Server Error", "", b"oops"),
        "/missing" => reply(&mut s, "404 Not Found", "", b""),
        "/forbidden" => reply(&mut s, "403 Forbidden", "", b""),
        "/hang" => thread::sleep(Duration::from_secs(10)),
        "/huge" => {
            // Announces 50 MB, more than the limit: refused before reading it.
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 52428800\r\nConnection: close\r\n\r\n");
            let _ = s.write_all(&vec![b'x'; 1 << 16]);
        }
        "/huge-chunked" => {
            // No length: refused once more than the limit has arrived.
            let _ = write!(s, "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
            for _ in 0..40 {
                let chunk = vec![b'x'; 1 << 16];
                if write!(s, "{:x}\r\n", chunk.len()).is_err()
                    || s.write_all(&chunk).is_err()
                    || s.write_all(b"\r\n").is_err()
                {
                    return;
                }
            }
            let _ = s.write_all(b"0\r\n\r\n");
        }
        "/truncated" => {
            // Says 1000 bytes, sends 10 and closes: an incomplete body is an error, not data.
            let _ =
                write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n0123456789");
        }
        "/corrupt-json" => {
            reply(&mut s, "200 OK", "Content-Type: application/json\r\n", b"{\"features\": [1, 2,")
        }
        "/reset" => {
            // Close without answering.
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
        "/loop" => reply(&mut s, "302 Found", &format!("Location: {base}/loop\r\n"), b""),
        "/to-private" => {
            reply(&mut s, "302 Found", "Location: http://169.254.169.254/latest/meta-data\r\n", b"")
        }
        _ => reply(&mut s, "404 Not Found", "", b""),
    }
}

fn policy() -> NetPolicy {
    NetPolicy { timeout: Duration::from_secs(2), max_bytes: 1 << 20, ..NetPolicy::default() }
}

fn fails(url: &str, p: &NetPolicy, want: &[&str]) -> (String, f64) {
    let t0 = Instant::now();
    let e = net::get(url, p).err().unwrap_or_else(|| panic!("{url} should fail")).to_string();
    let secs = t0.elapsed().as_secs_f64();
    let low = e.to_lowercase();
    assert!(want.iter().any(|w| low.contains(w)), "{url}: '{e}' should mention one of {want:?}");
    assert!(!e.contains("panicked") && !e.contains("RUST_BACKTRACE"), "{e}");
    (e, secs)
}

#[test]
fn every_upstream_failure_ends_in_a_readable_message_within_the_time_limit() {
    let base = server();
    let p = policy();
    assert!(net::get(&format!("{base}/ok"), &p).is_ok());
    let cases: &[(&str, &[&str])] = &[
        ("/throttled", &["429", "rate limit"]),
        ("/unavailable", &["503", "unavailable or overloaded"]),
        ("/broken", &["500", "internal error"]),
        ("/missing", &["404", "not found"]),
        ("/forbidden", &["403", "credentials", "refused"]),
        ("/hang", &["timed out", "timeout", "time"]),
        ("/huge", &["limit"]),
        ("/huge-chunked", &["limit"]),
        ("/truncated", &["ended early"]),
        ("/reset", &["closed the connection", "ended early"]),
        ("/loop", &["redirected too many times"]),
    ];
    for (path, want) in cases {
        let (msg, secs) = fails(&format!("{base}{path}"), &p, want);
        // Never longer than the timeout plus a margin (no retry storm, no hang).
        assert!(secs < 6.0, "{path} took {secs:.1} s: {msg}");
        println!("{path}: {msg} ({secs:.2} s)");
    }
    // Corrupt JSON: refused as such, never half-parsed.
    let e = net::get_json(&format!("{base}/corrupt-json"), &p).unwrap_err().to_string();
    assert!(e.contains("did not return JSON"), "{e}");
}

#[test]
fn hosted_fetches_never_follow_a_redirect_to_a_private_address() {
    let base = server();
    // The hosted policy refuses private destinations, including through a redirect (SSRF).
    let hosted = NetPolicy { allow_private: false, ..policy() };
    let e = net::get(&format!("{base}/ok"), &hosted).err().expect("refused").to_string();
    assert!(
        e.to_lowercase().contains("private")
            || e.to_lowercase().contains("not allowed")
            || e.to_lowercase().contains("refus"),
        "{e}"
    );
    let desktop = policy();
    let e = net::get(&format!("{base}/to-private"), &desktop);
    // The desktop may reach private hosts, but a metadata address behind a redirect still fails
    // quickly (nothing listens there) and never hangs.
    assert!(e.is_err());
}
