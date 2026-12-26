#!/bin/sh
# Downloads Latchbell to a temporary directory, runs it and cleans up. Installs nothing by itself.
#   curl -fsSL https://github.com/dariuszim/latchbell/releases/latest/download/run.sh | sh
set -eu
main() {
  url=${LATCHBELL_URL:-https://github.com/dariuszim/latchbell/releases/latest/download}
  case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) f=latchbell-linux-x86_64 ;;
    Linux-aarch64 | Linux-arm64) f=latchbell-linux-aarch64 ;;
    Darwin-arm64) f=latchbell-macos-aarch64 ;;
    Darwin-x86_64) f=latchbell-macos-x86_64 ;;
    *) echo "Latchbell: unsupported system: $(uname -s) $(uname -m)" >&2; exit 1 ;;
  esac
  if command -v curl >/dev/null; then get() { curl -fsSL -o "$2" "$1"; }
  elif command -v wget >/dev/null; then get() { wget -qO "$2" "$1"; }
  else echo "Latchbell: curl or wget is needed" >&2; exit 1; fi

  dir=$(mktemp -d)
  trap 'rm -rf "$dir"' EXIT
  trap 'exit 130' INT TERM HUP
  echo "Downloading Latchbell…"
  get "$url/$f" "$dir/$f"
  get "$url/SHA256SUMS" "$dir/SHA256SUMS"
  cd "$dir"
  grep " $f\$" SHA256SUMS >sum || { echo "Latchbell: checksum missing" >&2; exit 1; }
  if command -v sha256sum >/dev/null; then sha256sum -c sum >/dev/null; else shasum -a 256 -c sum >/dev/null; fi ||
    { echo "Latchbell: wrong checksum, stopping" >&2; exit 1; }
  mv "$f" latchbell
  chmod 755 "$dir" latchbell
  # stdin is this script when piped from curl; the program needs the keyboard.
  # An agent running this has no terminal at all.
  if [ -t 0 ] || ! (: </dev/tty) 2>/dev/null; then ./latchbell "$@"; else ./latchbell "$@" </dev/tty; fi
}
main "$@"
