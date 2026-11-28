"""Operations executed as the SSH login on the music server."""

import json
import os
from pathlib import Path
import re
import sys
import tempfile


HOME = Path.home()
CONFIG = HOME / ".config" / "musshic" / "config.json"
PLAYLISTS = HOME / ".local" / "share" / "musshic" / "playlists"
EXTENSIONS = {".mp3", ".flac", ".ogg", ".opus", ".m4a", ".aac", ".wav", ".wma", ".aiff"}


def save_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary = tempfile.mkstemp(dir=path.parent, prefix=".musshic-")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as file:
            json.dump(value, file, ensure_ascii=False, indent=2)
            file.write("\n")
        os.replace(temporary, path)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def configuration():
    if not CONFIG.exists():
        save_json(CONFIG, {"music_dir": str(HOME / "Music")})
    with CONFIG.open(encoding="utf-8") as file:
        config = json.load(file)
    return Path(config["music_dir"]).expanduser().resolve()


def playlist_path(name):
    if not re.fullmatch(r"[A-Za-z0-9 _-]{1,80}", name) or not name.strip():
        raise ValueError("Playlist names must contain only letters, numbers, spaces, _ or -")
    return PLAYLISTS / (name + ".json")


def track_path(root, value):
    path = Path(value).resolve()
    if not path.is_relative_to(root) or not path.is_file() or path.suffix.lower() not in EXTENSIONS:
        raise ValueError("Track is not a music file inside the configured library")
    return path


def read_playlist(name):
    path = playlist_path(name)
    if not path.exists():
        raise ValueError("Playlist does not exist")
    with path.open(encoding="utf-8") as file:
        tracks = json.load(file)
    if not isinstance(tracks, list) or not all(isinstance(track, str) for track in tracks):
        raise ValueError("Invalid playlist")
    return tracks


def main(args):
    root = configuration()
    operation = args[0]
    if operation == "configure":
        root = Path(args[1]).expanduser().resolve()
        if not root.is_dir():
            raise ValueError("Music directory does not exist")
        save_json(CONFIG, {"music_dir": str(root)})
        return str(root)
    if operation == "library":
        if not root.is_dir():
            raise ValueError(f"Music directory does not exist: {root}; configure it with --music-dir")
        tracks = []
        for directory, _, files in os.walk(root):
            for name in files:
                path = Path(directory) / name
                if path.suffix.lower() in EXTENSIONS:
                    try:
                        tracks.append(str(track_path(root, path)))
                    except (OSError, ValueError):
                        continue
        return sorted(set(tracks), key=str.casefold)
    if operation == "playlists":
        PLAYLISTS.mkdir(parents=True, exist_ok=True)
        return sorted((p.stem for p in PLAYLISTS.glob("*.json") if p.is_file()), key=str.casefold)
    if operation == "create":
        path = playlist_path(args[1])
        if path.exists():
            raise ValueError("Playlist already exists")
        save_json(path, [])
        return None
    if operation == "playlist":
        return read_playlist(args[1])
    if operation == "add":
        tracks = read_playlist(args[1])
        track = str(track_path(root, args[2]))
        if track not in tracks:
            tracks.append(track)
            save_json(playlist_path(args[1]), tracks)
        return None
    if operation == "remove":
        tracks = read_playlist(args[1])
        if args[2] in tracks:
            tracks.remove(args[2])
            save_json(playlist_path(args[1]), tracks)
        return None
    if operation == "stream":
        with track_path(root, args[1]).open("rb") as file:
            while chunk := file.read(65536):
                sys.stdout.buffer.write(chunk)
        return None
    raise ValueError("Unknown operation")


if __name__ == "__main__":
    try:
        result = main(sys.argv[1:])
        if sys.argv[1] != "stream":
            print(json.dumps(result, ensure_ascii=False))
    except (OSError, ValueError, KeyError, IndexError, json.JSONDecodeError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
