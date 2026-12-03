import fcntl
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parent.parent
CACHE = Path.home() / ".cache"


def run(*args, cwd=None, env=None, check=True):
    result = subprocess.run(args, cwd=cwd, env=env, text=True, capture_output=True)
    if check and result.returncode:
        raise AssertionError(f"{args} exited {result.returncode}\n{result.stdout}\n{result.stderr}")
    return result


def snapshot(path):
    return sorted(str(p.relative_to(path)) for p in path.rglob("*")) if path.exists() else []


class InstallTest(unittest.TestCase):
    def setUp(self):
        CACHE.mkdir(exist_ok=True)
        self._tmp = tempfile.TemporaryDirectory(dir=CACHE, prefix="switchboard-install-test-")
        self.addCleanup(self._tmp.cleanup)
        self.base = Path(self._tmp.name)
        self.repo = self.base / "repo"
        self.home = self.base / "home"
        self.prefix = self.base / "prefix"
        self.target = self.base / "target"
        self.stubs = self.base / "stubs"
        self.log = self.base / "calls.log"
        self.home.mkdir()
        self.stubs.mkdir()
        (self.repo / "scripts").mkdir(parents=True)
        shutil.copy(REPO / "scripts/install", self.repo / "scripts/install")
        cargo = (REPO / "Cargo.toml").read_text()
        cargo = re.sub(r'^version = ".*"$', 'version = "0.1.0"', cargo, count=1, flags=re.M)
        (self.repo / "Cargo.toml").write_text(cargo)
        shutil.copytree(REPO / "systemd", self.repo / "systemd")
        shutil.copytree(REPO / "integrations", self.repo / "integrations")
        shutil.copy(REPO / "scripts/install-hooks.sh", self.repo / "scripts/install-hooks.sh")
        (self.repo / "examples").mkdir()
        for name in ("claude-hooks.json", "codex-hooks.json", "switchboard.plist", "switchboard-ui.plist"):
            shutil.copy(REPO / "examples" / name, self.repo / "examples" / name)
        for name in ("install-launchd.sh", "switchboard-launch.c"):
            shutil.copy(REPO / "scripts" / name, self.repo / "scripts" / name)
        run("git", "init", "-q", cwd=self.repo)
        self.commit()
        self.stub("cargo", f'''
echo "cargo $* BUILD_REVISION=${{BUILD_REVISION:-}}" >> {self.log}
mkdir -p "$CARGO_TARGET_DIR/release"
for b in switchboard switchboard-hook; do
  printf '#!/bin/sh\\n[ "$1" = --version ] && echo "%s 0.1.0+%s"\\n' $b "$BUILD_REVISION" > "$CARGO_TARGET_DIR/release/$b"
  chmod +x "$CARGO_TARGET_DIR/release/$b"
done
''')
        self.stub("systemctl", f'echo "systemctl $*" >> {self.log}\necho 0')

    def darwin(self, running=None):
        self.stub("uname", "echo Darwin")
        for name in ("launchctl", "plutil", "codesign", "cc"):
            self.stub(name, f'echo "{name} $*" >> {self.log}\n[ "$1" = print ] && exit 1\n[ "$1" = -o ] && touch "$2" && chmod +x "$2"\nexit 0')
        self.stub("pgrep", f'echo "pgrep $*" >> {self.log}\necho 4242')
        self.stub("lsof", f'echo n{self.root}/releases/{running}/switchboard' if running else "exit 1")

    def stub(self, name, body):
        path = self.stubs / name
        path.write_text("#!/bin/sh\n" + body + "\n")
        path.chmod(0o755)

    def commit(self, message="c"):
        run("git", "add", "-A", cwd=self.repo)
        run("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", message, cwd=self.repo)

    def sha(self):
        return run("git", "rev-parse", "--short", "HEAD", cwd=self.repo).stdout.strip()

    def env(self):
        env = {k: v for k, v in os.environ.items() if k not in ("XDG_CONFIG_HOME", "CARGO_TARGET_DIR")}
        env.update(HOME=str(self.home), CARGO_TARGET_DIR=str(self.target), PATH=f"{self.stubs}:{os.environ['PATH']}")
        return env

    def install(self, *args, check=True, prefix=True, script=None):
        cmd = [str(script or self.repo / "scripts/install")]
        if prefix:
            cmd += ["--prefix", str(self.prefix)]
        return run(*cmd, *args, cwd=self.repo, env=self.env(), check=check)

    def source(self, ver, names=("switchboard", "switchboard-hook"), module=None, wrong=None):
        src = self.base / f"src-{ver}"
        src.mkdir(exist_ok=True)
        for name in names:
            shown = wrong if wrong and name == "switchboard-hook" else ver
            path = src / name
            path.write_text(f'#!/bin/sh\n[ "$1" = --version ] && echo "{name} {shown}"\n')
            path.chmod(0o755)
        if module:
            shutil.copy(module, src / "libswitchboard-waybar.so")
        return src

    def full(self, rev):
        return f"0.1.0+{rev}"

    @property
    def root(self):
        return self.prefix / "share/switchboard"

    def current(self):
        return os.readlink(self.root / "current")

    def calls(self):
        return self.log.read_text() if self.log.exists() else ""

    def put(self, rev, flags=(), **kw):
        src = self.source(self.full(rev), **kw)
        return self.install("--from", str(src), "--revision", rev, *flags)

    def test_should_create_release_and_point_current_when_installing_from_a_directory(self):
        self.put("aaa")
        for b in ("switchboard", "switchboard-hook"):
            self.assertTrue(os.access(self.root / "releases/0.1.0+aaa" / b, os.X_OK))
        self.assertEqual(self.current(), "releases/0.1.0+aaa")

    def test_should_make_current_a_relative_link_when_installing(self):
        self.put("aaa")
        self.assertFalse(os.path.isabs(self.current()))

    def test_should_link_bins_through_current_when_installing(self):
        self.put("aaa")
        for b in ("switchboard", "switchboard-hook"):
            link = self.prefix / "bin" / b
            self.assertEqual(os.readlink(link), str(self.root / "current" / b))
            self.assertEqual(run(str(link), "--version").stdout.strip(), f"{b} 0.1.0+aaa")

    def test_should_write_both_units_under_current_with_no_placeholders_when_installing(self):
        self.put("aaa")
        units = self.prefix / "share/systemd/user"
        daemon = (units / "switchboard.service").read_text()
        waybar = (units / "switchboard-waybar.service").read_text()
        self.assertIn(f"ExecStart={self.root}/current/switchboard\n", daemon)
        self.assertIn(f"ExecStart={self.root}/current/switchboard waybar serve\n", waybar)
        self.assertIn("Wants=switchboard.service", waybar)
        self.assertNotIn("@", daemon + waybar)

    def test_should_install_module_and_report_revision_when_the_source_has_one(self):
        if run("pkg-config", "--exists", "gio-2.0", check=False).returncode:
            self.skipTest("gio-2.0 missing")
        (self.repo / "scripts").mkdir(exist_ok=True)
        shutil.copy(REPO / "scripts/build-waybar-circles.py", self.repo / "scripts/")
        shutil.copytree(REPO / "waybar", self.repo / "waybar")
        self.commit()
        self.stub("waybar", "exit 0")
        self.install()
        ver = self.full(self.sha())
        so = self.root / "releases" / ver / "libswitchboard-waybar.so"
        self.assertTrue(so.exists())
        link = self.prefix / "lib/switchboard/libswitchboard-waybar.so"
        self.assertEqual(os.readlink(link), str(self.root / "current/libswitchboard-waybar.so"))
        self.assertIn(ver.encode(), so.read_bytes())

    def test_should_skip_module_and_link_when_no_module_or_source_lacks_it(self):
        self.put("aaa")
        self.assertFalse((self.prefix / "lib/switchboard/libswitchboard-waybar.so").is_symlink())
        self.assertFalse((self.root / "releases/0.1.0+aaa/libswitchboard-waybar.so").exists())
        fake = self.base / "fake.so"
        fake.write_bytes(b"x")
        src = self.source(self.full("bbb"), module=fake)
        self.install("--from", str(src), "--revision", "bbb", "--no-module")
        self.assertFalse((self.root / "releases/0.1.0+bbb/libswitchboard-waybar.so").exists())

    def test_should_not_invoke_cargo_when_from_is_given(self):
        self.put("aaa")
        self.assertNotIn("cargo", self.calls())

    def test_should_run_locked_release_build_with_revision_when_from_is_absent(self):
        self.install("--revision", "abc", "--no-module")
        self.assertIn("cargo build --release --locked BUILD_REVISION=abc", self.calls())
        self.assertEqual(self.current(), "releases/0.1.0+abc")

    def test_should_use_the_git_short_sha_when_revision_is_absent(self):
        self.install("--no-module")
        self.assertEqual(self.current(), f"releases/0.1.0+{self.sha()}")

    def test_should_keep_the_old_release_and_repoint_current_when_a_second_version_installs(self):
        self.put("aaa")
        self.put("bbb")
        self.assertTrue((self.root / "releases/0.1.0+aaa").is_dir())
        self.assertEqual(self.current(), "releases/0.1.0+bbb")

    def test_should_keep_only_current_plus_n_releases_when_keep_is_given(self):
        for i, rev in enumerate(["a1", "a2", "a3", "a4", "a5"]):
            self.put(rev, flags=("--keep", "2"))
            release = self.root / "releases" / self.full(rev)
            os.utime(release, (1000 + i, 1000 + i))
        names = sorted(p.name for p in (self.root / "releases").iterdir())
        self.assertEqual(len(names), 3)
        self.assertIn("0.1.0+a5", names)

    def test_should_keep_only_current_when_keep_is_zero(self):
        self.put("aaa")
        self.put("bbb", flags=("--keep", "0"))
        self.assertEqual([p.name for p in (self.root / "releases").iterdir()], ["0.1.0+bbb"])

    def test_should_never_prune_foreign_names_and_remove_stale_stage_when_installing(self):
        releases = self.root / "releases"
        (releases / "deadbeef1234").mkdir(parents=True)
        (releases / "notes.txt").write_text("x")
        (releases / ".stage.old").mkdir()
        os.utime(releases / "deadbeef1234", (1, 1))
        self.put("aaa", flags=("--keep", "0"))
        self.assertTrue((releases / "deadbeef1234").is_dir())
        self.assertTrue((releases / "notes.txt").exists())
        self.assertFalse((releases / ".stage.old").exists())

    def test_should_reuse_the_release_and_say_already_current_when_the_same_version_installs_twice(self):
        self.put("aaa")
        out = self.put("aaa")
        self.assertIn("already current", out.stdout)
        self.assertEqual(self.current(), "releases/0.1.0+aaa")

    def test_should_copy_the_wezterm_and_pi_integrations_into_the_release_when_installing(self):
        self.put("aaa")
        rel = self.root / "releases/0.1.0+aaa"
        for src, name in (("wezterm/switchboard.lua", "switchboard.lua"), ("pi/switchboard.ts", "switchboard.ts")):
            self.assertEqual((rel / name).read_bytes(), (REPO / "integrations" / src).read_bytes())
            self.assertEqual((rel / name).stat().st_mode & 0o777, 0o644)

    def test_should_print_the_systemctl_hint_unless_given_no_next(self):
        out = self.put("aaa")
        self.assertIn("next:\n  systemctl --user daemon-reload\n", out.stdout)
        out = self.put("bbb", flags=("--no-next",))
        self.assertNotIn("next:", out.stdout)
        self.assertNotIn("systemctl", out.stdout)
        self.assertEqual(self.current(), "releases/0.1.0+bbb")

    def test_should_copy_install_hooks_and_its_examples_into_the_release_when_installing(self):
        self.put("aaa")
        rel = self.root / "releases/0.1.0+aaa"
        for name, mode in (("scripts/install-hooks.sh", 0o755), ("examples/claude-hooks.json", 0o644), ("examples/codex-hooks.json", 0o644)):
            self.assertEqual((rel / name).read_bytes(), (REPO / name).read_bytes())
            self.assertEqual((rel / name).stat().st_mode & 0o777, mode)

    def test_should_fail_and_keep_current_when_a_hook_file_is_missing(self):
        self.put("aaa")
        (self.repo / "examples/codex-hooks.json").unlink()
        src = self.source(self.full("bbb"))
        result = self.install("--from", str(src), "--revision", "bbb", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing release file", result.stderr)
        self.assertEqual(self.current(), "releases/0.1.0+aaa")

    def test_should_fail_and_keep_current_when_an_integration_file_is_missing(self):
        self.put("aaa")
        (self.repo / "integrations/pi/switchboard.ts").unlink()
        src = self.source(self.full("bbb"))
        result = self.install("--from", str(src), "--revision", "bbb", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing integration", result.stderr)
        self.assertEqual(self.current(), "releases/0.1.0+aaa")
        self.assertEqual([p.name for p in (self.root / "releases").iterdir()], ["0.1.0+aaa"])

    def test_should_refuse_and_leave_a_reused_release_untouched_when_it_lacks_integration_files(self):
        self.put("aaa")
        gone = self.root / "releases/0.1.0+aaa/switchboard.lua"
        gone.unlink()
        result = self.install("--from", str(self.source(self.full("aaa"))), "--revision", "aaa", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing integration files", result.stderr)
        self.assertFalse(gone.exists())

    def test_should_refuse_rollback_and_keep_current_when_the_previous_release_lacks_integration_files(self):
        self.put("aaa")
        self.put("bbb")
        (self.root / "releases/0.1.0+aaa/switchboard.ts").unlink()
        result = self.install("--rollback", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing integration files", result.stderr)
        self.assertEqual(self.current(), "releases/0.1.0+bbb")

    def test_should_leave_current_unchanged_and_no_stage_when_a_binary_reports_the_wrong_version(self):
        self.put("aaa")
        src = self.source(self.full("bbb"), wrong="9.9.9+zzz")
        result = self.install("--from", str(src), "--revision", "bbb", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.current(), "releases/0.1.0+aaa")
        self.assertEqual([p.name for p in (self.root / "releases").iterdir()], ["0.1.0+aaa"])

    def test_should_fail_with_a_clear_message_when_the_source_lacks_a_binary(self):
        src = self.source(self.full("aaa"), names=("switchboard",))
        result = self.install("--from", str(src), "--revision", "aaa", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing binary", result.stderr)
        self.assertFalse((self.root / "current").exists())

    def test_should_refuse_and_write_nothing_when_a_bin_link_path_is_a_regular_file(self):
        (self.prefix / "bin").mkdir(parents=True)
        (self.prefix / "bin/switchboard").write_text("mine")
        before = snapshot(self.prefix)
        result = self.install("--from", str(self.source(self.full("aaa"))), "--revision", "aaa", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(snapshot(self.prefix), before)
        self.assertEqual((self.prefix / "bin/switchboard").read_text(), "mine")

    def test_should_refuse_when_current_is_a_real_directory(self):
        (self.root / "current").mkdir(parents=True)
        result = self.install("--from", str(self.source(self.full("aaa"))), "--revision", "aaa", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / "releases").exists())

    def test_should_refuse_when_a_unit_destination_is_a_symlink(self):
        units = self.prefix / "share/systemd/user"
        units.mkdir(parents=True)
        (units / "switchboard.service").symlink_to(self.base / "elsewhere")
        result = self.install("--from", str(self.source(self.full("aaa"))), "--revision", "aaa", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / "current").exists())

    def test_should_write_nothing_and_call_nothing_when_dry_run(self):
        before = snapshot(self.base)
        result = self.install("--dry-run")
        self.assertEqual(snapshot(self.base), before)
        self.assertIn("would", result.stdout)
        self.assertEqual(self.calls(), "")

    def test_should_refuse_when_a_tracked_file_is_modified_and_allow_dirty_is_absent(self):
        (self.repo / "Cargo.toml").write_text((self.repo / "Cargo.toml").read_text() + "\n# x\n")
        result = self.install("--no-module", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("tracked changes", result.stderr)

    def test_should_name_the_release_dirty_with_a_stamp_when_allow_dirty_and_a_tracked_file_is_modified(self):
        (self.repo / "Cargo.toml").write_text((self.repo / "Cargo.toml").read_text() + "\n# x\n")
        self.install("--no-module", "--allow-dirty")
        self.assertRegex(self.current(), rf"^releases/0\.1\.0\+{self.sha()}-dirty-\d{{14}}$")

    def test_should_ignore_untracked_files_when_checking_dirtiness(self):
        (self.repo / "notes.md").write_text("x")
        self.install("--no-module")
        self.assertEqual(self.current(), f"releases/0.1.0+{self.sha()}")

    def test_should_exit_2_and_write_nothing_when_revision_is_malformed(self):
        for bad in ("a/b", "a b", ""):
            result = self.install("--from", str(self.source(self.full("aaa"))), "--revision", bad, check=False)
            self.assertEqual(result.returncode, 2, bad)
        self.assertFalse(self.prefix.exists())

    def test_should_exit_2_when_prefix_contains_whitespace_or_percent(self):
        for bad in ("/tmp/a b", "/tmp/a%t"):
            result = self.install("--prefix", bad, prefix=False, check=False)
            self.assertEqual(result.returncode, 2, bad)

    def test_should_absolutize_a_relative_prefix_in_units_and_links(self):
        cmd = [str(self.repo / "scripts/install"), "--prefix", "rel", "--from", str(self.source(self.full("aaa"))), "--revision", "aaa"]
        run(*cmd, cwd=self.base, env=self.env())
        unit = (self.base / "rel/share/systemd/user/switchboard.service").read_text()
        self.assertIn(f"ExecStart={self.base}/rel/share/switchboard/current/switchboard", unit)
        self.assertTrue(os.path.isabs(os.readlink(self.base / "rel/bin/switchboard")))

    def test_should_exit_2_with_usage_when_given_bad_flags(self):
        for args in (["--bogus"], ["--prefix"], ["--keep", "-1"], ["--keep", "x"]):
            result = self.install(*args, prefix=False, check=False)
            self.assertEqual(result.returncode, 2, args)
            self.assertIn("usage", result.stderr)

    def test_should_flip_to_the_previous_release_and_back_when_rollback_runs_twice(self):
        self.put("aaa")
        self.put("bbb")
        os.utime(self.root / "releases/0.1.0+aaa", (1, 1))
        self.install("--rollback")
        self.assertEqual(self.current(), "releases/0.1.0+aaa")
        self.install("--rollback")
        self.assertEqual(self.current(), "releases/0.1.0+bbb")

    def test_should_flip_to_the_most_recent_other_release_when_rolling_back_with_many_releases(self):
        for rev in ("aaa", "bbb", "ccc", "ddd"):
            self.put(rev)
        for i, rev in enumerate(("aaa", "bbb", "ccc")):
            os.utime(self.root / f"releases/0.1.0+{rev}", (i + 1, i + 1))
        for _ in range(10):
            self.install("--rollback")
            self.assertEqual(self.current(), "releases/0.1.0+ccc")
            self.install("--rollback")
            self.assertEqual(self.current(), "releases/0.1.0+ddd")

    def test_should_refuse_rollback_and_keep_current_when_there_is_no_previous_release(self):
        self.put("aaa")
        result = self.install("--rollback", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.current(), "releases/0.1.0+aaa")

    def test_should_refuse_rollback_when_the_previous_binary_reports_a_mismatched_version(self):
        self.put("aaa")
        self.put("bbb")
        hook = self.root / "releases/0.1.0+aaa/switchboard-hook"
        hook.write_text('#!/bin/sh\necho "switchboard-hook 9.9.9+x"\n')
        self.install("--rollback", check=False)
        self.assertEqual(self.current(), "releases/0.1.0+bbb")

    def test_should_never_call_systemctl_and_print_commands_when_installing(self):
        result = self.put("aaa")
        self.assertNotIn("systemctl", self.calls())
        self.assertIn("systemctl --user daemon-reload", result.stdout)
        self.assertIn("systemctl --user restart switchboard.service switchboard-waybar.service", result.stdout)

    def test_should_warn_when_a_unit_in_config_overrides_the_installed_one(self):
        cfg = self.home / ".config/systemd/user"
        cfg.mkdir(parents=True)
        (cfg / "switchboard.service").write_text("[Service]\nExecStart=/old/target/release/switchboard\n")
        result = self.put("aaa")
        self.assertIn("overrides the installed unit", result.stderr)
        self.assertIn("ExecStart=/old/target/release/switchboard", result.stderr)

    def test_should_list_consumer_files_that_still_name_target_release_when_they_exist(self):
        settings = self.home / ".claude/settings.json"
        settings.parent.mkdir(parents=True)
        settings.write_text('{"command": "/x/target/release/switchboard-hook"}')
        result = self.put("aaa")
        self.assertIn(str(settings), result.stderr)

    def test_should_exit_non_zero_when_another_process_holds_the_install_lock(self):
        self.root.mkdir(parents=True)
        with open(self.root / ".lock", "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            result = self.install("--from", str(self.source(self.full("aaa"))), "--revision", "aaa", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("another install is running", result.stderr)
        self.assertFalse((self.root / "current").exists())

    def test_should_want_the_daemon_from_default_target_and_keep_waybar_graphical_when_installing(self):
        self.put("aaa")
        units = self.prefix / "share/systemd/user"
        daemon = (units / "switchboard.service").read_text()
        waybar = (units / "switchboard-waybar.service").read_text()
        self.assertIn("WantedBy=default.target", daemon)
        self.assertNotIn("graphical-session", daemon)
        self.assertIn("PartOf=graphical-session.target", waybar)
        self.assertIn("WantedBy=graphical-session.target", waybar)

    def test_should_report_current_and_not_running_when_status_and_mainpid_is_zero(self):
        self.put("aaa")
        result = self.install("--status")
        self.assertIn("current: 0.1.0+aaa", result.stdout)
        self.assertIn("not running", result.stdout)

    def features_file(self, rev):
        return self.root / f"releases/0.1.0+{rev}/features"

    def test_should_pass_features_to_the_release_build_and_record_them_when_features_is_given(self):
        self.install("--revision", "abc", "--no-module", "--features", "attention")
        self.assertIn("cargo build --release --locked --features attention BUILD_REVISION=abc", self.calls())
        self.assertEqual(self.features_file("abc").read_text().strip(), "attention")

    def test_should_take_features_from_the_environment_when_the_flag_is_absent(self):
        cmd = [str(self.repo / "scripts/install"), "--prefix", str(self.prefix), "--revision", "abc", "--no-module"]
        run(*cmd, cwd=self.repo, env=dict(self.env(), SWITCHBOARD_FEATURES="attention"))
        self.assertIn("--features attention", self.calls())

    def test_should_prefer_the_flag_when_both_flag_and_environment_give_features(self):
        cmd = [str(self.repo / "scripts/install"), "--prefix", str(self.prefix), "--revision", "abc", "--no-module", "--features", "history"]
        run(*cmd, cwd=self.repo, env=dict(self.env(), SWITCHBOARD_FEATURES="attention"))
        self.assertIn("--features history ", self.calls())
        self.assertNotIn("attention", self.calls())

    def test_should_build_with_default_features_when_the_list_is_empty(self):
        self.install("--revision", "abc", "--no-module", "--features", "")
        self.assertNotIn("--features", self.calls())
        self.assertEqual(self.features_file("abc").read_text().strip(), "")

    def test_should_normalize_commas_and_spaces_when_features_has_both(self):
        self.install("--revision", "abc", "--no-module", "--features", " dashboard, attention  history,,")
        self.assertIn("--features dashboard,attention,history ", self.calls())

    def test_should_exit_2_and_build_nothing_when_a_feature_name_is_malformed(self):
        result = self.install("--revision", "abc", "--no-module", "--features", "a;b", check=False)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(snapshot(self.root), [])
        self.assertEqual(self.calls(), "")

    def test_should_fail_and_keep_current_when_cargo_rejects_an_unknown_feature(self):
        self.put("aaa")
        self.stub("cargo", 'echo "error: unknown feature nope" >&2\nexit 101')
        result = self.install("--revision", "bbb", "--no-module", "--features", "nope", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unknown feature nope", result.stderr)
        self.assertEqual(self.current(), "releases/0.1.0+aaa")
        self.assertFalse((self.root / "releases/0.1.0+bbb").exists())

    def test_should_refuse_when_a_reused_release_was_built_with_other_features(self):
        self.install("--revision", "abc", "--no-module", "--features", "attention")
        result = self.install("--revision", "abc", "--no-module", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("features", result.stderr)

    def test_should_reuse_the_release_when_the_features_match(self):
        self.install("--revision", "abc", "--no-module", "--features", "attention")
        result = self.install("--revision", "abc", "--no-module", "--features", "attention")
        self.assertIn("already current", result.stdout)

    def test_should_show_the_build_features_when_dry_run(self):
        result = self.install("--revision", "abc", "--no-module", "--dry-run", "--features", "attention")
        self.assertIn("--features attention", result.stdout)
        self.assertEqual(self.calls(), "")

    def test_should_print_the_running_releases_features_when_status(self):
        self.darwin(running=self.full("abc"))
        self.install("--revision", "abc", "--no-module", "--features", "attention")
        result = self.install("--status")
        self.assertIn("features: attention", result.stdout)

    def test_should_print_default_features_when_the_running_release_recorded_none(self):
        self.darwin(running=self.full("aaa"))
        self.put("aaa")
        (self.features_file("aaa")).unlink()
        result = self.install("--status")
        self.assertIn("features: default", result.stdout)

    def test_should_print_no_features_when_nothing_is_running(self):
        self.put("aaa")
        result = self.install("--status")
        self.assertNotIn("features:", result.stdout)

    def test_should_use_the_new_base_name_when_only_the_name_line_changes(self):
        script = self.repo / "scripts/install"
        script.write_text(script.read_text().replace("name=switchboard\n", "name=altboard\n", 1))
        src = self.source(self.full("aaa"), names=("altboard", "altboard-hook"))
        self.install("--from", str(src), "--revision", "aaa")
        root = self.prefix / "share/altboard"
        self.assertEqual(os.readlink(root / "current"), "releases/0.1.0+aaa")
        self.assertTrue((self.prefix / "bin/altboard-hook").is_symlink())
        unit = (self.prefix / "share/systemd/user/altboard-waybar.service").read_text()
        self.assertIn("Wants=altboard.service", unit)
        daemon = (self.prefix / "share/systemd/user/altboard.service").read_text()
        self.assertIn("WantedBy=default.target", daemon)
        self.assertIn(f"ExecStart={root}/current/altboard waybar serve", unit)

    def test_should_copy_itself_into_the_release_when_installing(self):
        self.put("aaa")
        script = self.root / "releases/0.1.0+aaa/scripts/install"
        self.assertEqual(script.read_bytes(), (self.repo / "scripts/install").read_bytes())
        self.assertEqual(script.stat().st_mode & 0o777, 0o755)

    def test_should_refuse_an_unsupported_os_before_writing_anything(self):
        self.stub("uname", "echo FreeBSD")
        result = self.install("--from", str(self.source(self.full("aaa"))), "--revision", "aaa", check=False)
        self.assertEqual(result.returncode, 1)
        self.assertIn("unsupported OS: FreeBSD", result.stderr)
        self.assertEqual(snapshot(self.prefix), [])

    def test_should_ship_the_launch_agent_files_and_write_no_units_when_on_darwin(self):
        self.darwin()
        result = self.put("aaa")
        rel = self.root / "releases/0.1.0+aaa"
        for name in ("scripts/install-launchd.sh", "scripts/switchboard-launch.c", "examples/switchboard.plist", "examples/switchboard-ui.plist"):
            self.assertEqual((rel / name).read_bytes(), (self.repo / name).read_bytes(), name)
        self.assertFalse((self.prefix / "share/systemd").exists())
        self.assertFalse((self.prefix / "lib").exists())
        self.assertIn(f"next:\n  bash {self.root}/current/scripts/install-launchd.sh {self.prefix}/bin/switchboard\n", result.stdout)
        self.assertNotIn("systemctl", result.stdout + self.calls())

    def test_should_ship_a_prebuilt_launcher_when_the_tree_has_one_on_darwin(self):
        self.darwin()
        launcher = self.repo / "scripts/switchboard-launch"
        launcher.write_text("prebuilt\n")
        launcher.chmod(0o755)
        self.put("aaa")
        shipped = self.root / "releases/0.1.0+aaa/scripts/switchboard-launch"
        self.assertEqual(shipped.read_text(), "prebuilt\n")
        self.assertEqual(shipped.stat().st_mode & 0o777, 0o755)

    def test_should_load_the_launch_agents_and_report_the_running_release_when_restarting_on_darwin(self):
        self.darwin(running="0.1.0+aaa")
        result = self.put("aaa", flags=("--restart",))
        self.assertIn("running: 0.1.0+aaa", result.stdout)
        self.assertNotIn("next:", result.stdout)
        plist = (self.home / "Library/LaunchAgents/com.switchboard.daemon.plist").read_text()
        self.assertIn(f"<string>{self.prefix}/bin/switchboard</string>", plist)
        self.assertIn("launchctl bootstrap", self.calls())
        self.assertIn(f"pgrep -u {os.getuid()} -f ^{self.prefix}/bin/switchboard$", self.calls())

    def test_should_fail_when_restarting_and_the_old_release_keeps_running_on_darwin(self):
        self.darwin(running="0.1.0+old")
        src = self.source(self.full("aaa"))
        env = self.env() | {"SWITCHBOARD_RESTART_TIMEOUT": "1"}
        result = run(str(self.repo / "scripts/install"), "--prefix", str(self.prefix), "--from", str(src), "--revision", "aaa", "--restart", cwd=self.repo, env=env, check=False)
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"the daemon runs {self.root}/releases/0.1.0+old/switchboard, expected 0.1.0+aaa", result.stderr)
        self.assertEqual(self.current(), "releases/0.1.0+aaa")

    def test_should_restart_the_rolled_back_release_when_given_restart(self):
        self.darwin(running="0.1.0+aaa")
        self.put("aaa")
        self.put("bbb")
        result = self.install("--rollback", "--restart")
        self.assertEqual(self.current(), "releases/0.1.0+aaa")
        self.assertIn("running: 0.1.0+aaa", result.stdout)

    def test_should_report_the_running_release_when_status_on_darwin(self):
        self.darwin(running="0.1.0+aaa")
        self.put("aaa")
        result = self.install("--status")
        self.assertIn(f"running: {self.root}/releases/0.1.0+aaa/switchboard", result.stdout)

    def test_should_reload_enable_and_restart_through_systemd_when_restarting_on_linux(self):
        env = self.env() | {"SWITCHBOARD_RESTART_TIMEOUT": "0"}
        src = self.source(self.full("aaa"))
        result = run(str(self.repo / "scripts/install"), "--from", str(src), "--revision", "aaa", "--restart", cwd=self.repo, env=env, check=False)
        calls = self.calls()
        for call in ("systemctl --user daemon-reload", "systemctl --user enable --now switchboard.service", "systemctl --user restart switchboard.service"):
            self.assertIn(call, calls)
        # The stub reports MainPID 0, so nothing new is running.
        self.assertEqual(result.returncode, 1)
        self.assertIn("the daemon runs nothing, expected 0.1.0+aaa", result.stderr)

    def test_should_skip_the_restart_and_warn_when_the_prefix_is_off_systemds_path(self):
        result = self.put("aaa", flags=("--restart",))
        self.assertIn("is not on systemd's search path; link the unit there and run:", result.stderr)
        self.assertNotIn("systemctl", self.calls())

    def test_should_lock_with_a_directory_when_flock_is_missing(self):
        tools = self.base / "tools"
        tools.mkdir()
        for tool in ("bash", "sh", "git", "mkdir", "rmdir", "ln", "mv", "rm", "install", "ls", "sed", "head", "grep", "basename",
                     "dirname", "readlink", "mktemp", "touch", "cat", "date", "cp", "chmod", "env", "sleep", "python3", "uname"):
            os.symlink(shutil.which(tool), tools / tool)
        env = self.env() | {"PATH": f"{self.stubs}:{tools}"}
        src = self.source(self.full("aaa"))
        args = (str(self.repo / "scripts/install"), "--prefix", str(self.prefix), "--from", str(src), "--revision", "aaa")
        self.root.mkdir(parents=True)
        (self.root / ".lock.d").mkdir()
        held = run(*args, cwd=self.repo, env=env, check=False)
        self.assertNotEqual(held.returncode, 0)
        self.assertIn("another install is running", held.stderr)
        self.assertFalse((self.root / "current").exists())
        (self.root / ".lock.d").rmdir()
        run(*args, cwd=self.repo, env=env)
        self.assertEqual(self.current(), "releases/0.1.0+aaa")
        self.assertFalse((self.root / ".lock.d").exists())


if __name__ == "__main__":
    unittest.main()
