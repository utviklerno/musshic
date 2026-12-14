# musshic

An SSH-native music player for the terminal.

Browse a library on a remote host and stream it to your local speakers, or play
it on the server’s speakers. Likes, playlists, resources and preferences live
on the server, so every workstation that logs in as the same SSH user sees the
same setup. The audio library itself is never written to.

![musshic screencap](screencap.gif)

[Watch the full-quality MP4 screencap](screencap.mp4)

## Features

- **SSH transport** — no server package installation. A small POSIX agent is
  written to `~/.musshic/agent.sh` on first connect.
- **Single-list navigation** — one full-width list with a back/forward history.
  Folder views mix child folders and loose tracks.
- **Instant back/forward** — folder listings are cached in memory for the
  session. **Refresh inventory** in the menu clears the cache and rebuilds the
  filter index.
- **Home** — libraries, Liked songs and Liked albums in one place.
- **Local or remote playback** — stream PCM to this workstation, or let a
  helper play through the server’s sound card. `--remote` or the `m` menu.
- **Likes** — `Insert` to like, `Shift+R` to unlike tracks and albums, stored on the server.
- **Named, sandboxed resources** — the player starts with an empty library.
  Only folders added as resources can be browsed; `..` stops at the resource
  root and symlinks that escape it are refused.
- **Server-side playlists and config** — M3U playlists, likes and preferences in
  `~/.musshic` on the SSH host.
- **Batched durations** — track lengths are probed in one background batch per
  view (one SSH call remotely), cached locally.
- **Filter view** — drill down by artist → albums → tracks, or browse albums by
  title or last added.
- **Stereo spectrum analyser** — 4096-point FFT per channel, left and right
  shown side by side, 1/8-cell Unicode bars (`▁▂▃▄▅▆▇█`), log-spaced 30 Hz–18
  kHz, smoothing, and narrow peak markers that hold for one second above 60 %.
  The green→yellow→orange→red palette is fixed and does not follow the UI
  theme.
- **MPRIS** — media keys, Omarchy’s media OSD/bar, and MPRIS controllers drive
  the player. Linux-only (needs D-Bus); `--no-mpris` disables it.
- **Omarchy theme aware** — `theme = "omarchy"` follows the active theme on each
  workstation, including light themes.
- **Tab completion** for resource paths, including remote folders.

## Requirements

On the workstation:

- Linux with PipeWire, PulseAudio or ALSA (`cpal`), or macOS
  (CoreAudio, also via `cpal`)
- `ffmpeg` and `ffprobe` (on macOS: `brew install ffmpeg`)
- SSH key authentication (the app uses `BatchMode=yes`)
- Rust 1.80+ to build, and on macOS the Xcode Command Line Tools
  (`xcode-select --install`)

On a remote host used for **local streaming**:

- `ffmpeg` and `ffprobe`
- any POSIX `sh`

On a remote host used for **remote playback**:

- `ffmpeg`, `libasound`
- PipeWire, PulseAudio, or a readable ALSA device (`/dev/snd`)
- a connected output (USB DAC, analog, or HDMI with a sink attached)
- a helper binary compatible with the server’s architecture and libc

### Tools outside the server’s default PATH

Non-interactive SSH sessions usually get a minimal PATH (often just
`/usr/bin:/bin`), so an `ffmpeg` installed under Homebrew, Nix, `/usr/local`
or a NAS package directory is not found. Every remote command musshic runs
puts `~/.musshic/bin` first on PATH, so tools placed there are used instead:

```bash
# on the server: link a tool that is installed but not on PATH
ln -s /opt/homebrew/bin/ffprobe ~/.musshic/bin/ffprobe

# or drop in a static build, which also replaces a system ffmpeg
# that lacks codecs you need (some NAS builds have no AAC decoder)
install -m700 ffmpeg ffprobe ~/.musshic/bin/
```

`musshic --host HOST selftest /path/to/track` shows whether probing and
decoding work on that host.

## Install

### Homebrew

Homebrew 7 and later require trusting a third-party tap before loading its
formulae:

```bash
brew trust utviklerno/musshic
brew install utviklerno/musshic/musshic
```

`ffmpeg` is installed as a dependency. On Linux the formula also pulls in
`alsa-lib`. Upgrade with `brew upgrade musshic`.

### Installer

The installer builds and installs in one step, verifies the CPU architecture of
both binaries, and adds the install directory to `PATH` if it is not already
there:

```bash
./install.sh                  # build, then re-execute with sudo to install
sudo ./install.sh             # build as $SUDO_USER, install system-wide
./install.sh --prefix /opt/musshic
./install.sh --no-build       # install existing target/release binaries
```

It installs to `/usr/local/bin` by default and warns when `ffmpeg`/`ffprobe`
are missing; install those first with `brew install ffmpeg`.

Both binaries must live in the same directory: `musshic` uploads its sibling
`musshic-remote` when remote play is first used.

Check the environment:

```bash
musshic selftest                         # tools, audio, theme
musshic selftest /path/to/track.flac     # probe + decode + spectrum
```

`selftest` exits non-zero when `ffmpeg`/`ffprobe` are missing on a local host
(they are not needed on the workstation when the connected host decodes).

## Uninstall

### Homebrew

```bash
brew uninstall musshic          # binaries only
brew uninstall --zap musshic    # also remove local settings, cache and ~/.musshic
brew untap utviklerno/musshic   # optional: drop the tap
```

`--zap` removes `~/.config/musshic`, `~/.cache/musshic` and `~/.musshic` for
the current user. It never touches SSH hosts.

### Installer

The installer can remove what it installed. It refuses to delete symlinks
(such as the ones Homebrew creates) and checks that the binary is really
musshic before removing it:

```bash
sudo ./install.sh --uninstall                  # binaries and PATH entries, keep data
sudo ./install.sh --uninstall --purge          # also remove local config, cache and ~/.musshic
./install.sh --uninstall --prefix /opt/musshic
sudo ./install.sh --uninstall --purge --yes    # no confirmation prompt
```

`--purge` removes `~/.config/musshic` (hosts, themes), `~/.cache/musshic`
(durations, search cache) and `~/.musshic` (this machine's likes, playlists
and resources). Add `--yes` to skip the confirmation and `--force` to remove a
binary that does not identify itself as musshic. Without `--purge`, settings,
cache and this machine's `~/.musshic` are kept.

This only removes the copy that `install.sh` installed. If musshic was also
installed with Homebrew, remove that copy too (`brew uninstall musshic`); the
uninstaller warns when it finds another install on `PATH`'s usual locations.
Quit any running player first — uninstalling does not stop it.

### Remote hosts

Remote data lives on the SSH host, not on this machine, so a client uninstall
does not touch it. Remove it per host when you want it gone:

```bash
ssh MyServer 'rm -rf ~/.musshic'
```

`~/.musshic` on a host holds its likes, playlists and uploaded helper.

## Build from source

```bash
cargo build --release
mkdir -p ~/.local/bin
install -m755 target/release/musshic        ~/.local/bin/musshic
install -m755 target/release/musshic-remote ~/.local/bin/musshic-remote
```

`~/.local/bin` must be on `PATH`. (The old `install -Dm755` form is GNU-only:
macOS and BSD `install` do not create missing parent directories.)

On macOS, install the media tools first and make sure the compiler toolchain is
present:

```bash
xcode-select --install        # once, for clang/CoreAudio headers
brew install ffmpeg
cargo build --release
```

## macOS notes

Local playback and streaming from a remote Linux host work on macOS; audio goes
through CoreAudio.

- **Media keys / MPRIS** need a D-Bus session bus, which macOS does not have.
  MPRIS is skipped silently there; media keys and `playerctl` are Linux-only.
- **Themes:** Omarchy theme files do not exist on macOS, so the built-in theme
  is used. Set one explicitly with `musshic config set theme dark|light`.
- **Icons:** Nerd Font detection checks `~/Library/Fonts`, `/Library/Fonts` and
  `/System/Library/Fonts` as well as Ghostty's macOS config location. Force it
  with `MUSSHIC_ICONS=nerd` (or `MUSSHIC_NERD_FONT=1`) if detection misses.
- **Remote playback (`--remote`)** runs `musshic-remote` on the SSH host, so the
  helper must be a **Linux** binary. The helper built by `cargo build` on macOS
  cannot run there. Build one for the server and point
  `MUSSHIC_REMOTE_HELPER` at it, either on the server itself or in a Linux
  container:

  ```bash
  # from the repository root. --platform linux/amd64 matches most servers;
  # use linux/arm64 for an ARM server. CARGO_TARGET_DIR keeps the Linux build
  # away from the macOS target/ directory.
  docker run --rm --platform linux/amd64 -v "$PWD":/src -w /src \
    -e CARGO_TARGET_DIR=/src/target/linux-amd64 \
    rust:1-bookworm bash -c \
    'apt-get update && apt-get install -y libasound2-dev && \
     cargo build --release --bin musshic-remote'

  MUSSHIC_REMOTE_HELPER=$PWD/target/linux-amd64/release/musshic-remote \
    musshic --remote MyServer
  ```

  Without an override, remote play reports an incompatibility instead of
  uploading a Mac binary. If the server already has a matching helper (uploaded
  from a Linux machine), no local helper is needed.

## CLI

Running with no arguments prints the help list.

```bash
musshic                          # help
musshic help                     # same
musshic play                     # player, default host
musshic MyServer                 # host shorthand: player on MyServer
musshic MyServer --remote        # play on MyServer's speakers
musshic --remote MyServer        # same, flags can come first
musshic play --no-mpris          # disable media-key integration
musshic --host MyServer          # same as `musshic MyServer`
```

Flags are honoured anywhere. A positional host and `--host` are both accepted,
but conflicting values are an error:

```
musshic: conflicting hosts: positional "MyServer" vs --host "worker"
```

The host shorthand is for opening the player. Subcommands use `--host`:

```bash
musshic --host MyServer init
musshic --host MyServer library add Music /mnt/slowstore3tb/Torrents/Music
musshic --host MyServer library list
musshic --host MyServer playlist list
musshic --host MyServer config set theme catppuccin
```

### Commands

| Command | Purpose |
| --- | --- |
| `play [HOST]` | open the player |
| `init` | create `~/.musshic` on the connected host |
| `hosts` | list local host profiles |
| `library list` | list resources |
| `library add NAME PATH` | add a named resource (becomes the default) |
| `library remove NAME` | remove a resource |
| `library default NAME` | choose a default resource |
| `playlist list\|show\|add\|rm` | server-side M3U playlists |
| `config show\|path\|set` | server preferences |
| `selftest [FILE]` | check tools, audio, theme, decoding |

### Options

| Option | Meaning |
| --- | --- |
| `--host NAME`, `-H NAME` | host profile or raw SSH target |
| `--remote` | play on the server’s speakers |
| `--no-mpris` | disable MPRIS media-key integration |
| `-h`, `--help` | help list |
| `-V`, `--version` | version |

## Hosts

Local host profiles live in `~/.config/musshic/config.toml`:

```toml
default_host = "worker"

[[hosts]]
name = "local"

[[hosts]]
name = "worker"
target = "worker"

[[hosts]]
name = "MyServer"
target = "MyServer"
```

Any name not listed is treated as a raw SSH target, so
`musshic alice@musicbox` works immediately. The default host opens when you run
`musshic play` without `--host`.

## Navigation

The player opens at **Home**:

```
Home
├── <Library name>            ← each configured resource
├── Liked songs (N)
└── Liked albums (N)
```

- `Enter` on a library opens its root.
- `←` / `Backspace` / `h` goes back; `→` goes forward. History restores the
  exact row and scroll position.
- A folder view lists child folders and loose tracks together; folders first.
- Folder and album headers show a right-aligned count — `8 tracks` or
  `3 Folders` — whichever is the majority inside that list.
- Track rows show the duration and favourite state at the far right: a solid
  red heart when liked, and nothing when not liked.
- `Enter` on a child folder drills in; `Enter` on a track plays it.
- The playback order is the visible track list, in display order, starting at
  the selected track. Navigating elsewhere does not rewrite it.

There is no separate queue view. The list you play from is the queue.

## Caching and refresh

Folder listings are cached in memory after they are fetched, so going back to
an album’s parent, or forward into a folder you already visited, is instant.
The cache lives for the session.

- `r` refreshes the current listing (or reindexes the filter) and bypasses the
  cached copy.
- `m` → **Refresh inventory** clears all cached folders, drops the in-memory
  filter index, and reloads the current view. Use it after adding or renaming
  files on the server outside musshic.
- The filter index still has its on-disk cache in
  `$XDG_CACHE_HOME/musshic/`; Refresh inventory forces a fresh walk.

## Liked songs and albums

Likes are stored server-side in `~/.musshic/liked.toml` and shared between
workstations.

- `Insert` on a track → add to Liked songs
- `Shift+R` on a track → remove from Liked songs
- `Insert` on a folder/album → add to Liked albums
- `Shift+R` on a folder/album → remove from Liked albums
- `Insert` / `Shift+R` on a Home or liked-list row → no-op with a status message

Liked entries show a solid red heart; unliked rows show no heart.
Liked songs play in liked order, newest first.
Liked albums open the album folder, with Back returning to the liked list.

`Resources` is now in the `m` menu rather than on a direct key, because
`Shift+R` removes likes.

## Searching

Press `F1` (or `?`) for a global fuzzy search over the current library. It
searches **folders and audio tracks**, with folders listed first and then
tracks.

- Typing filters live; multiple words are matched together.
- Direct matches rank above loose fuzzy matches; among direct hits, folders
  come before tracks.
- `↑` / `↓` (or PageUp/PageDown) move through results; `Enter` opens.
- Opening a folder navigates to it.
- Opening a track navigates to its album folder and plays the track.
- `Esc` closes the search.
- `Insert` likes the selected track or album without leaving the search.
- `Ctrl+R` inside the search rebuilds the index with a live progress count.

The first search builds a tree index in the background and caches it in
`$XDG_CACHE_HOME/musshic/tree-<host>-<hash>.tsv`. Later launches on the same
workstation show cached results immediately and then revalidate the tree in the
background, so newly added folders appear without a manual rescan. `Ctrl+R`
forces an immediate rebuild.

Results are limited to the current library/resource, or the default resource
when searching from Home. The overlay shows a spinner and entry count while
indexing.

## Filter

Press `f` (or `F`) to open the ordering modal:

- **Last added** — albums ordered by their newest track
- **Album title** — albums A–Z
- **Artist** — artists → their albums → tracks

Track lists sort naturally when titles begin with numbers, so `2 - Song` comes
before `10 - Song` in both folders and filter track views. Playlists keep their
saved order.

The filter is a drill-down single list:

- `Enter` on an artist shows its albums; `Enter` on an album shows its tracks
- `Enter` on a track plays the displayed track list
- `Backspace` / `←` goes back one level; `Esc` leaves the filter
- `Insert` and `Shift+R` work on album rows and track rows
- `R` in the ordering modal rescans the library index, showing a live file
  count while it works
- `r` refreshes the current view or reindexes the filter

Artist and album come from the folder layout:

```
Music/Artist/Album/Track.flac     → Artist / Album
Music/Artist/Album/CD2/02.flac    → Artist / Album   (disc folder skipped)
Music/Album/Track.flac            → Unknown Artist / Album
Music/Track.flac                  → Unknown Artist / Unknown Album
```

The index is cached in `$XDG_CACHE_HOME/musshic/` (usually `~/.cache/musshic/`).

## Track durations

When a folder, album, liked list, playlist or filter track list opens, musshic
collects the paths without a cached duration and probes them in the background:

- locally, with a small parallel `ffprobe` pool
- remotely, with one SSH call running `ffprobe` on the server

Results are cached by host + path in `$XDG_CACHE_HOME/musshic/durations.tsv`.
Known durations appear immediately; unknown ones show `--:--` until the batch
finishes. Stale batches are harmless.

## Spectrum

- The analyser is stereo: the left channel fills the left half of the row, the
  right channel the right half, separated by a blank column.
- Bars use `▁▂▃▄▅▆▇█`, 1/8-cell vertical resolution.
- Peak markers are drawn **only when that band reaches 60 % or higher**.
- Above 60 %, the marker keeps the gradient colour of its own peak height for
  about one second, then fades.
- The palette is fixed: green → yellow → orange → red. It is independent of the
  Omarchy/UI theme.
- Peaks reset when a new track starts; the analyser ignores the first FFT
  window so startup zero-padding and DC rumble do not create false low-band
  peaks.
- Locally and remotely (`--remote`) the same peak state is shown.

The spectrum never needs a Nerd Font. Bars and the fallback peaks use only
Block Elements, which ordinary terminal fonts contain.

Peak markers have two glyph styles, plus `off`:

- `legacy` — thin quarter-height stems `U+1CE49`–`U+1CE4C`. These look best,
  but they are Unicode 16 additions and most macOS terminal fonts do not have
  them; a font without them draws replacement boxes (`?`).
- `blocks` — `▔` (`U+2594`, upper one-eighth block) in the peak colour. Same
  Block Elements range as the bars, so it renders everywhere.

`auto` uses the stems only when the configured terminal font is Adwaita Mono
(which contains them), and otherwise falls back to `blocks`. Choose explicitly
if detection guesses wrong:

```toml
[ui]
spectrum_peaks = "auto"   # or "blocks", "legacy", "off"
```

or from the command line:

```bash
musshic config set spectrum_peaks blocks
```

`MUSSHIC_SPECTRUM_PEAKS=auto|blocks|legacy|off` overrides the config, and the
active mode is shown in the in-app help (`F10`). With `--remote` the UI is
drawn on this machine, so a setting stored on the SSH host cannot describe this
terminal; `auto` and `MUSSHIC_SPECTRUM_PEAKS` are what apply.

## Playback modes

### Local output (default)

Audio is decoded on the server and streamed to this workstation:

```
ssh host ffmpeg ... -f s16le  →  local cpal sink
```

### Remote output

Audio is decoded and played on the server; only state and spectrum levels are
sent back over SSH:

```bash
musshic --host MyServer --remote
```

or `m` → **Remote play**. On first use the client probes compatibility, uploads
`musshic-remote` to `~/.musshic/bin/` (mode `0700`) if missing or outdated, and
starts it. The helper exits when the SSH channel closes.

Compatible setups: PipeWire/PulseAudio with a default sink, ALSA with an
accessible device, or a container with `/dev/snd` passed through and the user
in `audio`. The helper requests 48 kHz and falls back across output devices.

If audio is unavailable, the menu shows **“Not compatible for remote play”**
with reasons. `--remote` prints the same verdict and continues with local
playback.

**Binary portability:** the helper is uploaded from the same build as `musshic`
and needs a compatible architecture and a server libc at least as new as the
helper’s build environment. It must be a Linux executable: a helper built on
macOS cannot run on the SSH host, so build one for the server and set
`MUSSHIC_REMOTE_HELPER=/path/to/musshic-remote` (see “macOS notes”).

## MPRIS and media keys

While the TUI runs, musshic exposes:

```
org.mpris.MediaPlayer2.musshic
```

MPRIS uses D-Bus, so it is Linux-only; on macOS the service is skipped and the
player runs normally without media-key integration.

Supported: play, pause, play/pause, stop, next, previous, seek, position,
volume, metadata, and playback status. Omarchy’s `XF86Audio*` bindings already
route through MPRIS, so the media keys, OSD, bar widget and media panel work
without extra configuration. `playerctl` also works if installed:

```bash
playerctl --player=musshic play-pause
playerctl --player=musshic next
```

Use `--no-mpris` to skip the D-Bus service. If tmux was started before the
graphical session, `DBUS_SESSION_BUS_ADDRESS` may be missing; restart tmux from
the session or import the environment.

## Themes

Press `t` in the player for the theme picker:

1. **System** — follow the active Omarchy theme; greyscale if Omarchy is absent
2. **Greyscale** — built-in neutral monochrome palette
3. **Terminal Green** — built-in green-on-black palette
4. **Super Pink** — built-in hot-pink palette
5. **LGBTQ+** — built-in pride palette with rainbow help key badges

Number keys apply immediately; `Enter` applies the highlighted entry. Custom
themes appear after the built-ins.

The server stores only a preference. `theme = "omarchy"` (or `auto`/`system`)
follows the active Omarchy theme on whichever workstation is running:

```
~/.local/state/omarchy/current/theme/colors.toml
```

with a fallback to `~/.config/omarchy/current/theme/colors.toml`. Theme names
also work:

```bash
musshic config set theme catppuccin   # Omarchy stock/user theme
musshic config set theme super-pink   # built-in pink palette
musshic config set theme lgbt         # built-in pride palette
musshic config set theme dark         # built-in dark
musshic config set theme light        # built-in light
```

Resolution order: `~/.config/musshic/themes/<name>.toml`, `.yaml` or `.yml`,
`~/.config/omarchy/themes/<name>/colors.toml`, then
`/usr/share/omarchy/themes/<name>/colors.toml`.

### Custom themes

Create a file on the machine running the TUI (not the SSH host):
`~/.config/musshic/themes/<name>.toml`, `.yaml` or `.yml`. It appears in the
`t` picker and can be selected with `musshic config set theme <name>`.

The smallest useful theme is a background, foreground and accent:

```toml
# ~/.config/musshic/themes/mine.toml
background = "#101014"
foreground = "#d8dee9"
accent = "#89b4fa"
```

The same file in YAML (quote colours so `#` is not read as a comment):

```yaml
# ~/.config/musshic/themes/mine.yaml
background: "#101014"
foreground: "#d8dee9"
accent: "#89b4fa"
```

Optional keys:

| Key | Meaning |
| --- | --- |
| `selection` | selected-row background |
| `lighter_background` / `panel` | panels and dialogs |
| `dark_foreground` / `dim` | secondary text |
| `muted` | borders (also used for `dim` when set alone) |
| `border` | explicit border colour |
| `red` / `error` | errors |
| `yellow` / `warn` | warnings |
| `green` / `good` | success |
| `mode` | `"light"` or `"dark"`; inferred from background when omitted |

Short aliases `bg`, `fg`, `text`, `dim` and `panel` work as well. Missing
colours are derived from the background and foreground, so a three-line theme
is enough.

When Omarchy is not present (macOS, a plain Linux desktop) or the named theme
cannot be found, the fallback is the built-in **greyscale** palette, not a
coloured one. `theme = "dark"` and `theme = "light"` are still the built-in
coloured palettes.

## Playlists

Playlists are plain M3U files in `~/.musshic/playlists/` on the server.

```bash
musshic --host MyServer playlist add ambient /srv/music/a.flac /srv/music/b.flac
musshic --host MyServer playlist show ambient
musshic --host MyServer playlist rm ambient
```

`P` loads a playlist as a normal track list (and starts the first track).
`s` saves the currently visible track list — or updates the loaded playlist
when you are inside it; `S` saves as a new name.

## Server layout

Created on first connect, owned by the SSH user, `0700` directories and `0600`
files:

```
~/.musshic/
├── VERSION
├── config.toml        preferences, named resources, default resource
├── liked.toml         liked songs and liked albums
├── playlists/         M3U playlists
├── cache/             reserved
├── bin/
│   └── musshic-remote helper for remote playback (created on demand)
└── agent.sh           auto-installed POSIX helper (regenerated if stale)
```

Example config:

```toml
version = 2

[library]
default = "Music"

[[library.resources]]
name = "Music"
path = "/mnt/slowstore3tb/Torrents/Music"

[ui]
theme = "omarchy"
visualizer = "bars"
icons = "auto"
spectrum_peaks = "auto"

[playback]
volume = 0.8
```

## Icons

Musshic uses Nerd Font glyphs for folders, tracks, playback state and the
favourite heart when it can find a Nerd Font. Without one, the solid heart uses
the text-presentation `❤` character. Detection checks the configured
font of Ghostty, kitty, Alacritty, WezTerm and foot, then falls back to whether
any Nerd Font is installed. The font search covers the usual Linux locations
plus `~/Library/Fonts`, `/Library/Fonts` and `/System/Library/Fonts` on macOS.
If none is found it uses plain symbols that work in any terminal.

Set the choice explicitly when detection guesses wrong:

```toml
[ui]
icons = "nerd"   # or "ascii", or "auto"
```

The `MUSSHIC_ICONS=nerd|ascii|auto` environment variable overrides the config,
and `MUSSHIC_NERD_FONT=1|0` only overrides the detection step. The active mode
is shown at the bottom of the in-app help (`F10`).

## Isolation and security

Isolation is the SSH login. Each user has their own home, so `~/.musshic` is
private; two users can share a read-only music tree and keep independent likes,
playlists and settings. Nothing is stored beside the audio.

- Directories `0700`, files `0600`; symlinked `~/.musshic` is refused.
- Playlist names are validated; config, likes and playlists are written
  atomically.
- The agent only touches `$HOME/.musshic`.
- The browser is confined to resources. Playlists and likes are trusted user
  data and may reference absolute paths.
- The remote helper is uploaded only when remote play is requested and is
  killed when the channel closes.

## Troubleshooting

**“not found on host: /path”** — the path must exist on the connected host.
Check `ssh host ls /path`. A local connection cannot see remote mounts; use
`--host`.

**Audio unavailable at startup** — the boot screen reports `no output device`
and playback starts disabled. Start PipeWire/PulseAudio or connect an output;
`MUSSHIC_DEBUG=1` prints the underlying cpal error after the app exits. Raw
ALSA diagnostic lines are hidden so they do not flood the terminal.

**“Not compatible for remote play”** — the menu or `--remote` prints reasons.
Common causes: no PipeWire/PulseAudio session and `/dev/snd` not readable
(add the user to `audio`), HDMI with no connected sink, missing `ffmpeg` or
`libasound`, a helper that cannot run on that architecture/libc, or a helper
built on macOS (which is not a Linux program — see “macOS notes”).

**Durations stay `--:--`** — the batch is still running, the file is corrupt,
or `ffprobe` cannot read it. `r` refreshes the listing/filter index.

**`selftest` says `ffmpeg MISSING` on macOS** — local playback needs the media
tools: `brew install ffmpeg`. They are not needed on the workstation when the
connected SSH host decodes the stream.

**Media keys do nothing** — check
`busctl --user list | grep org.mpris.MediaPlayer2.musshic`. If missing, the
app was probably started without a session bus (tmux/SSH), or you are on macOS,
where MPRIS/`playerctl` is not available.

**“musshic-remote was not found next to musshic”** — install both binaries into
the same directory.

**SSH does not connect** — key authentication only (`BatchMode=yes`).
`ssh -o BatchMode=yes HOST true` must succeed.

## Keys

| Key | Action |
| --- | --- |
| `j` / `k`, ↑ / ↓ | move |
| `PageUp` / `PageDown` | move one page |
| `Enter` / `l` | open folder, enter filter level, or play track |
| `Backspace` / `h` / `←` | back |
| `→` | forward |
| `Esc` | leave filter or clear status |
| `Space` | pause / resume |
| `Shift+←` / `Shift+→` | seek -10 / +10 seconds |
| `[` / `]` | seek -5 / +5 seconds |
| `n` / `p` | next / previous track |
| `+` / `-` | volume |
| `Insert` | like track or album |
| `Shift+R` | unlike track or album |
| `f` / `F` | filter (artist / album / last added) |
| `P` | playlists |
| `m` | menu (remote play, filter, resources, theme, playlists, help, quit) |
| `t` | theme picker (system, greyscale, green, pink, lgbt, custom) |
| `s` / `S` | save visible list / save as |
| `r` | refresh current listing / reindex filter (bypasses cache) |
| `v` | toggle spectrum |
| `g` / `G` | first / last entry |
| `F1` | fuzzy search the library |
| `F2` | liked songs |
| `F3` | liked albums |
| `F9` | toggle clean / detail titles |
| `F10` | in-app help |
| `?` | search alias (F1) |
| `q` | quit |

The key hints sit in a line at the top, with `q Quit` on the right. Holding
Shift replaces them with “← Skip 10 seconds left” and “→ Skip 10 seconds
right”. Terminals that do not report modifier-only events
still show the message when the Shift+arrow is pressed.

## Limitations

- One host per session; switching hosts means restarting.
- No queue view; playback order is the list you started from.
- Browser is sandboxed to resources; playlists and likes are trusted user data.
- Hidden files and directories are not listed.
- Folder listings are cached for the session; use `r` or Refresh inventory to
  see external changes.
- Remote seeking restarts the decoder, so there is a brief gap.
- No gapless playback, ReplayGain, or crossfade.
- Playlist writes are last-writer-wins.
- Artist/album metadata is derived from folder names, not embedded tags.
- Search covers the current library only (or the default library from Home).
- Remote play depends on the server’s audio setup and binary compatibility.

## Development

```bash
cargo build                # builds musshic and musshic-remote
cargo build --release
musshic selftest
```

```
src/
├── lib.rs             shared library
├── main.rs            CLI + TUI entry point
├── ui.rs              ratatui UI, single list, Home, filter, likes
├── player.rs          ffmpeg decoder, ring buffer, cpal output
├── mpris.rs           desktop media integration
├── spectrum.rs        4096-point FFT, log bars, smoothing
├── transport.rs       local/SSH agent, files, ffmpeg and ffprobe batches
├── remote.rs          compatibility probe, helper upload, JSON protocol
├── library.rs         artist/album index and duration helpers
├── likes.rs           liked songs/albums model
├── config.rs          server + local config
├── theme.rs           Omarchy theme loading
├── playlist.rs        M3U parsing/rendering
├── agent.sh           embedded POSIX agent
└── bin/
    └── musshic-remote.rs   server-side playback helper
```

Licensed under MIT.
