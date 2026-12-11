import hashlib
import json
import os
from pathlib import Path
import pty
import re
import select
import shutil
import subprocess
import tarfile
import tempfile
import time
import unittest

REPO = Path(__file__).resolve().parent.parent
SCRIPT = REPO / "install.sh"
CACHE = Path.home() / ".cache"
LINUX = "x86_64-unknown-linux-gnu"
NAME = f"switchboard-{LINUX}"
REVISION = "abc1234"
VERSION = re.search(r'^version = "(.*)"$', (REPO / "Cargo.toml").read_text(), re.M).group(1)
FULL = f"{VERSION}+{REVISION}"
needs_flock = unittest.skipUnless(shutil.which("flock"), "scripts/install needs flock")
needs_jq = unittest.skipUnless(shutil.which("jq"), "install-hooks.sh needs jq")
# `switchboard setup`, answered from FAKE_CHECK (exit code) and FAKE_ACCESS (granted, later or denied).
FAKE_SETUP = """echo "switchboard $*" >> {log}
case "$1 $2" in
"setup --check") echo "ok   daemon    fake"; exit "${{FAKE_CHECK:-0}}" ;;
"setup --dashboard-url") echo http://127.0.0.1:8788 ;;
"setup --wait-accessibility")
    case ${{FAKE_ACCESS:-granted}} in
    granted) echo "Accessibility: granted"; exit 0 ;;
    later) [ "$3" = 300 ] && {{ echo "Accessibility: granted"; exit 0; }} ;;
    esac
    echo "Accessibility: not granted after $3s" >&2; exit 1 ;;
esac
"""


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
        self.local = self.home / ".local"
        self.download = self.base / "download"
        self.download.mkdir()
        self.log = self.base / "calls.log"
        self.platform("Linux", "x86_64")
        # Never reach the real user manager or launchd.
        self.systemd(bus=True)
        for name in ("launchctl", "plutil", "codesign", "cc"):
            self.stub(name, f'echo "{name} $*" >> {self.log}\n[ "$1" = print ] && exit 1\nexit 0')
        self.stub("sysctl", "exit 1")

    def stub(self, name, body):
        path = self.stubs / name
        path.write_text("#!/bin/sh\n" + body + "\n")
        path.chmod(0o755)

    def platform(self, os_name, arch):
        self.stub("uname", f'case "$1" in -s) echo {os_name} ;; -m) echo {arch} ;; *) echo {os_name} ;; esac')

    # The launchd daemon, as scripts/install --restart finds it.
    def daemon_runs(self, version=FULL):
        self.stub("pgrep", "echo 4242")
        self.stub("lsof", f'echo p4242; echo n{self.local}/share/switchboard/releases/{version}/switchboard')

    # MainPID 4242 runs the installed release, as scripts/install --restart reads it.
    def systemd(self, bus, active=False):
        self.stub("systemctl", f'echo "systemctl $*" >> {self.log}\ncase "$*" in *show-environment*) exit {0 if bus else 1} ;; *is-active*) exit {0 if active else 3} ;; *MainPID*) echo 4242 ;; esac\nexit 0')
        real = shutil.which("readlink")
        self.stub("readlink", f'case "$1" in /proc/4242/exe) echo {self.local}/share/switchboard/releases/{FULL}/switchboard ;; *) exec {real} "$@" ;; esac')

    def tree(self, target):
        root = self.base / "build" / f"switchboard-{target}"
        (root / "scripts").mkdir(parents=True)
        (root / "examples").mkdir()
        shutil.copy(REPO / "Cargo.toml", root / "Cargo.toml")
        shutil.copytree(REPO / "integrations", root / "integrations")
        shutil.copy(REPO / "scripts/install-hooks.sh", root / "scripts/install-hooks.sh")
        shutil.copy(REPO / "scripts/uninstall", root / "scripts/uninstall")
        for name in ("claude-hooks.json", "codex-hooks.json"):
            shutil.copy(REPO / "examples" / name, root / "examples" / name)
        if target.endswith("linux-gnu"):
            shutil.copy(REPO / "scripts/install", root / "scripts/install")
            shutil.copytree(REPO / "systemd", root / "systemd")
        else:
            for name in ("install", "install-launchd.sh", "switchboard-launch.c"):
                shutil.copy(REPO / "scripts" / name, root / "scripts" / name)
            launcher = root / "scripts/switchboard-launch"
            launcher.write_text("prebuilt launcher\n")
            launcher.chmod(0o755)
            for name in ("switchboard.plist", "switchboard-ui.plist"):
                shutil.copy(REPO / "examples" / name, root / "examples" / name)
        (root / "REVISION").write_text(REVISION + "\n")
        for b in ("switchboard", "switchboard-hook"):
            path = root / b
            path.write_text(f'#!/bin/sh\n[ "$1" = --version ] && echo "{b} {FULL}" && exit 0\n{FAKE_SETUP.format(log=self.log)}')
            path.chmod(0o755)
        return root

    def release(self, sums=None, target=LINUX):
        name = f"switchboard-{target}"
        root = self.tree(target)
        archive = self.download / f"{name}.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(root, arcname=name)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        text = f"{digest}  {name}.tar.gz\n" if sums is None else sums
        (self.download / "SHA256SUMS").write_text(text)
        return digest

    def env(self, extra):
        env = {k: v for k, v in os.environ.items() if not k.startswith("SWITCHBOARD_") and k not in ("XDG_CACHE_HOME", "XDG_CONFIG_HOME")}
        env.update(HOME=str(self.home), PATH=f"{self.stubs}:{os.environ['PATH']}")
        env.setdefault("SWITCHBOARD_DOWNLOAD_URL", self.download.as_uri())
        env.update(extra)
        return env

    # A new session has no controlling tty, so /dev/tty cannot be opened.
    def run_script(self, *args, **extra):
        return subprocess.run(["sh", str(SCRIPT), *args], env=self.env(extra), text=True, capture_output=True, start_new_session=True)

    # Runs on a pty and answers each [y/N] prompt in turn.
    def run_on_tty(self, answers, *args, **extra):
        env = self.env(extra)
        pid, fd = pty.fork()
        if pid == 0:
            os.execvpe("sh", ["sh", str(SCRIPT), *args], env)
        out = b""
        answers = list(answers)
        answered = 0
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            ready, _, _ = select.select([fd], [], [], 0.1)
            if not ready:
                continue
            try:
                chunk = os.read(fd, 4096)
            except OSError:
                break
            if not chunk:
                break
            out += chunk
            while answers and answered < out.count(b"[y/N]"):
                os.write(fd, answers.pop(0).encode() + b"\n")
                answered += 1
        _, status = os.waitpid(pid, 0)
        return os.waitstatus_to_exitcode(status), out.decode(errors="replace")

    def leftovers(self):
        cache = self.home / ".cache/switchboard"
        return sorted(p.name for p in cache.iterdir()) if cache.exists() else []

    def calls(self):
        return self.log.read_text() if self.log.exists() else ""

    def harnesses(self):
        (self.home / ".claude").mkdir()
        (self.home / ".claude/settings.json").write_text(json.dumps({"x": 1}))
        (self.home / ".codex").mkdir()
        (self.home / ".pi").mkdir()

    def hook_commands(self, path):
        data = json.loads(path.read_text())
        return [h["command"] for entries in data.get("hooks", {}).values() for e in entries for h in e["hooks"]]

    def installed_hooks(self):
        return f"{self.local}/share/switchboard/current/scripts/install-hooks.sh"

    @needs_flock
    def test_should_install_the_release_through_scripts_install_when_the_checksum_matches(self):
        self.release()
        result = self.run_script("--prefix", str(self.prefix))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(os.readlink(self.prefix / "share/switchboard/current"), f"releases/{FULL}")
        for b in ("switchboard", "switchboard-hook"):
            self.assertTrue(os.access(self.prefix / "bin" / b, os.X_OK))
        self.assertTrue((self.prefix / "share/systemd/user/switchboard.service").is_file())
        self.assertTrue(os.access(self.prefix / "share/switchboard/current/scripts/install-hooks.sh", os.X_OK))
        self.assertFalse((self.prefix / "lib/switchboard").exists())
        self.assertNotIn("may dangle", result.stderr)
        self.assertEqual(self.leftovers(), [])

    @needs_flock
    def test_should_forward_arguments_to_scripts_install_when_given_after_the_script(self):
        self.release()
        result = self.run_script("--prefix", str(self.prefix), "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"would: install {FULL}", result.stdout)
        self.assertFalse(self.prefix.exists())
        self.assertNotIn("systemctl", self.calls())

    def test_should_run_the_installed_uninstaller_without_downloading_when_given_uninstall(self):
        installed = self.prefix / "share/switchboard/current/scripts/uninstall"
        installed.parent.mkdir(parents=True)
        installed.write_text(f'echo "uninstall $*" >> {self.log}\n')
        result = self.run_script("--uninstall", "--prefix", str(self.prefix), "--purge")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"uninstall --prefix {self.prefix} --purge", self.calls())
        self.assertNotIn("downloading", result.stdout)

    def test_should_download_the_release_uninstaller_when_none_is_installed(self):
        self.release()
        result = self.run_script("--uninstall", "--prefix", str(self.prefix), "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("no installed uninstaller", result.stderr)
        self.assertIn("downloading", result.stdout)
        # install.sh's own download directory is the only thing there is to remove.
        self.assertEqual(
            [line for line in result.stdout.splitlines() if line.startswith("would")],
            [f"would remove: {self.home}/.cache/switchboard"],
        )
        self.assertFalse(self.prefix.exists())

    def test_should_fail_when_the_release_has_no_uninstaller_and_none_is_installed(self):
        root = self.tree(LINUX)
        (root / "scripts/uninstall").unlink()
        archive = self.download / f"{NAME}.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(root, arcname=NAME)
        (self.download / "SHA256SUMS").write_text(f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {NAME}.tar.gz\n")
        result = self.run_script("--uninstall", "--prefix", str(self.prefix))
        self.assertEqual(result.returncode, 1)
        self.assertIn("the release has no scripts/uninstall", result.stderr)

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

    def test_should_fail_clearly_when_the_os_is_unsupported(self):
        for os_name in ("FreeBSD", "MINGW64_NT-10.0", ""):
            with self.subTest(os=os_name):
                self.platform(os_name, "x86_64")
                result = self.run_script()
                self.assertEqual(result.returncode, 1)
                self.assertIn("unsupported OS", result.stderr)

    def test_should_fail_clearly_when_the_arch_has_no_release(self):
        for os_name, arch in (("Linux", "armv7l"), ("Linux", "riscv64"), ("Linux", "i686"), ("Darwin", "ppc")):
            with self.subTest(os=os_name, arch=arch):
                self.platform(os_name, arch)
                result = self.run_script()
                self.assertEqual(result.returncode, 1)
                self.assertIn(f"no release for {os_name} {arch}", result.stderr)

    def test_should_pick_the_asset_for_the_platform_when_detecting_os_and_arch(self):
        self.stub("curl", f'echo "$@" >> {self.log}\nexit 22')
        cases = [
            ("Linux", "x86_64", "x86_64-unknown-linux-gnu"),
            ("Linux", "amd64", "x86_64-unknown-linux-gnu"),
            ("Linux", "aarch64", "aarch64-unknown-linux-gnu"),
            ("Linux", "arm64", "aarch64-unknown-linux-gnu"),
            ("Darwin", "arm64", "aarch64-apple-darwin"),
            ("Darwin", "x86_64", "x86_64-apple-darwin"),
        ]
        for os_name, arch, target in cases:
            with self.subTest(os=os_name, arch=arch):
                self.log.unlink(missing_ok=True)
                self.platform(os_name, arch)
                result = self.run_script()
                self.assertEqual(result.returncode, 1)
                self.assertIn(f"/switchboard-{target}.tar.gz", self.calls())

    def test_should_pick_the_arm64_asset_when_a_rosetta_shell_reports_x86_64_on_apple_silicon(self):
        self.stub("curl", f'echo "$@" >> {self.log}\nexit 22')
        self.stub("sysctl", '[ "$2" = hw.optional.arm64 ] && echo 1')
        self.platform("Darwin", "x86_64")
        self.run_script()
        self.assertIn("/switchboard-aarch64-apple-darwin.tar.gz", self.calls())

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
                self.assertIn(f"{url}{NAME}.tar.gz", self.calls())

    def test_should_download_from_another_repo_when_switchboard_repo_is_set(self):
        self.stub("curl", f'echo "$@" >> {self.log}\nexit 22')
        result = self.run_script(SWITCHBOARD_REPO="someone/fork", SWITCHBOARD_DOWNLOAD_URL="")
        self.assertEqual(result.returncode, 1)
        self.assertIn("https://github.com/someone/fork/releases/latest/download/", self.calls())

    def test_should_reject_switchboard_version_when_it_has_unsafe_characters(self):
        self.stub("curl", f'echo "$@" >> {self.log}\nexit 22')
        for version in ("1.0;rm -rf", "../1.0", "1 2", "1.0/x", "$(id)"):
            with self.subTest(version=version):
                result = self.run_script(SWITCHBOARD_VERSION=version)
                self.assertEqual(result.returncode, 1)
                self.assertIn("bad SWITCHBOARD_VERSION", result.stderr)
                self.assertFalse(self.log.exists())

    def test_should_reject_switchboard_hooks_when_it_is_not_ask_yes_or_no(self):
        result = self.run_script(SWITCHBOARD_HOOKS="maybe")
        self.assertEqual(result.returncode, 1)
        self.assertIn("bad SWITCHBOARD_HOOKS", result.stderr)

    @needs_flock
    def test_should_enable_and_start_the_service_when_a_user_bus_is_available(self):
        self.release()
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        calls = self.calls()
        self.assertIn("systemctl --user daemon-reload", calls)
        self.assertIn("systemctl --user enable --now switchboard.service", calls)
        self.assertNotIn("restart", calls)
        self.assertLess(calls.index("daemon-reload"), calls.index("enable --now"))
        self.assertNotIn("next:", result.stdout)
        self.assertIn(f"running: {FULL}", result.stdout)

    @needs_flock
    def test_should_fail_when_the_service_does_not_run_the_new_release(self):
        self.release()
        real = shutil.which("readlink")
        self.stub("readlink", f'case "$1" in /proc/*) echo /old/releases/0.0.1+old/switchboard ;; *) exec {real} "$@" ;; esac')
        result = self.run_script("--no-hooks", SWITCHBOARD_RESTART_TIMEOUT="1")
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"expected {FULL}", result.stderr)

    @needs_flock
    def test_should_restart_the_service_when_it_was_already_running(self):
        self.release()
        self.systemd(bus=True, active=True)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("systemctl --user restart switchboard.service", self.calls())

    @needs_flock
    def test_should_skip_the_service_and_print_the_commands_when_there_is_no_user_bus(self):
        self.release()
        self.systemd(bus=False)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("enable", self.calls())
        self.assertIn("no systemd user session", result.stderr)
        self.assertIn("systemctl --user enable --now switchboard.service", result.stderr)

    @needs_flock
    def test_should_not_enable_the_service_when_the_prefix_is_off_systemds_path(self):
        self.release()
        result = self.run_script("--prefix", str(self.prefix))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("enable", self.calls())
        self.assertIn("not on systemd's search path", result.stderr)

    @needs_flock
    def test_should_print_the_hook_commands_and_edit_nothing_when_there_is_no_tty(self):
        self.release()
        self.harnesses()
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("No terminal to ask on; nothing in your configs was changed.", result.stdout)
        for harness in ("claude", "codex", "pi"):
            self.assertIn(f"  {self.installed_hooks()} {harness}\n", result.stdout)
        self.assertEqual(json.loads((self.home / ".claude/settings.json").read_text()), {"x": 1})
        self.assertFalse((self.home / ".codex/hooks.json").exists())
        self.assertFalse((self.home / ".pi/agent").exists())

    @needs_flock
    @needs_jq
    def test_should_install_hooks_for_every_detected_harness_when_given_yes(self):
        self.release()
        self.harnesses()
        for flags, extra in ((("--yes",), {}), ((), {"SWITCHBOARD_HOOKS": "yes"})):
            with self.subTest(flags=flags, extra=extra):
                result = self.run_script(*flags, **extra)
                self.assertEqual(result.returncode, 0, result.stderr)
                hook = f"{self.local}/bin/switchboard-hook"
                claude = self.hook_commands(self.home / ".claude/settings.json")
                self.assertIn(f"{hook} claude SessionStart", claude)
                self.assertEqual(json.loads((self.home / ".claude/settings.json").read_text())["x"], 1)
                self.assertTrue(all(c.startswith(f"{hook} codex ") for c in self.hook_commands(self.home / ".codex/hooks.json")))
                self.assertEqual(os.readlink(self.home / ".pi/agent/extensions/switchboard.ts"), f"{self.local}/share/switchboard/current/switchboard.ts")
                self.assertNotIn("To install hooks later", result.stdout)

    @needs_flock
    def test_should_skip_hooks_and_print_the_commands_when_given_no_hooks(self):
        self.release()
        self.harnesses()
        for flags, extra in ((("--no-hooks",), {}), ((), {"SWITCHBOARD_HOOKS": "no"})):
            with self.subTest(flags=flags, extra=extra):
                result = self.run_script(*flags, **extra)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn("Skipped hooks; nothing in your configs was changed.", result.stdout)
                self.assertIn(f"  {self.installed_hooks()} claude\n", result.stdout)
                self.assertEqual(json.loads((self.home / ".claude/settings.json").read_text()), {"x": 1})

    @needs_flock
    def test_should_print_all_hook_commands_when_no_harness_config_exists(self):
        self.release()
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("No Claude Code, Codex or Pi config found.", result.stdout)
        for harness in ("claude", "codex", "pi"):
            self.assertIn(f"  {self.installed_hooks()} {harness}", result.stdout)

    @needs_flock
    def test_should_print_the_wezterm_command_when_a_wezterm_config_exists(self):
        self.release()
        (self.home / ".config/wezterm").mkdir(parents=True)
        result = self.run_script("--no-hooks")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"{self.installed_hooks()} wezterm", result.stdout)

    @needs_flock
    def test_should_name_the_prefix_in_the_hook_commands_when_the_prefix_is_not_the_default(self):
        self.release()
        (self.home / ".claude").mkdir()
        result = self.run_script("--prefix", str(self.prefix))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"SWITCHBOARD_PREFIX={self.prefix} {self.prefix}/share/switchboard/current/scripts/install-hooks.sh claude", result.stdout)

    @needs_flock
    def test_should_link_pi_into_the_prefix_when_given_yes_and_a_non_default_prefix(self):
        self.release()
        (self.home / ".pi").mkdir()
        result = self.run_script("--prefix", str(self.prefix), "--yes")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(os.readlink(self.home / ".pi/agent/extensions/switchboard.ts"), f"{self.prefix}/share/switchboard/current/switchboard.ts")

    @needs_flock
    @needs_jq
    def test_should_ask_per_harness_and_edit_only_what_was_accepted_when_on_a_tty(self):
        self.release()
        self.harnesses()
        code, out = self.run_on_tty(["y", "n", ""])
        self.assertEqual(code, 0, out)
        self.assertIn(f"Install Switchboard hooks for Claude Code? This edits {self.home}/.claude/settings.json. [y/N]", out)
        self.assertIn(f"Install Switchboard hooks for Codex? This edits {self.home}/.codex/hooks.json. [y/N]", out)
        self.assertIn(f"Install Switchboard hooks for Pi? This edits {self.home}/.pi/agent/extensions. [y/N]", out)
        self.assertIn(f"{self.local}/bin/switchboard-hook claude SessionStart", self.hook_commands(self.home / ".claude/settings.json"))
        self.assertFalse((self.home / ".codex/hooks.json").exists())
        self.assertFalse((self.home / ".pi/agent").exists())
        self.assertIn(f"{self.installed_hooks()} codex", out)
        self.assertIn(f"{self.installed_hooks()} pi", out)
        self.assertNotIn(f"{self.installed_hooks()} claude", out)

    def test_should_install_the_macos_release_and_load_the_launch_agents_when_on_darwin(self):
        for arch, target in (("arm64", "aarch64-apple-darwin"), ("x86_64", "x86_64-apple-darwin")):
            with self.subTest(arch=arch):
                shutil.rmtree(self.base / "build", ignore_errors=True)
                shutil.rmtree(self.home, ignore_errors=True)
                self.home.mkdir()
                self.platform("Darwin", arch)
                self.daemon_runs()
                self.release(target=target)
                result = self.run_script("--no-hooks")
                self.assertEqual(result.returncode, 0, result.stderr)
                root = self.local / "share/switchboard"
                self.assertEqual(os.readlink(root / "current"), f"releases/{FULL}")
                for b in ("switchboard", "switchboard-hook"):
                    self.assertEqual(os.readlink(self.local / "bin" / b), f"{root}/current/{b}")
                for name in ("switchboard.lua", "switchboard.ts", "scripts/install-hooks.sh", "scripts/install-launchd.sh", "examples/claude-hooks.json"):
                    self.assertTrue((root / "current" / name).exists(), name)
                launcher = self.home / "Library/Application Support/switchboard/switchboard-launch"
                self.assertEqual(launcher.read_text(), "prebuilt launcher\n")
                plist = (self.home / "Library/LaunchAgents/com.switchboard.daemon.plist").read_text()
                self.assertIn(f"<string>{self.local}/bin/switchboard</string>", plist)
                self.assertIn("launchctl bootstrap", self.calls())
                self.assertNotIn("cc ", self.calls())
                self.assertNotIn("systemctl", self.calls())
                self.assertIn(f"running: {FULL}", result.stdout)
                self.assertIn(f"  {self.installed_hooks()} claude", result.stdout)
                self.assertEqual(self.leftovers(), [])

    def test_should_keep_three_previous_releases_when_installing_on_darwin(self):
        self.platform("Darwin", "arm64")
        self.daemon_runs()
        self.release(target="aarch64-apple-darwin")
        releases = self.local / "share/switchboard/releases"
        releases.mkdir(parents=True)
        old = [f"0.0.{i}+old{i}" for i in range(5)]
        for i, name in enumerate(old):
            (releases / name).mkdir()
            os.utime(releases / name, (1_000_000 + i, 1_000_000 + i))
        (releases / "notes").mkdir()
        result = self.run_script("--no-hooks")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(sorted(p.name for p in releases.iterdir()), sorted([FULL, *old[2:], "notes"]))
        self.assertIn(f"pruned: {old[0]}", result.stdout)
        self.assertIn(f"pruned: {old[1]}", result.stdout)

    def test_should_forward_flags_to_scripts_install_when_on_darwin(self):
        self.platform("Darwin", "arm64")
        self.release(target="aarch64-apple-darwin")
        result = self.run_script("--no-hooks", "--dry-run", "--keep", "2")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("would: prune to 2 previous releases", result.stdout)
        self.assertIn(f"would: restart the daemon and wait for {FULL}", result.stdout)
        self.assertFalse(self.local.exists())

    def test_should_fail_when_the_new_release_is_not_running_after_install_on_darwin(self):
        self.platform("Darwin", "arm64")
        self.daemon_runs("0.0.1+old")
        self.release(target="aarch64-apple-darwin")
        result = self.run_script("--no-hooks", SWITCHBOARD_RESTART_TIMEOUT="1")
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"expected {FULL}", result.stderr)

    # A Darwin install with a desktop login: `launchctl print gui/UID` succeeds, nothing else does.
    def darwin_desktop(self):
        self.platform("Darwin", "arm64")
        self.daemon_runs()
        self.release(target="aarch64-apple-darwin")
        self.stub("launchctl", f'echo "launchctl $*" >> {self.log}\n[ "$1" = print ] && {{ [ "$2" = "gui/$(id -u)" ] && exit 0; exit 1; }}\nexit 0')
        self.stub("open", f'echo "open $*" >> {self.log}')

    def launcher(self):
        return self.home / "Library/Application Support/switchboard/switchboard-launch"

    def test_should_open_accessibility_settings_and_the_launcher_then_wait_when_access_is_not_granted(self):
        self.darwin_desktop()
        result = self.run_script("--no-hooks", FAKE_ACCESS="later")
        self.assertEqual(result.returncode, 0, result.stderr)
        calls = self.calls()
        self.assertIn("open x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility\n", calls)
        self.assertIn(f"open -R {self.launcher()}\n", calls)
        self.assertIn("switchboard setup --wait-accessibility 300\n", calls)
        self.assertIn("Waiting up to 5 minutes", result.stdout)
        # A toggle left on for an older launcher build looks granted but is not.
        self.assertIn("already on, remove it with -", result.stdout)
        self.assertLess(calls.index("--wait-accessibility 300"), calls.index("setup --check"))
        self.assertIn("open http://127.0.0.1:8788\n", calls)

    def test_should_fail_and_skip_the_check_when_accessibility_is_not_granted_within_five_minutes(self):
        self.darwin_desktop()
        result = self.run_script("--no-hooks", FAKE_ACCESS="denied")
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"Accessibility was not granted. Turn on {self.launcher()}", result.stderr)
        self.assertIn("remove it with - and add it again", result.stderr)
        self.assertNotIn("setup --check", self.calls())

    def test_should_not_open_settings_when_accessibility_is_already_granted(self):
        self.darwin_desktop()
        result = self.run_script("--no-hooks", FAKE_ACCESS="granted")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Accessibility: already granted", result.stdout)
        self.assertNotIn("x-apple.systempreferences", self.calls())
        self.assertNotIn("--wait-accessibility 300", self.calls())

    def test_should_skip_accessibility_and_still_pass_when_there_is_no_desktop_login(self):
        self.platform("Darwin", "arm64")
        self.daemon_runs()
        self.release(target="aarch64-apple-darwin")
        self.stub("open", f'echo "open $*" >> {self.log}')
        result = self.run_script("--no-hooks", FAKE_ACCESS="denied")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Accessibility: no desktop login", result.stdout)
        self.assertNotIn("open ", self.calls())
        self.assertIn("switchboard setup --check", self.calls())

    @needs_flock
    def test_should_run_the_setup_check_and_print_the_dashboard_when_the_install_finishes(self):
        self.release()
        result = self.run_script("--no-hooks")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("switchboard setup --check", self.calls())
        self.assertIn("Dashboard: http://127.0.0.1:8788", result.stdout)
        self.assertNotIn("--wait-accessibility", self.calls())

    @needs_flock
    def test_should_fail_and_say_how_to_recheck_when_the_setup_check_fails(self):
        self.release()
        result = self.run_script("--no-hooks", FAKE_CHECK="1")
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"then run: {self.local}/bin/switchboard setup --check", result.stderr)

    def test_should_not_run_the_setup_check_when_given_dry_run(self):
        self.release()
        result = self.run_script("--no-hooks", "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("setup", self.calls())

    @needs_flock
    @needs_jq
    def test_should_skip_harnesses_that_already_have_hooks_when_run_again(self):
        self.release()
        self.harnesses()
        first = self.run_script("--yes")
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertIn("Restart open agent sessions", first.stdout)
        before = (self.home / ".claude/settings.json").read_text()
        second = self.run_script("--yes")
        self.assertEqual(second.returncode, 0, second.stderr)
        for label in ("Claude Code", "Codex", "Pi"):
            self.assertIn(f"{label} hooks: already installed", second.stdout)
        self.assertNotIn("Restart open agent sessions", second.stdout)
        self.assertEqual((self.home / ".claude/settings.json").read_text(), before)

    @needs_flock
    @needs_jq
    def test_should_ask_only_about_harnesses_without_hooks_when_run_again_on_a_tty(self):
        self.release()
        self.harnesses()
        self.assertEqual(self.run_script("--yes").returncode, 0)
        (self.home / ".codex/hooks.json").write_text("{}\n")
        code, out = self.run_on_tty(["n"])
        self.assertEqual(code, 0, out)
        self.assertIn("Claude Code hooks: already installed", out)
        self.assertIn("Install Switchboard hooks for Codex?", out)
        self.assertNotIn("Install Switchboard hooks for Claude Code?", out)


if __name__ == "__main__":
    unittest.main()
