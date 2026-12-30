cask "tinybooth" do
  version "0.4.0"
  sha256 "8132ac654c4e75fe3282bf41e30cb4049d28cd0ddb6fd983af21ad168c003bcc"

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
