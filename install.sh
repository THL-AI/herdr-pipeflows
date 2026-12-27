#!/bin/sh
# Installs Pipeflows from its latest release, or updates it: the engine with its service, the skill, and the panel.
#   install.sh                        on this computer
#   install.sh --on MACHINE           on another computer of Herdr (`herdr-core machine ls`), which may have another system
#   install.sh [--on MACHINE] --remove   takes it away again; your pipelines and jobs stay
# A copy of it stays in the data folder, to update and to remove. Needs curl, or gh while the repo is private.
set -e

repo=THL-AI/herdr-pipeflows
data=$HOME/.local/share/pipeflows
skill=$HOME/.claude/skills/new-pipeline
window=${HERDR_APP_HOME:-$HOME/.config/herdr-app}
core=$HOME/.local/bin/herdr-core
app=$HOME/.local/bin/herdr-app
unit=$HOME/.config/systemd/user/pipeflows.service
agent=$HOME/Library/LaunchAgents/pipeflows.plist

fail() {
  echo "$*" >&2
  exit 1
}

# All is in functions, so that a script that arrives only in part does nothing.
main() {
  on='' do=install
  while [ $# -gt 0 ]; do
    case $1 in
      --on) [ -n "$2" ] || fail "Which machine? See: herdr-core machine ls"; on=$2; shift ;;
      --remove) do=remove ;;
      --unpacked) do=unpacked ;; # for itself: install what lies beside this script
      *) fail "Usage: install.sh [--on MACHINE] [--remove]" ;;
    esac
    shift
  done
  [ -x "$core" ] || [ "$do$on" = remove ] || fail "Herdr is needed: there is no $core"
  case $do in
    install) install ;;
    unpacked) put_in_place "$(cd "$(dirname "$0")" && pwd)" ;;
    remove) remove ;;
  esac
}

there() { # the machine and a script for its sh, which gets our input
  "$core" exec -i --timeout 600 --on "$1" sh -c "$2"
}

install() {
  if [ -n "$on" ]; then system=$(there "$on" 'uname -sm'); else system=$(uname -sm); fi
  system=$(echo "$system" | tr ' ' -)
  case $system in
    Linux-x86_64 | Linux-aarch64 | Darwin-arm64 | Darwin-x86_64) ;;
    *) fail "There is no ready binary for $system" ;;
  esac
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  fetch "pipeflows-$system.tar.gz" "$tmp/new.tar.gz"
  if [ -n "$on" ]; then
    there "$on" 'd=$(mktemp -d) && tar xzf - -C "$d" && sh "$d/install.sh" --unpacked; r=$?; rm -rf "$d"; exit $r' < "$tmp/new.tar.gz"
    # Without this, systemd ends the service there when ssh hangs up.
    there "$on" 'command -v loginctl > /dev/null || exit 0
      loginctl enable-linger || echo "The service ends when you log out there. This keeps it: sudo loginctl enable-linger $(id -un)" >&2'
    echo "Installed on $on. Its open projects show in the panel here in a moment."
  else
    tar xzf "$tmp/new.tar.gz" -C "$tmp"
    sh "$tmp/install.sh" --unpacked
  fi
}

fetch() { # a file of the latest release, and where to
  why=$(curl -fsSL -o "$2" "https://github.com/$repo/releases/latest/download/$1" 2>&1) && return
  # A private repo shows its releases only to those who are logged in.
  command -v gh > /dev/null || fail "Cannot fetch $1: $why"
  gh release download -R "$repo" -p "$1" -O "$2" --clobber || fail "Cannot fetch $1: $why"
}

place() { # a file and its new place. Not written over: the old one may be running
  mkdir -p "$(dirname "$2")"
  cp "$1" "$2.new"
  mv -f "$2.new" "$2"
}

put_in_place() { # the folder with all that a release holds
  has_window=
  if [ -f "$window/layouts/main.json" ]; then
    has_window=yes
    python3 -c '' 2> /dev/null || fail "The panel needs Python 3: there is no python3"
  fi
  place "$1/pipeflows" "$data/pipeflows"
  place "$1/install.sh" "$data/install.sh"
  place "$1/skills/new-pipeline/SKILL.md" "$skill/SKILL.md"
  if [ $has_window ]; then
    place "$1/panel/layout.py" "$data/layout.py"
    for file in "$1"/panel/mods/pipelines/*; do place "$file" "$window/mods/pipelines/${file##*/}"; done
    HERDR_APP_HOME=$window python3 "$data/layout.py"
  fi
  # Agents at work go on in their tabs while the service starts again.
  if [ "$(uname)" = Darwin ]; then launchd; else systemd; fi
  "$data/pipeflows" wake
  if [ $has_window ]; then
    "$app" check "$window/mods/pipelines"
  else
    echo "Without the panel: the window of Herdr was never open on this computer."
  fi
  echo "Pipeflows is installed. Whether all works: $data/pipeflows doctor"
  echo "To update it: $data/install.sh, and with --remove it goes away."
}

systemd() {
  mkdir -p "$(dirname "$unit")"
  cat > "$unit" << 'END'
[Unit]
Description=Pipeflows
StartLimitIntervalSec=300
StartLimitBurst=5

[Service]
ExecStart=%h/.local/share/pipeflows/pipeflows serve
Restart=on-failure
RestartSec=10
KillMode=mixed
TimeoutStopSec=25

[Install]
WantedBy=default.target
END
  systemctl --user daemon-reload
  systemctl --user enable -q pipeflows
}

launchd() {
  mkdir -p "$(dirname "$agent")"
  cat > "$agent" << END
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>pipeflows</string>
  <key>ProgramArguments</key><array><string>$data/pipeflows</string><string>serve</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ThrottleInterval</key><integer>10</integer>
  <key>ExitTimeOut</key><integer>25</integer>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>$data/service.log</string>
  <key>StandardErrorPath</key><string>$data/service.log</string>
</dict></plist>
END
  unload # a changed file is read only by a fresh start
}

unload() {
  service=gui/$(id -u)/pipeflows
  launchctl bootout "$service" 2> /dev/null || true
  for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do
    launchctl print "$service" > /dev/null 2>&1 || return 0
    sleep 1
  done
  fail "The old service does not end"
}

remove() {
  if [ -n "$on" ]; then
    there "$on" 'sh "$HOME/.local/share/pipeflows/install.sh" --remove'
    return
  fi
  if [ "$(uname)" = Darwin ]; then
    unload
    rm -f "$agent"
  elif [ -f "$unit" ]; then
    systemctl --user disable -q --now pipeflows
    rm -f "$unit"
    systemctl --user daemon-reload
  fi
  if grep -q '"layout": *"pipelines"' "$window/shared.json" 2> /dev/null; then
    "$app" do layout.switch --name main > /dev/null 2>&1 || true # it fails when the window is closed
  fi
  rm -f "$window/layouts/pipelines.json" "$window/layouts/.state/pipelines.json"
  rm -rf "$window/mods/pipelines"
  rm -f "$skill/SKILL.md"
  rmdir "$skill" 2> /dev/null || true # not when the user has put something there
  rm -f "$data/pipeflows" "$data/layout.py" "$data/install.sh"
  echo "Pipeflows is removed. Your jobs, settings and private pipelines are still in $data: delete that folder if you do not need them."
  if [ -e "/var/lib/systemd/linger/$(id -un)" ]; then
    echo "Your services still go on when you log out. If nothing else needs that: loginctl disable-linger"
  fi
}

main "$@" < /dev/null # programs that it starts must not read the script that comes from a pipe
