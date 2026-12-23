"""Uji installer lewat pipe dengan terminal pengendali sungguhan."""
import errno
import fcntl
import os
from pathlib import Path
import pty
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time
import unittest

from fixture import fixture


INSTALLER = Path(__file__).resolve().parents[2] / "install.sh"


class TerminalInstall(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="nonius-tty-")
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.home = self.root / "home"
        self.home.mkdir()
        self.target = subprocess.check_output(
            ["sh", "-c", ". /dev/stdin <<EOF\n$(sed '$d' \"$1\")\nEOF\ndetect_target \"$(uname -s)\" \"$(uname -m)\" ''",
             "sh", str(INSTALLER)], text=True
        ).strip()

    def start(self, columns, args=(), **overrides):
        self.transcript = bytearray()
        env = dict(os.environ)
        for name in ("CI", "LC_ALL", "LC_CTYPE", "NONIUS_NONINTERACTIVE", "NO_COLOR", "NONIUS_SKIP_SETUP"):
            env.pop(name, None)
        env.update(HOME=str(self.home), NONIUS_HOME=str(self.home / ".nonius"), SHELL="/bin/zsh",
                   COLUMNS=str(columns), TERM="xterm", LANG="en_US.UTF-8", TMPDIR=str(self.root))
        env.update(overrides)
        reader, writer = os.pipe()
        self.pid, self.tty = pty.fork()
        if self.pid == 0:
            os.close(writer)
            os.dup2(reader, 0)
            os.close(reader)
            os.execvpe("sh", ["sh", "-s", "--", *args], env)
        os.close(reader)
        with os.fdopen(writer, "wb") as script:
            script.write(INSTALLER.read_bytes())
        self.addCleanup(self.clean, self.pid, self.tty)
        fcntl.ioctl(self.tty, termios.TIOCSWINSZ, struct.pack("HHHH", 24, columns, 0, 0))

    def clean(self, pid, tty):
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        try:
            os.waitpid(pid, 0)
        except ChildProcessError:
            pass
        os.close(tty)

    def read_until(self, marker=None):
        end = time.monotonic() + 25
        while time.monotonic() < end:
            if marker and marker in self.transcript:
                return
            if not select.select([self.tty], [], [], 0.2)[0]:
                continue
            try:
                data = os.read(self.tty, 8192)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                data = b""
            if not data:
                if marker:
                    self.fail(f"missing {marker!r}: {self.transcript!r}")
                return
            self.transcript.extend(data)
        self.fail(f"installer did not finish: {self.transcript!r}")

    def finished(self, code=0):
        self.read_until()
        _, status = os.waitpid(self.pid, 0)
        self.assertEqual(os.waitstatus_to_exitcode(status), code, self.transcript)
        self.assertEqual(list(self.root.glob("nonius-install.*")), [])

    def test_width_and_terminal_modes(self):
        for width, framed in ((40, False), (80, True), (200, True)):
            with self.subTest(width=width):
                self.start(width, ("--dry-run",), LANG="C")
                self.finished()
                self.assertEqual(b"+-----" in self.transcript, framed)
                self.assertIn(b"[ok]", self.transcript)
        self.start(80, ("--dry-run",), TERM="dumb")
        self.finished()
        self.assertNotIn(b"+-----", self.transcript)
        self.assertNotIn(b"\x1b", self.transcript)

    def test_prompts_read_controlling_terminal_with_script_on_stdin(self):
        root = self.root / "release"
        root.mkdir()
        fixture(root, self.target, "9.1.2", "good")
        self.start(80, NONIUS_RELEASE_DIR=str(root), NO_COLOR="1")
        self.read_until(b"Install directory")
        os.write(self.tty, (str(self.home / "my bin") + "\n").encode())
        self.read_until(b"Add to PATH")
        os.write(self.tty, b"n\n")
        self.read_until(b"Run the setup wizard")
        os.write(self.tty, b"y\n")
        self.finished()
        self.assertTrue((self.home / "my bin" / "nonius").exists())
        self.assertFalse((self.home / ".zshrc").exists())
        self.assertIn(b"+-+-+", self.transcript)
        self.assertNotIn(b"\x1b", self.transcript)

    def test_interrupt_restores_cursor_and_removes_temp(self):
        root = self.root / "slow"
        server = subprocess.Popen([sys.executable, str(Path(__file__).with_name("fixture.py")),
                                   str(root), self.target, "9.1.2", "slow"],
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        def stop_server():
            server.terminate()
            server.wait(timeout=5)
        self.addCleanup(stop_server)
        for _ in range(300):
            if (root / "port").is_file():
                break
            if server.poll() is not None:
                self.fail(f"HTTPS fixture exited with status {server.returncode} before binding")
            time.sleep(0.1)
        else:
            self.fail("HTTPS fixture did not start listening")
        port = (root / "port").read_text()
        self.start(80, ("--yes", "--no-modify-path", "--skip-setup"),
                   NONIUS_RELEASE_BASE=f"https://127.0.0.1:{port}/releases",
                   CURL_CA_BUNDLE=str(root / "cert.pem"))
        self.read_until(b"\x1b[?25l")
        os.write(self.tty, b"\x03")
        self.finished(130)
        self.assertIn(b"\x1b[?25h", self.transcript)


if __name__ == "__main__":
    unittest.main()
