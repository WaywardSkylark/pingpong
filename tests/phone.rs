// SPDX-License-Identifier: GPL-2.0-or-later
//! The phone page's routes, against a real `phone::serve` and a stand-in window (no GUI): the
//! clipboard, the open tasks, a tab's terminal, the machine's status and tabs, an upload, and a line
//! typed into a tab — plus the gate in front of them (the cookie, the page's header, the PIN).
use pingpong::control::Request;
use pingpong::phone;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the stand-in window was asked, for the test to look at afterwards.
#[derive(Default)]
struct Seen {
    clip: Vec<String>,
    reads: Vec<(String, String)>,
    sends: Vec<(String, Vec<u8>)>,
    upload: Option<Vec<u8>>,
    args: Vec<(String, String, Vec<u8>)>,
}

const TASK_JSON: &str = "{\"tasks\":[{\"id\":\"t-1\",\"agent\":\"jane\",\"machine\":\"desk\",\"from\":\"you@desk\",\"age\":30,\"state\":\"given\",\"text\":\"ship it\",\"last\":5,\"stuck\":null,\"parent\":null,\"request\":\"t-1\"}]}\n";

/// One ready branch, as `tools queue`'s show gives it: a single line of JSON, all strings escaped.
const REVIEW_JSON: &str = "{\"id\":\"q1\",\"agent\":\"echo\",\"branch\":\"tools-x\",\"commit\":\"abc1234\",\"tests\":\"checks passed: 3 pass\",\"age\":5,\"base\":\"main\",\"stat\":\"1 file changed\",\"diff\":\"+two\"}\n";

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// A port the page answers on (another test process may take the one free_port just gave back).
fn start(rt: &tokio::runtime::Runtime, tx: std::sync::mpsc::Sender<Request>, pin: String) -> u16 {
    for _ in 0..20 {
        let port = free_port();
        if phone::serve(rt.handle(), tx.clone(), Arc::new(|| {}), port, TOKEN.into(), String::new(), pin.clone(), "", "me@example.com").is_ok() {
            return port;
        }
    }
    panic!("no port for the phone page");
}

/// The window's side: answers each request as the real one would, and keeps what it was asked.
fn window(seen: Arc<Mutex<Seen>>) -> std::sync::mpsc::Sender<Request> {
    let (tx, rx) = std::sync::mpsc::channel::<Request>();
    std::thread::spawn(move || {
        while let Ok(req) = rx.recv() {
            let mut s = seen.lock().unwrap();
            s.args.push((req.verb.clone(), req.tab.clone(), req.arg.clone()));
            let answer = match (req.verb.as_str(), req.tab.as_str()) {
                ("clip", "get") => Ok("shared clip ✓".to_string()),
                ("clip", "set") => {
                    s.clip.push(String::from_utf8_lossy(&req.arg).trim_start_matches('\n').to_string());
                    Ok(String::new())
                }
                ("read", tab) => {
                    s.reads.push((tab.to_string(), String::from_utf8_lossy(&req.arg).to_string()));
                    Ok(format!("last lines of {tab}"))
                }
                ("send", tab) => {
                    s.sends.push((tab.to_string(), req.arg.clone()));
                    Ok(String::new())
                }
                ("status", "") => Ok("desk  connected  load 0.52 (4 cores) · mem 4.2 of 7.2 GB · disk 47%\nagents: none running\n".to_string()),
                ("list", "") => Ok("tabs:\n  1  desk  connected  Linux\nconnections:\n  desk  me@example.com:22\n".to_string()),
                ("tasks", "") => Ok(TASK_JSON.to_string()),
                ("tools", "queue") => {
                    // (the page asks for exactly one branch's show, as JSON, and nothing else)
                    if String::from_utf8_lossy(&req.arg) == "\nshow\ntools-x\n--json" { Ok(REVIEW_JSON.to_string()) } else { Err("not the review's show".to_string()) }
                }
                ("tools", "merged") => (String::from_utf8_lossy(&req.arg) == "\nq1\nclean").then(|| "tools-x is merged (echo was told)\n".to_string()).ok_or_else(|| "not the page's merge".to_string()),
                ("tools", "sendback") => (String::from_utf8_lossy(&req.arg) == "\nq1\nneeds work").then(|| "tools-x went back (echo was told)\n".to_string()).ok_or_else(|| "not the page's send back".to_string()),
                ("file", "") => {
                    // (the upload route left the bytes in a temp file; read them while it waits)
                    let text = String::from_utf8_lossy(&req.arg).to_string();
                    let path = text.lines().nth(1).unwrap_or("").to_string();
                    s.upload = std::fs::read(&path).ok();
                    Ok("Shared note.txt (12 bytes).\n".to_string())
                }
                (v, t) => Err(format!("the stand-in window doesn't know {v} {t}")),
            };
            let _ = req.reply.send(answer);
        }
    });
    tx
}

struct Response {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Response {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// One request, with the headers it needs (a cookie, the page's own header), read to the end.
fn http(port: u16, method: &str, path: &str, cookie: Option<&str>, header: &str, body: &[u8]) -> Response {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{header}");
    if let Some(c) = cookie {
        req += &format!("Cookie: {c}\r\n");
    }
    req += &format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    s.write_all(req.as_bytes()).unwrap();
    s.write_all(body).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let at = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..at]).to_string();
    let status = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    Response { status, head, body: raw[at + 4..].to_vec() }
}

/// Sends only a request's head, announcing a body it never sends: if the page reads the body, this
/// times out instead of answering (which is the point of the test that uses it).
fn head_only(port: u16, method: &str, path: &str, content_length: usize) -> (u16, String, Duration) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let start = std::time::Instant::now();
    let req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {content_length}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).expect("the page answered without the announced body");
    let took = start.elapsed();
    let at = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..at]).to_string();
    let status = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, String::from_utf8_lossy(&raw[at + 4..]).to_string(), took)
}

/// Signs in with the address's secret; the cookie stands for it from then on.
fn sign_in(port: u16, token: &str) -> String {
    let r = http(port, "GET", &format!("/{token}/"), None, "", b"");
    assert_eq!(r.status, 303, "the secret signs in: {}", r.head);
    let at = r.head.find("pp_session=").expect("a session cookie");
    let rest = &r.head[at + "pp_session=".len()..];
    format!("pp_session={}", rest.split(';').next().unwrap())
}

/// A fresh config folder, so sessions and phone.log land in a temp folder, not the user's.
fn scratch_config() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pp-phone-routes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: this test binary has one test, and it sets this before serve() (and so before any of
    // its threads) reads the config path; nothing else in the process changes the environment.
    unsafe { std::env::set_var("PINGPONG_CONFIG_DIR", &dir) };
    dir
}

#[test]
fn the_tools_routes_and_their_gate() {
    let dir = scratch_config();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let port = start(&rt, window(seen.clone()), String::new());
    let cookie = sign_in(port, TOKEN);

    // the page itself carries the Tools tab and the upload input, and its script is allowed by hash
    let page = http(port, "GET", "/", Some(&cookie), "", b"");
    assert_eq!(page.status, 200);
    assert!(page.text().contains("data-v=\"tools\"") && page.text().contains("id=\"upfile\""));
    assert!(page.text().contains("data-review="), "the Ready-to-merge cards offer a review");
    assert!(page.head.to_lowercase().contains("content-security-policy") && page.head.contains("'sha256-"), "the page's new script is hashed into its CSP");

    // the clipboard: what's there, and text put there (with the page's own header)
    let r = http(port, "GET", "/clip", Some(&cookie), "", b"");
    assert_eq!((r.status, r.text()), (200, "shared clip ✓".to_string()));
    let r = http(port, "POST", "/clip", Some(&cookie), "X-Pingpong: 1\r\n", b"one\ntwo");
    assert_eq!(r.status, 200);
    assert_eq!(seen.lock().unwrap().clip.last().unwrap(), "one\ntwo");

    // a tab's terminal: its last N lines, by number or by name
    let r = http(port, "GET", "/read?tab=2&n=50", Some(&cookie), "", b"");
    assert_eq!((r.status, r.text()), (200, "last lines of 2".to_string()));
    assert_eq!(seen.lock().unwrap().reads.last().unwrap().clone(), ("2".to_string(), "50".to_string()));
    let _ = http(port, "GET", "/read?tab=desk%20laptop&n=1", Some(&cookie), "", b"");
    assert_eq!(seen.lock().unwrap().reads.last().unwrap().0, "desk laptop");
    assert_eq!(http(port, "GET", "/read", Some(&cookie), "", b"").status, 400, "no tab, no read");

    // the machines and the tabs, read-only
    let r = http(port, "GET", "/status", Some(&cookie), "", b"");
    assert_eq!(r.status, 200);
    assert!(r.text().starts_with("desk  connected  load 0.52"), "{}", r.text());
    let r = http(port, "GET", "/tabs", Some(&cookie), "", b"");
    assert_eq!(r.status, 200);
    assert!(r.text().contains("tabs:") && r.text().contains("connections:"));

    // the open tasks: every one with ?all=1, the requests' trees without it
    let r = http(port, "GET", "/tasks?all=1", Some(&cookie), "", b"");
    assert_eq!(r.status, 200);
    assert!(r.text().contains("\"tasks\"") && r.text().contains("ship it"));
    let _ = http(port, "GET", "/tasks", Some(&cookie), "", b"");
    let args = seen.lock().unwrap().args.clone();
    assert_eq!(String::from_utf8_lossy(&args[args.len() - 1].2), "trees");
    assert!(args.iter().rev().take(2).any(|a| String::from_utf8_lossy(&a.2) == "json"));

    // a line typed into a tab: the window gets it with an Enter, and an empty line is refused
    let r = http(port, "POST", "/type", Some(&cookie), "X-Pingpong: 1\r\n", b"2\nls -la\n");
    assert_eq!(r.status, 200);
    assert_eq!(seen.lock().unwrap().sends.last().unwrap().clone(), ("2".to_string(), b"ls -la\r".to_vec()));
    assert_eq!(http(port, "POST", "/type", Some(&cookie), "X-Pingpong: 1\r\n", b"2\n\n").status, 400);
    assert_eq!(http(port, "POST", "/type", Some(&cookie), "X-Pingpong: 1\r\n", b"2\nls\t-la").status, 400, "a control character is refused");

    // an upload: its name, a line, then its bytes; the window files it, and the temp file goes
    let r = http(port, "POST", "/upload", Some(&cookie), "X-Pingpong: 1\r\n", b"note.txt\nhello upload");
    assert_eq!(r.status, 200, "{}", r.text());
    {
        let s = seen.lock().unwrap();
        assert_eq!(s.upload.as_deref(), Some(&b"hello upload"[..]));
        let arg = String::from_utf8_lossy(&s.args.last().unwrap().2).to_string();
        let path = arg.lines().nth(1).unwrap_or("").to_string();
        assert!(path.ends_with("note.txt"), "{path}");
        assert!(!std::path::Path::new(&path).exists(), "the temp file is removed after the window has it");
    }
    // ...and an owner's upload may be bigger than the 64 KB everyone else gets: 100 KB arrives whole
    let big = vec![b'x'; 100_000];
    let body = [b"big.txt\n".as_slice(), big.as_slice()].concat();
    let r = http(port, "POST", "/upload", Some(&cookie), "X-Pingpong: 1\r\n", &body);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(seen.lock().unwrap().upload.as_ref().map(|v| v.len()), Some(100_000), "an owner's upload keeps its bytes past 64 KB");

    // what was done is in phone.log: a typed line with its tab, an upload with its name, and no clip text
    let log = std::fs::read_to_string(dir.join("phone.log")).unwrap_or_default();
    assert!(log.contains("POST type 2: ls -la"), "the line typed is in the log:\n{log}");
    assert!(log.contains("POST upload: note.txt") && log.contains("POST upload: big.txt"), "{log}");
    assert!(log.contains("POST clip") && !log.contains("one two"), "a clip's text isn't in the log:\n{log}");

    // one ready branch's review: the window is asked for just that branch's show, and its JSON
    // comes back as it is (the page reads base and the stored check result from it)
    let r = http(port, "GET", "/queue/review?branch=tools-x", Some(&cookie), "", b"");
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("\"base\":\"main\"") && r.text().contains("\"checks passed: 3 pass\"") && r.text().contains("\"stat\":\"1 file changed\"") && r.text().contains("\"diff\":\"+two\""), "{}", r.text());
    {
        let s = seen.lock().unwrap();
        let a = s.args.iter().rev().find(|a| a.0 == "tools" && a.1 == "queue").expect("the review asked tools queue");
        let arg = String::from_utf8_lossy(&a.2);
        assert!(arg.contains("show") && arg.contains("tools-x"), "{arg}");
    }
    assert_eq!(http(port, "GET", "/queue/review", Some(&cookie), "", b"").status, 400, "no branch, no review");

    // merging and sending back: the branch on the first line, the note or why after it
    let r = http(port, "POST", "/queue/merge", Some(&cookie), "X-Pingpong: 1\r\n", b"q1\nclean");
    assert_eq!(r.status, 200, "{}", r.text());
    {
        let s = seen.lock().unwrap();
        let a = s.args.last().unwrap();
        let arg = String::from_utf8_lossy(&a.2);
        assert_eq!((a.0.as_str(), a.1.as_str()), ("tools", "merged"), "the merge is the queue's own verb");
        assert_eq!(arg, "\nq1\nclean", "the page merges the entry it reviewed, not a newer one on that branch");
    }
    let r = http(port, "POST", "/queue/sendback", Some(&cookie), "X-Pingpong: 1\r\n", b"q1\nneeds work");
    assert_eq!(r.status, 200, "{}", r.text());
    {
        let s = seen.lock().unwrap();
        let a = s.args.last().unwrap();
        assert_eq!((a.0.as_str(), a.1.as_str()), ("tools", "sendback"), "the send-back is the queue's own verb");
        assert_eq!(String::from_utf8_lossy(&a.2), "\nq1\nneeds work", "the page sends back the entry it reviewed");
    }
    assert_eq!(http(port, "POST", "/queue/sendback", Some(&cookie), "X-Pingpong: 1\r\n", b"q1\n").status, 400, "a send-back needs a why");
    assert_eq!(http(port, "POST", "/queue/sendback", Some(&cookie), "", b"q1\nneeds work").status, 403, "a send-back needs the page's own header");

    // the gate: no page header, no change; no cookie, nothing
    assert_eq!(http(port, "POST", "/clip", Some(&cookie), "", b"x").status, 403, "a POST needs the page's header");
    assert_eq!(http(port, "POST", "/type", Some(&cookie), "", b"2\nls").status, 403);
    assert_eq!(http(port, "GET", "/clip", None, "", b"").status, 404, "no cookie, no secret: nothing");

    // with a PIN set, typing acts: it needs the PIN, and a wrong one is refused
    let port2 = start(&rt, window(seen.clone()), phone::pin_hash("2468"));
    let cookie2 = sign_in(port2, TOKEN);
    assert_eq!(http(port2, "POST", "/type", Some(&cookie2), "X-Pingpong: 1\r\n", b"2\nls").status, 403, "a PIN is needed");
    assert_eq!(http(port2, "POST", "/type", Some(&cookie2), "X-Pingpong: 1\r\nX-Pingpong-Pin: 0000\r\n", b"2\nls").status, 403, "the wrong PIN");
    let r = http(port2, "POST", "/type", Some(&cookie2), "X-Pingpong: 1\r\nX-Pingpong-Pin: 2468\r\n", b"2\nls");
    assert_eq!(r.status, 200, "{}", r.text());
    // merging and sending back act on the queue too, so a PIN is needed for them as well
    let r = http(port2, "POST", "/queue/merge", Some(&cookie2), "X-Pingpong: 1\r\n", b"q1\nclean");
    assert_eq!((r.status, r.text()), (403, "a PIN is needed".to_string()));
    let r = http(port2, "POST", "/queue/merge", Some(&cookie2), "X-Pingpong: 1\r\nX-Pingpong-Pin: 2468\r\n", b"q1\nclean");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(http(port2, "POST", "/queue/sendback", Some(&cookie2), "X-Pingpong: 1\r\n", b"q1\nneeds work").status, 403, "a send-back needs the PIN too");
    // (a read stays open without it)
    assert_eq!(http(port2, "GET", "/read?tab=1&n=5", Some(&cookie2), "", b"").status, 200);

    // an unsigned upload that announces a big body is answered from its head alone: the page never
    // reads (or waits for) the body, so this returns at once instead of timing out
    let (code, why, took) = head_only(port2, "POST", "/x/upload", 21 << 20);
    assert_eq!((code, why.as_str()), (404, "not found"), "an unsigned upload is not found");
    assert!(took < Duration::from_secs(2), "answered in {took:?}: it didn't wait for the body");

    drop(rt);
    let _ = std::fs::remove_dir_all(dir);
}
