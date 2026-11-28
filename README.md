# musshic

An SSH-native music player for the terminal.

Browse a music folder on a remote host, stream it to your local speakers, or
play it on the **server's** speakers. Playlists, preferences and resources live
on the server, so every workstation that logs in as the same SSH user sees the
same library and the same setup. The audio library itself is never written to.

```
 musshic  worker remote │ ▶ Midnight City   vol 65%
┌ Music / electronic ─────────────┐┌ queue · friday-night (12) ───────────────┐
│ ▸ ../                           ││   1 ▶ Midnight City              3:42    │
│ ▸ M83/                          ││   2   Outro                      4:07    │
│ ▸ Tycho/                        ││   3   Awake                      4:19    │
│                                 ││                                          │
└─────────────────────────────────┘└──────────────────────────────────────────┘
┌ spectrum ───────────────────────────────────────────────────────────────────┐
│                          ▁▂▄█▆▃▂▁     ▁▃▅█▇▄▂                                │
│                      ▂▄▆███████▅▃▁ ▃▅██████▆▄▂                              │
└─────────────────────────────────────────────────────────────────────────────┘
██████████████████████░░░░░░░░░░░░░░░░  1:24 / 4:07
 browser · space pause · ←/→ seek · n/p track · a add · m menu · ? help · q quit
```

## Features

- **SSH transport** — no server package installation. A small POSIX agent is
  written to `~/.musshic/agent.sh` on first connect.
- **Local or remote playback** — stream PCM from the server to your workstation,
  or let a helper play through the server's sound card. Switch at runtime from
  the menu (`m`) or start with `--remote`.
- **Named, sandboxed resources** — the player starts with an empty browser.
  Only folders explicitly added as resources can be browsed; `..` stops at the
  resource root and symlinks that escape it are refused.
- **Server-side playlists and config** — M3U playlists and preferences in
  `~/.musshic` on the SSH host. Same login from any machine = same playlists.
- **Spectrum analyser** — 4096-point FFT over the audio being played, 1/8-cell
  Unicode bars (`▁▂▃▄▅▆▇█`), log-spaced 30 Hz–18 kHz, smoothing and peak hold.
  In remote mode the levels are computed by the server helper and sent back.
- **Library filter** — group by last added, album title, or artist. Artist
  rows expand into albums beneath them; the songs for the selected artist or
  album appear on the right.
- **Omarchy theme aware** — `theme = "omarchy"` follows the active theme on each
  workstation, including light themes.
- **Tab completion** for resource paths, including remote folders.
- **Centered scrolling** — the selected row stays in the middle of the list
  whenever the list has enough rows above and below it.
- **Plain M3U** playlists that `mpv`/VLC can also play on the server.

## Requirements

On the workstation:

- Linux with PipeWire, PulseAudio or ALSA (`cpal`)
- `ffmpeg` and `ffprobe`
- SSH key authentication (the app uses `BatchMode=yes`)
- Rust 1.80+ to build

On a remote host used for **local streaming**:

- `ffmpeg` and `ffprobe`
- a shell (any POSIX `sh`)

On a remote host used for **remote playback**:

- `ffmpeg`, `libasound`
- PipeWire, PulseAudio, or a readable ALSA device (`/dev/snd`)
- a connected output (USB DAC, onboard analog, or HDMI with a sink attached)
- the helper binary must be compatible with the server's architecture and libc

The server never needs root or a package install for the agent. Remote playback
needs audio permissions that already exist for the SSH user.

## Build and install

```bash
cd ~/development/musshic
cargo build --release
install -Dm755 target/release/musshic        ~/.local/bin/musshic
install -Dm755 target/release/musshic-remote ~/.local/bin/musshic-remote
```

Both binaries must live in the same directory: `musshic` uploads the sibling
`musshic-remote` when remote play is first used.

Check the environment:

```bash
musshic selftest                         # tools, audio, theme
musshic selftest /path/to/track.flac     # probe + decode + spectrum
```

## CLI

Running with no arguments shows the help list.

```bash
musshic                          # help
musshic help                     # same
musshic play                     # player, default host
musshic docker                   # host shorthand: player on docker
musshic docker --remote          # play on docker's speakers
musshic --remote docker          # same, flags can come first
musshic play docker --remote     # explicit form
musshic --host docker            # same as `musshic docker`
```

Flags are honoured anywhere on the line. A positional host and `--host` are
both accepted, but conflicting values are an error:

```
musshic: conflicting hosts: positional "docker" vs --host "worker"
```

The host shorthand is for opening the player. Subcommands use `--host`:

```bash
musshic --host docker init
musshic --host docker library add Music /mnt/slowstore3tb/Torrents/Music
musshic --host docker library list
musshic --host docker playlist list
musshic --host docker config set theme catppuccin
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
| `library default NAME` | choose the startup resource |
| `playlist list\|show\|add\|rm` | server-side M3U playlists |
| `config show\|path\|set` | server preferences |
| `selftest [FILE]` | check tools, audio, theme, decoding |

### Options

| Option | Meaning |
| --- | --- |
| `--host NAME`, `-H NAME` | host profile or raw SSH target |
| `--remote` | play on the server's speakers |
| `-h`, `--help` | help list |
| `-V`, `--version` | version |

## Hosts

Host profiles live locally in `~/.config/musshic/config.toml`:

```toml
default_host = "worker"

[[hosts]]
name = "local"

[[hosts]]
name = "worker"
target = "worker"

[[hosts]]
name = "docker"
target = "docker"
```

Any name not listed is treated as a raw SSH target, so
`musshic alice@musicbox` works immediately. The default host opens when you run
`musshic play` without `--host`.

## Resources: start empty, stay sandboxed

A fresh install has **no resources**. The browser is empty and only the
resource manager is usable until you add a named folder.

Add one from the CLI:

```bash
musshic library add Music /mnt/slowstore3tb/Torrents/Music
```

Or in the player: `m` → **Resources**, or press `R` directly.

- `n` — add a resource: type a name, `Tab`, type the path
- `a` — add the folder you are currently browsing, name prefilled
- `Tab` in the path field — complete the current folder; ambiguous prefixes
  list their matches; `Shift+Tab` returns to the name field
- `Enter` — open the selected resource
- `D` — make it the default for future launches
- `x` — remove it
- `Esc` — close

Adding a resource opens it immediately and makes it the default. Browsing is
confined to the selected resource: there is no `..` at its root, paths are
canonicalised before entering, and symlinks pointing outside are rejected.

Resources are stored in `~/.musshic/config.toml` as `[[library.resources]]`
entries with a `name` and `path`; `library.default` names the startup resource.

### Mounts and slow storage

A non-interactive SSH session does not see desktop automounts. Mount the disk
system-wide (`/etc/fstab` or a systemd mount unit) and verify:

```bash
ssh docker ls /mnt/slowstore3tb/Torrents/Music
```

If that works, the resource path works. Large directories can take a moment to
list on slow storage; playback only reads the current file.

## Playback modes

### Local output (default)

Audio is decoded on the server and streamed to this workstation:

```
ssh host ffmpeg ... -f s16le  →  local cpal sink
```

The spectrum is computed from exactly the samples you hear.

### Remote output

Audio is decoded and played on the server; only state and spectrum levels are
sent back over SSH:

```
musshic --host docker --remote
```

or press `m` → **Remote play**.

On first use the client runs a cheap compatibility probe, then uploads
`musshic-remote` to `~/.musshic/bin/` (mode `0700`) if it is missing or out of
date. The helper exits when the SSH channel closes, so a dropped connection
never leaves music running.

Compatibility covers the common Linux setups:

- PipeWire or PulseAudio with a normal default sink
- ALSA with an accessible device (USB DAC, onboard analog, HDMI with a sink)
- containers with `/dev/snd` passed through and the user in `audio`

The helper asks for 48 kHz and falls back across available output devices.

If the host cannot play audio, the menu shows **“Not compatible for remote
play”** and the reasons, for example:

```
✕ Remote play   Not compatible for remote play
not compatible: no accessible audio output (add the SSH user to the audio group)
```

`--remote` on an incompatible host prints the same verdict and continues with
local playback rather than failing to start.

**Binary portability:** `musshic-remote` is uploaded from the same build as
`musshic`. It requires a compatible architecture and a server libc at least as
new as the one the helper was built against. If the helper cannot start, the
host is reported as not compatible. Build on an older distribution (or in a
container) if you need to support older servers.

## Menu

Press `m` to open the modal menu. It is a list of actions, designed to grow:

- **Remote play** / **Play on this machine** — switch output, with the
  compatibility verdict shown inline
- **Filter library** — order by last added, album title, or artist
- **Resources** — named, sandboxed music folders
- **Playlists** — load a playlist from the server
- **Help** — key reference
- **Quit**

`j`/`k` move, `Enter` selects, `m`/`Esc` closes. Disabled entries stay visible
with their reason instead of disappearing.

## Keys

| Key | Action |
| --- | --- |
| `m` | menu |
| `j` / `k`, ↑ / ↓ | move |
| `PageUp` / `PageDown` | move one page |
| `Enter` / `l` | open folder or play file |
| `Backspace` / `h` | parent folder (stops at resource root) |
| `Tab` | switch browser / queue |
| `Space` | pause / resume |
| `←` / `→` | switch pane (browser/queue, filter tree/songs) |
| `[` / `]` | seek -5 / +5 seconds |
| `n` / `p` | next / previous track |
| `+` / `-` | volume |
| `f` | filter the library (last added / album / artist) |
| `a` | append selected file to the queue |
| `d` | remove selected queue entry |
| `c` | clear queue |
| `P` | playlists |
| `R` | resources |
| `s` | save queue to the loaded playlist |
| `S` | save queue as a new playlist |
| `v` | toggle spectrum |
| `r` | refresh listing |
| `g` / `G` | first / last entry |
| `?` | in-app help |
| `q` | quit |

Titles and album names are displayed with underscores replaced by spaces; the
stored paths and playlist entries are unchanged.

## Server layout

Created on first connect, owned by the SSH user, `0700` directories and `0600`
files:

```
~/.musshic/
├── VERSION
├── config.toml        preferences, named resources, default resource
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

[playback]
volume = 0.8
```

## Themes

The server stores only a preference, never a palette. `theme = "omarchy"`
follows the active Omarchy theme on whichever workstation is running:

```
~/.local/state/omarchy/current/theme/colors.toml
```

with a fallback to the older `~/.config/omarchy/current/theme/colors.toml`.
The same shared config therefore looks native on every machine, light or dark.

Theme names also work:

```bash
musshic config set theme catppuccin   # Omarchy stock/user theme
musshic config set theme dark         # built-in dark
musshic config set theme light        # built-in light
```

Resolution order: `~/.config/musshic/themes/<name>.toml`,
`~/.config/omarchy/themes/<name>/colors.toml`, then
`/usr/share/omarchy/themes/<name>/colors.toml`. A custom theme uses Omarchy’s
keys (`background`, `foreground`, `accent`, `selection`, `muted`, `red`, …).

## Filtering the library

Press `f` to open the ordering modal:

- **Last added** — albums ordered by their newest track
- **Album title** — a flat album list, A–Z
- **Artist** — artists with their albums nested one level beneath

The left pane is the grouping; the right pane shows the songs for the selected
artist or album and updates as you move. `Tab` or `←`/`→` switches between the
tree and the songs, `Enter` on the tree moves to the songs, and `Enter` on a song plays
that group (the group becomes the queue). `a` appends the selected song to the
existing queue. `Esc` returns to the folder browser; the queue keeps playing.

Opening the filter builds an index by walking the whole resource. The index is
cached locally in `$XDG_CACHE_HOME/musshic/` (usually `~/.cache/musshic/`), so
later opens are instant; `r` inside
the filter re-walks the resource. On a remote host the walk runs on the server
and travels as one listing.

Artist and album come from the folder layout:

```
Music/Artist/Album/Track.flac     → Artist / Album
Music/Artist/Album/CD2/02.flac    → Artist / Album   (disc folder skipped)
Music/Album/Track.flac            → Unknown Artist / Album
Music/Track.flac                  → Unknown Artist / Unknown Album
```

The index sees audio files only; hidden folders are skipped.

## Playlists

Playlists are plain M3U files in `~/.musshic/playlists/` on the server.

```bash
musshic --host docker playlist add ambient /srv/music/a.flac /srv/music/b.flac
musshic --host docker playlist show ambient
musshic --host docker playlist rm ambient
```

In the player, `P` opens the list; `s` saves the current queue to the loaded
playlist and `S` saves as a new name.

## Isolation and security

Isolation is the SSH login. Each user has their own home, so `~/.musshic` is
private; two users can share a read-only music tree and keep independent
playlists and settings. Nothing is stored beside the audio.

- Directories `0700`, files `0600`; symlinked `~/.musshic` is refused.
- Playlist names are validated; writes are atomic.
- The agent only touches `$HOME/.musshic`.
- The browser is confined to resources. Playlists are trusted user data and may
  reference absolute paths; the TUI cannot browse them.
- The remote helper is uploaded only when remote play is requested, with mode
  `0700`, and is killed when the channel closes.

## Troubleshooting

**“not found on host: /path”** — the path must exist on the connected host.
Check with `ssh host ls /path`. A local connection cannot see remote mounts;
use `--host`.

**“Not compatible for remote play”** — the menu or `--remote` prints reasons.
Common causes:

- no PipeWire/PulseAudio session and `/dev/snd` not readable: add the user to
  `audio` (`sudo usermod -aG audio USER`, then reconnect) or use a desktop host
- HDMI output with no connected sink
- `ffmpeg` or `libasound` missing on the server
- the helper cannot run there (architecture or older libc)

**Remote audio is silent but compatible** — check the server's mixer and that
the chosen output (HDMI vs analog vs USB) is connected and unmuted.

**“musshic-remote was not found next to musshic”** — install both binaries into
the same directory.

**SSH does not connect** — key authentication only (`BatchMode=yes`).
`ssh -o BatchMode=yes HOST true` must succeed.

**Tab completion does not find a folder** — hidden directories are not listed;
paths are resolved on the connected host, not locally.

## Limitations

- One host per session; switching hosts means restarting.
- No search or incremental filter yet.
- Browser is sandboxed to resources; playlists are trusted user data.
- The filter derives artist/album from folder names, not embedded tags.
- Queue changes stay in memory until saved (volume/theme/visualizer persist).
- Hidden files and directories are not listed.
- Remote seeking restarts the decoder, so there is a brief gap.
- No gapless playback, ReplayGain, or crossfade.
- Playlist writes are last-writer-wins.
- Remote play depends on the server's audio setup and binary compatibility.
- One remote helper binary is supported per architecture/libc pairing.

## Development

```bash
cargo build                # builds musshic and musshic-remote
cargo build --release
musshic selftest
```

Workspace layout:

```
src/
├── lib.rs             shared library
├── main.rs            CLI + TUI entry point
├── ui.rs              ratatui interface, menu, resources, spectrum drawing
├── player.rs          ffmpeg decoder, ring buffer, cpal output
├── spectrum.rs        4096-point FFT, log bars, smoothing
├── transport.rs       local/SSH agent, config/playlists, ffmpeg commands
├── remote.rs          compatibility probe, helper upload, JSON protocol
├── config.rs          server + local config
├── theme.rs           Omarchy theme loading
├── playlist.rs        M3U parsing/rendering
├── agent.sh           embedded POSIX agent
└── bin/
    └── musshic-remote.rs   server-side playback helper
```

`src/agent.sh` and the helper protocol are versioned; bump the agent version in
both places when changing it.

Licensed under MIT.
