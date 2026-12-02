import os
from pathlib import Path
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parent.parent
CACHE = Path.home() / ".cache"

# Stands in for ssh and the host's sshd. With -i it acts on the host's authorized_keys
# line for that key: command= gets the stream, no command= gets a shell. Without -i it
# runs the command with HOME set to the host's home. Host "down" is unreachable.
FAKE_SSH = r"""#!/bin/sh
key=""
while [ "$1" != -- ]; do
    [ "$1" = -i ] && { shift; key=$1; }
    shift
done
shift
host=$1
shift
echo "$host $*" >> "$SSH_LOG"
[ "$host" = down ] && { echo "ssh: connect to host down port 22: Connection refused" >&2; exit 255; }
if [ -z "$key" ]; then
    mkdir -p "$REMOTE/$host"
    HOME="$REMOTE/$host" exec "$@"
fi
blob=$(cut -d' ' -f2 "$key.pub")
line=$(grep -F "$blob" "$REMOTE/$host/.ssh/authorized_keys" 2>/dev/null) || { echo "Permission denied (publickey)." >&2; exit 255; }
case $line in
*command=*)
    [ "${FAKE_DAEMON:-up}" = down ] && { echo "Error: switchboard daemon is not running" >&2; exit 1; }
    echo "{\"hostname\":\"$host\",\"forced\":true,\"rows\":[]}"
    ;;
*) echo "uid=501($host) gid=20(staff)" ;;
esac
"""


class FederationKeyTest(unittest.TestCase):
    def setUp(self):
        CACHE.mkdir(exist_ok=True)
        self._tmp = tempfile.TemporaryDirectory(dir=CACHE, prefix="switchboard-federation-key-test-")
        self.addCleanup(self._tmp.cleanup)
        self.base = Path(self._tmp.name)
        self.home = self.base / "home"
        self.home.mkdir()
        self.remote = self.base / "remote"
        self.remote.mkdir()
        self.hosts = self.base / "hosts"
        self.log = self.base / "ssh.log"
        self.log.write_text("")
        stubs = self.base / "stubs"
        stubs.mkdir()
        ssh = stubs / "ssh"
        ssh.write_text(FAKE_SSH)
        ssh.chmod(0o755)
        self.path = f"{stubs}:{os.environ['PATH']}"

    def run_script(self, *args, daemon="up"):
        env = dict(
            os.environ,
            HOME=str(self.home),
            PATH=self.path,
            SWITCHBOARD_HOSTS=str(self.hosts),
            REMOTE=str(self.remote),
            SSH_LOG=str(self.log),
            FAKE_DAEMON=daemon,
        )
        return subprocess.run(
            ["bash", str(REPO / "scripts/federation-key"), *args],
            env=env, text=True, capture_output=True, stdin=subprocess.DEVNULL,
        )

    def authorized(self, host):
        return (self.remote / host / ".ssh/authorized_keys").read_text()

    def seed_authorized(self, host, text):
        ssh = self.remote / host / ".ssh"
        ssh.mkdir(parents=True, exist_ok=True)
        (ssh / "authorized_keys").write_text(text)

    def blob(self, host):
        return (self.home / f".ssh/switchboard_{host}.pub").read_text().split()[1]

    def test_should_make_the_key_and_install_a_restricted_line_when_the_host_has_none(self):
        result = self.run_script("macbook")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.home / ".ssh/switchboard_macbook").exists())
        lines = self.authorized("macbook").splitlines()
        self.assertEqual(len(lines), 1)
        self.assertTrue(lines[0].startswith('restrict,command="~/.local/bin/switchboard stream" ssh-ed25519 '), lines[0])
        self.assertIn(self.blob("macbook"), lines[0])
        self.assertIn("ok: the key gets the stream", result.stdout)

    def test_should_leave_the_key_and_authorized_keys_unchanged_when_run_again(self):
        self.assertEqual(self.run_script("macbook").returncode, 0)
        key = (self.home / ".ssh/switchboard_macbook").read_bytes()
        before = self.authorized("macbook")
        result = self.run_script("macbook")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.home / ".ssh/switchboard_macbook").read_bytes(), key)
        self.assertEqual(self.authorized("macbook"), before)
        self.assertIn("already has the line", result.stdout)

    def test_should_keep_other_keys_when_installing_the_line(self):
        self.seed_authorized("macbook", "ssh-ed25519 AAAAother me@laptop\n")
        self.assertEqual(self.run_script("macbook").returncode, 0)
        lines = self.authorized("macbook").splitlines()
        self.assertEqual(lines[0], "ssh-ed25519 AAAAother me@laptop")
        self.assertEqual(len(lines), 2)

    def test_should_replace_the_line_for_the_same_key_when_the_from_address_changes(self):
        self.seed_authorized("macbook", "ssh-ed25519 AAAAother me@laptop\n")
        self.assertEqual(self.run_script("macbook").returncode, 0)
        result = self.run_script("--from", "100.64.0.1", "macbook")
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = self.authorized("macbook").splitlines()
        self.assertEqual(len(lines), 2)
        ours = [line for line in lines if self.blob("macbook") in line]
        self.assertEqual(len(ours), 1)
        self.assertIn(',from="100.64.0.1" ', ours[0])

    def test_should_replace_an_unrestricted_line_for_the_key_when_installing(self):
        self.assertEqual(self.run_script("macbook").returncode, 0)
        blob = self.blob("macbook")
        self.seed_authorized("macbook", f"ssh-ed25519 {blob} plain\n")
        result = self.run_script("macbook")
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = self.authorized("macbook").splitlines()
        self.assertEqual(len(lines), 1)
        self.assertIn("command=", lines[0])

    def test_should_fail_the_check_when_the_key_gets_a_shell(self):
        self.assertEqual(self.run_script("macbook").returncode, 0)
        self.seed_authorized("macbook", f"ssh-ed25519 {self.blob('macbook')} plain\n")
        result = self.run_script("--check", "macbook")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("gets a shell", result.stderr)

    def test_should_not_touch_authorized_keys_when_only_checking(self):
        self.assertEqual(self.run_script("macbook").returncode, 0)
        self.seed_authorized("macbook", "ssh-ed25519 AAAAother me@laptop\n")
        self.log.write_text("")
        result = self.run_script("--check", "macbook")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.authorized("macbook"), "ssh-ed25519 AAAAother me@laptop\n")
        self.assertNotIn("sh -s", self.log.read_text())

    def test_should_fail_the_check_when_no_key_exists(self):
        result = self.run_script("--check", "macbook")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("no key at", result.stderr)
        self.assertFalse((self.home / ".ssh/switchboard_macbook").exists())

    def test_should_pass_the_check_with_a_note_when_no_daemon_runs_on_the_host(self):
        result = self.run_script("macbook", daemon="down")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("no daemon runs there", result.stdout)

    def test_should_read_hosts_from_the_hosts_file_when_no_host_is_given(self):
        self.hosts.write_text("macbook  # mac\n\nserver\nmacbook\nbad name\n")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("command=", self.authorized("macbook"))
        self.assertIn("command=", self.authorized("server"))
        installs = [line for line in self.log.read_text().splitlines() if line.endswith("sh -s")]
        self.assertEqual(installs, ["macbook sh -s", "server sh -s"])

    def test_should_fail_when_no_host_is_given_and_the_hosts_file_is_missing(self):
        result = self.run_script()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("no hosts file", result.stderr)

    def test_should_reject_a_bad_host_name_before_contacting_any_host(self):
        result = self.run_script("macbook", "-oProxyCommand=x")
        self.assertNotEqual(result.returncode, 0)
        result = self.run_script("macbook", "a;b")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("bad host name", result.stderr)
        self.assertEqual(self.log.read_text(), "")
        self.assertFalse((self.home / ".ssh").exists())

    def test_should_reject_a_from_address_with_quotes_or_spaces(self):
        for bad in ['1.2.3.4" x', "1.2.3.4 x", "a'b", ""]:
            result = self.run_script("--from", bad, "macbook")
            if bad == "":
                self.assertEqual(result.returncode, 0, result.stderr)
                continue
            self.assertNotEqual(result.returncode, 0, bad)
            self.assertIn("bad --from", result.stderr)

    def test_should_carry_on_to_later_hosts_and_fail_when_one_host_is_unreachable(self):
        result = self.run_script("down", "macbook")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("failed: down", result.stderr)
        self.assertIn("command=", self.authorized("macbook"))


if __name__ == "__main__":
    unittest.main()
