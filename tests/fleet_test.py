import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parent.parent
CACHE = Path.home() / ".cache"
GIT = ["git", "-c", "user.name=test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main"]


class FleetTest(unittest.TestCase):
    def setUp(self):
        CACHE.mkdir(exist_ok=True)
        self._tmp = tempfile.TemporaryDirectory(dir=CACHE, prefix="switchboard-fleet-test-")
        self.addCleanup(self._tmp.cleanup)
        self.base = Path(self._tmp.name)
        self.home = self.base / "home"
        self.home.mkdir()
        self.origin = self.base / "origin.git"
        self.git("init", "-q", "--bare", str(self.origin))
        self.src = self.base / "src"
        (self.src / "scripts").mkdir(parents=True)
        shutil.copy(REPO / "scripts/fleet", self.src / "scripts/fleet")
        # Stands in for scripts/install: logs its arguments.
        install = self.src / "scripts/install"
        install.write_text('#!/bin/sh\necho "install $*" >> "$HOME/install.log"\n')
        install.chmod(0o755)
        (self.src / "Cargo.toml").write_text('[package]\nname = "switchboard"\nversion = "0.3.0"\n')
        self.git("init", "-q", str(self.src))
        self.git("-C", str(self.src), "add", ".")
        self.git("-C", str(self.src), "commit", "-q", "-m", "init")
        self.git("-C", str(self.src), "remote", "add", "origin", str(self.origin))
        self.git("-C", str(self.src), "push", "-q", "origin", "main")
        self.short = self.git("-C", str(self.src), "rev-parse", "--short=7", "HEAD").strip()
        self.checkout = self.home / "Projects/switchboard"
        self.git("clone", "-q", str(self.origin), str(self.checkout))
        self.hosts = self.base / "hosts"
        self.hosts.write_text("")
        self.stubs = self.base / "stubs"
        self.stubs.mkdir()
        self.log = self.base / "ssh.log"
        # ssh runs the host script locally; host "down" is unreachable.
        self.stub("ssh", f'while [ "$1" != -- ]; do shift; done; shift\necho "$1" >> {self.log}\n[ "$1" = down ] && exit 255\nshift\nexec "$@"')
        self.stub("systemctl", "echo 0")

    def git(self, *args):
        return subprocess.run(GIT + list(args), check=True, text=True, capture_output=True).stdout

    def stub(self, name, body):
        path = self.stubs / name
        path.write_text("#!/bin/sh\n" + body + "\n")
        path.chmod(0o755)

    def fleet(self, *args):
        env = dict(os.environ, HOME=str(self.home), PATH=f"{self.stubs}:{os.environ['PATH']}", SWITCHBOARD_HOSTS=str(self.hosts))
        return subprocess.run(["bash", str(self.src / "scripts/fleet"), *args], env=env, text=True, capture_output=True)

    def contacted(self):
        return self.log.read_text().split() if self.log.exists() else []

    def test_should_list_local_then_the_hosts_file_when_no_hosts_are_given(self):
        self.hosts.write_text("alpha\n\n# comment\nbeta.lan # note\nalpha\nbad host!\n-dash\n")
        result = self.fleet("--hosts")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.split(), ["local", "alpha", "beta.lan"])

    def test_should_skip_this_machine_when_the_hosts_file_names_it(self):
        me = subprocess.run(["hostname", "-s"], text=True, capture_output=True).stdout.strip() or socket.gethostname()
        self.hosts.write_text(f"{me}\nalpha\n")
        result = self.fleet("--hosts")
        self.assertEqual(result.stdout.split(), ["local", "alpha"])

    def test_should_list_only_local_when_the_hosts_file_is_missing(self):
        self.hosts.unlink()
        result = self.fleet("--hosts")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.split(), ["local"])

    def test_should_use_only_the_named_hosts_when_hosts_are_given(self):
        self.hosts.write_text("alpha\nbeta\n")
        result = self.fleet("--hosts", "beta")
        self.assertEqual(result.stdout.split(), ["beta"])

    def test_should_reject_a_bad_host_name_when_one_is_given(self):
        result = self.fleet("--status", "a;b")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("bad host", result.stderr)
        self.assertEqual(self.contacted(), [])

    def test_should_refuse_an_unknown_revision_before_contacting_any_host(self):
        result = self.fleet("--dry-run", "--rev", "no-such-rev", "remote")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unknown revision", result.stderr)
        self.assertEqual(self.contacted(), [])

    def test_should_report_the_version_it_would_install_when_dry_run(self):
        result = self.fleet("--dry-run", "local", "remote")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(f"[local] would install 0.3.0+{self.short} (installed none, running nothing)", result.stdout)
        self.assertIn(f"[remote] would install 0.3.0+{self.short}", result.stdout)
        self.assertFalse((self.home / f".worktrees/switchboard/deploy-{self.short}").exists())

    def test_should_keep_going_and_fail_when_one_host_is_unreachable(self):
        result = self.fleet("--dry-run", "down", "remote")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(self.contacted(), ["down", "remote"])
        self.assertIn("fleet: ok: remote", result.stdout)
        self.assertIn("fleet: failed: down", result.stderr)

    def installs(self):
        log = self.home / "install.log"
        return log.read_text().splitlines() if log.exists() else []

    def test_should_install_and_restart_from_a_fresh_worktree_and_remove_it_when_deploying(self):
        result = self.fleet("local")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.installs(), [f"install --revision {self.short} --no-next --restart"])
        self.assertFalse((self.home / f".worktrees/switchboard/deploy-{self.short}").exists())
        worktrees = self.git("-C", str(self.checkout), "worktree", "list", "--porcelain")
        self.assertNotIn("deploy-", worktrees)

    def feature_map(self, text):
        path = self.base / "fleet-features"
        path.write_text(text)
        return path

    def fleet_with(self, features_file, *args):
        env = dict(os.environ, HOME=str(self.home), PATH=f"{self.stubs}:{os.environ['PATH']}", SWITCHBOARD_HOSTS=str(self.hosts), SWITCHBOARD_FLEET_FEATURES=str(features_file))
        return subprocess.run(["bash", str(self.src / "scripts/fleet"), *args], env=env, text=True, capture_output=True)

    def test_should_pass_the_hosts_features_to_install_when_the_map_names_the_host(self):
        path = self.feature_map("# comment\nlocal attention,dashboard\nother history\n")
        result = self.fleet_with(path, "local")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.installs(), [f"install --revision {self.short} --no-next --restart --features attention,dashboard"])

    def test_should_pass_no_features_when_the_map_lacks_the_host(self):
        path = self.feature_map("other attention\n")
        self.fleet_with(path, "local")
        self.assertEqual(self.installs(), [f"install --revision {self.short} --no-next --restart"])

    def test_should_pass_no_features_when_the_map_file_is_missing(self):
        self.fleet_with(self.base / "nope", "local")
        self.assertEqual(self.installs(), [f"install --revision {self.short} --no-next --restart"])

    def test_should_match_the_short_hostname_when_deploying_locally(self):
        me = subprocess.run(["hostname", "-s"], text=True, capture_output=True).stdout.strip()
        path = self.feature_map(f"{me} attention\n")
        self.fleet_with(path, "local")
        self.assertEqual(self.installs(), [f"install --revision {self.short} --no-next --restart --features attention"])

    def test_should_refuse_before_contacting_any_host_when_the_map_has_a_bad_feature_name(self):
        path = self.feature_map("remote a;b\n")
        result = self.fleet_with(path, "remote")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("bad features", result.stderr)
        self.assertEqual(self.contacted(), [])

    def test_should_treat_a_host_with_no_features_as_default_when_its_line_has_only_the_name(self):
        path = self.feature_map("local\n")
        result = self.fleet_with(path, "local")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.installs(), [f"install --revision {self.short} --no-next --restart"])

    def test_should_remove_the_worktree_when_the_install_fails(self):
        self.git("-C", str(self.src), "rm", "-q", "scripts/install")
        failing = self.src / "scripts/install"
        failing.write_text("#!/bin/sh\nexit 3\n")
        failing.chmod(0o755)
        self.git("-C", str(self.src), "add", "scripts/install")
        self.git("-C", str(self.src), "commit", "-q", "-m", "failing install")
        self.git("-C", str(self.src), "push", "-q", "origin", "main")
        short = self.git("-C", str(self.src), "rev-parse", "--short=7", "HEAD").strip()
        result = self.fleet("local")
        self.assertEqual(result.returncode, 1)
        self.assertIn("fleet: failed: local", result.stderr)
        self.assertFalse((self.home / f".worktrees/switchboard/deploy-{short}").exists())

    def test_should_deploy_when_a_cleanup_deleted_an_earlier_worktree_directory(self):
        tree = self.home / f".worktrees/switchboard/deploy-{self.short}"
        self.git("-C", str(self.checkout), "worktree", "add", "-q", "--detach", str(tree))
        shutil.rmtree(tree)
        result = self.fleet("local")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(len(self.installs()), 1)

    def test_should_refuse_to_deploy_when_a_leftover_worktree_has_local_changes(self):
        tree = self.home / f".worktrees/switchboard/deploy-{self.short}"
        self.git("-C", str(self.checkout), "worktree", "add", "-q", "--detach", str(tree))
        (tree / "Cargo.toml").write_text("changed\n")
        result = self.fleet("--dry-run", "local")
        self.assertEqual(result.returncode, 1)
        self.assertIn("has local changes", result.stdout)

    def test_should_fail_on_a_host_when_the_revision_is_not_on_origin(self):
        (self.src / "Cargo.toml").write_text('[package]\nname = "switchboard"\nversion = "0.4.0"\n')
        self.git("-C", str(self.src), "commit", "-q", "-am", "unpushed")
        result = self.fleet("--dry-run", "--rev", "HEAD", "local")
        self.assertEqual(result.returncode, 1)
        self.assertIn("is not in", result.stdout)

    def test_should_report_nothing_installed_when_asked_for_status_on_a_fresh_host(self):
        result = self.fleet("--status", "remote")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("[remote] installed none, running nothing", result.stdout)


if __name__ == "__main__":
    unittest.main()
