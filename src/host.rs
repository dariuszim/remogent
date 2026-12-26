//! The computer being helped: asks its owner, then runs what the agent sends.
use crate::{lang::t, proto::*, sys};
use anyhow::{Context, Result, bail};
use console::style;
use iroh::{
    Endpoint, EndpointId, SecretKey,
    endpoint::{Connection, Incoming, RecvStream, SendStream, presets},
};
use std::{io::Write, path::PathBuf, pin::pin, process::Stdio, sync::{Arc, OnceLock, atomic::{AtomicBool, Ordering::Relaxed}}, time::{Duration, SystemTime}};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::{mpsc, oneshot},
    task::JoinSet,
    time::{Instant, interval, sleep, sleep_until, timeout},
};

struct Ask {
    id: EndpointId,
    name: String,
    answer: oneshot::Sender<bool>,
}

enum Gate {
    /// Ask the person at the keyboard, but only about agents that know the code.
    Ask { tx: mpsc::Sender<Ask>, proof: [u8; 32] },
    /// Only agents paired earlier.
    Paired,
}

struct Host {
    gate: Gate,
    until: Option<Instant>,
    permanent_id: Option<String>,
}

/// What the owner has to know, for the window on Windows. Without a window the same goes to the terminal as text.
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Event {
    Code { code: String, minutes: u64 },
    /// The window answers "yes N", so a click can never let in anybody but the one it showed.
    Ask { n: u32, name: String },
    /// Whoever asked has gone before getting an answer.
    GaveUp,
    Approved,
    Log(String),
}
pub static UI: OnceLock<Box<dyn Fn(Event) + Send + Sync>> = OnceLock::new();

/// False if there is no window, so the caller should print.
fn tell(e: Event) -> bool {
    UI.get().map(|ui| ui(e)).is_some()
}

/// Shown to the owner. The service has no window on Windows, so there it also goes to a file (on Linux: journald).
fn log(s: impl std::fmt::Display) {
    if tell(Event::Log(console::strip_ansi_codes(&s.to_string()).into())) {
        return;
    }
    println!("{s}");
    if cfg!(windows) && SERVICE.load(Relaxed) {
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let file = std::fs::OpenOptions::new().append(true).create(true).open(sys::data_dir().join("latchbell.log"));
        // ponytail: grows without limit; rotate if it ever gets big
        let _ = file.and_then(|mut f| writeln!(f, "{time} {}", console::strip_ansi_codes(&s.to_string())));
    }
}
static SERVICE: AtomicBool = AtomicBool::new(false);

pub async fn bind(key: SecretKey) -> Result<Endpoint> {
    let ep = Endpoint::builder(presets::N0).secret_key(key).alpns(vec![ALPN.to_vec()]).bind().await?;
    timeout(Duration::from_secs(20), ep.online()).await.ok().context(t("no internet connection", "brak połączenia z internetem"))?;
    Ok(ep)
}

fn is_paired(id: EndpointId) -> bool {
    let list = std::fs::read_to_string(sys::data_dir().join("allowed")).unwrap_or_default();
    list.lines().any(|l| l.trim() == id.to_string())
}

/// The owner's answer to question number `asked`; None if it was about an earlier one or makes no sense.
fn answer(line: &str, asked: u32) -> Option<bool> {
    match line.split_once(' ') {
        Some(("yes", n)) => (n.parse() == Ok(asked)).then_some(true),
        _ if matches!(line, "t" | "tak" | "y" | "yes") => Some(true),
        _ if matches!(line, "n" | "nie" | "no") => Some(false),
        _ => None,
    }
}

/// Shares this computer until the owner stops it, or, with `pair`, until one agent is paired for good.
pub async fn share(minutes: u64, pair: bool, mut keys: mpsc::Receiver<String>) -> Result<()> {
    if pair {
        sys::service_supported()?;
    }
    say!("\nConnecting…", "\nŁączę…");
    let code = new_code()?;
    let mut binding = pin!(bind(code_key(&code).unwrap()));
    let ep = loop {
        tokio::select! {
            ep = &mut binding => break ep?,
            line = keys.recv() => if line.is_none_or(|l| l.trim().eq_ignore_ascii_case("q")) { return Ok(()) },
        }
    };
    let until = Instant::now() + Duration::from_secs(minutes * 60);
    // Instant stands still while the computer sleeps; the owner's clock does not.
    let wall = SystemTime::now() + Duration::from_secs(minutes * 60);
    let mut tick = interval(Duration::from_secs(5));
    let mut stop = pin!(stop_signal());
    let (tx, mut asks) = mpsc::channel(4);
    let permanent_id = if pair { Some(sys::key("host.key")?.public().to_string()) } else { None };
    let host = Arc::new(Host { gate: Gate::Ask { tx, proof: code_proof(&code).unwrap() }, until: Some(until), permanent_id });

    if !tell(Event::Code { code: code.clone(), minutes }) {
        say!("\nGive this code to the agent:\n\n      {}\n", "\nPodaj ten kod agentowi:\n\n      {}\n", style(&code).bold().cyan());
        say!("For example: “connect to {code} and find out why the printer does not work”.", "Np. „połącz się z komputerem {code} i sprawdź, czemu nie działa drukarka”.");
        if !pair {
            say!("Sharing ends by itself in {minutes} min.", "Udostępnianie skończy się samo za {minutes} min.");
        }
        say!("To stop at any moment: {} and Enter.\n", "Aby przerwać w dowolnej chwili: {} i Enter.\n", style("q").bold());
    }

    let mut conns = JoinSet::new();
    let mut approved: Option<EndpointId> = None;
    let mut denied = Vec::new();
    let mut pending: Option<Ask> = None;
    let mut asked = 0;
    loop {
        tokio::select! {
            Some(incoming) = ep.accept() => { conns.spawn(connection(incoming, host.clone())); }
            Some(ended) = conns.join_next() => {
                // The approved agent has its answer; somebody else hanging up means nothing.
                if pair && approved.is_some() && ended.ok().flatten() == approved { break }
            }
            Some(ask) = asks.recv() => {
                if pending.as_ref().is_some_and(|a| a.answer.is_closed()) {
                    pending = None; // that agent has given up
                }
                if approved == Some(ask.id) {
                    let _ = ask.answer.send(true);
                } else if approved.is_some() || pending.is_some() || denied.contains(&ask.id) {
                    let _ = ask.answer.send(false);
                } else {
                    let what = match (pair, sys::elevated()) {
                        (true, true) => t("PERMANENT access as administrator, also after a restart", "STAŁEGO dostępu jako administrator, także po restarcie"),
                        (true, false) => t("PERMANENT access to your account, also after a restart", "STAŁEGO dostępu do Twojego konta, także po restarcie"),
                        (false, true) => t("FULL access as administrator", "PEŁNEGO dostępu jako administrator"),
                        (false, false) => t("access to your account (files and commands)", "dostępu do Twojego konta (pliki i polecenia)"),
                    };
                    asked += 1;
                    if !tell(Event::Ask { n: asked, name: ask.name.clone() }) {
                        say!("\x07{} The agent from {} asks for {}.", "\x07{} Agent z komputera {} prosi o udzielenie {}.", style("?").bold().yellow(),
                            style(&ask.name).bold(), style(what).bold());
                        say!("  Identifier: {}", "  Identyfikator: {}", ask.id.fmt_short());
                        say!("  Allow it? Type {} or {} and Enter.", "  Zezwolić? Wpisz {} albo {} i Enter.", style(t("yes", "tak")).bold(), style(t("no", "nie")).bold());
                    }
                    pending = Some(ask);
                }
            }
            line = keys.recv() => {
                let line = line.map(|l| l.trim().to_lowercase());
                if line.is_none() || line.as_deref() == Some("q") {
                    if pair { approved = None } // changed their mind before it was set up
                    break
                }
                if pending.is_some() {
                    let line = line.unwrap_or_default();
                    let Some(yes) = answer(&line, asked) else {
                        // E.g. a right click in the Windows console pastes the copied code in front of the answer.
                        say!("“{}” is not an answer. Type just {} or {} and Enter.", "Nie rozumiem odpowiedzi „{}”. Wpisz samo {} albo {} i Enter.", printable(&line), style(t("yes", "tak")).bold(), style(t("no", "nie")).bold());
                        continue;
                    };
                    let Some(ask) = pending.take() else { continue };
                    if yes && !ask.answer.is_closed() {
                        approved = Some(ask.id);
                        sys::ignore_clicks(); // the code has been copied by now
                        tell(Event::Approved);
                        say!("{} Access granted. Everything the agent asks for appears below.\n", "{} Dostęp udzielony. Poniżej widać wszystko, o co prosi agent.\n", style("✓").green());
                    } else if yes {
                        tell(Event::GaveUp);
                        say!("The agent has already disconnected. Ask it to try again.", "Agent już się rozłączył. Niech spróbuje jeszcze raz.");
                    } else {
                        denied.push(ask.id);
                        say!("Declined.", "Odmówiono.");
                    }
                    let _ = ask.answer.send(yes);
                }
            }
            _ = tick.tick() => if Instant::now() >= until || SystemTime::now() >= wall {
                say!("Time is up.", "Czas minął.");
                break
            },
            _ = &mut stop => {
                if pair { approved = None }
                break
            }
        }
    }
    conns.shutdown().await;
    ep.close().await;
    match approved {
        Some(id) if pair => {
            let before = std::fs::read_to_string(sys::data_dir().join("allowed")).unwrap_or_default();
            let mut list = before.clone();
            if !is_paired(id) {
                list += &format!("{id}\n");
            }
            sys::write_private("allowed", &list)?;
            if let Err(e) = sys::install_service() {
                // Do not leave this agent authorised behind the owner's back.
                if before.is_empty() { sys::uninstall_service()? } else { sys::write_private("allowed", &before)? }
                return Err(e.context(t("could not turn on permanent access; nothing has been shared", "nie udało się włączyć stałego dostępu; nic nie zostało udostępnione")));
            }
            say!("{} Done: the agent has permanent access. Revoke it in the same menu.", "{} Gotowe: agent ma stały dostęp. Cofniesz go w tym samym menu.", style("✓").green());
            say!("Agents with permanent access to this account: {}", "Agentów ze stałym dostępem do tego konta: {}", list.lines().count());
        }
        _ => say!("Sharing has ended.", "Udostępnianie zakończone."),
    }
    Ok(())
}

/// Ctrl-C, closing the terminal window, or being asked to terminate.
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut hup), Ok(mut term)) = (signal(SignalKind::hangup()), signal(SignalKind::terminate())) else { return };
        tokio::select! { _ = tokio::signal::ctrl_c() => {} _ = hup.recv() => {} _ = term.recv() => {} }
    }
    #[cfg(windows)]
    {
        let Ok(mut close) = tokio::signal::windows::ctrl_close() else { return };
        tokio::select! { _ = tokio::signal::ctrl_c() => {} _ = close.recv() => {} }
    }
}

/// Permanent access: serves paired agents only, never asks.
pub async fn service() -> Result<()> {
    if !sys::service_installed() {
        bail!(t("no paired agent", "brak sparowanego agenta"));
    }
    SERVICE.store(true, Relaxed);
    sys::ignore_clicks();
    let stamp = sys::exe_stamp();
    let key = sys::key("host.key")?;
    // The network may come up after us.
    let ep = loop {
        match bind(key.clone()).await {
            Ok(ep) => break ep,
            Err(e) => log(tr!("{e}; trying again", "{e}; próbuję ponownie")),
        }
        sleep(Duration::from_secs(5)).await;
    };
    log(tr!("Latchbell {}: permanent access is on.", "Latchbell {}: stały dostęp działa.", crate::update::VERSION));
    if cfg!(windows) && !sys::elevated() {
        say!("Closing this window turns it off until the next logon.", "Zamknięcie tego okna wyłącza go do następnego logowania.");
    }
    let host = Arc::new(Host { gate: Gate::Paired, until: None, permanent_id: None });
    let mut conns = JoinSet::new();
    let mut stop = pin!(stop_signal());
    let mut check = interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = check.tick() => {
                let updated = sys::exe_stamp().is_some_and(|s| Some(s) != stamp);
                if updated {
                    log(t("New program version, restarting.", "Nowa wersja programu, uruchamiam ponownie."));
                    // The agent may have run the update: let it see the result. Being told to stop still wins.
                    if timeout(Duration::from_secs(3), &mut stop).await.is_ok() {
                        conns.shutdown().await;
                        ep.close().await;
                        return Ok(());
                    }
                }
                if updated || !sys::service_installed() {
                    conns.shutdown().await;
                    ep.close().await;
                    let stopped = timeout(Duration::ZERO, &mut stop).await.is_ok();
                    return if updated && !stopped { sys::restart_service() } else { Ok(()) };
                }
            }
            incoming = ep.accept() => match incoming {
                Some(i) => { conns.spawn(connection(i, host.clone())); }
                None => bail!(t("network connection closed", "połączenie sieciowe zamknięte")),
            },
            Some(_) = conns.join_next() => {}
            _ = &mut stop => {
                conns.shutdown().await;
                ep.close().await;
                return Ok(());
            }
        }
    }
}

/// Returns who it was.
async fn connection(incoming: Incoming, host: Arc<Host>) -> Option<EndpointId> {
    let conn = timeout(Duration::from_secs(20), async { incoming.await }).await.ok()?.ok()?;
    let mut approved = false;
    if let Err(e) = serve(&conn, &host, &mut approved).await {
        if approved {
            log(tr!("Agent disconnected ({e}).", "Agent rozłączony ({e})."));
        }
    }
    conn.close(0u32.into(), b"bye");
    Some(conn.remote_id())
}

async fn serve(conn: &Connection, host: &Host, approved: &mut bool) -> Result<()> {
    let id = conn.remote_id();
    if matches!(host.gate, Gate::Paired) && !is_paired(id) {
        bail!("not paired");
    }
    // Nothing is served before this first exchange is approved.
    let (mut send, mut recv) = timeout(Duration::from_secs(20), conn.accept_bi()).await??;
    let Request::Hello { name, proof } = timeout(Duration::from_secs(20), read_json(&mut recv)).await?? else {
        bail!("expected hello")
    };
    let name: String = printable(&name).replace('\n', " ").chars().take(60).collect();
    let ok = match &host.gate {
        Gate::Paired => true,
        Gate::Ask { tx, proof: expected } => {
            if proof.as_ref() != Some(expected) {
                bail!("wrong code"); // the public id is not a secret, so do not even show a prompt
            }
            let (answer, got) = oneshot::channel();
            tx.send(Ask { id, name: name.clone(), answer }).await?;
            tokio::select! {
                a = got => a.unwrap_or(false),
                _ = conn.closed() => false,
            }
        }
    };
    let info: Reply<Info> = if ok {
        Ok(Info {
            hostname: sys::hostname(),
            os: sys::os(),
            shell: sys::SHELL.into(),
            user: sys::user(),
            elevated: sys::elevated(),
            minutes_left: host.until.map(|u| (u - Instant::now()).as_secs() / 60),
            permanent_id: host.permanent_id.clone(),
        })
    } else {
        Err("the computer's owner declined".into())
    };
    write_json(&mut send, &info).await?;
    send.finish()?;
    if !ok || host.permanent_id.is_some() {
        // Let the reply arrive; pairing continues over the installed service.
        let _ = timeout(Duration::from_secs(5), conn.closed()).await;
        return Ok(());
    }
    *approved = true;
    log(tr!("Agent connected: {name}", "Agent połączony: {name}"));

    let mut jobs = JoinSet::new(); // dropped, and its commands killed, when the connection ends
    let mut check = interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = check.tick() => if matches!(host.gate, Gate::Paired) && !is_paired(id) { bail!(t("access revoked", "dostęp cofnięty")) },
            streams = conn.accept_bi() => {
                let (send, recv) = streams?;
                jobs.spawn(async move {
                    if let Err(e) = request(send, recv).await { log(tr!("  error: {}", "  błąd: {}", printable(&e.to_string()))); }
                });
            }
            Some(_) = jobs.join_next() => {}
        }
    }
}

fn resolve(path: &str) -> PathBuf {
    let rest = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")).unwrap_or(path);
    sys::home().join(rest) // an absolute path replaces the base
}

async fn request(mut send: SendStream, mut recv: RecvStream) -> Result<()> {
    match timeout(Duration::from_secs(20), read_json(&mut recv)).await?? {
        Request::Hello { .. } => bail!("unexpected hello"),
        Request::Exec { command, timeout } => {
            log(format!("{} {}", style("$").bold().green(), printable(&command)));
            exec(&command, timeout.clamp(1, 3600), &mut send).await?;
        }
        Request::Put { path, size } => {
            let path = resolve(&path);
            log(tr!("{} write file {} ({size} B)", "{} zapis pliku {} ({size} B)", style("↓").bold().green(), printable(&path.display().to_string())));
            let reply: Reply<()> = put(&path, size, &mut recv).await.map_err(|e| format!("{e:#}"));
            write_json(&mut send, &reply).await?;
        }
        Request::Get { path } => {
            let path = resolve(&path);
            log(tr!("{} read file {}", "{} odczyt pliku {}", style("↑").bold().green(), printable(&path.display().to_string())));
            let opened = async {
                let f = tokio::fs::File::open(&path).await?;
                let meta = f.metadata().await?;
                if !meta.is_file() {
                    bail!("not a regular file");
                }
                Ok((f, meta.len()))
            };
            match opened.await {
                Ok((f, size)) => {
                    write_json(&mut send, &Ok::<u64, String>(size)).await?;
                    tokio::io::copy(&mut f.take(size), &mut send).await?;
                }
                Err(e) => write_json(&mut send, &Err::<u64, String>(e.to_string())).await?,
            }
        }
    }
    send.finish()?;
    Ok(())
}

async fn put(path: &PathBuf, size: u64, recv: &mut RecvStream) -> Result<()> {
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let path = &path.canonicalize().unwrap_or_else(|_| path.clone()); // replace a symlink's target, not the symlink
    let old = tokio::fs::metadata(path).await.ok();
    // Written aside first, so a broken transfer never leaves a half-written file.
    // Random and new: nobody else can have prepared a symlink there.
    let part = part_name(&path.display().to_string())?;
    let mut open = tokio::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    if let Some(old) = &old {
        open.mode(std::os::unix::fs::PermissionsExt::mode(&old.permissions()) & 0o777);
    }
    let result = async {
        let mut f = open.open(&part).await?;
        let n = tokio::io::copy(&mut recv.take(size), &mut f).await?;
        f.flush().await?;
        drop(f);
        if n != size {
            bail!("transfer interrupted");
        }
        if let Some(old) = &old {
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, chown};
                let _ = chown(&part, Some(old.uid()), Some(old.gid())); // only root can, and only root needs to
            }
            tokio::fs::set_permissions(&part, old.permissions()).await?;
        }
        Ok(tokio::fs::rename(&part, path).await?)
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    result
}

async fn frame(send: &mut SendStream, kind: u8, data: &[u8]) -> Result<()> {
    send.write_u8(kind).await?;
    send.write_u32(data.len() as u32).await?;
    send.write_all(data).await?;
    Ok(())
}

async fn pump(mut from: impl AsyncRead + Unpin, to: mpsc::Sender<Vec<u8>>) {
    let mut buf = vec![0; 32 * 1024];
    while let Ok(n @ 1..) = from.read(&mut buf).await {
        if to.send(buf[..n].to_vec()).await.is_err() {
            break;
        }
    }
}

async fn exec(command: &str, secs: u64, send: &mut SendStream) -> Result<()> {
    let spawned = sys::shell(command).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            frame(send, FRAME_OUTPUT, format!("cannot start the shell: {e}").as_bytes()).await?;
            return frame(send, FRAME_EXIT, &serde_json::to_vec(&Exit { code: None, timed_out: false })?).await;
        }
    };
    let mut tree = sys::Tree(child.id());
    let (tx, mut output) = mpsc::channel(8);
    let mut pumps = JoinSet::new();
    pumps.spawn(pump(child.stdout.take().unwrap(), tx.clone()));
    pumps.spawn(pump(child.stderr.take().unwrap(), tx));

    let mut stop = Instant::now() + Duration::from_secs(secs);
    let mut status = None;
    let mut open = true;
    while open || status.is_none() {
        tokio::select! {
            chunk = output.recv(), if open => match chunk {
                Some(c) => frame(send, FRAME_OUTPUT, &c).await?,
                None => open = false,
            },
            s = child.wait(), if status.is_none() => {
                status = Some(s?);
                // A program left in the background may hold the pipe open: collect what is there and move on.
                stop = Instant::now() + Duration::from_millis(500);
            }
            _ = sleep_until(stop) => break,
        }
    }
    if status.is_some() {
        tree.0 = None;
    }
    drop(tree); // on timeout this kills the command
    let exit = Exit { code: status.and_then(|s| s.code()), timed_out: status.is_none() };
    frame(send, FRAME_EXIT, &serde_json::to_vec(&exit)?).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uses the real network, like the program itself.
    #[test]
    fn yes_counts_only_for_the_question_shown() {
        assert_eq!(answer("yes 2", 2), Some(true));
        assert_eq!(answer("yes 1", 2), None);
        assert_eq!(answer("tak", 2), Some(true));
        assert_eq!(answer("nie", 2), Some(false));
        assert_eq!(answer("7k2m-q9xd tak", 2), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn public_id_alone_never_reaches_the_owner() {
        let code = new_code().unwrap();
        let ep = bind(code_key(&code).unwrap()).await.unwrap();
        let (tx, mut asks) = mpsc::channel(4);
        let host = Arc::new(Host { gate: Gate::Ask { tx, proof: code_proof(&code).unwrap() }, until: None, permanent_id: None });
        let addr = ep.addr();
        tokio::spawn(async move {
            while let Some(i) = ep.accept().await {
                tokio::spawn(connection(i, host.clone()));
            }
        });
        let agent = Endpoint::bind(presets::N0).await.unwrap();
        for (proof, prompted) in [(None, false), (code_proof(&new_code().unwrap()), false), (code_proof(&code), true)] {
            let conn = agent.connect(addr.clone(), ALPN).await.unwrap();
            let (mut send, _recv) = conn.open_bi().await.unwrap();
            write_json(&mut send, &Request::Hello { name: "x".into(), proof }).await.unwrap();
            assert_eq!(timeout(Duration::from_secs(3), asks.recv()).await.is_ok(), prompted);
        }
    }
}
