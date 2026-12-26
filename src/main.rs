//! Latchbell: supervised access to a computer for an AI agent.
#[macro_use]
mod lang;
mod agent;
#[cfg(windows)]
mod gui;
mod host;
mod proto;
mod sys;
mod update;

use anyhow::{Result, bail};
use console::style;
use lang::t;
use tokio::sync::mpsc;

const HELP_PL: &str = "latchbell                      menu
latchbell share [MINUTY]       udostępnij ten komputer (domyślnie 60 min)
latchbell pair                 nadaj agentowi stały dostęp (usługa)
latchbell uninstall            cofnij stały dostęp
latchbell install              zapisz program na tym komputerze (Linux, macOS)
latchbell update               pobierz najnowszą wersję
latchbell setup-agent          podłącz Claude Code na tym komputerze
latchbell name IMIĘ             jak przedstawiać się na drugim komputerze
latchbell mcp                  serwer MCP dla agenta
Dla agenta z powłoką:
latchbell ls                   komputery ze stałym dostępem
latchbell connect KOD          połącz się z komputerem
latchbell x NAZWA [SEKUNDY]    wykonaj skrypt ze standardowego wejścia
latchbell cp SKĄD DOKĄD        skopiuj plik; zdalny to NAZWA:ścieżka
Uruchom jako root/administrator, aby udostępnić pełne uprawnienia.
LATCHBELL_LANG=en albo pl wybiera język.";

const HELP: &str = "latchbell                      menu
latchbell share [MINUTES]      share this computer (60 min by default)
latchbell pair                 give an agent permanent access (a service)
latchbell uninstall            revoke permanent access
latchbell install              save the program on this computer (Linux, macOS)
latchbell update               get the latest version
latchbell setup-agent          connect Claude Code on this computer
latchbell name NAME            how to introduce yourself on the other computer
latchbell mcp                  MCP server for an agent
For an agent with a shell:
latchbell ls                   computers with permanent access
latchbell connect CODE         connect to a computer
latchbell x NAME [SECONDS]     run the script given on standard input
latchbell cp FROM TO           copy a file; a remote one is NAME:path
Run as root/administrator to share full control.
LATCHBELL_LANG=en or pl chooses the language.";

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
        bail!(t("run this on an ordinary account, not as administrator", "uruchom tę opcję na zwykłym koncie, nie jako administrator"));
    }
    let exe = sys::install_exe()?;
    say!("Program saved to {}", "Program zapisany w {}", exe.display());
    // A skill costs the model one line until it is needed, an MCP server its whole tool list.
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()).map_or_else(|| sys::home().join(".claude"), Into::into).join("skills/latchbell");
    std::fs::create_dir_all(&dir)?;
    // A profile directory may only link to the real one, and may disappear.
    let dir = if cfg!(unix) { dir.canonicalize()? } else { dir };
    let quoted = |p: &std::path::Path| format!("\"{}\"", if cfg!(windows) { p.display().to_string().replace('\\', "/") } else { p.display().to_string() });
    let skill = include_str!("../skill/SKILL.md").replace("{{EXE}}", &quoted(&exe)).replace("{{DIR}}", &quoted(&dir));
    for (name, text) in [("SKILL.md", skill.as_str()), ("diag.ps1", include_str!("../skill/diag.ps1")), ("ui.ps1", include_str!("../skill/ui.ps1"))] {
        std::fs::write(dir.join(name), text)?;
    }
    say!("{} Claude Code is connected ({}). Restart it and give it the code from the other computer.", "{} Claude Code podłączony ({}). Uruchom go ponownie i podaj mu kod z drugiego komputera.", style("✓").green(), dir.display());
    say!("Another agent: add this MCP server {}", "Inny agent: dodaj serwer MCP {}", serde_json::json!({"mcpServers": {"latchbell": {"command": exe, "args": ["mcp"]}}}));
    Ok(())
}

fn install() -> Result<()> {
    if cfg!(windows) {
        bail!(t("on Windows, simply keep the latchbell.exe file", "na Windowsie po prostu zachowaj plik latchbell.exe"));
    }
    let exe = sys::install_exe()?;
    let run = if sys::has("latchbell") { "latchbell".into() } else { exe.display().to_string() };
    say!("{} Saved. Next time run: {}", "{} Zapisano. Następnym razem uruchom: {}", style("✓").green(), style(run).bold());
    Ok(())
}

fn uninstall() -> Result<()> {
    if !sys::service_installed() {
        bail!(tr!("permanent access is not on for this account{}", "stały dostęp nie jest włączony dla tego konta{}", if sys::elevated() { "" } else { t(" (to check the administrator's, run as administrator)", " (dla administratora sprawdź jako administrator)") }));
    }
    sys::uninstall_service()?;
    say!("{} Permanent access revoked.", "{} Stały dostęp cofnięty.", style("✓").green());
    Ok(())
}

async fn menu() -> Result<()> {
    let newer = update::available().await;
    let admin = if cfg!(windows) { "administrator" } else { "root" };
    say!("\n{} {}  let an AI agent help on this computer\n", "\n{} {}  pomoc agenta AI na tym komputerze\n", style("Latchbell").bold().cyan(), update::VERSION);
    if sys::elevated() {
        say!("Permissions: {}\n", "Uprawnienia: {}\n", style(tr!("{admin} (full control)", "{admin} (pełna kontrola)")).bold().red());
    } else {
        say!("Permissions: {} (ordinary account)\n", "Uprawnienia: {} (zwykłe konto)\n", style(sys::user()).bold());
    }
    let mut items = vec![("share", t("Share this computer for a while", "Udostępnij ten komputer na chwilę").to_string())];
    if !sys::elevated() {
        items.push(("admin", tr!("Restart as {admin}, if system settings need changing", "Uruchom ponownie jako {admin}, gdy trzeba zmienić ustawienia systemu")));
    }
    items.push(("pair", t("Give an agent permanent access (survives restarts)", "Daj agentowi stały dostęp (działa też po restarcie)").into()));
    if sys::service_installed() {
        items.push(("uninstall", t("Revoke permanent access", "Cofnij stały dostęp").into()));
    }
    items.push(("setup-agent", t("The agent runs here: connect Claude Code", "To komputer z agentem: podłącz Claude Code").into()));
    if cfg!(unix) && !sys::installed_exe().exists() {
        items.push(("install", t("Save the program on this computer, so you need not download it again", "Zapisz program na tym komputerze, żeby nie pobierać go za każdym razem").into()));
    }
    items.push(("update", match newer {
        Some(v) => style(tr!("Update to version {v}", "Zaktualizuj do wersji {v}")).green().to_string(),
        None => t("Check for updates", "Sprawdź aktualizacje").into(),
    }));
    for (i, (_, label)) in items.iter().enumerate() {
        println!("  {}  {label}", style(i + 1).bold());
    }
    say!("  {}  Quit\n\nType a number and press Enter (just Enter = 1):", "  {}  Zakończ\n\nWybierz numer i naciśnij Enter (sam Enter = 1):", style("q").bold());

    let mut keys = keyboard();
    loop {
        let Some(line) = keys.recv().await else { return Ok(()) };
        let choice = match line.trim() {
            "" => "share",
            "q" | "Q" => return Ok(()),
            n => match n.parse::<usize>().ok().and_then(|n| items.get(n.wrapping_sub(1))) {
                Some((c, _)) => c,
                None => {
                    say!("No such option.", "Nie ma takiej opcji.");
                    continue;
                }
            },
        };
        match choice {
            "share" => {
                say!("For how many minutes? (just Enter = 60)", "Na ile minut? (sam Enter = 60)");
                let minutes = keys.recv().await.unwrap_or_default();
                host::share(minutes_from(minutes.trim())?, false, keys).await?
            }
            "pair" => host::share(15, true, keys).await?,
            // The child needs the keyboard, which our reader thread would steal: it is blocked on a full
            // channel or on read, and exec replaces it on Unix. On Windows a new window opens.
            "admin" => sys::relaunch_elevated("")?,
            "uninstall" => uninstall()?,
            "install" => install()?,
            "update" => update::update().await?,
            _ => setup_agent()?,
        }
        if cfg!(windows) && choice != "admin" {
            say!("\nYou can close this window.", "\nMożesz zamknąć to okno.");
            std::thread::sleep(std::time::Duration::from_secs(5));
        }
        return Ok(());
    }
}

fn minutes_from(s: &str) -> Result<u64> {
    match if s.is_empty() { Ok(60) } else { s.parse() } {
        Ok(n @ 1..=1440) => Ok(n),
        _ => bail!(t("give a number of minutes from 1 to 1440", "podaj liczbę minut od 1 do 1440")),
    }
}

async fn dispatch(args: &[&str]) -> Result<()> {
    match args {
        [] => menu().await,
        ["share"] => host::share(60, false, keyboard()).await,
        ["share", m] => host::share(minutes_from(m)?, false, keyboard()).await,
        ["pair"] => host::share(15, true, keyboard()).await,
        ["service"] => host::service().await,
        ["uninstall"] => uninstall(),
        ["install"] => install(),
        ["update"] => update::update().await,
        ["setup-agent"] => setup_agent(),
        ["name", name] => agent::set_name(name),
        ["ls"] => Ok(agent::list()),
        ["connect" | "x" | "cp", ..] => match agent::cli(args).await? {
            0 => Ok(()),
            code => std::process::exit(code),
        },
        ["mcp"] => agent::mcp().await,
        ["--version"] => Ok(println!("latchbell {}", update::VERSION)),
        _ => Ok(println!("{}", t(HELP, HELP_PL))),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    #[cfg(windows)]
    match args[..] {
        ["gui"] => return gui::run(""),
        ["gui", start] => return gui::run(start),
        [] if gui::no_terminal() => return gui::run(""),
        _ => gui::need_terminal(),
    }
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    let result = rt.block_on(dispatch(&args));
    // Drops every task, which kills commands still running, without waiting for the keyboard thread.
    rt.shutdown_timeout(std::time::Duration::from_secs(5));
    if let Err(e) = result {
        eprintln!("{} {e:#}", style(t("Error:", "Błąd:")).red().bold());
        if cfg!(windows) && args.is_empty() {
            std::thread::sleep(std::time::Duration::from_secs(15)); // the window closes with us
        }
        std::process::exit(1);
    }
}
