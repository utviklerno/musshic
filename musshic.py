#!/usr/bin/env python3
"""Terminal music player using SSH and ffplay."""

import argparse
import curses
import json
from pathlib import Path
import shlex
import shutil
import subprocess
import sys


REMOTE = Path(__file__).with_name("musshic_remote.py").read_text(encoding="utf-8")


class Server:
    def __init__(self, host):
        self.host = host

    def command(self, *args):
        remote = shlex.join(["python3", "-c", REMOTE, *args])
        return ["ssh", "-o", "BatchMode=yes", "--", self.host, remote]

    def request(self, *args):
        result = subprocess.run(
            self.command(*args), stdin=subprocess.DEVNULL, capture_output=True, timeout=30
        )
        if result.returncode:
            raise RuntimeError(result.stderr.decode("utf-8", "replace").strip() or "SSH request failed")
        return json.loads(result.stdout)


class Player:
    def __init__(self, server):
        self.server = server
        self.stream = None
        self.player = None

    def stop(self):
        for process in (self.player, self.stream):
            if process and process.poll() is None:
                process.terminate()
        for process in (self.player, self.stream):
            if process:
                try:
                    process.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
        self.player = self.stream = None

    def play(self, track):
        self.stop()
        self.stream = subprocess.Popen(
            self.server.command("stream", track), stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL
        )
        try:
            self.player = subprocess.Popen(
                ["ffplay", "-nodisp", "-autoexit", "-loglevel", "error", "-i", "pipe:0"],
                stdin=self.stream.stdout, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
            )
        except OSError:
            self.stream.stdout.close()
            self.stop()
            raise
        self.stream.stdout.close()


def draw_line(screen, y, text, attr=0):
    height, width = screen.getmaxyx()
    if 0 <= y < height and width > 1:
        screen.addnstr(y, 0, text, width - 1, attr)


def prompt(screen, message):
    height, width = screen.getmaxyx()
    if height < 3 or width < 4:
        return ""
    screen.timeout(-1)
    curses.curs_set(1)
    text = ""
    try:
        while True:
            height, width = screen.getmaxyx()
            if height < 3 or width < 4:
                return ""
            screen.move(height - 2, 0)
            screen.clrtoeol()
            draw_line(screen, height - 2, message)
            screen.move(height - 1, 0)
            screen.clrtoeol()
            visible = text[-(width - 2):]
            draw_line(screen, height - 1, visible)
            screen.move(height - 1, len(visible))
            screen.refresh()
            key = screen.get_wch()
            if key in ("\n", "\r", curses.KEY_ENTER):
                return text.strip()
            if key == "\x1b":
                return ""
            if key in ("\b", "\x7f", curses.KEY_BACKSPACE):
                text = text[:-1]
            elif isinstance(key, str) and " " <= key <= "~" and len(text) < 80:
                text += key
    finally:
        curses.curs_set(0)
        screen.timeout(500)


def run_ui(screen, server):
    curses.curs_set(0)
    screen.keypad(True)
    screen.timeout(500)
    player = Player(server)
    tracks = server.request("library")
    playlist = None
    selected = 0
    current = None
    message = ""
    try:
        while True:
            if player.player and player.player.poll() is not None:
                code = player.player.returncode
                player.stop()
                message = "Playback finished" if code == 0 else "Playback failed; check the file and audio output"
                current = None
            screen.erase()
            height, _ = screen.getmaxyx()
            draw_line(screen, 0, "musshic — " + (playlist or "Library"))
            draw_line(screen, 1, "↑/↓ select  Enter play  Space stop  n new  p open  a add  d remove  l library  r refresh  q quit")
            visible = max(0, height - 4)
            start = max(0, selected - visible + 1)
            for row, track in enumerate(tracks[start:start + visible], 2):
                marker = "♪ " if track == current else "  "
                draw_line(screen, row, marker + track, curses.A_REVERSE if start + row - 2 == selected else 0)
            draw_line(screen, height - 2, message)
            screen.refresh()
            key = screen.getch()
            try:
                if key == ord("q"):
                    break
                if key in (curses.KEY_UP, ord("k")):
                    selected = max(0, selected - 1)
                elif key in (curses.KEY_DOWN, ord("j")):
                    selected = min(max(0, len(tracks) - 1), selected + 1)
                elif key in (10, 13, curses.KEY_ENTER) and tracks:
                    player.play(tracks[selected])
                    current = tracks[selected]
                    message = "Playing " + current
                elif key == ord(" "):
                    player.stop()
                    current = None
                    message = "Stopped"
                elif key == ord("n"):
                    name = prompt(screen, "New playlist name: ")
                    if name:
                        server.request("create", name)
                        message = "Created playlist " + name
                elif key in (ord("p"), ord("a")):
                    names = server.request("playlists")
                    name = prompt(screen, "Playlist (" + ", ".join(names) + "): ")
                    if name and name in names:
                        if key == ord("p"):
                            tracks = server.request("playlist", name)
                            playlist, selected = name, 0
                            message = "Opened playlist " + name
                        elif tracks:
                            server.request("add", name, tracks[selected])
                            message = "Added to " + name
                    elif name:
                        message = "Playlist not found"
                elif key == ord("d") and playlist and tracks:
                    server.request("remove", playlist, tracks[selected])
                    tracks = server.request("playlist", playlist)
                    selected = min(selected, max(0, len(tracks) - 1))
                    message = "Removed from " + playlist
                elif key in (ord("l"), ord("r")):
                    if key == ord("l"):
                        playlist = None
                    tracks = server.request("playlist", playlist) if playlist else server.request("library")
                    selected = min(selected, max(0, len(tracks) - 1))
                    message = "Refreshed"
            except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
                message = str(error)
    finally:
        player.stop()


def main():
    parser = argparse.ArgumentParser(description="Stream your music library over SSH")
    parser.add_argument("host", help="SSH host or user@host (also accepts SSH config aliases)")
    parser.add_argument("--music-dir", help="set the server's music directory before opening the player")
    args = parser.parse_args()
    if not shutil.which("ssh") or not shutil.which("ffplay"):
        parser.error("ssh and ffplay must be installed locally")
    server = Server(args.host)
    try:
        if args.music_dir:
            server.request("configure", args.music_dir)
        curses.wrapper(run_ui, server)
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError, curses.error) as error:
        print(f"musshic: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
