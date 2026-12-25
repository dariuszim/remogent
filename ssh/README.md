# Remogent

Agent prosi o dostęp do Twojej maszyny, Ty zatwierdzasz, a on dostaje sesję SSH, która sama wygasa.

```
agent ── request_session(host, diag|admin, powód, minuty) ──▶ okno na Macu: host, zakres, czas, powód
                                                              │ wpisujesz hasło CA
agent ◀── certyfikat SSH: jeden host, jeden zakres, 1–60 min ─┘
agent ── exec ──▶ sshd ──▶ remogent-shell: sprawdza ważność, loguje, uruchamia z limitem czasu
```

To zwykły OpenSSH z certyfikatami, bez własnej kryptografii, demona na hostach i trwałych kluczy agenta.

| Zakres | Na hoście |
|---|---|
| `diag` | konto bez sudo, z odczytem logów (`adm`, `systemd-journal`) |
| `admin` | każde polecenie jako root |

## Instalacja

Wymagania: Mac z Pythonem 3.9+, hosty z Linuksem, OpenSSH, sudo i kluczem hosta ed25519.

1. **Sieć.** Dla maszyn za NAT zainstaluj Tailscale (lub WireGuard) na Macu i hostach. Nie włączaj „Tailscale SSH”
   (`--ssh`): przejmuje port 22, więc ominąłby sshd i te zabezpieczenia.
2. **Klucz CA.** Wybierz długie hasło. To ono jest Twoją zgodą, więc nie podawaj go agentowi.
   ```
   python3 remogent.py init
   ```
3. **Hosty**, przez Twój obecny dostęp SSH z sudo:
   ```
   python3 remogent.py enroll web1 user@adres-w-tailnecie
   ```
4. **Agent:**
   ```
   claude mcp add --scope user remogent -- python3 /pełna/ścieżka/remogent.py mcp
   ```

Potem wystarczy: „sprawdź, czemu nginx na web1 zwraca 502”.

## Kontrola

- `python3 remogent.py list` pokazuje sesje, a `python3 remogent.py kill` zrywa wszystkie.
  Jeśli host nie potwierdzi zamknięcia, `kill` to zgłosi, a sesja zostanie na liście do ponowienia.
- Polecenia na hoście: `journalctl -t remogent`. Wpisy tylko z konta admin, których `diag` nie podrobi:
  `journalctl -t remogent _UID=$(id -u remogent-admin)`.
- Log pokazuje, o co agent poprosił, a nie wszystko, co się wykonało: `curl … | bash` to jeden wpis.
- Usunięcie z hosta (jako root):
  ```
  rm -rf /etc/ssh/sshd_config.d/remogent.conf /etc/ssh/remogent /etc/sudoers.d/remogent /usr/local/libexec/remogent-{shell,end} /var/lib/remogent
  systemctl reload ssh || systemctl reload sshd
  sed -i '/^remogent-diag$/d' /etc/cron.deny /etc/at.deny
  userdel remogent-diag; userdel remogent-admin
  ```

## Czego to nie chroni

- **`admin` to root.** W czasie sesji agent może wszystko, także zostawić sobie dostęp albo zmienić logi.
  Wygaśnięcie niczego nie cofa. Zatwierdzaj go tak, jak dałbyś komuś klawiaturę.
- **Agent działa na Twoim koncie na Macu.** Nie zna hasła CA, ale złośliwy proces na tym samym koncie mógłby
  podmienić ten skrypt, pokazać fałszywe okno albo ukryć sesję przed `list` i `kill`. Jeśli agent ma pełną powłokę bez nadzoru, uruchamiaj go na
  osobnym koncie.
- **Procesy odłączone** (`setsid`, usługi) przeżywają koniec sesji.
- **`diag` czyta logi**, a w logach bywają sekrety. Trafią wtedy do modelu.

## Test

`python3 test_e2e.py [kontekst-dockera]` uruchamia prawdziwy sshd w kontenerze i sprawdza odmowę, zakresy,
powiązanie z hostem, wygaśnięcie, zrywanie sesji i próby ominięcia logu (ok. 1,5 min).
