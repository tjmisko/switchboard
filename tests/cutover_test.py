import importlib.util
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parent.parent / "scripts/waybar-cutover.py"
spec = importlib.util.spec_from_file_location("cutover", SCRIPT)
cutover = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cutover)


class CutoverTest(unittest.TestCase):
    def test_should_default_bin_to_the_installed_switchboard_when_imported(self):
        self.assertEqual(cutover.BIN, Path.home() / ".local/bin/switchboard")

    def fixture(self, base):
        linux = base / "linux"
        (linux / "waybar").mkdir(parents=True)
        (linux / "hypr").mkdir()
        library = base / "native.so"
        library.write_bytes(b"fixture")
        top = [{"name": "top", "modules-right": ["cffi/switchboard"], "cffi/switchboard": {
            "module_path": str(library), "ctl": "old", "on-scroll-up": "old prev", "on-scroll-down": "old next", "on-click-right": "old picker", "tooltip": True}}]
        bottom = {"name": "claude"}
        for i in range(10):
            bottom[f"custom/claude-{i}"] = {key: "old" for key in ["exec", "on-click", "on-click-right", "on-click-middle", "on-scroll-up", "on-scroll-down"]}
        (linux / "waybar/config.jsonc").write_text("// retain this comment\n" + json.dumps(top))
        (linux / "waybar/claude.jsonc").write_text(json.dumps([bottom]))
        (linux / "waybar/config.switchboard-combined.jsonc").write_text(json.dumps(top + [bottom]))
        (linux / "hypr/hyprland.lua").write_text('    hl.exec_cmd("systemctl --user restart --no-block switchboard.service")\n')
        binary = base / "switchboard"
        binary.write_bytes(b"fixture")
        runtime = base / "runtime/switchboard"
        runtime.mkdir(parents=True)
        (runtime / "display.json").write_text('{"connected":true,"mode":"circles","sessions":[]}')
        return linux, binary

    def test_prepare_apply_and_automatic_rollback_preserve_inputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            linux, binary = self.fixture(base)
            plan_dir = base / "plan"
            calls = []

            def service(*args, **kwargs):
                calls.append(args)
                return SimpleNamespace(returncode=0)

            with patch.object(cutover, "LINUX", linux), patch.object(cutover, "BIN", binary), patch.dict(cutover.os.environ, {"XDG_RUNTIME_DIR": str(base / "runtime")}):
                original = {p: p.read_bytes() for p in linux.rglob("*") if p.is_file()}
                cutover.prepare(plan_dir)
                self.assertTrue(all(p.read_bytes() == data for p, data in original.items()))
                plan = json.loads((plan_dir / "plan.json").read_text())
                plan["links"] = []
                (plan_dir / "plan.json").write_text(json.dumps(plan))
                with patch.object(cutover, "systemctl", service), patch.object(cutover, "restart_waybar", return_value=SimpleNamespace(poll=lambda: None)), patch.object(cutover.subprocess, "run", side_effect=RuntimeError("reload failed")):
                    with self.assertRaisesRegex(RuntimeError, "reload failed"):
                        cutover.apply(plan_dir)
                self.assertTrue(all(p.read_bytes() == data for p, data in original.items()))
                self.assertFalse((linux / "waybar/claude.switchboard.jsonc").exists())
                self.assertIn(("enable", "--now", "switchboard.service"), calls)
                self.assertIn(("disable", "--now", "switchboard.service", "switchboard-waybar.service"), calls)

    def test_concurrent_edit_rejects_before_any_service_operation(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            linux, binary = self.fixture(base)
            plan_dir = base / "plan"
            with patch.object(cutover, "LINUX", linux), patch.object(cutover, "BIN", binary):
                cutover.prepare(plan_dir)
                path = linux / "waybar/config.jsonc"
                path.write_text(path.read_text() + "\n")
                with patch.object(cutover, "systemctl") as service:
                    with self.assertRaisesRegex(ValueError, "changed since preparation"):
                        cutover.apply(plan_dir)
                    service.assert_not_called()


if __name__ == "__main__":
    unittest.main()
