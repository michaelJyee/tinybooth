cask "tinybooth" do
  version "0.3.3"
  sha256 "ab34e21920cb8fc1a8047c96ce7bfd3854a8f894e2de56cbca795cf39eb15d3d"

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
