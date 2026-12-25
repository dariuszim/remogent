#!/bin/sh
# Downloads Remogent to a temporary directory, runs it and cleans up. Installs nothing by itself.
#   curl -fsSL https://github.com/dariuszim/remogent/releases/latest/download/run.sh | sh
set -eu
main() {
  url=${REMOGENT_URL:-https://github.com/dariuszim/remogent/releases/latest/download}
  case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) f=remogent-linux-x86_64 ;;
    Linux-aarch64 | Linux-arm64) f=remogent-linux-aarch64 ;;
    Darwin-arm64) f=remogent-macos-aarch64 ;;
    Darwin-x86_64) f=remogent-macos-x86_64 ;;
    *) echo "Remogent: nieobsługiwany system: $(uname -s) $(uname -m)" >&2; exit 1 ;;
  esac
  if command -v curl >/dev/null; then get() { curl -fsSL -o "$2" "$1"; }
  elif command -v wget >/dev/null; then get() { wget -qO "$2" "$1"; }
  else echo "Remogent: potrzebny curl albo wget" >&2; exit 1; fi

  dir=$(mktemp -d)
  trap 'rm -rf "$dir"' EXIT
  trap 'exit 130' INT TERM HUP
  echo "Pobieram Remogent…"
  get "$url/$f" "$dir/$f"
  get "$url/SHA256SUMS" "$dir/SHA256SUMS"
  cd "$dir"
  grep " $f\$" SHA256SUMS >sum || { echo "Remogent: brak sumy kontrolnej" >&2; exit 1; }
  if command -v sha256sum >/dev/null; then sha256sum -c sum >/dev/null; else shasum -a 256 -c sum >/dev/null; fi ||
    { echo "Remogent: zła suma kontrolna, przerywam" >&2; exit 1; }
  mv "$f" remogent
  chmod 755 "$dir" remogent
  # stdin is this script when piped from curl; the program needs the keyboard.
  if [ -t 0 ]; then ./remogent "$@"; else ./remogent "$@" </dev/tty; fi
}
main "$@"
