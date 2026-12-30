"""scripts/container-smoke.sh and the release workflow's container checks."""
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts/container-smoke.sh"
BASH = shutil.which("bash")
HOST = platform.machine().replace("AMD64", "x86_64").replace("arm64", "aarch64")

# A stand-in for docker: uname reports $FAKE_MACHINE, a conversion writes
# $FAKE_PDF into the mounted /work folder, head reads it back as the real
# image must, and every other run succeeds.
FAKE_DOCKER = r'''#!/usr/bin/env bash
set -e
[[ $1 == run ]] || exit 1
shift
work= entry=
while [[ $1 == -* ]]; do
  case $1 in
    -v) work=${2%%:*}; shift 2 ;;
    --entrypoint) entry=$2; shift 2 ;;
    *) shift ;;
  esac
done
shift  # image
case $entry in
  uname) echo "$FAKE_MACHINE" ;;
  head) [[ $* == "-c 5 /work/out.pdf" ]] && head -c 5 "$work/out.pdf" ;;
  "") if [[ $* == *"-o out.pdf"* ]]; then printf '%s' "$FAKE_PDF" > "$work/out.pdf"; fi ;;
  *anytopdf-plugin-$FAKE_BROKEN_PLUGIN) exit 1 ;;
esac
'''


@unittest.skipIf(sys.platform == "win32" or not BASH, "needs bash")
@unittest.skipUnless(HOST in ("x86_64", "aarch64"), "needs an x86_64 or aarch64 machine")
class ContainerSmokeTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="anytopdf container ")
        self.addCleanup(temporary.cleanup)
        docker = Path(temporary.name) / "docker"
        docker.write_text(FAKE_DOCKER, encoding="utf-8")
        docker.chmod(0o755)
        self.env = {**os.environ, "DOCKER": str(docker), "PYTHON": sys.executable,
                    "FAKE_MACHINE": HOST, "FAKE_PDF": "%PDF-1.7 ok", "FAKE_BROKEN_PLUGIN": "none"}

    def smoke(self, arch=HOST, **env):
        return subprocess.run([BASH, str(SCRIPT), "anytopdf:test", arch], env={**self.env, **env},
                              text=True, capture_output=True)

    def test_a_working_native_image_passes(self):
        result = self.smoke()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"runs natively on {HOST}", result.stdout)

    def test_each_problem_is_named(self):
        other = "aarch64" if HOST == "x86_64" else "x86_64"
        for env, arch, message in (({"FAKE_MACHINE": other}, HOST, f"runs as {other}, expected {HOST}"),
                                   ({"FAKE_MACHINE": other}, other, f"this machine is {HOST}"),
                                   ({"FAKE_BROKEN_PLUGIN": "faces"}, HOST, "plugin faces does not start"),
                                   ({"FAKE_PDF": ""}, HOST, "wrote no PDF"),
                                   ({"FAKE_PDF": "<html>"}, HOST, "not a PDF")):
            with self.subTest(message=message):
                result = self.smoke(arch, **env)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)

    def test_unknown_architectures_are_refused(self):
        self.assertEqual(self.smoke("armv7l").returncode, 2)


class ContainerWorkflowTests(unittest.TestCase):
    def setUp(self):
        self.release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")

    def job(self, name):
        match = re.search(rf"^  {re.escape(name)}:\n(.*?)(?=^  [\w-]+:|\Z)", self.release,
                          re.MULTILINE | re.DOTALL)
        self.assertIsNotNone(match, name)
        return match.group(1)

    def test_each_architecture_is_run_natively_before_the_push(self):
        smoke = self.job("container-smoke")
        self.assertIn("runner: ubuntu-24.04-arm\n            arch: arm64\n            machine: aarch64", smoke)
        self.assertIn("runner: ubuntu-24.04\n            arch: amd64\n            machine: x86_64", smoke)
        self.assertIn("bash scripts/container-smoke.sh anytopdf:smoke ${{ matrix.machine }}", smoke)
        self.assertNotIn("setup-qemu", smoke)
        # A Mac package job with no runner must not stop the Linux images being run.
        self.assertIn("needs.package.result != 'skipped'", smoke)
        self.assertNotIn("needs.package.result == 'success'", smoke)
        container = self.job("container")
        self.assertIn("needs: [package, publish, container-smoke]", container)
        self.assertIn("needs.container-smoke.result == 'success'", container)
        self.assertIn("platforms: linux/amd64,linux/arm64", container)

    def test_the_published_image_is_pulled_and_run_on_both_architectures(self):
        verify = self.job("container-verify")
        self.assertIn("needs: container", verify)
        self.assertIn("refs/tags/v", verify)
        for runner, machine in (("ubuntu-24.04", "x86_64"), ("ubuntu-24.04-arm", "aarch64")):
            self.assertIn(f"runner: {runner}\n            machine: {machine}", verify)
        self.assertIn('docker pull "$image"', verify)
        self.assertIn('bash scripts/container-smoke.sh "$image" ${{ matrix.machine }}', verify)


if __name__ == "__main__":
    unittest.main()
