import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parent.parent
SCRIPT = REPO / "scripts/install-hooks.sh"
CACHE = Path.home() / ".cache"


class InstallHooksTest(unittest.TestCase):
    def setUp(self):
        CACHE.mkdir(exist_ok=True)
        self._tmp = tempfile.TemporaryDirectory(dir=CACHE, prefix="switchboard-hooks-test-")
        self.addCleanup(self._tmp.cleanup)
        self.base = Path(self._tmp.name)
        self.home = self.base / "home"
        (self.home / ".local/bin").mkdir(parents=True)
        (self.home / ".config").mkdir()
        self.hook = self.home / ".local/bin/switchboard-hook"

    def install_hook(self):
        self.hook.write_text("#!/bin/sh\n")
        self.hook.chmod(0o755)

    def release(self):
        current = self.home / ".local/share/switchboard/current"
        current.mkdir(parents=True)
        (current / "switchboard.ts").write_text("// ext\n")
        (current / "switchboard.lua").write_text("-- lua\n")

    def run_script(self, *args, **extra):
        env = {k: v for k, v in os.environ.items() if k not in ("SWITCHBOARD_HOOK", "SWITCHBOARD_BIN")}
        env.update(HOME=str(self.home), XDG_CONFIG_HOME=str(self.home / ".config"), **extra)
        return subprocess.run([str(SCRIPT), *args], env=env, text=True, capture_output=True)

    def settings(self, data=None):
        path = self.base / "settings.json"
        path.write_text(json.dumps(data if data is not None else {}))
        return path

    def commands(self, path):
        data = json.loads(path.read_text())
        return [h["command"] for entries in data["hooks"].values() for e in entries for h in e["hooks"]]

    def test_should_write_the_installed_hook_path_and_a_backup_when_installing_claude_hooks(self):
        self.install_hook()
        target = self.settings()
        result = self.run_script("claude", str(target))
        self.assertEqual(result.returncode, 0, result.stderr)
        commands = self.commands(target)
        self.assertIn(f"{self.hook} claude SessionStart", commands)
        self.assertTrue(all(c.startswith(f"{self.hook} claude ") for c in commands))
        self.assertTrue(Path(f"{target}.pre-switchboard-hooks").exists())

    def test_should_use_switchboard_hook_when_the_override_is_set(self):
        other = self.base / "other-hook"
        other.write_text("#!/bin/sh\n")
        other.chmod(0o755)
        target = self.settings()
        result = self.run_script("claude", str(target), SWITCHBOARD_HOOK=str(other))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(all(c.startswith(f"{other} claude ") for c in self.commands(target)))

    def test_should_exit_1_and_leave_settings_untouched_when_the_hook_is_missing(self):
        target = self.settings({"x": 1})
        result = self.run_script("claude", str(target))
        self.assertEqual(result.returncode, 1)
        self.assertIn(str(self.hook), result.stderr)
        self.assertEqual(json.loads(target.read_text()), {"x": 1})
        self.assertFalse(Path(f"{target}.pre-switchboard-hooks").exists())

    def test_should_replace_an_old_switchboard_entry_and_keep_a_foreign_hook_when_installing(self):
        self.install_hook()
        old = "/x/target/release/switchboard-hook claude SessionStart"
        foreign = "echo hi"
        target = self.settings({"hooks": {"SessionStart": [
            {"hooks": [{"type": "command", "command": old}]},
            {"hooks": [{"type": "command", "command": foreign}]},
        ]}})
        result = self.run_script("claude", str(target))
        self.assertEqual(result.returncode, 0, result.stderr)
        commands = self.commands(target)
        self.assertNotIn(old, commands)
        self.assertIn(foreign, commands)
        self.assertIn(f"{self.hook} claude SessionStart", commands)

    def test_should_print_the_installed_paths_when_the_provider_is_wezterm(self):
        result = self.run_script("wezterm")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"pcall(dofile, '{self.home}/.local/share/switchboard/current/switchboard.lua')", result.stdout)
        self.assertIn(f"bin = '{self.home}/.local/bin/switchboard'", result.stdout)
        self.assertNotIn("target/release", result.stdout)
        self.assertNotIn(str(REPO), result.stdout)

    @unittest.skipUnless(shutil.which("lua") or shutil.which("luajit"), "needs lua")
    def test_should_keep_the_wezterm_config_loading_with_titles_unchanged_when_switchboard_lua_is_gone(self):
        result = self.run_script("wezterm")
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = [l for l in result.stdout.splitlines() if l.startswith(("local ", "if "))]
        self.assertEqual(len(lines), 2, result.stdout)
        config = self.base / "wezterm.lua"
        config.write_text("\n".join(lines) + "\nio.write(switchboard.format_window_title('project', { window_id = 1 }))\n")
        lua = shutil.which("lua") or shutil.which("luajit")
        run = subprocess.run([lua, str(config)], text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(run.stdout, "project")

    def test_should_link_the_extension_through_current_when_the_provider_is_pi(self):
        self.install_hook()
        self.release()
        ext = self.base / "ext"
        ext.mkdir()
        result = self.run_script("pi", str(ext))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(os.readlink(ext / "switchboard.ts"), f"{self.home}/.local/share/switchboard/current/switchboard.ts")

    def test_should_use_the_prefix_for_every_installed_path_when_switchboard_prefix_is_set(self):
        prefix = self.base / "opt"
        (prefix / "bin").mkdir(parents=True)
        hook = prefix / "bin/switchboard-hook"
        hook.write_text("#!/bin/sh\n")
        hook.chmod(0o755)
        current = prefix / "share/switchboard/current"
        current.mkdir(parents=True)
        (current / "switchboard.ts").write_text("// ext\n")
        ext = self.base / "ext"
        ext.mkdir()
        result = self.run_script("pi", str(ext), SWITCHBOARD_PREFIX=str(prefix))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(os.readlink(ext / "switchboard.ts"), f"{current}/switchboard.ts")
        target = self.settings()
        result = self.run_script("claude", str(target), SWITCHBOARD_PREFIX=str(prefix))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(all(c.startswith(f"{hook} claude ") for c in self.commands(target)))
        result = self.run_script("wezterm", SWITCHBOARD_PREFIX=str(prefix))
        self.assertIn(f"pcall(dofile, '{current}/switchboard.lua')", result.stdout)
        self.assertIn(f"bin = '{prefix}/bin/switchboard'", result.stdout)

    def test_should_exit_1_and_create_no_link_when_pi_has_no_release(self):
        self.install_hook()
        ext = self.base / "ext"
        ext.mkdir()
        result = self.run_script("pi", str(ext))
        self.assertEqual(result.returncode, 1)
        self.assertIn("switchboard.ts", result.stderr)
        self.assertFalse(os.path.lexists(ext / "switchboard.ts"))

    def test_should_exit_2_when_the_provider_is_unknown_or_empty(self):
        self.install_hook()
        for provider in ("nope", ""):
            with self.subTest(provider=provider):
                result = self.run_script(provider)
                self.assertEqual(result.returncode, 2)
                self.assertIn("usage", result.stderr)

    def test_should_not_name_target_release_or_a_home_path_in_any_consumer_file(self):
        files = ["integrations/pi/switchboard.ts", "scripts/install-hooks.sh", "scripts/waybar-actions.py","examples/switchboard.service"]
        for name in files:
            text = (REPO / name).read_text()
            with self.subTest(file=name):
                self.assertNotIn("target/release", text)
                self.assertNotIn("/home/", text)


if __name__ == "__main__":
    unittest.main()
