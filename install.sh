#!/bin/bash
# Install (or update) Tinybooth.app from the latest GitHub release:
#
#   curl -fsSL https://raw.githubusercontent.com/michaelJyee/tinybooth/master/install.sh | bash
#
# The version and checksum come from Casks/tinybooth.rb, which the Release
# workflow updates once a release is out. Set TINYBOOTH_DIR to install
# somewhere other than /Applications.
set -euo pipefail

REPO="michaelJyee/tinybooth"

tmp=""
download="" # process id of the download
fancy=""    # set when the terminal can show the animation
keyboard="" # the terminal's settings, while the button changes them

fail() { echo "Error: $*" >&2; exit 1; }

cleanup() {
  release_mouse
  [ -z "$download" ] || kill "$download" 2>/dev/null || true
  [ -z "$tmp" ] || rm -rf "$tmp"
  [ -z "$fancy" ] || printf '\033[0m\033[?25h' # normal color, cursor back
}

# Can this terminal show the animation? Sets $rows and $cols.
can_animate() {
  [ -t 1 ] && [ "${TERM:-dumb}" != dumb ] && [ -z "${NO_COLOR:-}" ] && [ -z "${CI:-}" ] || return 1
  local size
  size=$( (stty size </dev/tty) 2>/dev/null) || return 1
  rows=${size% *} cols=${size#* }
  [ "$rows" -ge 22 ] && [ "$cols" -ge 78 ]
}

# The app's intro (app/ui/intro.js) for the terminal.
#   animate intro            the logo and name appear out of moving characters
#   animate done "message"   the message appears in a box
# In awk, because every Mac has it. Only for show, so it never fails.
animate() {
  LC_ALL=C awk -v mode="$1" -v message="${2:-}" -v rows="$rows" -v cols="$cols" '
    function clamp(v) { return v < 0 ? 0 : v > 1 ? 1 : v }
    # A fixed random number (0 to 1) for each cell.
    function noise(x, y,  n) { n = sin(x * 127.1 + y * 311.7) * 43758.5453; n -= int(n); return n < 0 ? n + 1 : n }
    function scramble(x, y) { return substr("#%&@$*+=<>/|", int(noise(x, y) * 12) + 1, 1) }
    function put(x, y, color, char, at) { art[x, y] = char; tint[x, y] = color; when[x, y] = at }
    # Place a line of text that settles from left to right. Block characters
    # are 3 bytes long, starting with \342.
    function line(text, y, color, solid, at, time, jitter,  i, x, c, n, chars) {
      for (i = 1; i <= length(text); i += length(c)) {
        c = substr(text, i, 1)
        if (c == "\342") c = substr(text, i, 3)
        chars[++n] = c
      }
      x = int((W - n) / 2)
      for (i = 1; i <= n; i++) if (chars[i] != " ")
        put(x + i, y, chars[i] == "█" ? solid : color, chars[i], at + i / n * time + noise(i, y + 50) * jitter)
    }
    function inside(x, y, l, t, r, b) { return x >= l && x <= r && y >= t && y <= b }
    function logo(top, h, w,  x, y, u, v, dx, dy, dot, at, left) {
      left = int((W - w) / 2)
      for (y = 0; y < h; y++) for (x = 0; x < w; x++) {
        u = (x + 0.5) / w; v = (y + 0.5) / h
        dx = u < 0.22 ? 0.22 - u : u > 0.78 ? u - 0.78 : 0
        dy = v < 0.22 ? 0.22 - v : v > 0.78 ? v - 0.78 : 0
        if (dx * dx + dy * dy > 0.0484) continue # the round corners
        dot = sqrt((u - 0.69) ^ 2 + (v - 0.7) ^ 2)
        at = 0.2 + sqrt((u - 0.5) ^ 2 + (v - 0.5) ^ 2) * 0.5 + noise(x, y) * 0.3
        if (dot < 0.1) put(left + x + 1, top + y, RED, "@", at)
        else if (dot < 0.165) put(left + x + 1, top + y, TEXT, "O", at)
        else if (inside(u, v, 0.18, 0.24, 0.66, 0.36) || inside(u, v, 0.18, 0.44, 0.82, 0.56) || inside(u, v, 0.18, 0.64, 0.54, 0.76))
          put(left + x + 1, top + y, TEXT, "=", at)
        else put(left + x + 1, top + y, BLUE, "#", at)
      }
    }
    function repeat(c, n,  s) { while (n-- > 0) s = s c; return s }
    BEGIN {
      TEXT = "0;1"; BLUE = "0;38;5;33"; RED = "0;1;38;5;203"; GREEN = "0;1;38;5;35"
      FAR = "0;2;38;5;244"; MID = "0;38;5;244"
      W = cols - 1; if (W > 160) W = 160
      if (mode == "intro") {
        big = rows >= 30
        h = big ? 15 : 9; H = h + 12
        logo(2, h, big ? 29 : 19)
        y = h + 3
        line("████████╗██╗███╗   ██╗██╗   ██╗██████╗  ██████╗  ██████╗ ████████╗██╗  ██╗", y, BLUE, TEXT, 0.5, 0.5, 0.25)
        line("╚══██╔══╝██║████╗  ██║╚██╗ ██╔╝██╔══██╗██╔═══██╗██╔═══██╗╚══██╔══╝██║  ██║", y + 1, BLUE, TEXT, 0.5, 0.5, 0.25)
        line("   ██║   ██║██╔██╗ ██║ ╚████╔╝ ██████╔╝██║   ██║██║   ██║   ██║   ███████║", y + 2, BLUE, TEXT, 0.5, 0.5, 0.25)
        line("   ██║   ██║██║╚██╗██║  ╚██╔╝  ██╔══██╗██║   ██║██║   ██║   ██║   ██╔══██║", y + 3, BLUE, TEXT, 0.5, 0.5, 0.25)
        line("   ██║   ██║██║ ╚████║   ██║   ██████╔╝╚██████╔╝╚██████╔╝   ██║   ██║  ██║", y + 4, BLUE, TEXT, 0.5, 0.5, 0.25)
        line("   ╚═╝   ╚═╝╚═╝  ╚═══╝   ╚═╝   ╚═════╝  ╚═════╝  ╚═════╝    ╚═╝   ╚═╝  ╚═╝", y + 5, BLUE, TEXT, 0.5, 0.5, 0.25)
        line("F r e e   T o o l s", y + 7, TEXT, TEXT, 1.2, 0.4, 0)
        fade = 1.9; end = 2.5
      } else {
        H = 5; n = length(message) + 12
        line("╔" repeat("═", n) "╗", 1, GREEN, GREEN, 0, 0.35, 0.1)
        line("║" repeat(" ", n) "║", 2, GREEN, GREEN, 0, 0.35, 0.1)
        line("║   ✓   " message repeat(" ", 5) "║", 3, GREEN, GREEN, 0.15, 0.5, 0.2)
        line("║" repeat(" ", n) "║", 4, GREEN, GREEN, 0, 0.35, 0.1)
        line("╚" repeat("═", n) "╝", 5, GREEN, GREEN, 0, 0.35, 0.1)
        fade = 0; end = 0.9
      }
      for (y = 1; y <= H; y++) for (x = 1; x <= W; x++) {
        dx = x - W / 2; dy = (y - H * 0.35) * 2
        away[x, y] = sqrt(dx * dx + dy * dy); rough[x, y] = noise(x, y) * 7
        calm[x, y] = 0.12 + 0.88 * clamp((sqrt((dx / 44) ^ 2 + ((y - H / 2) / (H * 0.6)) ^ 2) - 0.75) * 2.2)
      }
      printf "\033[?25l%s\033[%dA", repeat("\n", H), H # hide the cursor, make room
      for (t = 0; ; t += 0.04) {
        last = t >= end
        out = ""; f++
        wave = t * 75
        hole = t > fade ? ((t - fade) / (end - fade)) ^ 2 * 85 : -9 # the field leaves from the middle
        for (x = 1; x <= W; x++) bendx[x] = cos((x - W / 2) * 0.0975 - t * 0.7)
        for (y = 1; y <= H; y++) {
          now = ""; s = ""
          py = (y - H * 0.35) * 0.1
          bendy = sin(py * 1.7 + t * 0.9)
          for (x = 1; x <= W; x++) {
            c = " "; color = now
            if ((x, y) in art && (last || t >= when[x, y])) { c = art[x, y]; color = tint[x, y] }
            else if ((x, y) in art && t >= when[x, y] - 0.26) { c = scramble(x + f, y); color = mode == "done" ? GREEN : BLUE }
            else if (mode == "intro" && !last && (behind = wave - away[x, y]) >= 0 && (edge = away[x, y] + rough[x, y] - hole) > 0) {
              if (hole > 0 && edge < 5) { c = scramble(x + f, y); color = BLUE }
              else {
                px = (x - W / 2) * 0.075; b = bendx[x] + bendy
                v = sin(px * 2 + py * 1.4 + b * 1.8 + t) * cos(py * 2.2 - px - b + t * 0.6)
                v = (v * 0.5 + 0.5) * calm[x, y] + (behind < 7 ? (1 - behind / 7) * 0.7 : 0)
                c = substr(" .:-=+*#%@", v >= 1 ? 10 : int(v * 10) + 1, 1)
                if (c != " ") color = behind < 5 || v > 0.72 ? BLUE : v > 0.4 ? MID : FAR
              }
            }
            if (color != now) { s = s "\033[" color "m"; now = color }
            s = s c
          }
          out = out s "\033[0m\033[K\n"
        }
        printf "%s", out
        if (last) break
        printf "\033[%dA", H
        if (system("sleep 0.03") != 0) break # also shows the frame; fails on Ctrl-C
      }
      printf "\033[?25h"
    }' </dev/null 2>/dev/null || true
}

release_mouse() {
  [ -n "$keyboard" ] || return 0
  printf '\033[?1000l\033[?1006l\033[?25h'
  stty "$keyboard" </dev/tty 2>/dev/null || true
  keyboard=""
}

# Show an "Open Tinybooth" button. Succeeds if it's clicked or Return is
# pressed; fails on any other key, or after a minute.
open_button() {
  local label="     Open Tinybooth     " width=$((cols > 161 ? 160 : cols - 1))
  local left=$(((width - 24) / 2)) row=0 c="" keys="" answer=1 b x y
  local hint="Click it or press Return. Any other key skips."
  keyboard=$( (stty -g </dev/tty) 2>/dev/null) || return 1
  # Read each key as it comes, unseen. Ctrl-C is then a key like any other.
  # (Not with -isig: read turns that back on.)
  stty -echo -icanon intr undef quit undef susp undef </dev/tty
  printf '\n'
  for c in "${label//[a-zA-Z]/ }" "$label" "${label//[a-zA-Z]/ }"; do
    printf '%*s\033[1;38;5;231;48;5;33m%s\033[0m\n' "$left" "" "$c"
  done
  printf '\n%*s\033[2m%s\033[0m\033[?25l' $(((width - ${#hint}) / 2)) "" "$hint"

  # Ask where the cursor is, to know where the button is. This also drops
  # keys pressed during the install.
  printf '\033[6n'
  while IFS= read -r -s -n 1 -t 2 c; do
    keys="$keys$c"
    [ "$c" != R ] || [[ ! "$keys" =~ \[([0-9]+)\;[0-9]+R$ ]] || { row=${BASH_REMATCH[1]}; break; }
  done </dev/tty
  printf '\033[?1000h\033[?1006h' # send clicks, as ESC [ < button ; x ; y M

  while IFS= read -r -s -n 1 -t 60 c; do
    if [ -z "$c" ]; then answer=0; break; fi # Return
    [ "$c" = $'\033' ] || break
    keys=""
    while IFS= read -r -s -n 1 -t 1 c; do
      keys="$keys$c"
      case "$c" in [a-zA-Z~]) break ;; esac
    done
    [[ "$keys" =~ ^\[\<([0-9]+)\;([0-9]+)\;([0-9]+)[Mm]$ ]] || break # another key
    b=${BASH_REMATCH[1]} x=${BASH_REMATCH[2]} y=${BASH_REMATCH[3]}
    # Opens when the left button is let go, so that the click is over.
    if [ "$c" = m ] && [ "$b" = 0 ] && [ "$x" -gt "$left" ] && [ "$x" -le $((left + 24)) ] &&
      [ "$y" -ge $((row - 4)) ] && [ "$y" -le $((row - 2)) ]; then answer=0; break; fi
  done </dev/tty
  release_mouse
  printf '\r\033[5A\033[J' # take the button away
  return $answer
}

# In a function, so a download cut off halfway runs nothing.
main() {
  local dir="${TINYBOOTH_DIR:-/Applications}"
  local app="$dir/Tinybooth.app"

  [ "$(uname -s)" = Darwin ] || fail "Tinybooth's app is for macOS only."
  [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ] || fail "Tinybooth needs a Mac with Apple Silicon (M1 or later)."
  [ "$(sw_vers -productVersion | cut -d. -f1)" -ge 14 ] || fail "Tinybooth needs macOS 14 or later."
  [ -d "$dir" ] && [ -w "$dir" ] || fail "Can't write to $dir. Use an administrator account, or set TINYBOOTH_DIR."
  if [ -d /opt/homebrew/Caskroom/tinybooth ]; then
    fail "Tinybooth was installed with Homebrew. Update it with: brew upgrade --cask michaeljyee/tinybooth/tinybooth"
  fi
  if pgrep -qf "$app/Contents/MacOS"; then fail "Quit Tinybooth first, then run this again."; fi

  local cask version sha256
  cask=$(curl -fsSL "https://raw.githubusercontent.com/$REPO/master/Casks/tinybooth.rb")
  version=$(sed -n 's/^ *version "\(.*\)"$/\1/p' <<<"$cask")
  sha256=$(sed -n 's/^ *sha256 "\(.*\)"$/\1/p' <<<"$cask")
  [ -n "$version" ] && [ -n "$sha256" ] || fail "Couldn't find the latest version."

  local url="https://github.com/$REPO/releases/download/v$version/Tinybooth-$version-macos-arm64.zip"
  local rows=0 cols=0
  tmp=$(mktemp -d)
  trap cleanup EXIT
  trap '[ -z "$fancy" ] || printf "\r\033[J"; exit 130' INT # wipe a half-drawn picture
  if can_animate; then
    # Download behind the animation.
    fancy=1
    curl -fsSL -o "$tmp/app.zip" "$url" 2>"$tmp/error" &
    download=$!
    animate intro
    while kill -0 "$download" 2>/dev/null; do
      printf '\r\033[KDownloading Tinybooth %s... %s KB' "$version" "$(($(stat -f %z "$tmp/app.zip" 2>/dev/null || echo 0) / 1024))"
      sleep 0.2
    done
    printf '\r\033[K'
    wait "$download" || { download=""; fail "The download failed. $(cat "$tmp/error")"; }
    download=""
  else
    echo "Downloading Tinybooth $version..."
    curl -fL --progress-bar -o "$tmp/app.zip" "$url"
  fi
  echo "$sha256  $tmp/app.zip" | shasum -a 256 -c - >/dev/null || fail "The download is damaged (wrong checksum). Try again."

  ditto -x -k "$tmp/app.zip" "$tmp/unzipped"
  [ -d "$tmp/unzipped/Tinybooth.app" ] || fail "The download doesn't contain Tinybooth.app."
  rm -rf "$app"
  ditto "$tmp/unzipped/Tinybooth.app" "$app"
  if [ -n "$fancy" ]; then
    animate done "Tinybooth $version installed successfully!"
    if open_button && open "$app"; then
      printf '\n  Opening Tinybooth...\n\n'
    else
      printf '\n  Open it:  \033[1mopen "%s"\033[0m\n\n' "$app"
    fi
  else
    echo "Tinybooth $version installed successfully in $dir. Open it with: open \"$app\""
  fi
}

main
