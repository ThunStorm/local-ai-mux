#!/usr/bin/env bash
# Build this checkout's macOS app, install it for the current user, and restart it.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
for candidate in "$HOME"/.nvm/versions/node/v*/bin/node; do
  [[ -x "$candidate" && -x "$(dirname "$candidate")/pnpm" ]] || continue
  if [[ "$("$candidate" -p 'process.versions.node.split(".")[0]')" -ge 22 ]]; then
    export PATH="$(dirname "$candidate"):$PATH"
  fi
done
node -e 'if (Number(process.versions.node.split(".")[0]) < 22) process.exit(1)'
export PATH="$HOME/.cargo/bin:$PATH"
bash scripts/package-macos.sh

SRC="$ROOT/target/release/bundle/macos/LocalAiMux.app"
DEST="$HOME/Applications/LocalAiMux.app"
LEGACY="$HOME/Applications/LocalMux.app"
test -d "$SRC" || { echo "missing app: $SRC" >&2; exit 1; }
APP_PROCESS="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$SRC/Contents/Info.plist")"
APP_ID="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$SRC/Contents/Info.plist")"
NATIVE_ARCH="$(uname -m)"
if [[ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" == 1 ]]; then
  NATIVE_ARCH=arm64
fi
if ! lipo "$SRC/Contents/MacOS/$APP_PROCESS" -verify_arch "$NATIVE_ARCH"; then
  echo "LocalAiMux build does not support native architecture $NATIVE_ARCH; installation cancelled" >&2
  exit 1
fi
DIST="$ROOT/dist/localmux"
BUILD_INFO="$DIST/build-info.txt"
LOGIN_DOMAIN="gui/$(id -u)"
LOGIN_JOB="$LOGIN_DOMAIN/LocalAiMux"
LOGIN_PLIST="$HOME/Library/LaunchAgents/LocalAiMux.plist"
INSTALLED_BIN="$DEST/Contents/MacOS/$APP_PROCESS"

hash_binary() {
  local checksum
  checksum="$(shasum -a 256 "$1")" || return
  printf '%s\n' "${checksum%% *}"
}

login_program_matches() {
  INSTALLED_PROGRAM="$INSTALLED_BIN" awk '
    /^[[:space:]]*program = / {
      sub(/^[[:space:]]*program = /, "")
      program = $0
    }
    /^[[:space:]]*arguments = \{/ {
      if (getline > 0) {
        sub(/^[[:space:]]*/, "")
        first_argument = $0
      }
    }
    END { exit !((program != "" ? program : first_argument) == ENVIRON["INSTALLED_PROGRAM"]) }
  ' <<< "$1"
}

recover_login_agent() {
  local job
  if job="$(launchctl print "$LOGIN_JOB" 2>/dev/null)"; then
    agent_pending=false
    if login_program_matches "$job"; then
      agent=loaded_after_error
    else
      agent=path_changed
    fi
    return 1
  fi
  # Only retry a job captured as loaded, using the same still-matching plist.
  if cmp -s "$LOGIN_PLIST" "$STAGE/login-agent.plist"; then
    launchctl bootstrap "$LOGIN_DOMAIN" "$LOGIN_PLIST" || true
    if job="$(launchctl print "$LOGIN_JOB" 2>/dev/null)"; then
      agent_pending=false
      if login_program_matches "$job"; then
        agent=recovered
        return 0
      fi
      agent=path_changed
      return 1
    fi
  fi
  agent_pending=false
  agent=recovery_failed
  return 1
}

reload_login_agent() {
  local job
  if [[ ! -f "$LOGIN_PLIST" ]] ||
    [[ "$(/usr/libexec/PlistBuddy -c 'Print :ProgramArguments:0' "$LOGIN_PLIST" 2>/dev/null)" != "$INSTALLED_BIN" ]] ||
    ! job="$(launchctl print "$LOGIN_JOB" 2>/dev/null)" ||
    ! login_program_matches "$job"; then
    return 0
  fi
  agent=reload_failed
  cp "$LOGIN_PLIST" "$STAGE/login-agent.plist" || return
  [[ "$(/usr/libexec/PlistBuddy -c 'Print :ProgramArguments:0' "$STAGE/login-agent.plist" 2>/dev/null)" == "$INSTALLED_BIN" ]] &&
    cmp -s "$LOGIN_PLIST" "$STAGE/login-agent.plist" || return 1
  agent_pending=true
  if launchctl bootout "$LOGIN_JOB" &&
    cmp -s "$LOGIN_PLIST" "$STAGE/login-agent.plist" &&
    launchctl bootstrap "$LOGIN_DOMAIN" "$LOGIN_PLIST" &&
    job="$(launchctl print "$LOGIN_JOB" 2>/dev/null)" &&
    login_program_matches "$job"; then
    agent_pending=false
    agent=reloaded
    return 0
  fi
  recover_login_agent
}

restore_previous_install() {
  if [[ "$replacement" == replacing && ! -d "$CANDIDATE" ]]; then
    if [[ "$startup" == starting ]] && pgrep -x "$APP_PROCESS" >/dev/null; then
      replacement=installed
      startup=running_unconfirmed
      return 1
    fi
    startup=stopped
    mv "$DEST" "$STAGE/failed.app" || return 1
  fi
  if [[ -d "$STAGE/previous.app" ]]; then
    mv "$STAGE/previous.app" "$DEST" || return 1
  fi
  if [[ -d "$STAGE/legacy.app" ]]; then
    mv "$STAGE/legacy.app" "$LEGACY" || return 1
  fi
  if [[ -f "$STAGE/previous-build-info.txt" ]]; then
    mv "$STAGE/previous-build-info.txt" "$BUILD_INFO" || return 1
  fi
  replacement=restored
  if [[ -f "$BUILD_INFO" ]]; then build_info=previous; else build_info=absent; fi
  if [[ "$startup" != untouched ]]; then
    startup=stopped
    if "$was_running"; then
      local previous_app="$DEST"
      if [[ ! -d "$previous_app" ]]; then previous_app="$LEGACY"; fi
      if ! pgrep -x "$APP_PROCESS" >/dev/null; then
        open "$previous_app" || { startup=restore_failed; return 1; }
        sleep 2
      fi
      pgrep -x "$APP_PROCESS" >/dev/null || { startup=restore_failed; return 1; }
      startup=previous_running
    fi
  fi
}

write_build_info() {
  local installed_hash copied_hash branch commit worktree_state
  build_info=failed
  installed_hash="$(hash_binary "$INSTALLED_BIN")" || return
  [[ "$installed_hash" == "$candidate_hash" ]] || return 1
  export_dir="$(mktemp -d "$DIST/.localmux-export.XXXXXX")" || return
  archive=failed
  ditto "$DEST" "$export_dir/LocalAiMux.app" || return
  codesign --verify --strict "$export_dir/LocalAiMux.app" || return
  copied_hash="$(hash_binary "$export_dir/LocalAiMux.app/Contents/MacOS/$APP_PROCESS")" || return
  [[ "$installed_hash" == "$copied_hash" ]] || return 1
  if [[ -d "$DIST/LocalAiMux.app" ]]; then
    mv "$DIST/LocalAiMux.app" "$export_dir/previous.app" || return
  fi
  if ! mv "$export_dir/LocalAiMux.app" "$DIST/LocalAiMux.app"; then
    if [[ -d "$export_dir/previous.app" ]]; then
      mv "$export_dir/previous.app" "$DIST/LocalAiMux.app" || return
    fi
    return 1
  fi
  archive=published
  branch="$(git branch --show-current)" || return
  commit="$(git rev-parse --short HEAD)" || return
  worktree_state="$(git status --porcelain)" || return
  if [[ -n "$worktree_state" ]]; then worktree_state=modified; else worktree_state=clean; fi
  printf 'source_root=%s\nbranch=%s\ncommit=%s\nworking_tree=%s\nbinary_sha256=%s\n' \
    "$ROOT" "$branch" "$commit" "$worktree_state" "$installed_hash" > "$export_dir/build-info.txt" || return
  [[ ! -e "$BUILD_INFO" && ! -L "$BUILD_INFO" ]] || return 1
  mv "$export_dir/build-info.txt" "$BUILD_INFO" || return
  build_info=written
}

finish() {
  local result="$1"
  trap - EXIT
  trap '' HUP INT TERM
  if "$agent_pending"; then
    recover_login_agent || true
  fi
  if [[ "$replacement" == replacing || "$startup" == stopping ]]; then
    if ! restore_previous_install; then
      if [[ "$replacement" == replacing ]]; then replacement=restore_failed; fi
      result=1
    fi
  fi
  printf 'Deployment status: app=%s startup=%s login_agent=%s archive=%s build_info=%s\n' \
    "$replacement" "$startup" "$agent" "$archive" "$build_info"
  if [[ "$result" != 0 && ( "$replacement" == installed || "$replacement" == restore_failed || "$startup" == restore_failed ) ]]; then
    printf 'Partial deployment. Recovery material: %s\n' "$STAGE" >&2
    if [[ -n "$export_dir" ]]; then printf 'Export material: %s\n' "$export_dir" >&2; fi
  else
    rm -rf "$STAGE"
    if [[ -n "$export_dir" ]]; then rm -rf "$export_dir"; fi
  fi
  exit "$result"
}

mkdir -p "$HOME/Applications" "$DIST"
STAGE="$(mktemp -d "$HOME/Applications/.localmux-deploy.XXXXXX")"
CANDIDATE="$STAGE/LocalAiMux.app"
replacement=unchanged
startup=untouched
agent=untouched
archive=untouched
build_info=untouched
agent_pending=false
was_running=false
export_dir=
trap 'finish "$?"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

ditto "$SRC" "$CANDIDATE"
if [[ ! -f "$CANDIDATE/Contents/_CodeSignature/CodeResources" ]]; then
  codesign --force --sign - "$CANDIDATE"
fi
codesign --verify --strict "$CANDIDATE"
candidate_hash="$(hash_binary "$CANDIDATE/Contents/MacOS/$APP_PROCESS")"

if pgrep -x "$APP_PROCESS" >/dev/null; then
  was_running=true
  startup=stopping
  osascript -e "tell application id \"$APP_ID\" to quit"
  for _ in {1..20}; do
    pgrep -x "$APP_PROCESS" >/dev/null || break
    sleep 1
  done
  if pgrep -x "$APP_PROCESS" >/dev/null; then
    echo "LocalAiMux is still running; installation cancelled" >&2
    exit 1
  fi
fi

replacement=replacing
# Invalidate the old canonical record before any executable at DEST can change.
if [[ -f "$BUILD_INFO" ]]; then mv "$BUILD_INFO" "$STAGE/previous-build-info.txt"; fi
build_info=absent
if [[ -d "$LEGACY" ]]; then mv "$LEGACY" "$STAGE/legacy.app"; fi
if [[ -d "$DEST" ]]; then mv "$DEST" "$STAGE/previous.app"; fi
mv "$CANDIDATE" "$DEST"
startup=starting
open "$DEST" || exit 1
sleep 2
if ! pgrep -x "$APP_PROCESS" >/dev/null; then
  echo "LocalAiMux did not stay running" >&2
  exit 1
fi
replacement=installed
startup=running

result=0
write_build_info || result=1
reload_login_agent || result=1
if [[ "$result" == 0 ]]; then
  printf 'Installed and restarted: %s (%s)\n' "$DEST" "$candidate_hash"
fi
exit "$result"
