import ctypes
import ctypes.util
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parent.parent
EXAMPLES = REPO / "examples"
DOC = REPO / "docs/keybindings.md"
CACHE = Path.home() / ".cache"
EXAMPLE_NAMES = ("hyprland.lua", "sway.conf", "i3.conf", "sxhkdrc")
MODIFIERS = {
    "$mod", "mod1", "mod2", "mod3", "mod4", "mod5", "shift", "control", "ctrl",
    "super", "alt", "hyper", "meta", "mode_switch", "lock",
}


def body(name):
    lines = (EXAMPLES / name).read_text().splitlines()
    while lines and lines[0].startswith(("#", "--")):
        lines.pop(0)
    return "\n".join(lines).strip() + "\n"


def keysym_lookup():
    path = ctypes.util.find_library("xkbcommon")
    if not path:
        return None
    lookup = ctypes.CDLL(path).xkb_keysym_from_name
    lookup.argtypes = [ctypes.c_char_p, ctypes.c_int]
    return lambda name: lookup(name.encode(), 0) != 0


def bindsym_keys(text):
    keys = []
    for line in text.splitlines():
        match = re.match(r"\s*bindsym\s+(\S+)", line)
        if match:
            keys += [k for k in match.group(1).split("+") if k.lower() not in MODIFIERS]
    return keys


def sxhkd_keys(text):
    keys = []
    for line in text.splitlines():
        if not line.strip() or line.startswith(("#", " ", "\t")):
            continue
        for part in line.split("+"):
            part = part.strip()
            if part.lower() in MODIFIERS:
                continue
            choices = re.fullmatch(r"\{(.*)\}", part)
            keys += [c.strip() for c in choices.group(1).split(",")] if choices else [part]
    return keys


class KeybindingsTest(unittest.TestCase):
    def setUp(self):
        CACHE.mkdir(exist_ok=True)
        self._tmp = tempfile.TemporaryDirectory(dir=CACHE, prefix="switchboard-keybindings-test-")
        self.addCleanup(self._tmp.cleanup)
        self.tmp = Path(self._tmp.name)

    def write(self, name, text):
        path = self.tmp / name
        path.write_text(text)
        return path

    def check(self, *args, env=None):
        return subprocess.run(args, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30, env=env)

    def sway(self, config):
        runtime = self.tmp / "runtime"
        runtime.mkdir(mode=0o700, exist_ok=True)
        env = dict(os.environ, WLR_BACKENDS="headless", WLR_RENDERER="pixman",
                   WLR_LIBINPUT_NO_DEVICES="1", XDG_RUNTIME_DIR=str(runtime))
        return self.check("sway", "-C", "-c", str(config), env=env)

    def test_should_show_each_example_verbatim_when_the_doc_cites_it(self):
        doc = DOC.read_text()
        for name in EXAMPLE_NAMES:
            with self.subTest(name):
                self.assertIn(f"`examples/{name}`", doc)
                self.assertIn(body(name), doc)

    def test_should_bind_next_prev_and_attention_in_every_example(self):
        for name in EXAMPLE_NAMES:
            text = (EXAMPLES / name).read_text()
            for command in ("next", "prev", "attention"):
                with self.subTest(name=name, command=command):
                    self.assertRegex(text, rf"switchboard \{{?[a-z,]*\b{command}\b")

    def test_should_name_only_real_keysyms_when_binding_on_sway_i3_and_sxhkd(self):
        known = keysym_lookup()
        if not known:
            self.skipTest("libxkbcommon not found")
        found = {
            "sway.conf": bindsym_keys(body("sway.conf")),
            "i3.conf": bindsym_keys(body("i3.conf")),
            "sxhkdrc": sxhkd_keys(body("sxhkdrc")),
        }
        for name, keys in found.items():
            with self.subTest(name):
                self.assertEqual(len(keys), 3, keys)
                self.assertEqual([k for k in keys if not known(k)], [])

    def test_should_reject_unknown_keysyms_when_checking_bindings(self):
        known = keysym_lookup()
        if not known:
            self.skipTest("libxkbcommon not found")
        self.assertFalse(known("Bogus"))
        self.assertEqual(bindsym_keys("bindsym $mod+Mod1+Bogus exec x"), ["Bogus"])
        self.assertEqual(sxhkd_keys("super + alt + {Bogus,Left}\n    x"), ["Bogus", "Left"])

    @unittest.skipUnless(shutil.which("Hyprland"), "Hyprland not installed")
    def test_should_load_the_hyprland_example_when_hyprland_verifies_it(self):
        result = self.check("Hyprland", "--verify-config", "-c", str(EXAMPLES / "hyprland.lua"))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        bad = self.write("bad.lua", 'hl.bind("SUPER + BOGUSKEY", hl.dsp.exec_cmd("x"))\n')
        result = self.check("Hyprland", "--verify-config", "-c", str(bad))
        self.assertNotEqual(result.returncode, 0, "Hyprland accepted an unknown key")

    @unittest.skipUnless(shutil.which("i3"), "i3 not installed")
    def test_should_load_the_i3_example_when_i3_checks_it(self):
        good = self.write("i3.conf", "set $mod Mod4\n" + body("i3.conf"))
        result = self.check("i3", "-C", "-c", str(good))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        bad = self.write("bad.conf", "set $mod Mod4\nbindsym $mod+a notacommand\nnotakeyword\n")
        self.assertNotEqual(self.check("i3", "-C", "-c", str(bad)).returncode, 0)

    @unittest.skipUnless(shutil.which("sway"), "sway not installed")
    def test_should_load_the_sway_example_when_sway_checks_it(self):
        good = self.write("sway.conf", "set $mod Mod4\n" + body("sway.conf"))
        result = self.sway(good)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        bad = self.write("bad.conf", "set $mod Mod4\nnotakeyword\n")
        self.assertNotEqual(self.sway(bad).returncode, 0)


if __name__ == "__main__":
    unittest.main()
