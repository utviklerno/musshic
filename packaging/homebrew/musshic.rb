class Musshic < Formula
  desc "SSH-native music player for the terminal"
  homepage "https://github.com/utviklerno/musshic"
  url "https://github.com/utviklerno/musshic/archive/refs/tags/v0.3.6.tar.gz"
  sha256 "80b4c59195d78f7721ea0fb9c52ae3b38451dc83e00ec9bcbc53f1571e1ec050"
  license "MIT"
  head "https://github.com/utviklerno/musshic.git", branch: "main"

  livecheck do
    url :head
    regex(/^v?(\d+(?:\.\d+)+)$/i)
    strategy :git
  end

  depends_on "rust" => :build
  depends_on "ffmpeg"

  on_linux do
    depends_on "pkg-config" => :build
    depends_on "alsa-lib"
  end

  def install
    system "cargo", "install", *std_cargo_args
  end

  def zap
    # Local client data only: config, cache and this machine's ~/.musshic.
    # Remote SSH hosts are not touched; remove their ~/.musshic separately.
    rm_r "#{Dir.home}/.config/musshic", force: true
    rm_r "#{Dir.home}/.cache/musshic", force: true
    rm_r "#{Dir.home}/.musshic", force: true
  end

  def caveats
    <<~EOS
      Local playback uses ffmpeg, which is installed as a dependency.

      Remote playback (--remote) runs musshic-remote on the SSH host. A Homebrew
      build on macOS provides a macOS helper, which cannot run on a Linux server.
      To use remote playback against Linux, build the helper for that server and
      point musshic at it:

        MUSSHIC_REMOTE_HELPER=/path/to/linux/musshic-remote musshic --remote HOST

      MPRIS media keys are available on Linux only.
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/musshic --version")
    assert_path_exists bin/"musshic-remote"
  end
end
