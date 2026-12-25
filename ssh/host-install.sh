#!/bin/bash
# Prepares a Linux host for remogent. Run as root: host-install.sh NAME "CA PUBLIC KEY"
# Safe to re-run. Normally invoked by `remogent.py enroll`.
set -euo pipefail

die() { echo "remogent install: $1" >&2; exit 1; }
[ $# = 2 ] || die 'usage: host-install.sh NAME "CA PUBLIC KEY"'
name=$1 ca=$2
export PATH=$PATH:/usr/sbin:/sbin
[ "$(uname)" = Linux ] || die "only Linux hosts are supported"
[ "$(id -u)" = 0 ] || die "must run as root"
[[ $name =~ ^[a-z0-9][a-z0-9-]{0,62}$ ]] || die "bad host name"
for c in sshd ssh-keygen sudo visudo timeout pkill logger useradd; do
  command -v "$c" >/dev/null || die "missing command: $c"
done

# Home is / (not writable by them) so nothing in it can hook the login.
for scope in diag admin; do
  id "remogent-$scope" >/dev/null 2>&1 ||
    useradd --system --no-create-home --home-dir / --shell /bin/sh "remogent-$scope"
  usermod -p '*' "remogent-$scope"   # no password, but not "locked" either
done
for g in adm systemd-journal; do     # lets diag read logs
  if getent group "$g" >/dev/null; then usermod -aG "$g" remogent-diag; fi
done

install -d -m 755 /usr/local/libexec /etc/ssh/remogent /etc/ssh/sshd_config.d
printf '%s\n' "$ca" >/etc/ssh/remogent/ca.pub
ssh-keygen -l -f /etc/ssh/remogent/ca.pub >/dev/null || die "bad CA key"
# The principal names the host, so a certificate for one host is useless on another.
echo "diag@$name"  >/etc/ssh/remogent/remogent-diag
echo "admin@$name" >/etc/ssh/remogent/remogent-admin
chmod 644 /etc/ssh/remogent/*

cat >/usr/local/libexec/remogent-shell <<'EOF'
#!/bin/bash -p
# Runs as the certificate's signed force-command: remogent-shell SERIAL EXPIRY
# Request is "SECONDS COMMAND", or "end" to close the session for good.
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
die() { echo "remogent: $1" >&2; exit 126; }

serial=${1:-} end=${2:-} req=${SSH_ORIGINAL_COMMAND:-}
[[ $serial =~ ^[0-9]+$ && $end =~ ^[0-9]+$ ]] || die "bad certificate"
[ "$req" != end ] || exec sudo -n /usr/local/libexec/remogent-end "$serial"
left=$((end - $(date +%s)))
[ "$left" -gt 0 ] || die "session expired"
[ ! -e "/var/lib/remogent/ended/$serial" ] || die "session closed"

case $(id -un) in
  remogent-admin) as=(sudo -n) ;;
  remogent-diag)  as=() ;;
  *) die "unexpected account" ;;
esac

# Refuse what syslog would silently truncate (rsyslog defaults to 8 KB).
line="session=$serial user=$(id -un) cmd=$(printf %q "$req")"
[ "$(printf %s "$line" | wc -c)" -le 7000 ] || die "command too long to log; split it up"
logger --socket-errors=on -S 8KiB -t remogent -p auth.notice -- "$line" || die "cannot write audit log"

[[ $req =~ ^([1-9][0-9]{0,3})\ (.+)$ ]] || die "expected: SECONDS COMMAND"
secs=${BASH_REMATCH[1]} cmd=${BASH_REMATCH[2]}
[ "$secs" -le "$left" ] || secs=$left
# No stdin: it would be an unlogged way to send commands.
# ponytail: a process that detaches itself (setsid, daemons) outlives the session; use systemd scopes if that matters
exec "${as[@]}" timeout -k 5 "$secs" bash -c "$cmd" "remogent-$serial" </dev/null
EOF

cat >/usr/local/libexec/remogent-end <<'EOF'
#!/bin/bash -p
# Root helper: permanently closes a session and stops its commands.
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
[[ ${1:-} =~ ^[0-9]{1,20}$ ]] || exit 2
: >"/var/lib/remogent/ended/$1" || exit 1
find /var/lib/remogent/ended -type f -mmin +120 -delete   # certificates last 60 min at most
pkill -f -- "remogent-$1\$"
sleep 1   # catch a command that passed the check just before the marker appeared
pkill -f -- "remogent-$1\$"
exit 0
EOF
chmod 755 /usr/local/libexec/remogent-shell /usr/local/libexec/remogent-end
install -d -m 755 /var/lib/remogent /var/lib/remogent/ended

# Keep diag from leaving scheduled jobs. A missing deny file means "root only" outside Debian: leave that alone.
if [ ! -e /etc/cron.allow ] && { [ -e /etc/cron.deny ] || [ -e /etc/debian_version ]; }; then
  grep -qxs remogent-diag /etc/cron.deny || echo remogent-diag >>/etc/cron.deny
fi
if [ -e /etc/at.deny ]; then
  grep -qx remogent-diag /etc/at.deny || echo remogent-diag >>/etc/at.deny
fi

tmp=$(mktemp)
printf '%s\n' 'remogent-admin ALL=(ALL) NOPASSWD: ALL' \
  'remogent-diag ALL=(root) NOPASSWD: /usr/local/libexec/remogent-end' >"$tmp"
visudo -cqf "$tmp" || die "sudoers check failed"
install -m 440 "$tmp" /etc/sudoers.d/remogent
rm -f "$tmp"

conf=/etc/ssh/sshd_config.d/remogent.conf
# No ForceCommand here: it would override the signed one in the certificate.
cat >"$conf" <<'EOF'
Match User remogent-diag,remogent-admin
  TrustedUserCAKeys /etc/ssh/remogent/ca.pub
  AuthorizedPrincipalsFile /etc/ssh/remogent/%u
  AuthorizedPrincipalsCommand none
  AuthorizedKeysFile none
  AuthorizedKeysCommand none
  AuthenticationMethods publickey
  PermitTTY no
  PermitUserRC no
  DisableForwarding yes
EOF
sshd -t || { rm -f "$conf"; die "sshd rejected the config; removed it"; }
for scope in diag admin; do
  eff=$(sshd -T -C "user=remogent-$scope,host=localhost,addr=127.0.0.1") || { rm -f "$conf"; die "sshd -T failed; removed $conf"; }
  for want in 'trustedusercakeys /etc/ssh/remogent/ca.pub' 'forcecommand none' \
              'authorizedkeysfile none' 'disableforwarding yes'; do
    grep -qixF "$want" <<<"$eff" || { rm -f "$conf"
      die "sshd ignores $conf (missing 'Include /etc/ssh/sshd_config.d/*.conf'?); removed it"; }
  done
done
if grep -qE '^allow(users|groups) ' <<<"$eff"; then
  echo "warning: sshd uses AllowUsers/AllowGroups; add remogent-diag and remogent-admin there" >&2
fi
systemctl reload ssh 2>/dev/null || systemctl reload sshd 2>/dev/null ||
  kill -HUP "$(cat /run/sshd.pid)" || die "could not reload sshd; reload it by hand"
echo "remogent: host '$name' ready"
