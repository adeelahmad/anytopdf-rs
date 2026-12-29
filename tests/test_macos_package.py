"""scripts/check-macos-package.sh, with stand-ins for macOS's developer tools."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts/check-macos-package.sh"
BASH = shutil.which("bash")
NAME = "anytopdf-1.2.3-aarch64-apple-darwin"

# Each stand-in reads the binary's fake properties from $FAKE_PROPS/<name>.props.
PROPS = 'props="$FAKE_PROPS/$(basename "${@: -1}").props"\n'
TOOLS = {
    "lipo": PROPS + 'grep "^archs=" "$props" | cut -d= -f2\n',
    "codesign": PROPS + 'grep -q "^signed=yes" "$props"\n',
    "otool": PROPS + 'echo "${@: -1}:"; grep "^lib=" "$props" | cut -d= -f2 | sed "s/^/\\t/; s/$/ (compatibility version 1.0.0)/"\n',
    "vtool": PROPS + 'echo "Load command 9"; echo "      cmd LC_BUILD_VERSION"; '
             'echo "    minos $(grep "^minos=" "$props" | cut -d= -f2)"\n',
    "shasum": 'exec sha256sum -c "${@: -1}"\n',
}
GOOD = {"archs": "arm64", "signed": "yes", "minos": "11.0",
        "lib": ["/usr/lib/libSystem.B.dylib", "/System/Library/Frameworks/Security.framework/Versions/A/Security"]}


@unittest.skipIf(sys.platform == "win32", "the check runs only on macOS runners")
@unittest.skipUnless(BASH and shutil.which("sha256sum"), "needs bash and sha256sum")
class MacosPackageCheckTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="anytopdf macos ")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        tools = self.root / "tools"
        tools.mkdir()
        for name, body in TOOLS.items():
            path = tools / name
            path.write_text("#!/usr/bin/env bash\nset -e\n" + body, encoding="utf-8")
            path.chmod(0o755)
        self.props = self.root / "props"
        self.env = {**os.environ, "PATH": f"{tools}{os.pathsep}{os.environ['PATH']}",
                    "FAKE_PROPS": str(self.props)}

    def package(self, **plugin):
        folder = self.root / "build" / NAME
        (folder / "plugins").mkdir(parents=True)
        self.props.mkdir(exist_ok=True)
        for relative, props in (("anytopdf", GOOD), ("plugins/anytopdf-plugin-faces", {**GOOD, **plugin})):
            binary = folder / relative
            binary.write_text("#!/bin/sh\n", encoding="utf-8")
            binary.chmod(0o755)
            lines = [f"{key}={value}" for key, value in props.items() if key != "lib"]
            lines += [f"lib={library}" for library in props["lib"]]
            (self.props / (binary.name + ".props")).write_text("\n".join(lines) + "\n")
        archive = self.root / f"{NAME}.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(folder, arcname=NAME)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        (self.root / f"{NAME}.tar.gz.sha256").write_text(f"{digest}  {archive.name}\n")
        return archive

    def check(self, archive, *arguments):
        return subprocess.run([BASH, str(SCRIPT), str(archive), *arguments], env=self.env,
                              text=True, capture_output=True)

    def test_a_good_package_passes(self):
        result = self.check(self.package())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("ok: plugins/anytopdf-plugin-faces (arm64, signed", result.stdout)
        self.assertIn("ok: anytopdf", result.stdout)

    def test_each_problem_is_named(self):
        for props, message in (({"archs": "x86_64"}, "built for 'x86_64', not arm64"),
                               ({"archs": "x86_64 arm64"}, "not arm64"),
                               ({"signed": "no"}, "no valid code signature"),
                               ({"lib": ["/opt/homebrew/lib/libonnxruntime.dylib"]}, "a user's Mac may not have"),
                               ({"lib": ["@rpath/libmissing.dylib"]}, "does not include"),
                               ({"minos": "14.0"}, "needs macOS 14.0, newer than 11.0")):
            with self.subTest(props=props):
                shutil.rmtree(self.root / "build", ignore_errors=True)
                result = self.check(self.package(**props))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("anytopdf-plugin-faces", result.stderr)
                self.assertIn(message, result.stderr)

    def test_a_corrupt_archive_fails_its_checksum(self):
        archive = self.package()
        with archive.open("ab") as stream:
            stream.write(b"x")
        self.assertNotEqual(self.check(archive).returncode, 0)

    def test_run_refuses_anything_but_apple_silicon(self):
        if subprocess.run(["uname", "-m"], capture_output=True, text=True).stdout.strip() == "arm64":
            self.skipTest("this machine is arm64")
        result = self.check(self.package(), "--run")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("--run needs Apple Silicon", result.stderr)

    def test_other_archives_are_refused(self):
        other = self.root / "anytopdf-1.2.3-x86_64-apple-darwin.tar.gz"
        other.write_bytes(b"")
        result = self.check(other)
        self.assertEqual(result.returncode, 1)
        self.assertIn("not an aarch64-apple-darwin archive", result.stderr)


if __name__ == "__main__":
    unittest.main()
