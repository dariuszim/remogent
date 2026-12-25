# Remogent

Daj agentowi AI (np. Claude Code) dostęp do komputera, żeby coś skonfigurował, zdiagnozował albo przetestował.
Jeden plik, bez instalacji, działa zza NAT-u. Widzisz każde polecenie i w każdej chwili możesz przerwać.

## Komputer, który ma dostać pomoc

**Linux** (też macOS), w terminalu:

```sh
curl -fsSL https://github.com/dariuszim/remogent/releases/latest/download/run.sh | sh
```

**Windows**: pobierz i uruchom
[**remogent.exe**](https://github.com/dariuszim/remogent/releases/latest/download/remogent.exe).
Plik nie jest podpisany cyfrowo, więc SmartScreen może ostrzec: „Więcej informacji” → „Uruchom mimo to”.

Naciśnij Enter, a zobaczysz kod w rodzaju `7K2M-Q9XD-40TB-HV6E`. Podaj go agentowi i potwierdź jego prośbę, wpisując `tak`.
Agent ma dokładnie takie uprawnienia jak konto, na którym działa program. Jeśli trzeba zmienić ustawienia systemu,
wybierz w menu ponowne uruchomienie jako root/administrator.

Dostęp kończy się po ustalonym czasie (domyślnie 60 min), po wpisaniu `q` albo po zamknięciu okna.

## Komputer z agentem

Uruchom ten sam program i wybierz **„To komputer z agentem: podłącz Claude Code”**. Potem wystarczy napisać:

> Połącz się z 7K2M-Q9XD-40TB-HV6E i sprawdź, czemu nie działa drukarka.

Inny agent z obsługą MCP: dodaj serwer `remogent mcp`.

## Stały dostęp

Opcja **„Daj agentowi stały dostęp”** paruje agenta raz, a potem łączy się on bez kodu i pytania, także po restarcie.
Przydaje się np. do testowania aplikacji na drugim systemie.

| Uruchomione jako | Linux (systemd) | Windows |
|---|---|---|
| zwykłe konto | usługa użytkownika | start po zalogowaniu, w zminimalizowanym oknie; widzi pulpit użytkownika |
| root / administrator | usługa systemowa | zadanie Harmonogramu jako SYSTEM od startu; bez dostępu do pulpitu |

Cofniesz go w tym samym menu (na tym samym poziomie uprawnień) albo poleceniem `remogent uninstall`.
Historia poleceń: `journalctl -u remogent` (zwykłe konto: `journalctl --user -u remogent`), a na Windowsie `remogent.log`
w `C:\Program Files\Remogent` lub `%LOCALAPPDATA%\Remogent`.

## Bezpieczeństwo

- Połączenie jest szyfrowane między komputerami ([iroh](https://github.com/n0-computer/iroh), QUIC/TLS 1.3). Gdy nie da się
  połączyć wprost, ruch idzie przez publiczny serwer pośredniczący iroh, który widzi adresy IP, ale nie treść.
- Kod ma 80 bitów, jest jednorazowy i sam nie wystarcza: trzeba jeszcze zgody przy komputerze. Bez kodu nie da się
  nawet wywołać pytania o zgodę. Po zgodzie inni agenci
  z tym samym kodem są odrzucani.
- Stały dostęp jest przypisany do klucza jednego agenta (`agent.key`). Kto go skopiuje, ma ten sam dostęp.
- **Zgoda to zaufanie.** Agent może na tym koncie zrobić wszystko, także zostawić coś, co przetrwa sesję. Koniec sesji
  zatrzymuje trwające polecenia, ale nie cofa zmian ani nie zamyka programów, które agent zostawił w tle.
- Wynik poleceń trafia do modelu, razem z sekretami, jeśli jakieś się w nim znajdą.
- **Nie zgadzaj się na prośby obcych.** Jeśli ktoś dzwoni i każe Ci uruchomić ten program, to oszustwo.

## Rozwój

```sh
cargo build --release
python3 test_e2e.py target/release/remogent             # prawdziwa sesja, przez sieć
sudo python3 test_e2e.py target/release/remogent --service   # instaluje i usuwa stały dostęp na tej maszynie!
```

Wydanie: `git tag v0.1.0 && git push origin v0.1.0`; GitHub Actions zbuduje, przetestuje i opublikuje pliki.

W `ssh/` jest wcześniejszy wariant oparty na certyfikatach OpenSSH, dla serwerów z sshd.
