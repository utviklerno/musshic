# Packaging musshic

musshic is a Rust application with two binaries (`musshic` and
`musshic-remote`) that must be installed into the same directory. Runtime
dependencies are `ffmpeg`/`ffprobe` and, on Linux, ALSA (linked by `cpal`).

## Homebrew

Homebrew only accepts new formulae from a tap. Publish a repository named
`homebrew-musshic` under your account and put `musshic.rb` in its `Formula/`
directory.

### 1. Tag a release

The stable formula URL points at a GitHub tag tarball:

```bash
git tag -a v0.3.1 -m "musshic 0.3.1"
git push origin v0.3.1
```

### 2. Create the tap

```bash
brew tap-new utviklerno/musshic
cp packaging/homebrew/musshic.rb \
  "$(brew --repository)/Library/Taps/utviklerno/homebrew-musshic/Formula/"
```

Push that tap directory to `github.com/utviklerno/homebrew-musshic`.

### 3. Fill in the checksum

```bash
curl -sL https://github.com/utviklerno/musshic/archive/refs/tags/v0.3.1.tar.gz \
  | shasum -a 256
```

Put the result in `sha256`, then test:

```bash
brew install --build-from-source utviklerno/musshic/musshic
brew test utviklerno/musshic/musshic
brew audit --new --strict utviklerno/musshic/musshic
```

Users then install with:

```bash
brew install utviklerno/musshic/musshic
```

Notes:

- Homebrew builds from source, so `rust` is a build dependency. This avoids
  maintaining bottles for every macOS/Linux combination.
- `ffmpeg` is a runtime dependency because the player shells out to
  `ffmpeg`/`ffprobe`.
- The macOS build produces a macOS `musshic-remote`. That binary cannot be
  uploaded to a Linux SSH host; macOS users doing `--remote` still need
  `MUSSHIC_REMOTE_HELPER` pointing at a Linux helper, as the README explains.
- Getting into Homebrew core needs notability (substantial user base). A tap is
  the normal route for a new app.

## Debian/Ubuntu (.deb and APT)

The quickest route is `cargo-deb`; its metadata lives in `Cargo.toml` under
`[package.metadata.deb]`.

### Build the package

```bash
cargo install cargo-deb
cargo deb --locked
```

The package is written to `target/debian/musshic_0.3.1-1_amd64.deb` (the
architecture suffix matches the build host). Inspect it with:

```bash
dpkg-deb -I target/debian/musshic_0.3.1-1_amd64.deb
dpkg-deb -c target/debian/musshic_0.3.1-1_amd64.deb
lintian target/debian/musshic_0.3.1-1_amd64.deb
```

Install it directly:

```bash
sudo apt install ./target/debian/musshic_0.3.1-1_amd64.deb
```

`$auto` picks up the linked `libasound2` dependency; `ffmpeg` is listed
explicitly because it is invoked as a program, not linked.

### Publish an APT repository

For a real `apt install musshic` you need a signed repository. Reprepro is the
smallest option:

```bash
sudo apt install reprepro gnupg
mkdir -p repo/conf
cat > repo/conf/distributions <<'EOF'
Origin: musshic
Label: musshic
Codename: stable
Architectures: amd64 arm64
Components: main
Description: musshic packages
SignWith: YOUR_GPG_KEY_ID
EOF

reprepro --basedir repo includedeb stable \
  target/debian/musshic_0.3.1-1_amd64.deb
```

Publish the resulting `repo/` tree over HTTPS (GitHub Pages works) and give
users:

```bash
curl -fsSL https://example.com/musshic/key.gpg \
  | sudo gpg --dearmor -o /usr/share/keyrings/musshic.gpg

echo "deb [signed-by=/usr/share/keyrings/musshic.gpg] https://example.com/musshic stable main" \
  | sudo tee /etc/apt/sources.list.d/musshic.list

sudo apt update
sudo apt install musshic
```

Hosted alternatives that avoid running your own repo: Cloudsmith, Gemfury, or
packagecloud. For Ubuntu, a Launchpad PPA is also an option.

### Getting into Debian/Ubuntu proper

That is a separate, larger process (ITP bug, Debian Rust team review, vendored
crate packaging, sponsorship). `cargo-deb` is the right first step: it produces
the binary package and proves the metadata, and the packaging can later be
converted to `debian/` for an upload.
