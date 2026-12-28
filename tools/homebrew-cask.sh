#!/bin/sh
# Print the Homebrew cask for a Tinybooth release.
#
#   tools/homebrew-cask.sh VERSION SHA256 > Casks/tinybooth.rb
#
# VERSION is without the "v" (0.2.0); SHA256 is the checksum of the release
# zip (shasum -a 256 Tinybooth-0.2.0-macos-arm64.zip). The Release workflow
# runs this after each release and commits Casks/tinybooth.rb to master:
# this repository doubles as the Homebrew tap.
set -eu

if [ $# -ne 2 ]; then
  echo "usage: $0 VERSION SHA256" >&2
  exit 2
fi
version=$1
sha256=$2

cat <<EOF
cask "tinybooth" do
  version "$version"
  sha256 "$sha256"

  url "https://github.com/michaelJyee/tinybooth/releases/download/v#{version}/Tinybooth-#{version}-macos-arm64.zip"
  name "Tinybooth"
  desc "Record several cameras, microphones and screens at once, each to its own file"
  homepage "https://github.com/michaelJyee/tinybooth"

  depends_on arch: :arm64
  depends_on macos: :sonoma

  app "Tinybooth.app"

  # Tinybooth isn't notarized by Apple yet, so without this macOS refuses to
  # open it the first time (and asks for "Open Anyway" in System Settings).
  postflight_steps do
    run "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "{{appdir}}/Tinybooth.app"]
  end

  zap trash: [
    "~/Library/Application Support/Tinybooth",
    "~/Library/Caches/org.tinybooth.desktop",
    "~/Library/Preferences/org.tinybooth.desktop.plist",
    "~/Library/WebKit/org.tinybooth.desktop",
  ]
end
EOF
