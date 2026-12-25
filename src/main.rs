//! Remogent: supervised access to a computer for an AI agent.
mod agent;
mod host;
mod proto;
mod sys;

use anyhow::{Result, bail};
use console::style;
use tokio::sync::mpsc;

const HELP: &str = "remogent                      menu
remogent share [MINUTY]       udostępnij ten komputer (domyślnie 60 min)
remogent pair                 nadaj agentowi stały dostęp (usługa)
remogent uninstall            cofnij stały dostęp
remogent setup-agent          podłącz Claude Code na tym komputerze
remogent mcp                  serwer MCP dla agenta
Uruchom jako root/administrator, aby udostępnić pełne uprawnienia.";

/// Reads the keyboard on its own thread, so prompts and network events can interleave.
fn keyboard() -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel(1);
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if tx.blocking_send(line).is_err() {
                break;
            }
        }
    });
    rx
}

fn setup_agent() -> Result<()> {
    if cfg!(windows) && sys::elevated() {
        bail!("uruchom tę opcję na zwykłym koncie, nie jako administrator");
    }
    let exe = sys::install_exe()?;
    println!("Program zapisany w {}", exe.display());
    // On Windows claude is a .cmd shim, which only cmd can start.
    #[cfg(windows)]
    let mut c = sys::cmd();
    #[cfg(windows)]
    c.args(["/c", "claude"]);
    #[cfg(unix)]
    let mut c = std::process::Command::new("claude");
    c.args(["mcp", "add", "--scope", "user", "remogent", "--"]).arg(&exe).arg("mcp");
    match sys::run(&mut c) {
        Ok(()) => println!("{} Claude Code podłączony. Uruchom go ponownie i podaj mu kod z drugiego komputera.", style("✓").green()),
        Err(e) => {
            println!("Nie udało się dodać do Claude Code: {e}\nW innym agencie dodaj serwer MCP:");
            println!("{}", serde_json::json!({"mcpServers": {"remogent": {"command": exe, "args": ["mcp"]}}}));
        }
    }
    Ok(())
}

fn uninstall() -> Result<()> {
    if !sys::service_installed() {
        bail!("stały dostęp nie jest włączony dla tego konta{}", if sys::elevated() { "" } else { " (dla administratora sprawdź jako administrator)" });
    }
    sys::uninstall_service()?;
    println!("{} Stały dostęp cofnięty.", style("✓").green());
    Ok(())
}

async fn menu() -> Result<()> {
    let admin = if cfg!(windows) { "administrator" } else { "root" };
    println!("\n{}  pomoc agenta AI na tym komputerze\n", style("Remogent").bold().cyan());
    if sys::elevated() {
        println!("Uprawnienia: {}\n", style(format!("{admin} (pełna kontrola)")).bold().red());
    } else {
        println!("Uprawnienia: {} (zwykłe konto)\n", style(sys::user()).bold());
    }
    let mut items = vec![("share", "Udostępnij ten komputer na chwilę".to_string())];
    if !sys::elevated() {
        items.push(("admin", format!("Uruchom ponownie jako {admin}, gdy trzeba zmienić ustawienia systemu")));
    }
    items.push(("pair", "Daj agentowi stały dostęp (działa też po restarcie)".into()));
    if sys::service_installed() {
        items.push(("uninstall", "Cofnij stały dostęp".into()));
    }
    items.push(("setup-agent", "To komputer z agentem: podłącz Claude Code".into()));
    for (i, (_, label)) in items.iter().enumerate() {
        println!("  {}  {label}", style(i + 1).bold());
    }
    println!("  {}  Zakończ\n\nWybierz numer i naciśnij Enter (sam Enter = 1):", style("q").bold());

    let mut keys = keyboard();
    loop {
        let Some(line) = keys.recv().await else { return Ok(()) };
        let choice = match line.trim() {
            "" => "share",
            "q" | "Q" => return Ok(()),
            n => match n.parse::<usize>().ok().and_then(|n| items.get(n.wrapping_sub(1))) {
                Some((c, _)) => c,
                None => {
                    println!("Nie ma takiej opcji.");
                    continue;
                }
            },
        };
        match choice {
            "share" => {
                println!("Na ile minut? (sam Enter = 60)");
                let minutes = keys.recv().await.unwrap_or_default();
                host::share(minutes_from(minutes.trim())?, false, keys).await?
            }
            "pair" => pair(keys).await?,
            // The child needs the keyboard, which our reader thread would steal: it is blocked on a full
            // channel or on read, and exec replaces it on Unix. On Windows a new window opens.
            "admin" => sys::relaunch_elevated()?,
            "uninstall" => uninstall()?,
            _ => setup_agent()?,
        }
        if cfg!(windows) && choice != "admin" {
            println!("\nMożesz zamknąć to okno.");
            std::thread::sleep(std::time::Duration::from_secs(5));
        }
        return Ok(());
    }
}

fn minutes_from(s: &str) -> Result<u64> {
    match if s.is_empty() { Ok(60) } else { s.parse() } {
        Ok(n @ 1..=1440) => Ok(n),
        _ => bail!("podaj liczbę minut od 1 do 1440"),
    }
}

async fn pair(keys: mpsc::Receiver<String>) -> Result<()> {
    sys::service_supported()?;
    host::share(15, true, keys).await
}

async fn dispatch(args: &[&str]) -> Result<()> {
    match args {
        [] => menu().await,
        ["share"] => host::share(60, false, keyboard()).await,
        ["share", m] => host::share(minutes_from(m)?, false, keyboard()).await,
        ["pair"] => pair(keyboard()).await,
        ["service"] => host::service().await,
        ["uninstall"] => uninstall(),
        ["setup-agent"] => setup_agent(),
        ["mcp"] => agent::mcp().await,
        ["--version"] => Ok(println!("remogent {}", env!("CARGO_PKG_VERSION"))),
        _ => Ok(println!("{HELP}")),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    let result = rt.block_on(dispatch(&args));
    // Drops every task, which kills commands still running, without waiting for the keyboard thread.
    rt.shutdown_timeout(std::time::Duration::from_secs(5));
    if let Err(e) = result {
        eprintln!("{} {e:#}", style("Błąd:").red().bold());
        if cfg!(windows) && args.is_empty() {
            std::thread::sleep(std::time::Duration::from_secs(15)); // the window closes with us
        }
        std::process::exit(1);
    }
}
