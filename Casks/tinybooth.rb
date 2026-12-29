cask "tinybooth" do
  version "0.2.1"
  sha256 "922eb270357f6c1b6b0d95b2deb5555923479bca7c454c9f8a0bdd21df6c85d4"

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
