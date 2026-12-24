"""Tests for native Rust launcher (bin/m-agi) and install.sh."""
import json
import os
import pty
import select
import shutil
import stat
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from helpers import KIT_ROOT

LAUNCHER = KIT_ROOT / "bin" / "m-agi"


class NativeLauncherTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.target = Path(tmp.name)

    def test_launcher_cli_presets_apply_snapshot_and_pty_launch(self):
        self.assertTrue(os.access(LAUNCHER, os.X_OK), "bin/m-agi must be executable")
        self.assertFalse((KIT_ROOT / "bin" / "my-workflow").exists())
        self.assertFalse((KIT_ROOT / "kit" / "tui.py").exists())
        listed = subprocess.run(
            [str(LAUNCHER), "--target", str(self.target), "--list-presets", "--json"],
            capture_output=True, text=True, check=True, timeout=30,
        )
        self.assertEqual(len(json.loads(listed.stdout)), 5)

        snap = subprocess.run(
            [str(LAUNCHER), "--target", str(self.target), "--preset", "go-systems",
             "--snapshot", "--width", "104", "--height", "28"],
            capture_output=True, text=True, check=True, timeout=30,
        )
        self.assertIn("M-AGI // LOADOUT", snap.stdout)
        self.assertIn("<go-systems>", snap.stdout)
        self.assertIn("┗━", snap.stdout)

        applied = subprocess.run(
            [str(LAUNCHER), "--target", str(self.target), "--adapter", "antigravity",
             "--preset", "go-systems", "--apply", "--json"],
            capture_output=True, text=True, check=True, timeout=30,
        )
        self.assertEqual(json.loads(applied.stdout)["packs"], ["golang"])
        self.assertTrue((self.target / ".agents/skills/go-service/SKILL.md").is_file())

        # Real PTY interactive launch + drill-down + quit
        master, slave = pty.openpty()
        env = dict(
            os.environ,
            TERM="xterm-256color",
            COLUMNS="104",
            LINES="28",
            M_AGI_AUTO_UPDATE="0",
        )
        proc = subprocess.Popen(
            [str(LAUNCHER), "--target", str(self.target)],
            stdin=slave, stdout=slave, stderr=slave, env=env, close_fds=True,
        )
        os.close(slave)
        chunks = []
        try:
            deadline = time.time() + 5.0
            sent_quit = False
            while time.time() < deadline:
                rlist, _, _ = select.select([master], [], [], 0.2)
                if rlist:
                    try:
                        data = os.read(master, 4096)
                    except OSError:
                        break
                    if not data:
                        break
                    chunks.append(data)
                    if not sent_quit and b"M-AGI // LOADOUT" in b"".join(chunks):
                        os.write(master, b"\rq")
                        sent_quit = True
                if proc.poll() is not None:
                    break
            if proc.poll() is None:
                os.write(master, b"q")
            code = proc.wait(timeout=5)
        finally:
            os.close(master)
        self.assertEqual(code, 0)
        self.assertIn(b"M-AGI // LOADOUT", b"".join(chunks))

    def test_launcher_fails_fast_without_native_binary_or_cargo(self):
        fake_root = self.target / "fake_kit"
        fake_bin = fake_root / "bin"
        fake_bin.mkdir(parents=True)
        fake_launcher = fake_bin / "m-agi"
        shutil.copy2(LAUNCHER, fake_launcher)
        fake_launcher.chmod(fake_launcher.stat().st_mode | stat.S_IXUSR)

        empty_home = self.target / "empty_home"
        empty_home.mkdir()

        res = subprocess.run(
            [str(fake_launcher), "--target", str(self.target)],
            capture_output=True,
            text=True,
            timeout=15,
            env={
                "PATH": "/bin:/usr/bin",
                "HOME": str(empty_home),
                "M_AGI_NO_AUTOBUILD": "1",
            },
        )
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("target/release/m-agi", res.stderr)
        self.assertIn("install.sh", res.stderr)
        self.assertNotIn("kit/tui.py", res.stderr)
        self.assertNotIn("M-AGI // LOADOUT", res.stdout + res.stderr)

    def test_install_script_exists_executable_and_valid_bash(self):
        install_sh = KIT_ROOT / "install.sh"
        self.assertTrue(install_sh.is_file(), "install.sh must exist")
        self.assertTrue(os.access(install_sh, os.X_OK), "install.sh must be executable")
        res = subprocess.run(
            ["bash", "-n", str(install_sh)],
            capture_output=True,
            text=True,
            timeout=15,
        )
        self.assertEqual(res.returncode, 0, res.stderr)


if __name__ == "__main__":
    unittest.main()
