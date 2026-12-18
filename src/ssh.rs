// SPDX-License-Identifier: GPL-2.0-or-later
//! One SSH connection: sign-in (through jump hosts if asked), the shell, file transfer and tunnels.
//!
//! It runs on the tokio runtime and knows nothing about the interface. The interface sends it
//! `Cmd`s and answers its questions (`Answer`); it sends back `Event`s and calls `wake` so the
//! window repaints.
use crate::config::{Forward, ForwardKind, Host};
use anyhow::{Context, Result, anyhow, bail};
use russh::keys::agent::client::AgentClient;
use russh::keys::{self, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate, ssh_key};
use russh::{ChannelMsg, Disconnect, client};
use russh_sftp::client::SftpSession;
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex, mpsc};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, mpsc as tmpsc};

pub enum Cmd {
    Input(Vec<u8>),
    Resize(u16, u16),
    List(String),
    /// A file, or a folder with everything in it. `local` is where it goes (the file or folder itself).
    /// `tag` comes back on its `Event::Transfer`s (0: nothing is waiting on it).
    Download { remote: String, local: PathBuf, tag: u64 },
    /// A file, or a folder with everything in it. `remote` is where it goes. `tag`: as for Download.
    Upload { local: PathBuf, remote: String, tag: u64 },
    Mkdir(String),
    Delete { path: String, is_dir: bool },
    Rename { from: String, to: String },
    /// Runs a command on the server, beside the shell (its own channel). Answered by `Event::Reply`.
    Exec { id: u64, command: String },
    /// A whole (small) remote file into memory. Answered by `Event::Reply` with its bytes.
    ReadFile { id: u64, path: String },
    /// Writes a (small) remote file. Answered by `Event::Reply`.
    WriteFile { id: u64, path: String, bytes: Vec<u8> },
    /// Writes a remote file, making the folders on its way (from the home folder) first; written
    /// under a temporary name and moved into place, so a half-carried file is never seen. Answered
    /// by `Event::Reply`.
    PutFile { id: u64, path: String, bytes: Vec<u8> },
    /// Reads a whole remote file into memory, as ReadFile does. Both this and PutFile open an SFTP
    /// session of their own for the one file, so a carry doesn't depend on the Files pane's session
    /// staying up (one that has gone quiet or been closed by the server fails every later transfer).
    GetFile { id: u64, path: String },
    Disconnect,
}

pub enum Answer {
    /// Trust the host key that was shown?
    HostKey(bool),
    /// A password or passphrase; None when cancelled.
    Secret(Option<String>),
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    /// Seconds since 1970.
    pub modified: Option<u64>,
}

pub enum Event {
    Status(String),
    /// A host we have no key for: the interface asks, then sends `Answer::HostKey`.
    AskHostKey { host: String, key_type: String, fingerprint: String },
    /// A password or passphrase is needed: answered with `Answer::Secret`.
    AskSecret { prompt: String, echo: bool },
    /// Signed in, with a shell.
    Connected,
    Output(Vec<u8>),
    /// File transfer is ready (or isn't: the server may not offer it).
    Sftp { ok: bool },
    Listing { path: String, entries: Vec<Entry> },
    Transfer { id: u64, name: String, upload: bool, done: u64, total: u64, finished: bool, error: Option<String>, tag: u64 },
    /// The answer to an Exec (its output in `text`), a ReadFile (`bytes`) or a WriteFile. Not ok: `text` says why.
    Reply { id: u64, ok: bool, text: String, bytes: Vec<u8> },
    /// What the server runs: "Linux", "Darwin"..., or "Windows". Sent once, soon after connecting.
    Os(String),
    /// A tunnel opened (or couldn't). `index` is its place in the host's list.
    Tunnel { index: usize, ok: bool, message: String },
    /// A file operation failed.
    Error(String),
    /// The connection is over, with the reason.
    Closed(String),
}

/// The interface's end of a connection.
pub struct Conn {
    pub cmd: tmpsc::UnboundedSender<Cmd>,
    pub answer: tmpsc::UnboundedSender<Answer>,
    pub events: mpsc::Receiver<Event>,
}

#[derive(Clone)]
struct Out {
    tx: mpsc::Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Out {
    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
        (self.wake)();
    }
    fn status(&self, s: impl Into<String>) {
        self.send(Event::Status(s.into()));
    }
}

/// Asks the person at the window and waits for the answer.
#[derive(Clone)]
struct Asker {
    out: Out,
    answers: Arc<Mutex<tmpsc::UnboundedReceiver<Answer>>>,
}

impl Asker {
    async fn host_key(&self, host: String, key_type: String, fingerprint: String) -> bool {
        self.out.send(Event::AskHostKey { host, key_type, fingerprint });
        let mut rx = self.answers.lock().await;
        loop {
            match rx.recv().await {
                Some(Answer::HostKey(ok)) => return ok,
                Some(_) => continue,
                None => return false,
            }
        }
    }

    async fn secret(&self, prompt: String, echo: bool) -> Option<String> {
        self.out.send(Event::AskSecret { prompt, echo });
        let mut rx = self.answers.lock().await;
        loop {
            match rx.recv().await {
                Some(Answer::Secret(s)) => return s,
                Some(_) => continue,
                None => return None,
            }
        }
    }
}

/// Remote tunnels: the server's listening port, and where on this side its connections go.
type RemoteMap = Arc<StdMutex<HashMap<u32, (String, u16)>>>;

pub struct Handler {
    host: String,
    port: u16,
    ask: Asker,
    remote: RemoteMap,
}

impl client::Handler for Handler {
    type Error = anyhow::Error;

    /// The host's key against ~/.ssh/known_hosts: a known key passes, a new host is asked about
    /// (and remembered on yes), and a key that has changed is refused.
    async fn check_server_key(&mut self, server_key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let key: ssh_key::PublicKey = match server_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(cert) => ssh_key::PublicKey::from(cert.public_key().clone()),
        };
        match keys::check_known_hosts(&self.host, self.port, &key) {
            Ok(true) => Ok(true),
            Ok(false) => {
                let fp = key.fingerprint(HashAlg::Sha256).to_string();
                let shown = if self.port == 22 { self.host.clone() } else { format!("{}:{}", self.host, self.port) };
                if !self.ask.host_key(shown, key.algorithm().to_string(), fp).await {
                    bail!("The host key was not accepted");
                }
                if let Err(e) = keys::known_hosts::learn_known_hosts(&self.host, self.port, &key) {
                    self.ask.out.status(format!("Couldn't save the host key: {e}"));
                }
                Ok(true)
            }
            Err(keys::Error::KeyChanged { line }) => bail!(
                "The host's key has CHANGED since you last connected (known_hosts line {line}). \
                 Someone may be intercepting the connection. If the server really was reinstalled, \
                 remove that line from your known_hosts file and connect again."
            ),
            // a line this program can't read (a key type newer than it knows): judged without those lines.
            // The host is then known by another line, or asked about and added
            Err(first) => {
                let path = dirs::home_dir().map(|h| h.join(".ssh").join("known_hosts"));
                let text = path.and_then(|p| std::fs::read_to_string(p).ok()).ok_or_else(|| anyhow::anyhow!("Couldn't read known_hosts: {first}"))?;
                let copy = std::env::temp_dir().join(format!("pingpong-known-hosts-{}", std::process::id()));
                // (a new file only this user can read: one planted at that name beforehand is not written through)
                let _ = std::fs::remove_file(&copy);
                let mut f = std::fs::OpenOptions::new();
                f.write(true).create_new(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut f, 0o600);
                std::io::Write::write_all(&mut f.open(&copy)?, readable_known_hosts(&text).as_bytes())?;
                let again = keys::known_hosts::check_known_hosts_path(&self.host, self.port, &key, &copy);
                let _ = std::fs::remove_file(&copy);
                match again {
                    Ok(true) => Ok(true),
                    Ok(false) => {
                        let fp = key.fingerprint(HashAlg::Sha256).to_string();
                        let shown = if self.port == 22 { self.host.clone() } else { format!("{}:{}", self.host, self.port) };
                        if !self.ask.host_key(shown, key.algorithm().to_string(), fp).await {
                            bail!("The host key was not accepted");
                        }
                        if let Err(e) = keys::known_hosts::learn_known_hosts(&self.host, self.port, &key) {
                            self.ask.out.status(format!("Couldn't save the host key: {e}"));
                        }
                        Ok(true)
                    }
                    Err(keys::Error::KeyChanged { line }) => bail!("The host's key has CHANGED since you last connected (known_hosts line {line}). Someone may be intercepting the connection. If the server really was reinstalled, remove that line from your known_hosts file and connect again."),
                    Err(e) => bail!("Couldn't read known_hosts: {e}"),
                }
            }
        }
    }

    /// Someone connected to a port the server listens on for us (a remote tunnel): join them to
    /// that tunnel's target on this side.
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let target = self.remote.lock().unwrap().get(&connected_port).cloned();
        let Some((host, port)) = target else { return Ok(()) }; // dropping `reply` refuses it
        reply.accept().await;
        tokio::spawn(async move {
            if let Ok(mut tcp) = TcpStream::connect((host.as_str(), port)).await {
                let mut stream = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
            }
        });
        Ok(())
    }
}

/// Starts a connection on the runtime. `all` is every saved connection (a jump host is looked up
/// in it by title). `wake` is called after every event.
pub fn connect(rt: &tokio::runtime::Handle, host: Host, all: Vec<Host>, cols: u16, rows: u16, wake: Arc<dyn Fn() + Send + Sync>) -> Conn {
    let (cmd_tx, cmd_rx) = tmpsc::unbounded_channel();
    let (ans_tx, ans_rx) = tmpsc::unbounded_channel();
    let (ev_tx, ev_rx) = mpsc::channel();
    let out = Out { tx: ev_tx, wake };
    let ask = Asker { out: out.clone(), answers: Arc::new(Mutex::new(ans_rx)) };
    rt.spawn(async move {
        let reason = match run(host, all, cols, rows, cmd_rx, out.clone(), ask).await {
            Ok(reason) => reason,
            Err(e) => format!("{e:#}"),
        };
        out.send(Event::Closed(reason));
    });
    Conn { cmd: cmd_tx, answer: ans_tx, events: ev_rx }
}

fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(p)
}

pub type Session = client::Handle<Handler>;

/// Signs in with a private key file. A passphrase is asked for when the key needs one.
async fn try_key_file(session: &mut Session, user: &str, path: &PathBuf, ask: &Asker, explicit: bool) -> Result<bool> {
    let key = match keys::load_secret_key(path, None) {
        Ok(k) => k,
        Err(keys::Error::KeyIsEncrypted) => {
            let Some(pass) = ask.secret(format!("Passphrase for {}", path.display()), false).await else {
                return Ok(false);
            };
            match keys::load_secret_key(path, Some(&pass)) {
                Ok(k) => k,
                Err(e) => {
                    ask.out.status(format!("Couldn't unlock {}: {e}", path.display()));
                    return Ok(false);
                }
            }
        }
        Err(e) => {
            if explicit {
                ask.out.status(format!("Couldn't read the key {}: {e}", path.display()));
            }
            return Ok(false);
        }
    };
    let hash = session.best_supported_rsa_hash().await?.flatten();
    let res = session.authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await?;
    Ok(res.success())
}

/// Signs in with a key held by the SSH agent (ssh-agent, or OpenSSH's agent service on Windows).
async fn try_agent(session: &mut Session, user: &str) -> Result<bool> {
    #[cfg(unix)]
    let agent = AgentClient::connect_env().await.ok().map(|a| a.dynamic());
    #[cfg(windows)]
    let agent = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await.ok().map(|a| a.dynamic());
    let Some(mut agent) = agent else { return Ok(false) };
    let Ok(ids) = agent.request_identities().await else { return Ok(false) };
    let rsa_hash = session.best_supported_rsa_hash().await?.flatten();
    for id in ids {
        let keys::agent::AgentIdentity::PublicKey { key, .. } = id else { continue };
        let hash = if key.algorithm().is_rsa() { rsa_hash } else { None };
        match session.authenticate_publickey_with(user, key, hash, &mut agent).await {
            Ok(r) if r.success() => return Ok(true),
            _ => {}
        }
    }
    Ok(false)
}

async fn sign_in(session: &mut Session, host: &Host, ask: &Asker) -> Result<()> {
    let user = host.user.trim();
    if !host.key_file.trim().is_empty() {
        let path = expand_home(host.key_file.trim());
        if try_key_file(session, user, &path, ask, true).await? {
            return Ok(());
        }
    }
    if try_agent(session, user).await? {
        return Ok(());
    }
    if host.key_file.trim().is_empty() {
        if let Some(home) = dirs::home_dir() {
            for name in ["id_ed25519", "id_ecdsa", "id_rsa"] {
                let path = home.join(".ssh").join(name);
                if path.exists() && try_key_file(session, user, &path, ask, false).await? {
                    return Ok(());
                }
            }
        }
    }
    for attempt in 0..3 {
        let prompt = if attempt == 0 {
            format!("Password for {}@{}", user, host.address)
        } else {
            format!("That wasn't accepted. Password for {}@{}", user, host.address)
        };
        let Some(pass) = ask.secret(prompt, false).await else { bail!("Sign-in was cancelled") };
        if session.authenticate_password(user, pass).await?.success() {
            return Ok(());
        }
    }
    // servers that only take passwords as "keyboard-interactive" (and one-time codes)
    let mut reply = session.authenticate_keyboard_interactive_start(user, None::<String>).await?;
    for _ in 0..8 {
        match reply {
            client::KeyboardInteractiveAuthResponse::Success => return Ok(()),
            client::KeyboardInteractiveAuthResponse::Failure { .. } => break,
            client::KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let mut answers = Vec::new();
                for p in prompts {
                    let Some(a) = ask.secret(p.prompt.trim().trim_end_matches(':').to_string(), p.echo).await else {
                        bail!("Sign-in was cancelled")
                    };
                    answers.push(a);
                }
                reply = session.authenticate_keyboard_interactive_respond(answers).await?;
            }
        }
    }
    bail!("The server didn't accept the sign-in for {user}")
}

pub fn remote_join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

pub fn remote_parent(dir: &str) -> String {
    let d = dir.trim_end_matches('/');
    match d.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(i) => d[..i].to_string(),
    }
}

async fn list(sftp: &SftpSession, path: &str) -> Result<(String, Vec<Entry>)> {
    let path = sftp.canonicalize(path).await.map_err(|e| anyhow!("{path}: {e}"))?.to_string();
    let mut entries = Vec::new();
    for e in sftp.read_dir(path.as_str()).await.map_err(|e| anyhow!("{path}: {e}"))? {
        let name = e.file_name().to_string();
        if name == "." || name == ".." {
            continue;
        }
        let m = e.metadata();
        let mut is_dir = m.is_dir();
        let is_link = m.is_symlink();
        if is_link {
            // a link to a folder opens like a folder
            if let Ok(t) = sftp.metadata(remote_join(&path, &name)).await {
                is_dir = t.is_dir();
            }
        }
        entries.push(Entry { name, is_dir, is_link, size: m.size.unwrap_or(0), modified: m.mtime.map(u64::from) });
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok((path, entries))
}

const CHUNK: usize = 64 * 1024;

/// One transfer's progress, sent to the window a few times a second.
struct Progress {
    id: u64,
    tag: u64,
    name: String,
    upload: bool,
    done: u64,
    total: u64,
    last: std::time::Instant,
    out: Out,
}

impl Progress {
    fn new(id: u64, tag: u64, name: String, upload: bool, out: Out) -> Self {
        let p = Progress { id, tag, name, upload, done: 0, total: 0, last: std::time::Instant::now(), out };
        p.send(false, None);
        p
    }

    fn send(&self, finished: bool, error: Option<String>) {
        self.out.send(Event::Transfer { id: self.id, name: self.name.clone(), upload: self.upload, done: self.done, total: self.total.max(self.done), finished, error, tag: self.tag });
    }

    fn add(&mut self, bytes: u64) {
        self.done += bytes;
        if self.last.elapsed() > Duration::from_millis(100) {
            self.last = std::time::Instant::now();
            self.send(false, None);
        }
    }

    fn finish(mut self, res: Result<()>) {
        if res.is_ok() {
            self.total = self.done;
        }
        self.send(true, res.err().map(|e| format!("{e:#}")));
    }
}

async fn download_file(sftp: &SftpSession, remote: &str, local: &Path, p: &mut Progress) -> Result<()> {
    let mut src = sftp.open(remote).await.map_err(|e| anyhow!("{remote}: {e}"))?;
    let mut dst = tokio::fs::File::create(local).await.with_context(|| local.display().to_string())?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = src.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n]).await?;
        p.add(n as u64);
    }
    dst.flush().await?;
    Ok(())
}

async fn upload_file(sftp: &SftpSession, local: &Path, remote: &str, p: &mut Progress) -> Result<()> {
    let mut src = tokio::fs::File::open(local).await.with_context(|| local.display().to_string())?;
    let mut dst = sftp.create(remote).await.map_err(|e| anyhow!("{remote}: {e}"))?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = src.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n]).await?;
        p.add(n as u64);
    }
    dst.flush().await?;
    dst.shutdown().await?;
    Ok(())
}

/// What's in a remote folder, all the way down: its folders (parents before children) and its
/// files with their sizes, as paths from `root`. Links to folders aren't followed (they can loop).
async fn walk_remote(sftp: &SftpSession, root: &str) -> Result<(Vec<String>, Vec<(String, u64)>)> {
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    let mut todo = vec![String::new()];
    while let Some(rel) = todo.pop() {
        let dir = if rel.is_empty() { root.to_string() } else { remote_join(root, &rel) };
        for e in sftp.read_dir(dir.as_str()).await.map_err(|e| anyhow!("{dir}: {e}"))? {
            let name = e.file_name().to_string();
            if name == "." || name == ".." {
                continue;
            }
            let child = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            let m = e.metadata();
            if m.is_dir() {
                dirs.push(child.clone());
                todo.push(child);
            } else if m.is_symlink() {
                // a link to a file comes down as the file; a link to a folder is left out
                if let Ok(t) = sftp.metadata(remote_join(&dir, &name)).await {
                    if !t.is_dir() {
                        files.push((child, t.size.unwrap_or(0)));
                    }
                }
            } else {
                files.push((child, m.size.unwrap_or(0)));
            }
        }
    }
    dirs.sort();
    Ok((dirs, files))
}

/// The same for a folder on this computer.
fn walk_local(root: &Path) -> Result<(Vec<String>, Vec<(String, u64)>)> {
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    let mut todo = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = todo.pop() {
        for e in std::fs::read_dir(&dir).with_context(|| dir.display().to_string())? {
            let e = e?;
            let name = e.file_name().to_string_lossy().to_string();
            let child = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let ft = e.file_type()?;
            if ft.is_dir() {
                dirs.push(child.clone());
                todo.push((e.path(), child));
            } else if let Ok(m) = std::fs::metadata(e.path()) {
                if m.is_file() {
                    files.push((child, m.len()));
                }
            }
        }
    }
    dirs.sort();
    Ok((dirs, files))
}

fn local_join(root: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(root.to_path_buf(), |p, part| p.join(part))
}

async fn remote_mkdir(sftp: &SftpSession, path: &str) -> Result<()> {
    if sftp.metadata(path).await.is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    match sftp.create_dir(path).await {
        Ok(()) => Ok(()),
        // (there after all: made meanwhile, or a server that answers metadata oddly for it)
        Err(_) if sftp.metadata(path).await.is_ok_and(|m| m.is_dir()) => Ok(()),
        Err(e) => Err(anyhow!("{path}: {e}")),
    }
}

async fn download(sftp: &SftpSession, remote: &str, local: &Path, p: &mut Progress) -> Result<()> {
    let meta = sftp.metadata(remote).await.map_err(|e| anyhow!("{remote}: {e}"))?;
    if !meta.is_dir() {
        p.total = meta.size.unwrap_or(0);
        return download_file(sftp, remote, local, p).await;
    }
    let (dirs, files) = walk_remote(sftp, remote).await?;
    p.total = files.iter().map(|f| f.1).sum();
    tokio::fs::create_dir_all(local).await.with_context(|| local.display().to_string())?;
    for d in &dirs {
        let path = local_join(local, d);
        tokio::fs::create_dir_all(&path).await.with_context(|| path.display().to_string())?;
    }
    for (f, _) in &files {
        download_file(sftp, &remote_join(remote, f), &local_join(local, f), p).await?;
    }
    Ok(())
}

async fn upload(sftp: &SftpSession, local: &Path, remote: &str, p: &mut Progress) -> Result<()> {
    let meta = tokio::fs::metadata(local).await.with_context(|| local.display().to_string())?;
    if !meta.is_dir() {
        p.total = meta.len();
        return upload_file(sftp, local, remote, p).await;
    }
    let root = local.to_path_buf();
    let (dirs, files) = tokio::task::spawn_blocking(move || walk_local(&root)).await??;
    p.total = files.iter().map(|f| f.1).sum();
    remote_mkdir(sftp, remote).await?;
    for d in &dirs {
        remote_mkdir(sftp, &remote_join(remote, d)).await?;
    }
    for (f, _) in &files {
        upload_file(sftp, &local_join(local, f), &remote_join(remote, f), p).await?;
    }
    Ok(())
}

/// A folder and everything in it, deepest first.
async fn remove_tree(sftp: &SftpSession, path: &str) -> Result<()> {
    let mut stack = vec![(path.to_string(), false)];
    while let Some((dir, emptied)) = stack.pop() {
        if emptied {
            sftp.remove_dir(dir.as_str()).await.map_err(|e| anyhow!("{dir}: {e}"))?;
            continue;
        }
        stack.push((dir.clone(), true));
        for e in sftp.read_dir(dir.as_str()).await.map_err(|e| anyhow!("{dir}: {e}"))? {
            let name = e.file_name().to_string();
            if name == "." || name == ".." {
                continue;
            }
            let child = remote_join(&dir, &name);
            if e.metadata().is_dir() {
                stack.push((child, false));
            } else {
                sftp.remove_file(child.as_str()).await.map_err(|e| anyhow!("{child}: {e}"))?;
            }
        }
    }
    Ok(())
}

async fn open_sftp(session: &Session) -> Result<SftpSession> {
    let channel = session.channel_open_session().await?;
    channel.request_subsystem(true, "sftp").await?;
    Ok(SftpSession::new(channel.into_stream()).await?)
}

/// Connects and signs in, going through the host's jump host first when it has one (and that
/// one's own, and so on). Returns the session, and the jump sessions it rides on: they must be
/// kept for as long as it's used.
fn establish<'a>(
    host: &'a Host,
    all: &'a [Host],
    ask: &'a Asker,
    out: &'a Out,
    remote: RemoteMap,
    depth: usize,
) -> Pin<Box<dyn Future<Output = Result<(Session, Vec<Session>)>> + Send + 'a>> {
    Box::pin(async move {
        let address = host.address.trim().to_string();
        if address.is_empty() {
            bail!("The connection \"{}\" has no address", host.title());
        }
        if host.user.trim().is_empty() {
            bail!("The connection \"{}\" has no user name", host.title());
        }
        let config = Arc::new(client::Config { keepalive_interval: Some(Duration::from_secs(30)), keepalive_max: 4, ..Default::default() });
        let handler = Handler { host: address.clone(), port: host.port, ask: ask.clone(), remote };
        let wait = Duration::from_secs(20);
        let jump = host.jump.trim();
        let (mut session, via) = if jump.is_empty() {
            out.status(format!("Connecting to {address}..."));
            match tokio::time::timeout(wait, client::connect(config, (address.as_str(), host.port), handler)).await {
                Err(_) => bail!("No answer from {address} port {} (timed out)", host.port),
                Ok(Err(e)) => return Err(e).context(format!("Couldn't connect to {address} port {}", host.port)),
                Ok(Ok(s)) => (s, Vec::new()),
            }
        } else {
            if depth >= 4 {
                bail!("Too many jump hosts in a row (does one lead back to another?)");
            }
            let Some(j) = all.iter().find(|h| h.title() == jump && *h != host) else {
                bail!("The jump host \"{jump}\" isn't among your saved connections");
            };
            let (js, mut via) = establish(j, all, ask, out, RemoteMap::default(), depth + 1).await?;
            out.status(format!("Connecting to {address} through {}...", j.title()));
            let channel = js
                .channel_open_direct_tcpip(address.clone(), host.port as u32, "127.0.0.1", 0)
                .await
                .map_err(|e| anyhow!("{} couldn't reach {address} port {}: {e}", j.title(), host.port))?;
            let s = match tokio::time::timeout(wait, client::connect_stream(config, channel.into_stream(), handler)).await {
                Err(_) => bail!("No answer from {address} port {} through {} (timed out)", host.port, j.title()),
                Ok(Err(e)) => return Err(e).context(format!("Couldn't connect to {address} through {}", j.title())),
                Ok(Ok(s)) => s,
            };
            via.push(js);
            (s, via)
        };
        out.status(format!("Signing in to {address}..."));
        sign_in(&mut session, host, ask).await?;
        Ok((session, via))
    })
}

/// A connection to a local tunnel's port, joined to its target through the server.
async fn pipe_local(session: Arc<Session>, mut tcp: TcpStream, host: String, port: u16) {
    let (from, from_port) = tcp.peer_addr().map(|a| (a.ip().to_string(), a.port() as u32)).unwrap_or(("127.0.0.1".into(), 0));
    if let Ok(channel) = session.channel_open_direct_tcpip(host, port as u32, from, from_port).await {
        let mut stream = channel.into_stream();
        let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
    }
}

/// A connection to the SOCKS proxy: SOCKS5 with no sign-in, CONNECT only. The server makes the
/// connection, so names are looked up there.
async fn socks(session: Arc<Session>, mut tcp: TcpStream) -> Result<()> {
    let mut head = [0u8; 2];
    tcp.read_exact(&mut head).await?;
    if head[0] != 5 {
        bail!("not SOCKS5");
    }
    let mut methods = vec![0u8; head[1] as usize];
    tcp.read_exact(&mut methods).await?;
    tcp.write_all(&[5, 0]).await?;
    let mut req = [0u8; 4];
    tcp.read_exact(&mut req).await?;
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            tcp.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        3 => {
            let n = tcp.read_u8().await? as usize;
            let mut a = vec![0u8; n];
            tcp.read_exact(&mut a).await?;
            String::from_utf8_lossy(&a).to_string()
        }
        4 => {
            let mut a = [0u8; 16];
            tcp.read_exact(&mut a).await?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        _ => bail!("unknown address type"),
    };
    let port = tcp.read_u16().await?;
    if req[1] != 1 {
        tcp.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?; // command not supported
        return Ok(());
    }
    match session.channel_open_direct_tcpip(host, port as u32, "127.0.0.1", 0).await {
        Ok(channel) => {
            tcp.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            let mut stream = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
        }
        Err(_) => tcp.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await?, // connection refused
    }
    Ok(())
}

/// Opens the host's tunnels, reporting each. The tasks returned are stopped when the connection ends.
async fn start_tunnels(session: &Arc<Session>, forwards: &[Forward], remote: &RemoteMap, out: &Out) -> Vec<tokio::task::JoinHandle<()>> {
    let mut tasks = Vec::new();
    for (index, f) in forwards.iter().enumerate() {
        let report = |ok: bool, message: String| out.send(Event::Tunnel { index, ok, message });
        match f.kind {
            ForwardKind::Remote => match session.tcpip_forward("localhost", f.listen_port as u32).await {
                Ok(bound) => {
                    let port = if bound == 0 { f.listen_port as u32 } else { bound };
                    remote.lock().unwrap().insert(port, (f.target_host.trim().to_string(), f.target_port));
                    report(true, "Open".into());
                }
                Err(e) => report(false, format!("The server wouldn't listen on port {}: {e}", f.listen_port)),
            },
            ForwardKind::Local | ForwardKind::Dynamic => match TcpListener::bind(("127.0.0.1", f.listen_port)).await {
                Ok(listener) => {
                    report(true, "Open".into());
                    let session = session.clone();
                    let f = f.clone();
                    tasks.push(tokio::spawn(async move {
                        while let Ok((tcp, _)) = listener.accept().await {
                            let session = session.clone();
                            if f.kind == ForwardKind::Dynamic {
                                tokio::spawn(async move {
                                    let _ = socks(session, tcp).await;
                                });
                            } else {
                                tokio::spawn(pipe_local(session, tcp, f.target_host.trim().to_string(), f.target_port));
                            }
                        }
                    }));
                }
                Err(e) => report(false, format!("Port {} on this computer can't be used: {e}", f.listen_port)),
            },
        }
    }
    tasks
}

/// Why a connection ended, when the person ended it: these aren't reconnected.
pub const SHELL_ENDED: &str = "The remote shell ended";
pub const DISCONNECTED: &str = "Disconnected";
/// ...and when it was dropped under them: this is.
pub const LOST: &str = "The connection was lost";

/// The whole life of a connection. Returns why it ended.
async fn run(host: Host, all: Vec<Host>, cols: u16, rows: u16, mut cmds: tmpsc::UnboundedReceiver<Cmd>, out: Out, ask: Asker) -> Result<String> {
    let remote = RemoteMap::default();
    let (session, _via) = establish(&host, &all, &ask, &out, remote.clone(), 0).await?;
    let session = Arc::new(session);
    let address = host.address.trim();

    let mut shell = session.channel_open_session().await?;
    shell.request_pty(false, "xterm-256color", cols as u32, rows as u32, 0, 0, &[]).await?;
    shell.request_shell(true).await?;
    out.send(Event::Connected);
    out.status(format!("Connected to {}@{address}", host.user.trim()));

    let tunnels = start_tunnels(&session, &host.forwards, &remote, &out).await;

    let sftp = match open_sftp(&session).await {
        Ok(s) => Some(Arc::new(s)),
        Err(e) => {
            out.status(format!("File transfer isn't available on this server ({e})"));
            None
        }
    };
    out.send(Event::Sftp { ok: sftp.is_some() });
    {
        let (session, out) = (session.clone(), out.clone());
        tokio::spawn(async move { out.send(Event::Os(detect_os(&session).await)) });
    }
    if let Some(s) = &sftp {
        match list(s, ".").await {
            Ok((path, entries)) => out.send(Event::Listing { path, entries }),
            Err(e) => out.send(Event::Error(format!("{e:#}"))),
        }
    }

    let mut next_transfer = 0u64;
    let result: Result<String> = async {
        loop {
            tokio::select! {
                cmd = cmds.recv() => {
                    let Some(cmd) = cmd else { return Ok("Closed".to_string()) };
                    match cmd {
                        Cmd::Input(bytes) => shell.data(&bytes[..]).await?,
                        Cmd::Resize(c, r) => shell.window_change(c as u32, r as u32, 0, 0).await?,
                        Cmd::Disconnect => return Ok(DISCONNECTED.to_string()),
                        Cmd::Exec { id, command } => {
                            let (session, out) = (session.clone(), out.clone());
                            tokio::spawn(async move {
                                match exec(&session, &command).await {
                                    Ok(text) => out.send(Event::Reply { id, ok: true, text, bytes: Vec::new() }),
                                    Err(e) => out.send(Event::Reply { id, ok: false, text: format!("{e:#}"), bytes: Vec::new() }),
                                }
                            });
                        }
                        // the chat's files: each on a fresh SFTP session (see Cmd::GetFile)
                        carry @ (Cmd::PutFile { .. } | Cmd::GetFile { .. }) => {
                            let (session, out) = (session.clone(), out.clone());
                            next_transfer += 1;
                            let id = next_transfer;
                            tokio::spawn(async move {
                                match open_sftp(&session).await {
                                    Ok(fresh) => file_command(Arc::new(fresh), carry, id, out).await,
                                    Err(e) => {
                                        let id = match carry { Cmd::PutFile { id, .. } | Cmd::GetFile { id, .. } => id, _ => 0 };
                                        out.send(Event::Reply { id, ok: false, text: format!("no file transfer session: {e:#}"), bytes: Vec::new() });
                                    }
                                }
                            });
                        }
                        file_cmd => {
                            let Some(sftp) = sftp.clone() else {
                                out.send(Event::Error("File transfer isn't available on this server".into()));
                                continue;
                            };
                            next_transfer += 1;
                            tokio::spawn(file_command(sftp, file_cmd, next_transfer, out.clone()));
                        }
                    }
                }
                msg = shell.wait() => {
                    match msg {
                        Some(ChannelMsg::Data { data }) => out.send(Event::Output(data.to_vec())),
                        Some(ChannelMsg::ExtendedData { data, .. }) => out.send(Event::Output(data.to_vec())),
                        // the shell said it was done (exit, logout): the person ended it
                        Some(ChannelMsg::ExitStatus { .. }) => return Ok(SHELL_ENDED.to_string()),
                        // it went without saying so: the server stopped, restarted, or the network did
                        Some(ChannelMsg::Close) | None => return Ok(LOST.to_string()),
                        _ => {}
                    }
                }
            }
        }
    }
    .await;
    for t in tunnels {
        t.abort();
    }
    let _ = session.disconnect(Disconnect::ByApplication, "", "en").await;
    result
}

/// One file operation, on its own task so a long transfer doesn't hold up the shell.
async fn file_command(sftp: Arc<SftpSession>, cmd: Cmd, id: u64, out: Out) {
    let relist = |dir: String| {
        let sftp = sftp.clone();
        let out = out.clone();
        async move {
            match list(&sftp, &dir).await {
                Ok((path, entries)) => out.send(Event::Listing { path, entries }),
                Err(e) => out.send(Event::Error(format!("{e:#}"))),
            }
        }
    };
    match cmd {
        Cmd::List(path) => relist(path).await,
        Cmd::Mkdir(path) => match sftp.create_dir(path.as_str()).await {
            Ok(()) => relist(remote_parent(&path)).await,
            Err(e) => out.send(Event::Error(format!("Couldn't make {path}: {e}"))),
        },
        Cmd::Delete { path, is_dir } => {
            let res = if is_dir { remove_tree(&sftp, &path).await } else { sftp.remove_file(path.as_str()).await.map_err(|e| anyhow!("{path}: {e}")) };
            if let Err(e) = res {
                out.send(Event::Error(format!("Couldn't delete: {e:#}")));
            }
            relist(remote_parent(&path)).await;
        }
        Cmd::Rename { from, to } => match sftp.rename(from.as_str(), to.as_str()).await {
            Ok(()) => relist(remote_parent(&to)).await,
            Err(e) => out.send(Event::Error(format!("Couldn't rename {from}: {e}"))),
        },
        Cmd::Download { remote, local, tag } => {
            let name = remote.trim_end_matches('/').rsplit('/').next().unwrap_or(&remote).to_string();
            let mut p = Progress::new(id, tag, name, false, out.clone());
            let res = download(&sftp, &remote, &local, &mut p).await;
            p.finish(res);
        }
        Cmd::Upload { local, remote, tag } => {
            let name = local.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let mut p = Progress::new(id, tag, name, true, out.clone());
            let res = upload(&sftp, &local, &remote, &mut p).await;
            p.finish(res);
            relist(remote_parent(&remote)).await;
        }
        Cmd::ReadFile { id, path } | Cmd::GetFile { id, path } => {
            let res: Result<Vec<u8>> = async {
                let mut f = sftp.open(path.as_str()).await.map_err(|e| anyhow!("{path}: {e}"))?;
                let mut bytes = Vec::new();
                f.read_to_end(&mut bytes).await?;
                Ok(bytes)
            }
            .await;
            match res {
                Ok(bytes) => out.send(Event::Reply { id, ok: true, text: String::new(), bytes }),
                Err(e) => out.send(Event::Reply { id, ok: false, text: format!("{e:#}"), bytes: Vec::new() }),
            }
        }
        Cmd::WriteFile { id, path, bytes } => {
            let res: Result<()> = async {
                let mut f = sftp.create(path.as_str()).await.map_err(|e| anyhow!("{path}: {e}"))?;
                f.write_all(&bytes).await?;
                f.flush().await?;
                f.shutdown().await?;
                Ok(())
            }
            .await;
            out.send(Event::Reply { id, ok: res.is_ok(), text: res.err().map(|e| format!("{e:#}")).unwrap_or_default(), bytes: Vec::new() });
        }
        Cmd::PutFile { id, path, bytes } => {
            let res: Result<()> = async {
                let mut dir = String::new();
                let parts: Vec<&str> = path.split('/').collect();
                for part in &parts[..parts.len().saturating_sub(1)] {
                    dir = if dir.is_empty() { part.to_string() } else { format!("{dir}/{part}") };
                    if !dir.is_empty() {
                        remote_mkdir(&sftp, &dir).await?;
                    }
                }
                let part = format!("{path}.part");
                let mut f = sftp.create(part.as_str()).await.map_err(|e| anyhow!("{part}: {e}"))?;
                f.write_all(&bytes).await?;
                f.flush().await?;
                f.shutdown().await?;
                // (a file there already by that name is the same one, carried before: replaced)
                let _ = sftp.remove_file(path.as_str()).await;
                sftp.rename(part.as_str(), path.as_str()).await.map_err(|e| anyhow!("{path}: {e}"))?;
                Ok(())
            }
            .await;
            out.send(Event::Reply { id, ok: res.is_ok(), text: res.err().map(|e| format!("{e:#}")).unwrap_or_default(), bytes: Vec::new() });
        }
        Cmd::Input(_) | Cmd::Resize(..) | Cmd::Disconnect | Cmd::Exec { .. } => {}
    }
}

/// Runs one command on the server on a channel of its own and returns what it printed.
pub async fn exec(session: &Session, command: &str) -> Result<String> {
    let run = async {
        let mut ch = session.channel_open_session().await?;
        ch.exec(true, command).await?;
        let mut out = Vec::new();
        while let Some(msg) = ch.wait().await {
            match msg {
                ChannelMsg::Data { data } => out.extend_from_slice(&data),
                ChannelMsg::ExtendedData { data, .. } => out.extend_from_slice(&data),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok::<_, anyhow::Error>(String::from_utf8_lossy(&out).to_string())
    };
    match tokio::time::timeout(Duration::from_secs(30), run).await {
        Ok(r) => r,
        Err(_) => bail!("the command didn't finish in 30 seconds"),
    }
}

/// "Linux", "Darwin" and so on from `uname -s`; a server with no uname is taken to be Windows.
async fn detect_os(session: &Session) -> String {
    match exec(session, "uname -s").await {
        Ok(s) if !s.trim().is_empty() && s.trim().chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') => s.trim().to_string(),
        _ => "Windows".to_string(),
    }
}

/// known_hosts with the lines of key types this program can't read turned into comments (the line
/// numbers stay as they are).
pub fn readable_known_hosts(text: &str) -> String {
    const KNOWN: [&str; 5] = ["ssh-ed25519", "ssh-rsa", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384", "ecdsa-sha2-nistp521"];
    let mut out = String::new();
    for line in text.lines() {
        let mut words = line.split_whitespace().skip_while(|w| w.starts_with('@')).skip(1);
        let keep = line.trim().is_empty() || line.trim_start().starts_with('#') || words.next().is_some_and(|kind| KNOWN.contains(&kind));
        out += if keep { line } else { "#" };
        out.push('\n');
    }
    out
}

/// A PowerShell script as one command that survives any shell on the way (cmd, PowerShell, sh):
/// `powershell -EncodedCommand` with the script as base64 of UTF-16.
pub fn powershell(script: &str) -> String {
    // (no progress records: on stderr, which reaches us mixed in with the output, PowerShell writes
    // them as CLIXML, "Preparing modules for first use.", wherever it pleases)
    let script = format!("$ProgressPreference = 'SilentlyContinue'; {script}");
    let utf16: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    format!("powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {}", base64(&utf16))
}

pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_known_hosts_lines_are_left_out() {
        let text = "a ssh-ed25519 AAAA\n127.0.0.1 ssh-mldsa44-ed25519 AAAA\n# note\n@cert-authority *.x ssh-rsa AAAA\n";
        assert_eq!(readable_known_hosts(text), "a ssh-ed25519 AAAA\n#\n# note\n@cert-authority *.x ssh-rsa AAAA\n");
    }

    #[test]
    fn base64_as_everyone_writes_it() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        // PowerShell's own example: "dir" in UTF-16
        // (every script first asks for no progress records: see powershell)
        let utf16: Vec<u8> = "$ProgressPreference = 'SilentlyContinue'; dir".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert!(powershell("dir").ends_with(&format!("-EncodedCommand {}", base64(&utf16))));
        assert!(base64(&utf16).ends_with("ZABpAHIA"));
    }
}
