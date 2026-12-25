//! Remogent: supervised access to a computer for an AI agent.
mod agent;
mod host;
mod proto;
mod sys;
mod update;

use anyhow::{Result, bail};
use console::style;
use tokio::sync::mpsc;

const HELP: &str = "remogent                      menu
remogent share [MINUTY]       udostępnij ten komputer (domyślnie 60 min)
remogent pair                 nadaj agentowi stały dostęp (usługa)
remogent uninstall            cofnij stały dostęp
remogent install              zapisz program na tym komputerze (Linux, macOS)
remogent update               pobierz najnowszą wersję
remogent setup-agent          podłącz Claude Code na tym komputerze
remogent mcp                  serwer MCP dla agenta
Dla agenta z powłoką:
remogent ls                   komputery ze stałym dostępem
remogent connect KOD          połącz się z komputerem
remogent x NAZWA [SEKUNDY]    wykonaj skrypt ze standardowego wejścia
remogent cp SKĄD DOKĄD        skopiuj plik; zdalny to NAZWA:ścieżka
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
    // A skill costs the model one line until it is needed, an MCP server its whole tool list.
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()).map_or_else(|| sys::home().join(".claude"), Into::into).join("skills/remogent");
    std::fs::create_dir_all(&dir)?;
    // A profile directory may only link to the real one, and may disappear.
    let dir = if cfg!(unix) { dir.canonicalize()? } else { dir };
    let quoted = |p: &std::path::Path| format!("\"{}\"", if cfg!(windows) { p.display().to_string().replace('\\', "/") } else { p.display().to_string() });
    let skill = include_str!("../skill/SKILL.md").replace("{{EXE}}", &quoted(&exe)).replace("{{DIR}}", &quoted(&dir));
    for (name, text) in [("SKILL.md", skill.as_str()), ("diag.ps1", include_str!("../skill/diag.ps1")), ("ui.ps1", include_str!("../skill/ui.ps1"))] {
        std::fs::write(dir.join(name), text)?;
    }
    println!("{} Claude Code podłączony ({}). Uruchom go ponownie i podaj mu kod z drugiego komputera.", style("✓").green(), dir.display());
    println!("Inny agent: dodaj serwer MCP {}", serde_json::json!({"mcpServers": {"remogent": {"command": exe, "args": ["mcp"]}}}));
    Ok(())
}

fn install() -> Result<()> {
    if cfg!(windows) {
        bail!("na Windowsie po prostu zachowaj plik remogent.exe");
    }
    let exe = sys::install_exe()?;
    let run = if sys::has("remogent") { "remogent".into() } else { exe.display().to_string() };
    println!("{} Zapisano. Następnym razem uruchom: {}", style("✓").green(), style(run).bold());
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
    let newer = update::available().await;
    let admin = if cfg!(windows) { "administrator" } else { "root" };
    println!("\n{} {}  pomoc agenta AI na tym komputerze\n", style("Remogent").bold().cyan(), update::VERSION);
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
    if cfg!(unix) && !sys::installed_exe().exists() {
        items.push(("install", "Zapisz program na tym komputerze, żeby nie pobierać go za każdym razem".into()));
    }
    items.push(("update", match newer {
        Some(v) => style(format!("Zaktualizuj do wersji {v}")).green().to_string(),
        None => "Sprawdź aktualizacje".into(),
    }));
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
            "install" => install()?,
            "update" => update::update().await?,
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
        ["install"] => install(),
        ["update"] => update::update().await,
        ["setup-agent"] => setup_agent(),
        ["ls"] => Ok(agent::list()),
        ["connect" | "x" | "cp", ..] => match agent::cli(args).await? {
            0 => Ok(()),
            code => std::process::exit(code),
        },
        ["mcp"] => agent::mcp().await,
        ["--version"] => Ok(println!("remogent {}", update::VERSION)),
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
