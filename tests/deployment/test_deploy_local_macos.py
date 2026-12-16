"""Run the full deploy entry point with synthetic bundles and command substitutes."""

import hashlib
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[2] / "scripts/deploy-local-macos.sh"
STUBS = r'''
node() { :; }
lipo() { :; }
sysctl() { printf '1\n'; }
git() {
  case "$1" in
    branch) printf 'fixture\n';;
    rev-parse) printf 'fixture-sha\n';;
    status) :;;
    *) return 99;;
  esac
}
ditto() { /bin/cp -R "$1" "$2"; }
mv() {
  if [[ "$CASE" == build_info_failure && "$1" == */.localmux-export.*/build-info.txt ]]; then
    return 56
  fi
  if [[ "$CASE" == rollback_failure && "$1" == */previous.app && "$2" == "$DEST" ]]; then
    return 57
  fi
  /bin/mv "$@" || return
  if [[ "$CASE" == term_after_replace && "$1" == */.localmux-deploy.*/LocalAiMux.app && "$2" == "$DEST" ]]; then
    kill -TERM "$$"
  fi
}
codesign() {
  printf 'codesign %s\n' "$1" >> trace
  if [[ "$1" == --verify && "$CASE" == bad_signature ]]; then return 55; fi
  return 0
}
pgrep() { [[ -e running ]]; }
open() {
  local version
  version="$(cat "$1/Contents/MacOS/fixture")" || return
  printf 'open %s\n' "$version" >> trace
  if [[ "$version" == new && ( "$CASE" == open_failure || "$CASE" == rollback_failure ) ]]; then
    return 22
  fi
  printf '%s\n' "$version" > running
}
osascript() { rm -f running; }
sleep() { :; }
launchctl() {
  printf '%s\n' "$1" >> trace
  case "$1" in
    print)
      [[ -f loaded ]] || return 44
      if [[ "$CASE" == arguments_only ]]; then
        printf '\targuments = {\n\t\t%s\n\t}\n' "$(cat loaded)"
      else
        printf '\tprogram = %s\n' "$(cat loaded)"
      fi
      ;;
    bootout)
      if [[ "$CASE" == bootout_failure ]]; then return 43; fi
      rm loaded
      if [[ "$CASE" == term_after_bootout ]]; then kill -TERM "$$"; fi
      ;;
    bootstrap)
      if [[ "$CASE" == recovery_failure ]]; then return 42; fi
      if [[ "$CASE" == bootstrap_failure && ! -e bootstrap_attempted ]]; then
        touch bootstrap_attempted
        return 42
      fi
      printf '%s\n' "$DEST/Contents/MacOS/fixture" > loaded
      ;;
    *) return 99;;
  esac
}
'''


class Fixture:
    def __init__(self, root, *, plist_path="target", loaded_path="target", signed=False):
        self.root = root
        self.home = root / "home"
        self.dest = self.home / "Applications/LocalAiMux.app"
        self.installed = self.dest / "Contents/MacOS/fixture"
        self.source = root / "target/release/bundle/macos/LocalAiMux.app"
        self.archive = root / "dist/localmux/LocalAiMux.app/Contents/MacOS/fixture"
        self.build_info = root / "dist/localmux/build-info.txt"
        self.loaded = root / "loaded"
        self.running = root / "running"

        scripts = root / "scripts"
        scripts.mkdir()
        shutil.copyfile(SCRIPT, scripts / SCRIPT.name)
        (scripts / "package-macos.sh").write_text("exit 0\n")
        (root / "stubs.sh").write_text(STUBS)
        self.write_bundle(self.dest, "old")
        self.write_bundle(self.source, "new")
        self.archive.parent.mkdir(parents=True)
        self.archive.write_text("old")
        self.old_record = "binary_sha256=" + hashlib.sha256(b"old").hexdigest() + "\n"
        self.build_info.write_text(self.old_record)
        if signed:
            signature = self.source / "Contents/_CodeSignature/CodeResources"
            signature.parent.mkdir()
            signature.touch()
        if plist_path is not None:
            plist = self.home / "Library/LaunchAgents/LocalAiMux.plist"
            plist.parent.mkdir(parents=True)
            plist.write_bytes(plistlib.dumps({"ProgramArguments": [self.path(plist_path)]}))
        if loaded_path is not None:
            self.loaded.write_text(self.path(loaded_path))

    def path(self, target):
        return str(self.installed) if target == "target" else "/fixture/another.app/fixture"

    @staticmethod
    def write_bundle(bundle, version):
        executable = bundle / "Contents/MacOS/fixture"
        executable.parent.mkdir(parents=True)
        executable.write_text(version)
        (bundle / "Contents/Info.plist").write_bytes(
            plistlib.dumps({"CFBundleExecutable": "fixture", "CFBundleIdentifier": "fixture"})
        )

    def run(self, case):
        (self.root / "trace").write_text("")
        return subprocess.run(
            ["/bin/bash", str(self.root / "scripts" / SCRIPT.name)],
            cwd=self.root,
            env={
                "HOME": str(self.home),
                "DEST": str(self.dest),
                "CASE": case,
                "PATH": "/usr/bin:/bin",
                "BASH_ENV": str(self.root / "stubs.sh"),
            },
            capture_output=True,
            text=True,
            timeout=10,
        )

    def trace(self):
        return (self.root / "trace").read_text().splitlines()

    def stages(self):
        return list(self.dest.parent.glob(".localmux-deploy.*"))


class DeployRecoveryTests(unittest.TestCase):
    def fixture(self, **kwargs):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        return Fixture(Path(directory.name), **kwargs)

    def assert_outcome(self, result, code, fields):
        output = result.stdout + result.stderr
        self.assertEqual(result.returncode, code, output)
        for field in fields:
            self.assertIn(field, output)

    def assert_published(self, fixture):
        self.assertEqual(fixture.installed.read_text(), "new")
        self.assertEqual(fixture.archive.read_bytes(), fixture.installed.read_bytes())
        digest = hashlib.sha256(fixture.installed.read_bytes()).hexdigest()
        self.assertIn(f"binary_sha256={digest}\n", fixture.build_info.read_text())
        self.assertEqual(fixture.running.read_text().strip(), "new")

    def test_signed_and_unsigned_bundles(self):
        for signed in (False, True):
            with self.subTest(signed=signed):
                f = self.fixture(signed=signed)
                self.assert_outcome(f.run("success"), 0, ["login_agent=reloaded"])
                self.assert_published(f)
                self.assertIn("codesign --verify", f.trace())
                self.assertEqual("codesign --force" in f.trace(), not signed)
                self.assertEqual(f.loaded.read_text().strip(), str(f.installed))
                self.assertFalse(f.stages())

    def test_unmanaged_agents(self):
        for config in (
            {"plist_path": None, "loaded_path": None},
            {"loaded_path": None},
            {"plist_path": "other", "loaded_path": "other"},
            {"loaded_path": "other"},
        ):
            with self.subTest(config=config):
                f = self.fixture(**config)
                previous = f.loaded.read_text() if f.loaded.exists() else None
                self.assert_outcome(f.run("success"), 0, ["login_agent=untouched"])
                self.assert_published(f)
                self.assertNotIn("bootout", f.trace())
                self.assertNotIn("bootstrap", f.trace())
                self.assertEqual(f.loaded.read_text() if f.loaded.exists() else None, previous)

    def test_signature_failure_keeps_old_install(self):
        f = self.fixture()
        self.assert_outcome(f.run("bad_signature"), 55, ["app=unchanged"])
        self.assertEqual(f.installed.read_text(), "old")
        self.assertEqual(f.build_info.read_text(), f.old_record)
        self.assertNotIn("bootout", f.trace())
        self.assertFalse(f.stages())

    def test_open_failure_restores_and_restarts_previous_running_install(self):
        f = self.fixture()
        f.running.write_text("old")
        self.assert_outcome(f.run("open_failure"), 1, ["app=restored", "startup=previous_running"])
        self.assertEqual(f.installed.read_text(), "old")
        self.assertEqual(f.build_info.read_text(), f.old_record)
        self.assertEqual(f.running.read_text().strip(), "old")
        self.assertNotIn("bootout", f.trace())
        self.assertFalse(f.stages())

    def test_bootout_error_keeps_new_app_and_reports_loaded_agent(self):
        f = self.fixture()
        self.assert_outcome(
            f.run("bootout_failure"), 1, ["login_agent=loaded_after_error", "Partial deployment"]
        )
        self.assert_published(f)
        self.assertEqual(f.loaded.read_text().strip(), str(f.installed))
        self.assertNotIn("bootstrap", f.trace())
        self.assertTrue((f.stages()[0] / "previous.app").is_dir())

    def test_bootstrap_failure_retries_original_loaded_job(self):
        f = self.fixture()
        self.assert_outcome(f.run("bootstrap_failure"), 0, ["login_agent=recovered"])
        self.assert_published(f)
        self.assertEqual(f.trace().count("bootstrap"), 2)
        self.assertEqual(f.loaded.read_text().strip(), str(f.installed))
        self.assertFalse(f.stages())

    def test_failed_recovery_keeps_material_and_current_build_info(self):
        f = self.fixture()
        self.assert_outcome(
            f.run("recovery_failure"), 1, ["login_agent=recovery_failed", "Partial deployment"]
        )
        self.assert_published(f)
        self.assertFalse(f.loaded.exists())
        self.assertEqual(f.trace().count("bootstrap"), 2)
        stage, = f.stages()
        for name in ("previous.app", "login-agent.plist", "previous-build-info.txt"):
            self.assertTrue((stage / name).exists(), name)

    def test_build_info_write_failure_invalidates_old_record(self):
        f = self.fixture()
        self.assert_outcome(
            f.run("build_info_failure"), 1,
            ["app=installed", "login_agent=reloaded", "archive=published", "build_info=failed"],
        )
        self.assertEqual(f.installed.read_text(), "new")
        self.assertEqual(f.running.read_text().strip(), "new")
        self.assertEqual(f.archive.read_text(), "new")
        self.assertFalse(f.build_info.exists())
        self.assertEqual((f.stages()[0] / "previous-build-info.txt").read_text(), f.old_record)
        export, = f.build_info.parent.glob(".localmux-export.*")
        self.assertTrue((export / "build-info.txt").exists())

    def test_repeated_deploy_keeps_one_loaded_agent_and_current_artifacts(self):
        f = self.fixture()
        for _ in range(2):
            self.assert_outcome(f.run("success"), 0, ["login_agent=reloaded"])
            self.assert_published(f)
            self.assertEqual(f.trace().count("bootstrap"), 1)
            self.assertFalse(f.stages())

    def test_interruption_after_bootout_recovers_loaded_job_and_reports_exit(self):
        f = self.fixture()
        self.assert_outcome(
            f.run("term_after_bootout"), 143, ["login_agent=recovered", "Partial deployment"]
        )
        self.assert_published(f)
        self.assertEqual(f.loaded.read_text().strip(), str(f.installed))
        self.assertTrue((f.stages()[0] / "login-agent.plist").is_file())

    def test_loaded_agent_program_arguments_are_checked(self):
        f = self.fixture()
        self.assert_outcome(f.run("arguments_only"), 0, ["login_agent=reloaded"])
        self.assert_published(f)

    def test_interruption_during_replacement_restores_old_install(self):
        f = self.fixture()
        f.running.write_text("old")
        self.assert_outcome(f.run("term_after_replace"), 143, ["app=restored", "startup=previous_running"])
        self.assertEqual(f.installed.read_text(), "old")
        self.assertEqual(f.build_info.read_text(), f.old_record)
        self.assertEqual(f.running.read_text().strip(), "old")
        self.assertNotIn("bootout", f.trace())
        self.assertFalse(f.stages())

    def test_install_restore_failure_retains_old_bundle_and_old_record(self):
        f = self.fixture()
        self.assert_outcome(
            f.run("rollback_failure"), 1, ["app=restore_failed", "Partial deployment"]
        )
        self.assertFalse(f.installed.exists())
        self.assertFalse(f.build_info.exists())
        stage, = f.stages()
        self.assertEqual((stage / "previous.app/Contents/MacOS/fixture").read_text(), "old")
        self.assertEqual((stage / "previous-build-info.txt").read_text(), f.old_record)


if __name__ == "__main__":
    unittest.main(verbosity=2)
