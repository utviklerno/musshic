class Musshic < Formula
  desc "SSH-native TUI music player with server-side playlists"
  homepage "https://github.com/utviklerno/musshic"
  url "https://github.com/utviklerno/musshic/archive/refs/tags/v0.3.1.tar.gz"
  # Replace after creating the v0.3.1 tag:
  #   curl -sL https://github.com/utviklerno/musshic/archive/refs/tags/v0.3.1.tar.gz \
  #     | shasum -a 256
  sha256 "REPLACE_WITH_RELEASE_TARBALL_SHA256"
  license "MIT"
  head "https://github.com/utviklerno/musshic.git", branch: "main"

  depends_on "pkg-config" => :build
  depends_on "rust" => :build
  depends_on "ffmpeg"

  on_linux do
    depends_on "alsa-lib"
  end

  def install
    # Installs both musshic and musshic-remote. They must stay side by side,
    # because remote play uploads the sibling helper to the SSH host.
    system "cargo", "install", *std_cargo_args
  end

  test do
    assert_match "musshic", shell_output("#{bin}/musshic --version")
    assert_predicate bin/"musshic-remote", :executable?
  end
end
