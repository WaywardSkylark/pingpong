// SPDX-License-Identifier: GPL-2.0-or-later
//! Tests against a real SSH server. They run only when PINGPONG_TEST_PORT is set, with:
//!   PINGPONG_TEST_USER / PINGPONG_TEST_PASSWORD   an account that takes that password
//!   PINGPONG_TEST_KEY                              a private key the account accepts (no passphrase)
//!   PINGPONG_TEST_ENC_KEY / PINGPONG_TEST_ENC_PASS a passphrase-protected key it accepts
//! HOME should point at a scratch folder: the host's key is written to its known_hosts.
use pingpong::config::Host;
use pingpong::ssh::{self, Answer, Cmd, Conn, Event};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.is_empty())
}

fn host(key: &str) -> Option<Host> {
    Some(Host {
        name: "test".into(),
        address: "127.0.0.1".into(),
        port: env("PINGPONG_TEST_PORT")?.parse().ok()?,
        user: env("PINGPONG_TEST_USER")?,
        key_file: key.into(),
        ..Default::default()
    })
}

/// Waits for an event `want` picks out, answering sign-in questions on the way.
fn wait<T>(conn: &Conn, secret: Option<&str>, mut want: impl FnMut(&Event) -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let ev = conn.events.recv_timeout(end.saturating_duration_since(Instant::now())).expect("timed out waiting for an event");
        if let Some(v) = want(&ev) {
            return v;
        }
        match ev {
            Event::AskHostKey { .. } => conn.answer.send(Answer::HostKey(true)).unwrap(),
            Event::AskSecret { .. } => conn.answer.send(Answer::Secret(secret.map(str::to_string))).unwrap(),
            Event::Closed(why) => panic!("closed early: {why}"),
            Event::Error(e) => panic!("error: {e}"),
            _ => {}
        }
    }
}

fn open(rt: &tokio::runtime::Runtime, h: Host, secret: Option<&str>) -> Conn {
    let conn = ssh::connect(rt.handle(), h, Vec::new(), 80, 24, Arc::new(|| {}));
    wait(&conn, secret, |e| matches!(e, Event::Connected).then_some(()));
    conn
}

fn output_until(conn: &Conn, needle: &str) -> String {
    let mut all = String::new();
    wait(conn, None, |e| {
        if let Event::Output(b) = e {
            all.push_str(&String::from_utf8_lossy(b));
        }
        all.contains(needle).then_some(())
    });
    all
}

#[test]
fn shell_files_and_sign_in() {
    let Some(_) = env("PINGPONG_TEST_PORT") else {
        eprintln!("skipped: PINGPONG_TEST_PORT isn't set");
        return;
    };
    let rt = tokio::runtime::Runtime::new().unwrap();

    // a key file; the host is new, so its key is asked about and then remembered
    let key = env("PINGPONG_TEST_KEY").unwrap();
    let conn = ssh::connect(rt.handle(), host(&key).unwrap(), Vec::new(), 80, 24, Arc::new(|| {}));
    let known = dirs::home_dir().map(|h| h.join(".ssh").join("known_hosts")).is_some_and(|p| {
        std::fs::read_to_string(p).is_ok_and(|t| t.contains(&format!("[127.0.0.1]:{}", env("PINGPONG_TEST_PORT").unwrap())))
    });
    let mut asked = false;
    loop {
        match conn.events.recv_timeout(Duration::from_secs(20)).unwrap() {
            Event::AskHostKey { fingerprint, .. } => {
                assert!(fingerprint.starts_with("SHA256:"));
                asked = true;
                conn.answer.send(Answer::HostKey(true)).unwrap();
            }
            Event::Connected => break,
            Event::Closed(why) => panic!("closed: {why}"),
            _ => {}
        }
    }
    assert_eq!(asked, !known, "a host's key is asked about only the first time");

    // the shell runs a command, and a resize reaches it
    conn.cmd.send(Cmd::Input(b"echo ping$((40+2))pong\r".to_vec())).unwrap();
    output_until(&conn, "ping42pong");
    conn.cmd.send(Cmd::Resize(132, 43)).unwrap();
    conn.cmd.send(Cmd::Input(b"stty size\r".to_vec())).unwrap();
    output_until(&conn, "43 132");

    // files: the home folder is listed, then make a folder, upload, rename, download, delete
    conn.cmd.send(Cmd::List(".".into())).unwrap();
    let (home, _) = wait(&conn, None, |e| match e {
        Event::Listing { path, entries } => Some((path.clone(), entries.clone())),
        _ => None,
    });
    let dir = ssh::remote_join(&home, "pingpong-test");
    conn.cmd.send(Cmd::Mkdir(dir.clone())).unwrap();
    let entries = wait(&conn, None, |e| match e {
        Event::Listing { entries, .. } => Some(entries.clone()),
        _ => None,
    });
    assert!(entries.iter().any(|e| e.name == "pingpong-test" && e.is_dir));

    let tmp = std::env::temp_dir().join(format!("pingpong-test-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let data: Vec<u8> = (0..300_000u32).map(|i| (i * 31 % 251) as u8).collect();
    std::fs::write(tmp.join("up.bin"), &data).unwrap();
    conn.cmd.send(Cmd::Upload { local: tmp.join("up.bin"), remote: ssh::remote_join(&dir, "up.bin"), tag: 0 }).unwrap();
    wait(&conn, None, |e| match e {
        Event::Transfer { finished: true, error, upload: true, .. } => {
            assert!(error.is_none(), "{error:?}");
            Some(())
        }
        _ => None,
    });
    conn.cmd.send(Cmd::Rename { from: ssh::remote_join(&dir, "up.bin"), to: ssh::remote_join(&dir, "renamed.bin") }).unwrap();
    let entries = wait(&conn, None, |e| match e {
        Event::Listing { path, entries } if *path == dir => Some(entries.clone()),
        _ => None,
    });
    let entries = if entries.iter().any(|e| e.name == "renamed.bin") {
        entries
    } else {
        wait(&conn, None, |e| match e {
            Event::Listing { path, entries } if *path == dir && entries.iter().any(|e| e.name == "renamed.bin") => Some(entries.clone()),
            _ => None,
        })
    };
    let f = entries.iter().find(|e| e.name == "renamed.bin").unwrap();
    assert_eq!(f.size, data.len() as u64);
    assert!(!f.is_dir && f.modified.is_some());

    conn.cmd.send(Cmd::Download { remote: ssh::remote_join(&dir, "renamed.bin"), local: tmp.join("down.bin"), tag: 0 }).unwrap();
    wait(&conn, None, |e| match e {
        Event::Transfer { finished: true, error, upload: false, .. } => {
            assert!(error.is_none(), "{error:?}");
            Some(())
        }
        _ => None,
    });
    assert_eq!(std::fs::read(tmp.join("down.bin")).unwrap(), data, "what comes back is what went up");

    conn.cmd.send(Cmd::Delete { path: dir.clone(), is_dir: true }).unwrap();
    let entries = wait(&conn, None, |e| match e {
        Event::Listing { path, entries } if *path == home => Some(entries.clone()),
        _ => None,
    });
    assert!(!entries.iter().any(|e| e.name == "pingpong-test"), "a folder is deleted with what's in it");
    std::fs::remove_dir_all(&tmp).unwrap();

    conn.cmd.send(Cmd::Disconnect).unwrap();
    loop {
        if let Event::Closed(_) = conn.events.recv_timeout(Duration::from_secs(10)).unwrap() {
            break;
        }
    }

    // a password, with the host now known (a question about its key would fail in wait's panic below)
    let pass = env("PINGPONG_TEST_PASSWORD").unwrap();
    let conn = ssh::connect(rt.handle(), host("/nonexistent/key").unwrap(), Vec::new(), 80, 24, Arc::new(|| {}));
    loop {
        match conn.events.recv_timeout(Duration::from_secs(20)).unwrap() {
            Event::AskHostKey { .. } => panic!("a known host isn't asked about again"),
            Event::AskSecret { .. } => conn.answer.send(Answer::Secret(Some(pass.clone()))).unwrap(),
            Event::Connected => break,
            Event::Closed(why) => panic!("closed: {why}"),
            _ => {}
        }
    }
    conn.cmd.send(Cmd::Input(b"exit\r".to_vec())).unwrap();
    wait_closed(&conn);

    // a wrong password is refused, three times, then the connection gives up
    let conn = ssh::connect(rt.handle(), host("/nonexistent/key").unwrap(), Vec::new(), 80, 24, Arc::new(|| {}));
    let mut asks = 0;
    loop {
        match conn.events.recv_timeout(Duration::from_secs(30)).unwrap() {
            Event::AskSecret { .. } => {
                asks += 1;
                conn.answer.send(Answer::Secret(Some("wrong".into()))).unwrap();
            }
            Event::Connected => panic!("signed in with a wrong password"),
            Event::Closed(_) => break,
            _ => {}
        }
    }
    assert!(asks >= 3);

    // a key with a passphrase
    let conn = open(&rt, host(&env("PINGPONG_TEST_ENC_KEY").unwrap()).unwrap(), Some(&env("PINGPONG_TEST_ENC_PASS").unwrap()));
    conn.cmd.send(Cmd::Disconnect).unwrap();
    wait_closed(&conn);
}

fn wait_closed(conn: &Conn) {
    loop {
        if let Event::Closed(_) = conn.events.recv_timeout(Duration::from_secs(10)).unwrap() {
            break;
        }
    }
}

/// A host whose key differs from the one in known_hosts is refused, with no question asked.
#[test]
fn changed_host_key_is_refused() {
    let Some(mut h) = host("") else { return };
    let Some(home) = dirs::home_dir() else { return };
    // the same server under another name, with a different key on file for that name
    h.address = "localhost".into();
    let kh = home.join(".ssh").join("known_hosts");
    std::fs::create_dir_all(kh.parent().unwrap()).unwrap();
    let mut text = std::fs::read_to_string(&kh).unwrap_or_default();
    text.push_str(&format!("[localhost]:{} ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFSs8PqEUOPyJL4cYjqNQk1OjGbUGZOcMdBmvFa7VbfG\n", h.port));
    std::fs::write(&kh, text).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let conn = ssh::connect(rt.handle(), h, Vec::new(), 80, 24, Arc::new(|| {}));
    loop {
        match conn.events.recv_timeout(Duration::from_secs(20)).unwrap() {
            Event::AskHostKey { .. } | Event::AskSecret { .. } | Event::Connected => panic!("a changed key must end the connection"),
            Event::Closed(why) => {
                assert!(why.contains("CHANGED"), "{why}");
                break;
            }
            _ => {}
        }
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Reads the first bytes a server sends on a new connection (an SSH server says "SSH-2.0-...").
fn greeting(mut s: std::net::TcpStream) -> String {
    use std::io::Read;
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut buf = [0u8; 8];
    s.read_exact(&mut buf).unwrap();
    String::from_utf8_lossy(&buf).to_string()
}

/// Local, remote and SOCKS tunnels all carry a connection, and a port in use is reported.
#[test]
fn tunnels() {
    use pingpong::config::{Forward, ForwardKind};
    use std::io::{Read, Write};
    let Some(key) = env("PINGPONG_TEST_KEY") else { return };
    let mut h = host(&key).unwrap();
    let ssh_port = h.port;
    let (local, socks, remote) = (free_port(), free_port(), free_port());
    // this side's end of the remote tunnel: a little server that says "pong"
    let target = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let target_port = target.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in target.incoming() {
            let _ = s.unwrap().write_all(b"pong-from-here");
        }
    });
    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    h.forwards = vec![
        Forward { kind: ForwardKind::Local, listen_port: local, target_host: "127.0.0.1".into(), target_port: ssh_port },
        Forward { kind: ForwardKind::Dynamic, listen_port: socks, ..Default::default() },
        Forward { kind: ForwardKind::Remote, listen_port: remote, target_host: "127.0.0.1".into(), target_port },
        Forward { kind: ForwardKind::Local, listen_port: busy.local_addr().unwrap().port(), target_host: "127.0.0.1".into(), target_port: 1 },
    ];
    let rt = tokio::runtime::Runtime::new().unwrap();
    let conn = ssh::connect(rt.handle(), h, Vec::new(), 80, 24, Arc::new(|| {}));
    let mut seen = [None; 4];
    wait(&conn, None, |e| {
        if let Event::Tunnel { index, ok, .. } = e {
            seen[*index] = Some(*ok);
        }
        seen.iter().all(|s| s.is_some()).then_some(())
    });
    assert_eq!(seen, [Some(true), Some(true), Some(true), Some(false)], "three open, and the one on a port in use says so");

    // local: this computer's port leads to the SSH server itself, as seen from the server
    assert_eq!(greeting(std::net::TcpStream::connect(("127.0.0.1", local)).unwrap()), "SSH-2.0-");

    // SOCKS5: ask the proxy for the same place, by name
    let mut s = std::net::TcpStream::connect(("127.0.0.1", socks)).unwrap();
    s.write_all(&[5, 1, 0]).unwrap();
    let mut two = [0u8; 2];
    s.read_exact(&mut two).unwrap();
    assert_eq!(two, [5, 0]);
    let name = b"localhost";
    let mut req = vec![5, 1, 0, 3, name.len() as u8];
    req.extend_from_slice(name);
    req.extend_from_slice(&ssh_port.to_be_bytes());
    s.write_all(&req).unwrap();
    let mut reply = [0u8; 10];
    s.read_exact(&mut reply).unwrap();
    assert_eq!(reply[1], 0, "the proxy connected");
    assert_eq!(greeting(s), "SSH-2.0-");

    // SOCKS5 to a port nothing listens on is refused, not left hanging
    let mut s = std::net::TcpStream::connect(("127.0.0.1", socks)).unwrap();
    s.write_all(&[5, 1, 0, 5, 1, 0, 1, 127, 0, 0, 1, 0, 1]).unwrap();
    let mut reply = [0u8; 12];
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.read_exact(&mut reply).unwrap();
    assert_eq!((reply[0], reply[1], reply[3]), (5, 0, 5), "greeting accepted, then the connection refused");

    // remote: the server's port leads back to the little server on this side
    let mut s = std::net::TcpStream::connect(("127.0.0.1", remote)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut got = String::new();
    s.read_to_string(&mut got).unwrap();
    assert_eq!(got, "pong-from-here");

    // the tunnels close with the connection
    conn.cmd.send(Cmd::Disconnect).unwrap();
    wait_closed(&conn);
    std::thread::sleep(Duration::from_millis(300));
    assert!(std::net::TcpStream::connect(("127.0.0.1", local)).is_err(), "the local port is released");
}

/// A connection through a jump host signs in to both, and a missing or looping jump says so.
#[test]
fn jump_hosts() {
    let Some(key) = env("PINGPONG_TEST_KEY") else { return };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut gate = host(&key).unwrap();
    gate.name = "gate".into();
    let mut inner = host(&key).unwrap();
    inner.name = "inner".into();
    inner.jump = "gate".into();
    let conn = ssh::connect(rt.handle(), inner.clone(), vec![gate.clone(), inner.clone()], 80, 24, Arc::new(|| {}));
    let mut through = false;
    wait(&conn, None, |e| {
        if let Event::Status(s) = e {
            through |= s.contains("through gate");
        }
        matches!(e, Event::Connected).then_some(())
    });
    assert!(through);
    conn.cmd.send(Cmd::Input(b"echo via$((1+1))jump\r".to_vec())).unwrap();
    output_until(&conn, "via2jump");
    conn.cmd.send(Cmd::Disconnect).unwrap();
    wait_closed(&conn);

    let closed = |h: pingpong::config::Host, all: Vec<pingpong::config::Host>| {
        let conn = ssh::connect(rt.handle(), h, all, 80, 24, Arc::new(|| {}));
        loop {
            match conn.events.recv_timeout(Duration::from_secs(30)).unwrap() {
                Event::Connected => panic!("connected"),
                Event::AskHostKey { .. } => conn.answer.send(Answer::HostKey(true)).unwrap(),
                Event::Closed(why) => return why,
                _ => {}
            }
        }
    };
    let mut lost = inner.clone();
    lost.jump = "nowhere".into();
    assert!(closed(lost, vec![gate.clone()]).contains("isn't among your saved connections"));
    // two that point at each other
    let mut a = gate.clone();
    a.jump = "inner".into();
    assert!(closed(inner.clone(), vec![a, inner]).contains("Too many jump hosts"));
}

/// A folder goes up and comes back with everything in it.
#[test]
fn folders_transfer_whole() {
    let Some(key) = env("PINGPONG_TEST_KEY") else { return };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let conn = open(&rt, host(&key).unwrap(), None);
    conn.cmd.send(Cmd::List(".".into())).unwrap();
    let home = wait(&conn, None, |e| match e {
        Event::Listing { path, .. } => Some(path.clone()),
        _ => None,
    });
    let tmp = std::env::temp_dir().join(format!("pingpong-tree-{}", std::process::id()));
    let src = tmp.join("src");
    std::fs::create_dir_all(src.join("a/b")).unwrap();
    std::fs::create_dir_all(src.join("empty")).unwrap();
    std::fs::write(src.join("top.txt"), b"top").unwrap();
    std::fs::write(src.join("a/one.bin"), vec![7u8; 150_000]).unwrap();
    std::fs::write(src.join("a/b/two with space.txt"), b"deep").unwrap();
    let remote = ssh::remote_join(&home, "pingpong-tree");
    conn.cmd.send(Cmd::Upload { local: src.clone(), remote: remote.clone(), tag: 0 }).unwrap();
    let total = wait(&conn, None, |e| match e {
        Event::Transfer { finished: true, error, upload: true, total, .. } => {
            assert!(error.is_none(), "{error:?}");
            Some(*total)
        }
        _ => None,
    });
    assert_eq!(total, 150_007, "progress counts every file's bytes");
    let back = tmp.join("back");
    conn.cmd.send(Cmd::Download { remote: remote.clone(), local: back.clone(), tag: 0 }).unwrap();
    wait(&conn, None, |e| match e {
        Event::Transfer { finished: true, error, upload: false, .. } => {
            assert!(error.is_none(), "{error:?}");
            Some(())
        }
        _ => None,
    });
    assert_eq!(std::fs::read(back.join("top.txt")).unwrap(), b"top");
    assert_eq!(std::fs::read(back.join("a/one.bin")).unwrap(), vec![7u8; 150_000]);
    assert_eq!(std::fs::read(back.join("a/b/two with space.txt")).unwrap(), b"deep");
    assert!(back.join("empty").is_dir(), "empty folders come along");
    conn.cmd.send(Cmd::Delete { path: remote, is_dir: true }).unwrap();
    wait(&conn, None, |e| matches!(e, Event::Listing { .. }).then_some(()));
    std::fs::remove_dir_all(&tmp).unwrap();
    conn.cmd.send(Cmd::Disconnect).unwrap();
    wait_closed(&conn);
}
