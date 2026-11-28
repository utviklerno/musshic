# musshic

A terminal music player that streams files from a music library over SSH.
Audio plays on the computer running the client, not on the storage server.

## Requirements

- Local: Python 3.9 or newer, OpenSSH `ssh`, and `ffplay` (from FFmpeg).
- Server: an SSH login with Python 3.9 or newer and read access to the music files.
- A terminal with curses support. Set up and test key-based SSH authentication
  first, e.g. `ssh user@server`; musshic uses SSH batch mode and cannot prompt
  for passwords or host-key confirmation. SSH configuration aliases and ports
  configured in `~/.ssh/config` are supported.

## Run

From this directory, run:

```sh
python3 musshic.py user@server
```

The default server library is `~/Music` for the SSH login. To select a different
directory, pass its path on the server:

```sh
python3 musshic.py user@server --music-dir /srv/music
```

The selected directory is saved on the server in
`~/.config/musshic/config.json`. Playlists are stored as JSON files in
`~/.local/share/musshic/playlists/` in the same login's home directory.
The directories and default configuration are created as needed. Supported
extensions are MP3, FLAC, Ogg, Opus, M4A, AAC, WAV, WMA and AIFF; actual
decoding depends on the local FFmpeg installation.
Because playback uses a non-seekable stream, some files (notably M4A files with
metadata at the end) may not be playable without first converting them to a
streamable format.

## Controls

- Up/down (or `k`/`j`): select a track; Enter: play it.
- Space: stop playback; `q`: quit.
- `n`: create a playlist; `p`: open a playlist by name.
- `a`: add the selected track to a playlist; `d`: remove it from the open playlist.
- `l`: return to the library; `r`: refresh the current view.

Playlist names may contain letters, numbers, spaces, `_` and `-`. Playback is
one track at a time; select another track to play it. Tracks must remain inside
the configured library directory, including when accessed through symlinks.

## Tests

```sh
python3 -m unittest -v test_musshic
```