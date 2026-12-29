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

fail() { echo "Error: $*" >&2; exit 1; }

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

  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  echo "Downloading Tinybooth $version..."
  curl -fL --progress-bar -o "$tmp/app.zip" \
    "https://github.com/$REPO/releases/download/v$version/Tinybooth-$version-macos-arm64.zip"
  echo "$sha256  $tmp/app.zip" | shasum -a 256 -c - >/dev/null || fail "The download is damaged (wrong checksum). Try again."

  ditto -x -k "$tmp/app.zip" "$tmp/unzipped"
  [ -d "$tmp/unzipped/Tinybooth.app" ] || fail "The download doesn't contain Tinybooth.app."
  rm -rf "$app"
  ditto "$tmp/unzipped/Tinybooth.app" "$app"
  echo "Installed $app. Open it with: open \"$app\""
}

main
