import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parent.parent
SCRIPT = REPO / "scripts/uninstall"
CACHE = Path.home() / ".cache"
VER = "0.1.0+abc1234"
LABELS = ("com.switchboard.daemon", "com.switchboard.ui", "com.switchboard.keys", "io.github.tjmisko.switchboard")
needs_jq = unittest.skipUnless(shutil.which("jq"), "stripping hooks needs jq")


def hook(command):
    return {"type": "command", "command": command, "timeout": 2}


class UninstallTest(unittest.TestCase):
    def setUp(self):
        CACHE.mkdir(exist_ok=True)
        self._tmp = tempfile.TemporaryDirectory(dir=CACHE, prefix="switchboard-uninstall-test-")
        self.addCleanup(self._tmp.cleanup)
        self.base = Path(self._tmp.name)
        self.home = self.base / "home"
        self.home.mkdir()
        self.local = self.home / ".local"
        self.root = self.local / "share/switchboard"
        self.bindir = self.local / "bin"
        self.stubs = self.base / "stubs"
        self.stubs.mkdir()
        self.log = self.base / "calls.log"
        self.loaded = self.base / "loaded"
        self.loaded.mkdir()
        self.platform("Darwin")
        # A label is loaded while a file of its name sits in self.loaded; bootout removes it.
        self.stub("launchctl", f'''echo "launchctl $*" >> {self.log}
case $1 in
print) [ -n "$NO_GUI" ] && exit 1; [ -e "{self.loaded}/${{2##*/}}" ] ;;
bootout) [ -n "$NO_GUI" ] && exit 5; rm -f "{self.loaded}/${{2##*/}}" ;;
esac''')
        self.stub("tccutil", f'echo "tccutil $*" >> {self.log}')
        self.stub("pgrep", "exit 1")
        self.systemd(session=True, loaded=())

    def stub(self, name, body):
        path = self.stubs / name
        path.write_text("#!/bin/sh\n" + body + "\n")
        path.chmod(0o755)

    def platform(self, os_name):
        self.stub("uname", f'echo {os_name}')

    def systemd(self, session, loaded):
        cases = " ".join(f'*"LoadState --value {u}"*) echo loaded ;;' for u in loaded)
        self.stub("systemctl", f'''echo "systemctl $*" >> {self.log}
case "$*" in
*show-environment*) exit {0 if session else 1} ;;
{cases}
*LoadState*) echo not-found ;;
esac
exit 0''')

    def run_script(self, *args, script=SCRIPT, **extra):
        env = {k: v for k, v in os.environ.items() if not k.startswith(("SWITCHBOARD_", "XDG_"))}
        env.update(HOME=str(self.home), PATH=f"{self.stubs}:{os.environ['PATH']}")
        env.update(extra)
        return subprocess.run(["bash", str(script), *args], env=env, text=True, capture_output=True, cwd=self.base)

    def calls(self):
        return self.log.read_text() if self.log.exists() else ""

    def write(self, path, text=""):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def link(self, path, target):
        path.parent.mkdir(parents=True, exist_ok=True)
        os.symlink(target, path)
        return path

    # What scripts/install and install-launchd.sh leave on macOS.
    def install_darwin(self):
        rel = self.root / "releases" / VER
        for b in ("switchboard", "switchboard-hook"):
            self.write(rel / b, "#!/bin/sh\n").chmod(0o755)
        self.write(rel / "scripts/uninstall", SCRIPT.read_text()).chmod(0o755)
        self.link(self.root / "current", f"releases/{VER}")
        self.write(self.root / ".lock")
        for b in ("switchboard", "switchboard-hook"):
            self.link(self.bindir / b, self.root / "current" / b)
        for label in ("com.switchboard.daemon", "com.switchboard.ui"):
            self.write(self.home / f"Library/LaunchAgents/{label}.plist", "<plist/>")
            self.write(self.loaded / label)
        support = self.home / "Library/Application Support/switchboard"
        self.write(support / "switchboard-launch")
        self.write(support / "switchboard-launch.c")
        self.write(self.home / "Library/Caches/switchboard/live.json", "{}")
        self.write(self.home / "Library/Logs/switchboard.log", "log")
        self.write(self.home / "Library/Logs/switchboard-ui.log", "log")
        self.write(self.home / ".cache/switchboard/state.json", "{}")

    def user_data(self):
        state = self.write(self.home / ".local/state/switchboard/history.sqlite", "db")
        config = self.write(self.home / ".config/switchboard/config", "record dashboard\n")
        return state.parent, config.parent

    def settings(self, data):
        return self.write(self.home / ".claude/settings.json", json.dumps(data, indent=2) + "\n")

    def assert_gone(self, *paths):
        for p in paths:
            self.assertFalse(os.path.lexists(p), f"{p} is still there")

    def test_should_remove_every_installed_file_and_unload_the_agents_when_installed_on_macos(self):
        self.install_darwin()
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_gone(
            self.root, self.bindir / "switchboard", self.bindir / "switchboard-hook",
            self.home / "Library/LaunchAgents/com.switchboard.daemon.plist",
            self.home / "Library/LaunchAgents/com.switchboard.ui.plist",
            self.home / "Library/Application Support/switchboard",
            self.home / "Library/Caches/switchboard",
            self.home / "Library/Logs/switchboard.log", self.home / "Library/Logs/switchboard-ui.log",
            self.home / ".cache/switchboard",
        )
        uid = os.getuid()
        self.assertIn(f"launchctl bootout gui/{uid}/com.switchboard.daemon", self.calls())
        self.assertIn(f"launchctl bootout gui/{uid}/com.switchboard.ui", self.calls())
        self.assertNotIn("bootout gui/{uid}/com.switchboard.keys", self.calls())
        self.assertEqual(list(self.loaded.iterdir()), [])
        self.assertIn("switchboard is uninstalled", result.stdout)

    def test_should_keep_config_and_history_and_grants_when_not_purging(self):
        self.install_darwin()
        state, config = self.user_data()
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((state / "history.sqlite").exists())
        self.assertTrue((config / "config").exists())
        self.assertIn(f"kept: {state}", result.stdout)
        self.assertIn(f"kept: {config}", result.stdout)
        self.assertNotIn("tccutil", self.calls())

    def test_should_remove_config_history_and_privacy_grants_when_purging(self):
        self.install_darwin()
        state, config = self.user_data()
        result = self.run_script("--purge")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_gone(state, config)
        self.assertIn("tccutil reset Accessibility com.switchboard.launch", self.calls())
        self.assertIn("tccutil reset AppleEvents com.switchboard.launch", self.calls())

    def test_should_purge_the_xdg_state_and_config_dirs_when_they_are_set(self):
        state = self.write(self.base / "xdg-state/switchboard/history.sqlite").parent
        config = self.write(self.base / "xdg-config/switchboard/config").parent
        default = self.write(self.home / ".config/switchboard/config").parent
        result = self.run_script("--purge", XDG_STATE_HOME=str(self.base / "xdg-state"), XDG_CONFIG_HOME=str(self.base / "xdg-config"))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_gone(state, config)
        self.assertTrue(default.exists())

    def test_should_succeed_and_change_nothing_when_nothing_is_installed(self):
        result = self.run_script("--purge")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("nothing to remove", result.stdout)
        self.assertEqual(sorted(p.name for p in self.home.iterdir()), [])
        self.assertNotIn("bootout", self.calls())
        # Grants outlive a launcher deleted by hand.
        self.assertIn("tccutil reset Accessibility com.switchboard.launch", self.calls())

    def test_should_report_nothing_to_remove_when_run_a_second_time(self):
        self.install_darwin()
        self.assertEqual(self.run_script().returncode, 0)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("nothing to remove", result.stdout)

    def test_should_refuse_and_remove_nothing_when_the_share_dir_is_not_a_switchboard_install(self):
        self.install_darwin()
        shutil.rmtree(self.root)
        self.write(self.root / "notes.txt", "mine")
        result = self.run_script()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not look like a switchboard install", result.stderr)
        self.assertTrue((self.root / "notes.txt").exists())
        self.assertTrue((self.home / "Library/LaunchAgents/com.switchboard.daemon.plist").exists())
        self.assertTrue((self.home / "Library/Caches/switchboard/live.json").exists())
        self.assertNotIn("bootout", self.calls())

    def test_should_refuse_when_the_share_path_is_a_file(self):
        self.write(self.root, "file")
        result = self.run_script()
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(self.root.is_file())

    def test_should_remove_an_empty_share_dir(self):
        self.root.mkdir(parents=True)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_gone(self.root)

    def test_should_reject_a_prefix_with_shell_metacharacters(self):
        result = self.run_script("--prefix", "/tmp/x;rm -rf ~")
        self.assertEqual(result.returncode, 2)
        self.assertIn("bad --prefix", result.stderr)

    def test_should_reject_the_root_directory_as_prefix(self):
        result = self.run_script("--prefix", "/")
        self.assertEqual(result.returncode, 2)

    def test_should_remove_only_the_given_prefix_when_one_is_passed(self):
        self.install_darwin()
        other = self.base / "opt"
        self.write(other / "share/switchboard/releases" / VER / "switchboard")
        self.link(other / "bin/switchboard", other / "share/switchboard/current/switchboard")
        result = self.run_script("--prefix", str(other))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_gone(other / "share/switchboard", other / "bin/switchboard")
        self.assertTrue(self.root.exists())
        self.assertTrue(os.path.lexists(self.bindir / "switchboard"))

    def test_should_remove_dangling_links_and_the_legacy_ctl_link_when_the_release_is_already_gone(self):
        self.link(self.bindir / "switchboard", self.root / "current/switchboard")
        self.link(self.bindir / "switchboard-ctl", self.root / "current/switchboard-ctl")
        pi = self.link(self.home / ".pi/agent/extensions/switchboard.ts", self.root / "current/switchboard.ts")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_gone(self.bindir / "switchboard", self.bindir / "switchboard-ctl", pi)

    def test_should_remove_the_legacy_launch_agent_when_an_old_install_left_it(self):
        plist = self.write(self.home / "Library/LaunchAgents/io.github.tjmisko.switchboard.plist")
        self.write(self.loaded / "io.github.tjmisko.switchboard")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_gone(plist)
        self.assertIn(f"bootout gui/{os.getuid()}/io.github.tjmisko.switchboard", self.calls())

    def test_should_leave_unrelated_launch_agents_and_bin_files_alone(self):
        self.install_darwin()
        other = self.write(self.home / "Library/LaunchAgents/com.example.agent.plist", "<plist/>")
        mine = self.write(self.bindir / "switchboard-dashboard", "#!/bin/sh\n")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(other.exists())
        self.assertTrue(mine.exists())

    def test_should_warn_and_keep_a_bin_switchboard_that_is_a_regular_file(self):
        binary = self.write(self.bindir / "switchboard", "#!/bin/sh\n")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(binary.exists())
        self.assertIn("is a file, not an installed link", result.stderr)

    def test_should_keep_a_bin_link_that_points_at_something_else(self):
        link = self.link(self.bindir / "switchboard", "/usr/bin/true")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(os.path.lexists(link))
        self.assertIn("not a switchboard binary", result.stderr)

    def test_should_keep_a_pi_extension_that_is_a_regular_file(self):
        ext = self.write(self.home / ".pi/agent/extensions/switchboard.ts", "// mine")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(ext.exists())

    def test_should_remove_files_and_warn_when_launchctl_has_no_gui_session(self):
        self.install_darwin()
        result = self.run_script(NO_GUI="1")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_gone(self.root, self.home / "Library/LaunchAgents/com.switchboard.daemon.plist")

    def test_should_change_nothing_when_dry_run(self):
        self.install_darwin()
        state, _ = self.user_data()
        settings = self.settings({"hooks": {"Stop": [{"hooks": [hook("switchboard-hook claude RunEnd")]}]}})
        before = settings.read_text()
        result = self.run_script("--dry-run", "--purge")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"would remove: {self.root}", result.stdout)
        self.assertIn(f"would remove: {state}", result.stdout)
        self.assertIn("would: launchctl bootout", result.stdout)
        self.assertIn("would: tccutil reset Accessibility", result.stdout)
        self.assertTrue(self.root.exists())
        self.assertTrue(state.exists())
        self.assertEqual(settings.read_text(), before)
        self.assertNotIn("bootout", self.calls())
        self.assertNotIn("tccutil", self.calls())
        self.assertEqual(len(list(self.loaded.iterdir())), 2)

    def test_should_remove_itself_when_run_from_the_installed_release(self):
        self.install_darwin()
        installed = self.root / "current/scripts/uninstall"
        result = self.run_script(script=installed)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_gone(self.root)
        self.assertIn("switchboard is uninstalled", result.stdout)

    def test_should_warn_when_a_process_still_runs_from_the_prefix(self):
        self.install_darwin()
        self.stub("pgrep", "echo 4242")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("still running from the removed install, kill these: 4242", result.stderr)

    def test_should_note_but_not_remove_dirs_named_by_environment_overrides(self):
        custom = self.write(self.base / "custom-state/history.sqlite").parent
        result = self.run_script("--purge", SWITCHBOARD_STATE_DIR=str(custom))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(custom.exists())
        self.assertIn(f"SWITCHBOARD_STATE_DIR is set to {custom}", result.stdout)

    def test_should_reject_an_unknown_flag(self):
        result = self.run_script("--force")
        self.assertEqual(result.returncode, 2)
        self.assertIn("unknown flag: --force", result.stderr)

    # Linux

    def install_linux(self):
        self.platform("Linux")
        self.write(self.root / "releases" / VER / "switchboard")
        self.link(self.root / "current", f"releases/{VER}")
        self.link(self.bindir / "switchboard", self.root / "current/switchboard")
        self.write(self.local / "share/systemd/user/switchboard.service", "[Unit]\n")
        self.link(self.home / ".config/systemd/user/default.target.wants/switchboard.service", self.local / "share/systemd/user/switchboard.service")
        self.write(self.home / ".cache/switchboard/install.x/junk")

    def test_should_stop_and_disable_the_unit_and_remove_it_when_installed_on_linux(self):
        self.install_linux()
        self.systemd(session=True, loaded=("switchboard.service",))
        runtime = self.write(self.base / "run/switchboard/live.json").parent
        result = self.run_script(XDG_RUNTIME_DIR=str(self.base / "run"))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("systemctl --user disable --now switchboard.service", self.calls())
        self.assertNotIn("disable --now switchboard-waybar.service", self.calls())
        self.assertIn("systemctl --user daemon-reload", self.calls())
        self.assert_gone(
            self.root, self.bindir / "switchboard", runtime, self.home / ".cache/switchboard",
            self.local / "share/systemd/user/switchboard.service",
            self.home / ".config/systemd/user/default.target.wants/switchboard.service",
        )
        self.assertNotIn("launchctl", self.calls())

    def test_should_remove_the_retired_waybar_unit_and_library_on_linux(self):
        self.install_linux()
        self.systemd(session=True, loaded=("switchboard.service", "switchboard-waybar.service"))
        unit = self.write(self.home / ".config/systemd/user/switchboard-waybar.service")
        lib = self.write(self.local / "lib/switchboard/libswitchboard-waybar.so").parent
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("disable --now switchboard-waybar.service", self.calls())
        self.assert_gone(unit, lib)

    def test_should_remove_files_and_warn_when_there_is_no_systemd_user_session(self):
        self.install_linux()
        self.systemd(session=False, loaded=())
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("no systemd user session", result.stderr)
        self.assertNotIn("disable", self.calls())
        self.assertNotIn("daemon-reload", self.calls())
        self.assert_gone(self.root, self.home / ".config/systemd/user/default.target.wants/switchboard.service")

    def test_should_not_reload_systemd_when_no_unit_was_removed(self):
        self.platform("Linux")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("daemon-reload", self.calls())
        self.assertIn("nothing to remove", result.stdout)

    def test_should_not_reset_grants_on_linux_when_purging(self):
        self.install_linux()
        result = self.run_script("--purge")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("tccutil", self.calls())

    # Hooks

    @needs_jq
    def test_should_strip_only_switchboard_hooks_and_keep_the_rest_of_the_settings(self):
        settings = self.settings({
            "model": "opus",
            "statusLine": {"type": "command", "command": "~/.claude/status"},
            "hooks": {
                "Stop": [
                    {"hooks": [hook(f"{self.bindir}/switchboard-hook claude RunEnd"), hook("notify-send done")]},
                    {"hooks": [hook("switchboard-ctl hook stop")]},
                ],
                "SessionStart": [{"hooks": [hook(f'"{self.bindir}/switchboard-hook" claude SessionStart')]}],
                "PreToolUse": [{"matcher": "Bash", "hooks": [hook("my-switchboard-hooker"), hook("guard.sh")]}],
                "Notification": [],
            },
        })
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(settings.read_text()), {
            "model": "opus",
            "statusLine": {"type": "command", "command": "~/.claude/status"},
            "hooks": {
                "Stop": [{"hooks": [hook("notify-send done")]}],
                "PreToolUse": [{"matcher": "Bash", "hooks": [hook("my-switchboard-hooker"), hook("guard.sh")]}],
                "Notification": [],
            },
        })
        self.assertIn(f"stripped switchboard hooks from: {settings}", result.stdout)

    @needs_jq
    def test_should_drop_the_hooks_key_when_only_switchboard_hooks_were_installed(self):
        events = json.loads((REPO / "examples/claude-hooks.json").read_text())
        settings = self.settings({"model": "opus", **events})
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(settings.read_text()), {"model": "opus"})

    @needs_jq
    def test_should_strip_codex_hooks_when_installed_from_the_example(self):
        path = self.write(self.home / ".codex/hooks.json", (REPO / "examples/codex-hooks.json").read_text())
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(path.read_text()), {})

    @needs_jq
    def test_should_leave_the_file_byte_for_byte_when_only_a_non_hook_field_mentions_switchboard_hook(self):
        text = '{"note":  "see switchboard-hook docs",\n "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "true"}]}]}}\n'
        settings = self.write(self.home / ".claude/settings.json", text)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(settings.read_text(), text)
        self.assertIn("nothing to remove", result.stdout)

    @needs_jq
    def test_should_warn_and_keep_a_settings_file_that_is_not_json(self):
        text = "{ not json switchboard-hook"
        settings = self.write(self.home / ".claude/settings.json", text)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(settings.read_text(), text)
        self.assertIn("cannot parse", result.stderr)

    @needs_jq
    def test_should_leave_settings_without_a_hooks_object_unchanged(self):
        text = '{"hooks": "switchboard-hook"}\n'
        settings = self.write(self.home / ".claude/settings.json", text)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(settings.read_text(), text)

    def test_should_warn_with_line_numbers_and_not_edit_when_wezterm_loads_switchboard_lua_unguarded(self):
        text = "local wezterm = require 'wezterm'\nlocal switchboard = dofile('x/switchboard.lua')\nswitchboard.setup { bin = 'x' }\nreturn {}\n"
        lua = self.write(self.home / ".wezterm.lua", text)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"WezTerm will fail to load {lua}", result.stderr)
        self.assertIn("    2:local switchboard = dofile('x/switchboard.lua')", result.stderr)
        self.assertIn("    3:switchboard.setup { bin = 'x' }", result.stderr)
        self.assertEqual(lua.read_text(), text)

    def test_should_only_note_when_wezterm_loads_switchboard_lua_through_pcall(self):
        text = "local ok, switchboard = pcall(dofile, 'x/switchboard.lua')\n"
        lua = self.write(self.home / ".config/wezterm/wezterm.lua", text)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"note: {lua} loads switchboard.lua through pcall", result.stdout)
        self.assertNotIn("WezTerm will fail", result.stderr)
        self.assertEqual(lua.read_text(), text)

    def test_should_find_switchboard_lua_in_a_split_wezterm_config_with_spaces_in_the_path(self):
        lua = self.write(self.home / ".config/wezterm/my modules/title.lua", "local switchboard = dofile('x/switchboard.lua')\n")
        self.write(self.home / ".config/wezterm/wezterm.lua", "return {}\n")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"WezTerm will fail to load {lua}", result.stderr)

    def test_should_say_nothing_about_wezterm_when_the_config_does_not_mention_switchboard(self):
        self.write(self.home / ".config/wezterm/wezterm.lua", "return {}\n")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("WezTerm", result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
