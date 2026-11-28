import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

from musshic import Server, prompt


REMOTE = Path(__file__).with_name("musshic_remote.py")


class RemoteTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.home = Path(self.temporary.name)
        self.music = self.home / "Music"
        self.music.mkdir()
        self.track = self.music / "song 'one'.mp3"
        self.track.write_bytes(b"audio bytes")

    def call(self, *args, success=True):
        result = subprocess.run(
            [sys.executable, str(REMOTE), *map(str, args)],
            env={**os.environ, "HOME": str(self.home)}, capture_output=True
        )
        self.assertEqual(result.returncode == 0, success, result.stderr)
        return result.stdout

    def test_library_playlist_and_stream(self):
        self.assertEqual(json.loads(self.call("library")), [str(self.track)])
        self.assertTrue((self.home / ".config/musshic/config.json").is_file())
        self.call("create", "Favorites")
        self.call("add", "Favorites", self.track)
        self.call("add", "Favorites", self.track)
        self.assertEqual(json.loads(self.call("playlists")), ["Favorites"])
        self.assertEqual(json.loads(self.call("playlist", "Favorites")), [str(self.track)])
        self.assertEqual(self.call("stream", self.track), b"audio bytes")
        self.call("remove", "Favorites", self.track)
        self.assertEqual(json.loads(self.call("playlist", "Favorites")), [])

    def test_configuration_and_boundaries(self):
        other = self.home / "other"
        other.mkdir()
        outside = other / "outside.mp3"
        outside.write_bytes(b"outside")
        (self.music / "link.mp3").symlink_to(outside)
        self.assertEqual(json.loads(self.call("library")), [str(self.track)])
        self.call("create", "../escape", success=False)
        self.call("create", "test")
        self.call("add", "test", outside, success=False)
        self.call("stream", outside, success=False)
        self.call("configure", other)
        self.assertEqual(json.loads(self.call("library")), [str(outside)])
        self.call("stream", self.track, success=False)

    def test_duplicate_and_missing_playlists(self):
        self.call("create", "test")
        self.call("create", "test", success=False)
        self.call("playlist", "missing", success=False)
        self.call("configure", self.home / "missing", success=False)


class ClientTests(unittest.TestCase):
    def test_remote_arguments_are_shell_quoted(self):
        import shlex

        command = Server("example").command("stream", "/Music/a'; touch /tmp/x.mp3")
        parsed = shlex.split(command[-1])
        self.assertEqual(parsed[:2], ["python3", "-c"])
        self.assertEqual(parsed[-2:], ["stream", "/Music/a'; touch /tmp/x.mp3"])

    def test_prompt_waits_for_input_and_restores_timeout(self):
        screen = Mock()
        screen.getmaxyx.return_value = (24, 80)
        screen.getstr.return_value = b"Favorites"
        with patch("musshic.curses.echo"), patch("musshic.curses.noecho"), patch("musshic.curses.curs_set"):
            self.assertEqual(prompt(screen, "Playlist: "), "Favorites")
        self.assertEqual([call.args for call in screen.timeout.call_args_list], [(-1,), (500,)])


if __name__ == "__main__":
    unittest.main()
