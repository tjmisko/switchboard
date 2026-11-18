import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parent.parent
CACHE = Path.home() / ".cache"


class InstallLaunchdTest(unittest.TestCase):
    def setUp(self):
        CACHE.mkdir(exist_ok=True)
        self._tmp = tempfile.TemporaryDirectory(dir=CACHE, prefix="switchboard-launchd-test-")
        self.addCleanup(self._tmp.cleanup)
        self.base = Path(self._tmp.name)
        self.home = self.base / "home"
        self.home.mkdir()
        self.tree = self.base / "tree"
        (self.tree / "scripts").mkdir(parents=True)
        (self.tree / "examples").mkdir()
        shutil.copy(REPO / "scripts/install-launchd.sh", self.tree / "scripts/install-launchd.sh")
        shutil.copy(REPO / "scripts/switchboard-launch.c", self.tree / "scripts/switchboard-launch.c")
        for name in ("switchboard.plist", "switchboard-ui.plist"):
            shutil.copy(REPO / "examples" / name, self.tree / "examples" / name)
        self.bin = self.base / "switchboard"
        self.bin.write_text("#!/bin/sh\n")
        self.bin.chmod(0o755)
        self.stubs = self.base / "stubs"
        self.stubs.mkdir()
        self.log = self.base / "calls.log"
        for name in ("launchctl", "plutil", "codesign"):
            self.stub(name, f'echo "{name} $*" >> {self.log}\n[ "$1" = print ] && exit 1\nexit 0')
        self.stub("cc", f'echo "cc $*" >> {self.log}\nwhile [ "$1" != -o ]; do shift; done\necho built > "$2"\nchmod +x "$2"')
        self.launcher = self.home / "Library/Application Support/switchboard/switchboard-launch"

    def stub(self, name, body):
        path = self.stubs / name
        path.write_text("#!/bin/sh\n" + body + "\n")
        path.chmod(0o755)

    def ship(self, text):
        shipped = self.tree / "scripts/switchboard-launch"
        shipped.write_text(text)
        shipped.chmod(0o755)

    def run_script(self):
        env = dict(os.environ, HOME=str(self.home), PATH=f"{self.stubs}:{os.environ['PATH']}")
        return subprocess.run(["bash", str(self.tree / "scripts/install-launchd.sh"), str(self.bin)], env=env, text=True, capture_output=True)

    def calls(self):
        return self.log.read_text() if self.log.exists() else ""

    def test_should_install_the_shipped_launcher_without_cc_when_one_sits_next_to_the_script(self):
        self.ship("shipped-1")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.launcher.read_text(), "shipped-1")
        self.assertTrue(os.access(self.launcher, os.X_OK))
        self.assertNotIn("cc ", self.calls())
        self.assertIn("installed", result.stdout)
        plist = (self.home / "Library/LaunchAgents/com.switchboard.daemon.plist").read_text()
        self.assertIn(str(self.launcher), plist)
        self.assertIn(str(self.bin), plist)

    def test_should_leave_the_launcher_file_alone_when_the_shipped_one_is_identical(self):
        self.ship("shipped-1")
        self.run_script()
        before = self.launcher.stat()
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        after = self.launcher.stat()
        self.assertEqual((before.st_ino, before.st_mtime_ns), (after.st_ino, after.st_mtime_ns))
        self.assertNotIn("installed", result.stdout)

    def test_should_replace_the_launcher_when_the_shipped_one_differs(self):
        self.ship("shipped-1")
        self.run_script()
        self.ship("shipped-2")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.launcher.read_text(), "shipped-2")
        self.assertFalse(self.launcher.with_name("switchboard-launch.new").exists())

    def test_should_build_the_launcher_with_cc_when_none_is_shipped(self):
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("cc -O2", self.calls())
        self.assertIn("codesign --force --sign -", self.calls())
        self.assertEqual(self.launcher.read_text(), "built\n")


if __name__ == "__main__":
    unittest.main()
