"""Uji prompt installer Windows dari ConPTY."""
import os
from pathlib import Path
import queue
import re
import subprocess
import sys
import tempfile
import threading

from fixture import fixture
from winpty import PtyProcess


def read_terminal(process, output):
    try:
        while True:
            chunk = process.read()
            if not chunk:
                break
            output.put(chunk)
    except EOFError:
        pass
    finally:
        output.put(None)


def test(shell):
    root = Path(__file__).resolve().parents[2]
    with tempfile.TemporaryDirectory(prefix="nonius-conpty-") as work:
        release = Path(work) / "release"
        release.mkdir()
        target = "x86_64-pc-windows-msvc"
        if "ARM64" in (os.environ.get("PROCESSOR_ARCHITECTURE"), os.environ.get("PROCESSOR_ARCHITEW6432")):
            target = "aarch64-pc-windows-msvc"
        fixture(release, target, "9.1.2", "good")
        env = os.environ.copy()
        for name in ("CI", "NONIUS_NONINTERACTIVE", "NONIUS_SKIP_SETUP", "NONIUS_NO_MODIFY_PATH", "NONIUS_INSTALL_DIR", "LC_ALL"):
            env.pop(name, None)
        env.update(NONIUS_HOME=str(Path(work) / "data"), NONIUS_RELEASE_DIR=str(release),
                   LANG="en_US.UTF-8", TERM="xterm", NO_COLOR="1")
        child = PtyProcess.spawn([shell, "-NoLogo", "-NoProfile", "-ExecutionPolicy", "ByPass",
                                  "-File", str(root / "install.ps1")], env=env)
        output = queue.Queue()
        threading.Thread(target=read_terminal, args=(child, output), daemon=True).start()
        transcript = ""
        ansi = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")

        def wait_for(prompt):
            nonlocal transcript
            while prompt not in ansi.sub("", transcript):
                try:
                    chunk = output.get(timeout=20)
                except queue.Empty as error:
                    raise AssertionError(f"Missing {prompt}: {transcript!r}") from error
                if chunk is None:
                    raise AssertionError(f"Missing {prompt}: {transcript!r}")
                transcript += chunk

        try:
            destination = Path(work) / "custom bin"
            wait_for("Install directory")
            child.write(f"{destination}\r")
            wait_for("Add to Windows user PATH")
            child.write("n\r")
            wait_for("Run the setup wizard")
            child.write("n\r")
            wait_for("+-+-+")
            version = subprocess.check_output([str(destination / "nonius.exe"), "--version"], text=True)
            assert version.strip() == "nonius 9.1.2", version
        finally:
            child.close()


if __name__ == "__main__":
    test(sys.argv[1])
