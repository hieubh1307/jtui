# Homebrew tap formula template for `hieubh1307/homebrew-tap` (`Formula/jtui.rb`).
#
# In normal tag-driven releases, `cargo-dist` generates and pushes the updated
# formula automatically via `.github/workflows/release.yml`. Keep this template
# as a reference for bootstrapping the external `homebrew-tap` repository or
# updating checksums manually.

class Jtui < Formula
  desc "Terminal UI client for Jira Cloud and Jira Data Center / Server"
  homepage "https://github.com/hieubh1307/jtui"
  version "0.1.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/hieubh1307/jtui/releases/download/v#{version}/jtui-aarch64-apple-darwin.tar.xz"
      sha256 "REPLACE_WITH_AARCH64_APPLE_DARWIN_SHA256"
    end
    on_intel do
      url "https://github.com/hieubh1307/jtui/releases/download/v#{version}/jtui-x86_64-apple-darwin.tar.xz"
      sha256 "REPLACE_WITH_X86_64_APPLE_DARWIN_SHA256"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/hieubh1307/jtui/releases/download/v#{version}/jtui-aarch64-unknown-linux-gnu.tar.xz"
      sha256 "REPLACE_WITH_AARCH64_UNKNOWN_LINUX_GNU_SHA256"
    end
    on_intel do
      url "https://github.com/hieubh1307/jtui/releases/download/v#{version}/jtui-x86_64-unknown-linux-gnu.tar.xz"
      sha256 "REPLACE_WITH_X86_64_UNKNOWN_LINUX_GNU_SHA256"
    end
  end

  def install
    bin.install "jtui"
    doc.install "README.md" if File.exist?("README.md")
    doc.install "CHANGELOG.md" if File.exist?("CHANGELOG.md")
    doc.install "LICENSE" if File.exist?("LICENSE")
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/jtui --version")
  end
end
