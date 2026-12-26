<p align="center"><a href="https://dariuszim.github.io/latchbell/"><img src="docs/social.png" alt="Latchbell. Your AI rings the bell. You open the door." width="820"></a></p>

<p align="center">
  <a href="https://github.com/dariuszim/latchbell/releases/latest"><img src="https://img.shields.io/github/v/release/dariuszim/latchbell?color=1d3f9e" alt="Latest release"></a>
  <a href="https://github.com/dariuszim/latchbell/actions/workflows/build.yml"><img src="https://github.com/dariuszim/latchbell/actions/workflows/build.yml/badge.svg" alt="Build"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-1d3f9e" alt="MIT license"></a>
</p>

Latchbell lets Claude Code, or any agent that can run commands or speak MCP, check, fix and set up **another computer**, after someone there says yes.

- **One file** for Windows, Linux and macOS. No account, no installation, no router settings; works behind NAT.
- **Consent first.** A one-time code finds the computer, and a person there still has to agree.
- **Made for people too.** On Windows it is a window with one big button and plain words, in English or Polish.
- **Light on tokens.** A skill instead of a long tool list, whole scripts in one call, output trimmed to about 6 kB.

![The Windows app: the one-time code, the question “Let them in?”, and a visit in progress with a red button that ends it](docs/windows.png)

[Website and a pretend visit you can click through](https://dariuszim.github.io/latchbell/) · [Download](https://github.com/dariuszim/latchbell/releases/latest)

## Quick start

**1. On the computer that needs help**

- **Windows:** download and open [latchbell.exe](https://github.com/dariuszim/latchbell/releases/latest/download/latchbell.exe), then press **Ask for help**.
  The file is not code-signed yet, so SmartScreen may warn you: *More info*, then *Run anyway*.
- **Linux, macOS:**
  ```sh
  curl -fsSL https://github.com/dariuszim/latchbell/releases/latest/download/run.sh | sh
  ```

You get a code such as `7K2M-Q9XD-40TB-HV6E`.

**2. On the computer with your agent** (once)

```sh
curl -fsSL https://github.com/dariuszim/latchbell/releases/latest/download/run.sh | sh -s setup-agent
```

This saves the program as `~/.local/bin/latchbell`, installs a Claude Code skill and prints the MCP entry for other agents.
On Windows, run `.\latchbell.exe setup-agent` in a terminal; the copy goes to `%LOCALAPPDATA%\Latchbell`.
If your shell does not find `latchbell`, use that full path in the commands below.

**3. Ask**

> Connect to 7K2M-Q9XD-40TB-HV6E and find out why the printer does not work.

The person at that computer sees who is asking and agrees. Access ends after 60 minutes, or as soon as they end it.

## Helping family

1. Choose the name they will see: `latchbell name Anna`.
2. Send them the link to `latchbell.exe`. On the phone, ask them to press **Ask for help** and read out the code.
3. Tell your agent: *Connect to CODE, look the computer over and tell me in plain words what is wrong.*

The bundled read-only check covers disks, memory, updates, antivirus, firewall, crashes, printers, battery and startup programs.
To change system settings, they tick **Also allow changing Windows settings** before asking for help.

## For agents

```sh
latchbell ls                          # computers with permanent access
latchbell connect CODE                # waits for the owner's answer
latchbell x NAME [SECONDS] < script   # PowerShell on Windows, bash elsewhere
latchbell cp report.txt NAME:C:/Temp/report.txt
latchbell mcp                         # the same as an MCP server on stdio
```

Use either the commands or the MCP server on one account, not both at once: they share a key and would cut each other off.

## Permanent access

**Ongoing care** in the window, or `latchbell pair`, lets one agent come back without a code, also after a restart.

| Started as | Linux (systemd) | Windows |
|---|---|---|
| ordinary user | user service | starts at logon in a minimised window; sees the desktop |
| root / administrator | system service | scheduled task as SYSTEM from boot; no desktop |

Turn it off in the window (all levels at once), in the menu, or with `latchbell uninstall`. On macOS only one-off visits are available.
Commands are logged: `journalctl -u latchbell` (ordinary user: `journalctl --user -u latchbell`), or `latchbell.log` in
`C:\Program Files\Latchbell` or `%LOCALAPPDATA%\Latchbell`.

## Security

- Traffic is encrypted end to end over [iroh](https://github.com/n0-computer/iroh) (QUIC, TLS 1.3). Without a direct path it goes through a public iroh relay, which sees IP addresses but not content.
  Computers find each other through iroh's public lookup service.
- The code has 80 random bits and serves one agent. Without it nobody can even make the question appear; with it, a person still has to agree.
- **A yes means trust.** There is no sandbox: the agent can do anything that account can, including leaving something behind. Ending a visit stops running commands but does not undo changes.
- Command output goes to your AI provider, including any secrets in it. Latchbell has no telemetry; it only asks GitHub whether a newer version exists.
- Permanent access is tied to one agent's key (`agent.key`). Whoever copies the key has the same access.
- **Never agree to a stranger's request.** If someone calls and tells you to run this, it is a scam.

Found a problem? See [SECURITY.md](SECURITY.md).

## How it compares

|  | Latchbell | [QuickDesk](https://github.com/barry-ran/QuickDesk) | [Windows-MCP](https://github.com/CursorTouch/Windows-MCP) | [ssh-mcp-server](https://github.com/classfang/ssh-mcp-server) |
|---|---|---|---|---|
| **Choose it for** | a one-off visit to someone else’s computer, or shell work on your own PCs | full remote desktop for people, which an agent can drive too | an agent clicking through the Windows PC it runs on | servers you already reach over SSH |
| **Who lets the agent in** | a person at that computer, by default | access code, invitation or password; approval on the host is an option | whoever installs it on that PC | whoever holds the SSH credentials |
| **From another network** | works behind NAT, nothing to set up | works through a signaling server, theirs or your own | you expose its HTTP server and set up a key or OAuth | the SSH server must be reachable, also through a jump host |
| **The agent works by** | scripts and files, plus Windows apps read as text | seeing the screen, mouse and keyboard, 60 tools | Windows UI elements, mouse and keyboard | commands and SFTP, with optional allowlists |
| **Computers it reaches** | Windows, Linux, macOS | Windows, macOS, Android | Windows 10 and 11 | anything with an SSH server |
| **GitHub stars** | new | 685 | 13,249 | 1,171 |
| **License** | MIT | MIT | MIT | ISC |

From each project's README on 26 December 2026. Corrections are welcome.

## Updates

The program offers a new version when there is one, or run `latchbell update`. It downloads from GitHub, verifies the checksum and replaces itself.
Nothing updates without your consent.

## Development

```sh
cargo build --release
cargo test
python3 test_e2e.py target/release/latchbell   # a real session over the network
```

`test_e2e.py --service` installs and removes permanent access on the machine it runs on; keep it for throwaway systems.
To release, push a tag `vX.Y.Z` that matches `Cargo.toml`. The website is `docs/`, served by GitHub Pages.
Another language means one more column in the text pairs around `src/lang.rs`; help is welcome.

## License

[MIT](LICENSE). The website uses [Sofia Sans](docs/fonts/OFL.txt) (OFL).
