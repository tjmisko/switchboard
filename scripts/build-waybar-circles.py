from pathlib import Path
import shlex
import subprocess

root = Path(__file__).resolve().parent.parent
output = root / "target/release/libswitchboard-waybar.so"
output.parent.mkdir(parents=True, exist_ok=True)
flags = shlex.split(subprocess.check_output(["pkg-config", "--cflags", "--libs", "gio-2.0"], text=True))
subprocess.run(["cc", "-shared", "-fPIC", "-O2", "-Wall", "-Wextra", "-Werror", str(root / "waybar/circles/module.c"), "-o", str(output), *flags, "-l:libgtk-3.so.0"], check=True)
test = root / "target/waybar-module-test"
subprocess.run(["cc", "-O2", "-Wall", "-Wextra", "-Werror", str(root / "waybar/circles/module_test.c"), "-o", str(test), *flags], check=True)
subprocess.run([str(test)], check=True)
print(output)
