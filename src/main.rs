mod config;
mod hub;
mod limits;
mod playback;
mod storage;

use clap::Parser;
use config::{Config, Options};
use hub::{Hub, Packet, encode};
use serde_json::{Value, json};
use socket2::{Domain, Socket, Type};
use std::{
    error::Error,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime},
};
use storage::{Rooms, Storage};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    signal::unix::{SignalKind, signal},
    sync::{Notify, mpsc, watch},
    time::{MissedTickBehavior, interval, sleep, timeout},
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        ServerConfig,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    },
};

type Shared = Arc<Mutex<Hub>>;
type Tls = Arc<Mutex<Option<TlsAcceptor>>>;
type ServerResult<T> = Result<T, Box<dyn Error>>;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn log_security(code: &str, ip: IpAddr) {
    if matches!(
        code.get(..5),
        Some("YS010" | "YS014" | "YS023" | "YS024" | "YS031" | "YS038")
    ) {
        eprintln!("{code} ({ip})");
    }
}

fn cert_modified(path: &Path) -> [Option<SystemTime>; 3] {
    ["cert.pem", "privkey.pem", "chain.pem"]
        .map(|p| path.join(p).metadata().and_then(|m| m.modified()).ok())
}

fn tls_acceptor(path: &Path) -> ServerResult<TlsAcceptor> {
    let mut certs =
        CertificateDer::pem_file_iter(path.join("cert.pem"))?.collect::<Result<Vec<_>, _>>()?;
    let chain = path.join("chain.pem");
    if chain.try_exists()? {
        certs.extend(CertificateDer::pem_file_iter(chain)?.collect::<Result<Vec<_>, _>>()?);
    }
    let key = PrivateKeyDer::from_pem_file(path.join("privkey.pem"))?;
    let options = ServerConfig::builder_with_provider(Arc::new(
        tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_no_client_auth()
    .with_single_cert(certs, key)?;
    Ok(TlsAcceptor::from(Arc::new(options)))
}

async fn reload_tls(path: PathBuf, tls: Tls, initial: [Option<SystemTime>; 3]) {
    let mut last = initial;
    loop {
        sleep(Duration::from_secs(30)).await;
        let path = path.clone();
        let result = tokio::task::spawn_blocking(move || {
            let modified = cert_modified(&path);
            if modified == last {
                return Ok(None);
            }
            tls_acceptor(&path)
                .map(|t| Some((t, modified)))
                .map_err(|_| ())
        })
        .await;
        match result {
            Ok(Ok(Some((new, modified)))) => {
                *lock(&tls) = Some(new);
                last = modified;
            }
            Ok(Ok(None)) => {}
            _ => eprintln!("YS007 TLS reload failed. Keeping previous certificate."),
        }
    }
}

fn listen(addr: SocketAddr) -> io::Result<TcpListener> {
    let sock = Socket::new(Domain::for_address(addr), Type::STREAM, None)?;
    if addr.is_ipv6() {
        sock.set_only_v6(true)?;
    }
    sock.set_reuse_address(true)?;
    sock.set_nonblocking(true)?;
    sock.bind(&addr.into())?;
    sock.listen(128)?;
    TcpListener::from_std(sock.into())
}

trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

async fn frame(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
    budget: &mut limits::Bucket,
) -> hub::Result<Value> {
    let mut frame = Vec::with_capacity(256);
    loop {
        let data = reader
            .fill_buf()
            .await
            .map_err(|_| "YS008 Cannot read client data")?;
        if data.is_empty() {
            return Err("YS009 Client disconnected");
        }
        let n = data
            .iter()
            .position(|&b| b == b'\n')
            .map_or(data.len(), |i| i + 1);
        if frame.len() + n > hub::MAX_LINE + 2 {
            return Err("YS010 Message too large");
        }
        frame.extend_from_slice(&data[..n]);
        reader.consume(n);
        if frame.ends_with(b"\n") {
            let ending = if frame.ends_with(b"\r\n") { 2 } else { 1 };
            if frame.len() - ending > hub::MAX_LINE {
                return Err("YS010 Message too large");
            }
            if !budget.take(1 + ((frame.len() - ending) / 1024) as u32) {
                return Err("YS038 Input rate exceeded");
            }
            if frame.iter().all(u8::is_ascii_whitespace) {
                frame.clear();
                continue;
            }
            return serde_json::from_slice(&frame).map_err(|_| "YS011 Invalid JSON");
        }
    }
}

async fn send(stream: &mut (impl AsyncWrite + Unpin), packet: &Packet) -> hub::Result {
    timeout(WRITE_TIMEOUT, stream.write_all(packet))
        .await
        .map_err(|_| "YS012 Send timeout")?
        .map_err(|_| "YS013 Send failed")
}

async fn reject(stream: &mut (impl AsyncWrite + Unpin), reason: &str) {
    let _ = send(stream, &encode(&json!({"Error":{"message":reason}}))).await;
}

fn should_reply_error(code: &str) -> bool {
    !matches!(
        code,
        "YS008 Cannot read client data"
            | "YS009 Client disconnected"
            | "YS034 Client ended session"
    )
}

async fn handshake(
    socket: TcpStream,
    ip: IpAddr,
    tls: Option<TlsAcceptor>,
    required: bool,
) -> Option<(Box<dyn Duplex>, Vec<u8>, Value)> {
    let mut reader = BufReader::new(Box::new(socket) as Box<dyn Duplex>);
    let mut encrypted = false;
    let mut budget = limits::Bucket::new(40, 4.0);
    for attempt in 0..2 {
        let message = match frame(&mut reader, &mut budget).await {
            Ok(value) => value,
            Err(e) => {
                log_security(e, ip);
                if should_reply_error(e) {
                    reject(&mut reader, e).await;
                }
                return None;
            }
        };
        if attempt == 0 && message["TLS"]["startTLS"] == "send" {
            let answer = if tls.is_some() { "true" } else { "false" };
            send(&mut reader, &encode(&json!({"TLS":{"startTLS":answer}})))
                .await
                .ok()?;
            if let Some(acceptor) = &tls {
                if !reader.buffer().is_empty() {
                    return None;
                }
                let secure = acceptor.accept(reader.into_inner()).await.ok()?;
                reader = BufReader::new(Box::new(secure));
                encrypted = true;
            }
        } else if required && !encrypted {
            log_security("YS014 TLS required", ip);
            reject(&mut reader, "YS014 TLS required").await;
            return None;
        } else if let Some(hello) = message.get("Hello").filter(|h| h.is_object()) {
            let leftover = reader.buffer().to_vec();
            return Some((reader.into_inner(), leftover, hello.clone()));
        } else {
            reject(&mut reader, "YS015 Expected Hello").await;
            return None;
        }
    }
    None
}

struct Session {
    hub: Shared,
    ip: IpAddr,
    id: Option<u64>,
    _done: mpsc::Sender<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut hub = lock(&self.hub);
        if let Some(id) = self.id {
            hub.disconnect(id);
        }
        hub.gate.close(self.ip);
    }
}

async fn session(
    mut session: Session,
    socket: TcpStream,
    addr: IpAddr,
    tls: Option<TlsAcceptor>,
    required: bool,
    mut shutdown: watch::Receiver<bool>,
) {
    let _ = socket.set_nodelay(true);
    let ready = tokio::select! {
        res = timeout(Duration::from_secs(10), handshake(socket, session.ip, tls, required)) => res,
        _ = shutdown.changed() => return,
    };
    let Ok(Some((mut stream, leftover, hello))) = ready else {
        return;
    };
    let (tx, mut rx) = mpsc::channel(48);
    let wake = Arc::new(Notify::new());
    let result = lock(&session.hub).login(&hello, session.ip, addr, tx, wake.clone());
    let id = match result {
        Ok(id) => id,
        Err(e) => {
            log_security(e, session.ip);
            reject(&mut stream, e).await;
            return;
        }
    };
    session.id = Some(id);
    let (input, mut output) = tokio::io::split(stream);
    // Keep partial lines alive while broadcasts are written independently.
    let mut reader = BufReader::new(io::Cursor::new(leftover).chain(input));
    let mut budget = limits::Bucket::new(96, 24.0);
    let read = async {
        loop {
            let message = match frame(&mut reader, &mut budget).await {
                Ok(message) => message,
                Err(e) => break e,
            };
            if let Err(e) = lock(&session.hub).handle(id, message) {
                break e;
            }
        }
    };
    let write = async {
        while let Some(packet) = rx.recv().await {
            if !matches!(
                timeout(WRITE_TIMEOUT, output.write_all(&packet)).await,
                Ok(Ok(()))
            ) {
                break;
            }
        }
    };
    let liveness = async {
        loop {
            tokio::select! {
                _ = sleep(Duration::from_secs(1)) => {},
                _ = wake.notified() => {},
            }
            if !lock(&session.hub).alive(id) {
                break;
            }
        }
    };
    tokio::select! {
        e = read => {
            log_security(e, session.ip);
            if should_reply_error(e) {
                let packet = encode(&json!({"Error":{"message":e}}));
                let _ = timeout(WRITE_TIMEOUT, output.write_all(&packet)).await;
            }
        },
        _ = write => {},
        _ = liveness => {},
        _ = shutdown.changed() => {},
    }
}

async fn accept(
    listener: TcpListener,
    hub: Shared,
    tls: Tls,
    required: bool,
    shutdown: watch::Receiver<bool>,
    done: mpsc::Sender<()>,
) {
    loop {
        let Ok((socket, addr)) = listener.accept().await else {
            eprintln!("YS016 Accept failed");
            sleep(Duration::from_millis(250)).await;
            continue;
        };
        let ip = limits::network(addr.ip());
        if !lock(&hub).gate.open(ip) {
            continue;
        }
        let lease = Session {
            hub: hub.clone(),
            ip,
            id: None,
            _done: done.clone(),
        };
        let acceptor = lock(&tls).clone();
        tokio::spawn(session(
            lease,
            socket,
            addr.ip(),
            acceptor,
            required,
            shutdown.clone(),
        ));
    }
}

async fn flush(db: Arc<Mutex<Storage>>, hub: Shared, all: bool) -> bool {
    let (data, users) = lock(&hub).snapshot(all);
    tokio::task::spawn_blocking(move || {
        let result = lock(&db).save(&data, &users);
        lock(&hub).saved(&data, result.is_ok());
        if let Err(e) = result {
            eprintln!("YS017 Database write failed ({e})");
            return false;
        }
        true
    })
    .await
    .unwrap_or(false)
}

fn family_unavailable(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::AddrNotAvailable || matches!(err.raw_os_error(), Some(93 | 97))
}

async fn run() -> ServerResult<()> {
    let config = Config::load(Options::parse())?;
    let o = &config.opts;
    let initial_tls = o.tls.as_deref().map(cert_modified);
    let tls = Arc::new(Mutex::new(
        o.tls
            .as_deref()
            .map(tls_acceptor)
            .transpose()
            .map_err(|_| "YS006 Cannot load TLS certificate or key")?,
    ));
    if let (Some(path), Some(initial)) = (o.tls.clone(), initial_tls) {
        tokio::spawn(reload_tls(path, tls.clone(), initial));
    }
    let dual_default = !o.ipv4_only
        && !o.ipv6_only
        && o.interface_ipv4 == Ipv4Addr::UNSPECIFIED
        && o.interface_ipv6 == Ipv6Addr::UNSPECIFIED;
    let mut listeners = Vec::new();
    for (on, addr) in [
        (!o.ipv4_only, IpAddr::V6(o.interface_ipv6)),
        (!o.ipv6_only, IpAddr::V4(o.interface_ipv4)),
    ] {
        if on {
            match listen(SocketAddr::new(addr, o.port)) {
                Ok(l) => listeners.push(l),
                Err(e) if dual_default && family_unavailable(&e) => {
                    eprintln!("YS018 Cannot listen on {addr} ({e})");
                }
                Err(e) => return Err(format!("YS018 Cannot listen on {addr} ({e})").into()),
            }
        }
    }
    if listeners.is_empty() {
        return Err("YS019 No listener available".into());
    }
    let mut rooms = Rooms::new();
    let db =
        Storage::open(o, &mut rooms).map_err(|e| format!("YS036 Cannot open storage ({e})"))?;
    let database = Arc::new(Mutex::new(db));
    let required = o.require_tls;
    let hub = Arc::new(Mutex::new(Hub::new(config, rooms)));
    let mut stop = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (done_tx, mut done_rx) = mpsc::channel(1);
    let mut accepting = Vec::new();
    for listener in listeners {
        println!(
            "{} {} listening on {}",
            config::title(),
            config::VERSION,
            listener.local_addr()?
        );
        accepting.push(tokio::spawn(accept(
            listener,
            hub.clone(),
            tls.clone(),
            required,
            shutdown_rx.clone(),
            done_tx.clone(),
        )));
    }
    let mut timer = interval(Duration::from_secs(1));
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut last_save = Instant::now();
    let mut saving = None::<tokio::task::JoinHandle<bool>>;
    loop {
        tokio::select! {
            _ = interrupt.recv() => break,
            _ = stop.recv() => break,
            _ = timer.tick() => {
                lock(&hub).tick();
                if saving.as_ref().is_none_or(|task| task.is_finished()) {
                    let all = last_save.elapsed() >= Duration::from_secs(60);
                    if all {
                        last_save = Instant::now();
                    }
                    saving = Some(tokio::spawn(flush(database.clone(), hub.clone(), all)));
                }
            }
        }
    }
    for task in accepting {
        task.abort();
    }
    let _ = shutdown_tx.send(true);
    drop(done_tx);
    let _ = timeout(Duration::from_secs(2), done_rx.recv()).await;
    if let Some(task) = saving {
        task.await?;
    }
    if !flush(database, hub, true).await {
        return Err("YS037 Final database flush failed".into());
    }
    Ok(())
}

#[tokio::main(worker_threads = 2)]
async fn main() -> std::process::ExitCode {
    if let Err(e) = run().await {
        eprintln!("{e}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use limits::Bucket;

    #[tokio::test]
    async fn blank_lines_count_towards_the_input_limit() {
        let mut data = b"\n  \r\n\r\n{}\r\n".as_slice();
        let result = frame(&mut data, &mut Bucket::new(3, 0.0)).await;
        assert_eq!(result, Err("YS038 Input rate exceeded"));
    }

    #[tokio::test]
    async fn line_limit_excludes_only_its_delimiter() {
        for end in ["\n", "\r\n"] {
            for n in [hub::MAX_LINE, hub::MAX_LINE + 1] {
                let input = format!("{{}}{}{end}", " ".repeat(n - 2));
                let mut data = BufReader::with_capacity(257, input.as_bytes());
                let result = frame(&mut data, &mut Bucket::new(32, 0.0)).await;
                assert_eq!(result.is_ok(), n == hub::MAX_LINE);
            }
        }
    }
}
