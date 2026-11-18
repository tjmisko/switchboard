import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import unittest

REPO = Path(__file__).resolve().parent.parent
SCRIPT = REPO / "install.sh"
CACHE = Path.home() / ".cache"
NAME = "switchboard-x86_64-unknown-linux-gnu"
REVISION = "abc1234"
VERSION = re.search(r'^version = "(.*)"$', (REPO / "Cargo.toml").read_text(), re.M).group(1)


class InstallShTest(unittest.TestCase):
    def setUp(self):
        CACHE.mkdir(exist_ok=True)
        self._tmp = tempfile.TemporaryDirectory(dir=CACHE, prefix="switchboard-install-sh-test-")
        self.addCleanup(self._tmp.cleanup)
        self.base = Path(self._tmp.name)
        self.home = self.base / "home"
        self.home.mkdir()
        self.stubs = self.base / "stubs"
        self.stubs.mkdir()
        self.prefix = self.base / "prefix"
        self.download = self.base / "download"
        self.download.mkdir()
        self.log = self.base / "calls.log"
        self.platform("Linux", "x86_64")

    def stub(self, name, body):
        path = self.stubs / name
        path.write_text("#!/bin/sh\n" + body + "\n")
        path.chmod(0o755)

    def platform(self, os_name, arch):
        self.stub("uname", f'case "$1" in -s) echo {os_name} ;; -m) echo {arch} ;; *) echo {os_name} ;; esac')

    def release(self, sums=None):
        root = self.base / "build" / NAME
        (root / "scripts").mkdir(parents=True)
        shutil.copy(REPO / "scripts/install", root / "scripts/install")
        shutil.copy(REPO / "Cargo.toml", root / "Cargo.toml")
        shutil.copytree(REPO / "systemd", root / "systemd")
        shutil.copytree(REPO / "integrations", root / "integrations")
        shutil.copy(REPO / "scripts/install-hooks.sh", root / "scripts/install-hooks.sh")
        (root / "examples").mkdir()
        for name in ("claude-hooks.json", "codex-hooks.json"):
            shutil.copy(REPO / "examples" / name, root / "examples" / name)
        (root / "REVISION").write_text(REVISION + "\n")
        for b in ("switchboard", "switchboard-hook"):
            path = root / b
            path.write_text(f'#!/bin/sh\n[ "$1" = --version ] && echo "{b} {VERSION}+{REVISION}"\n')
            path.chmod(0o755)
        archive = self.download / f"{NAME}.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(root, arcname=NAME)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        text = f"{digest}  {NAME}.tar.gz\n" if sums is None else sums
        (self.download / "SHA256SUMS").write_text(text)
        return digest

    def run_script(self, *args, **extra):
        env = {k: v for k, v in os.environ.items() if not k.startswith("SWITCHBOARD_") and k != "XDG_CACHE_HOME"}
        env.update(HOME=str(self.home), PATH=f"{self.stubs}:{os.environ['PATH']}")
        env.setdefault("SWITCHBOARD_DOWNLOAD_URL", self.download.as_uri())
        env.update(extra)
        return subprocess.run(["sh", str(SCRIPT), *args], env=env, text=True, capture_output=True)

    def leftovers(self):
        cache = self.home / ".cache/switchboard"
        return sorted(p.name for p in cache.iterdir()) if cache.exists() else []

    def installed(self):
        return (self.prefix / "share/switchboard/current").is_symlink()

    @unittest.skipUnless(shutil.which("flock"), "scripts/install needs flock")
    def test_should_install_the_release_through_scripts_install_when_the_checksum_matches(self):
        self.release()
        result = self.run_script("--prefix", str(self.prefix))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(os.readlink(self.prefix / "share/switchboard/current"), f"releases/{VERSION}+{REVISION}")
        for b in ("switchboard", "switchboard-hook"):
            self.assertTrue(os.access(self.prefix / "bin" / b, os.X_OK))
        self.assertTrue((self.prefix / "share/systemd/user/switchboard.service").is_file())
        self.assertFalse((self.prefix / "lib/switchboard").exists())
        self.assertNotIn("warning", result.stderr)
        self.assertEqual(self.leftovers(), [])

    @unittest.skipUnless(shutil.which("flock"), "scripts/install needs flock")
    def test_should_forward_arguments_to_scripts_install_when_given_after_the_script(self):
        self.release()
        result = self.run_script("--prefix", str(self.prefix), "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"would: install {VERSION}+{REVISION}", result.stdout)
        self.assertFalse(self.prefix.exists())

    def test_should_fail_and_install_nothing_when_the_checksum_does_not_match(self):
        self.release(sums=f"{'0' * 64}  {NAME}.tar.gz\n")
        result = self.run_script("--prefix", str(self.prefix))
        self.assertEqual(result.returncode, 1)
        self.assertIn("checksum mismatch", result.stderr)
        self.assertFalse(self.prefix.exists())
        self.assertEqual(self.leftovers(), [])

    def test_should_fail_when_the_checksum_belongs_to_a_different_archive(self):
        digest = self.release()
        (self.download / "SHA256SUMS").write_text(f"{digest}  switchboard-aarch64-unknown-linux-gnu.tar.gz\n")
        result = self.run_script("--prefix", str(self.prefix))
        self.assertEqual(result.returncode, 1)
        self.assertIn("no entry", result.stderr)
        self.assertFalse(self.prefix.exists())

    def test_should_fail_when_sha256sums_is_empty(self):
        self.release(sums="")
        result = self.run_script("--prefix", str(self.prefix))
        self.assertEqual(result.returncode, 1)
        self.assertIn("no entry", result.stderr)
        self.assertFalse(self.prefix.exists())

    def test_should_fail_when_the_archive_is_missing(self):
        result = self.run_script("--prefix", str(self.prefix))
        self.assertEqual(result.returncode, 1)
        self.assertIn("download failed", result.stderr)
        self.assertEqual(self.leftovers(), [])

    def test_should_point_at_building_from_source_and_download_nothing_when_the_os_is_macos(self):
        self.release()
        for arch in ("arm64", "x86_64"):
            with self.subTest(arch=arch):
                self.platform("Darwin", arch)
                result = self.run_script()
                self.assertEqual(result.returncode, 1)
                self.assertIn("macOS", result.stderr)
                self.assertIn("build from source", result.stderr)
                self.assertFalse((self.home / ".cache/switchboard").exists())

    def test_should_fail_clearly_when_the_os_is_unsupported(self):
        for os_name in ("FreeBSD", "MINGW64_NT-10.0", ""):
            with self.subTest(os=os_name):
                self.platform(os_name, "x86_64")
                result = self.run_script()
                self.assertEqual(result.returncode, 1)
                self.assertIn("unsupported OS", result.stderr)

    def test_should_fail_clearly_when_the_linux_arch_has_no_release(self):
        for arch in ("aarch64", "armv7l", "riscv64", "i686"):
            with self.subTest(arch=arch):
                self.platform("Linux", arch)
                result = self.run_script()
                self.assertEqual(result.returncode, 1)
                self.assertIn(f"no release for Linux {arch}", result.stderr)

    def test_should_accept_amd64_as_x86_64_when_detecting_the_arch(self):
        self.platform("Linux", "amd64")
        self.stub("curl", f'echo "$@" >> {self.log}\nexit 22')
        self.run_script()
        self.assertIn(f"{NAME}.tar.gz", self.log.read_text())

    def test_should_download_the_named_release_when_switchboard_version_is_set(self):
        self.stub("curl", f'echo "$@" >> {self.log}\nexit 22')
        cases = {
            "": "https://github.com/tjmisko/switchboard/releases/latest/download/",
            "1.2.3": "https://github.com/tjmisko/switchboard/releases/download/v1.2.3/",
            "v1.2.3": "https://github.com/tjmisko/switchboard/releases/download/v1.2.3/",
        }
        for version, url in cases.items():
            with self.subTest(version=version):
                self.log.unlink(missing_ok=True)
                result = self.run_script(SWITCHBOARD_VERSION=version, SWITCHBOARD_DOWNLOAD_URL="")
                self.assertEqual(result.returncode, 1)
                self.assertIn(f"{url}{NAME}.tar.gz", self.log.read_text())

    def test_should_download_from_another_repo_when_switchboard_repo_is_set(self):
        self.stub("curl", f'echo "$@" >> {self.log}\nexit 22')
        result = self.run_script(SWITCHBOARD_REPO="someone/fork", SWITCHBOARD_DOWNLOAD_URL="")
        self.assertEqual(result.returncode, 1)
        self.assertIn("https://github.com/someone/fork/releases/latest/download/", self.log.read_text())

    def test_should_reject_switchboard_version_when_it_has_unsafe_characters(self):
        self.stub("curl", f'echo "$@" >> {self.log}\nexit 22')
        for version in ("1.0;rm -rf", "../1.0", "1 2", "1.0/x", "$(id)"):
            with self.subTest(version=version):
                result = self.run_script(SWITCHBOARD_VERSION=version)
                self.assertEqual(result.returncode, 1)
                self.assertIn("bad SWITCHBOARD_VERSION", result.stderr)
                self.assertFalse(self.log.exists())


if __name__ == "__main__":
    unittest.main()
