import hashlib
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("release", ROOT / "scripts/release.py")
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class ReleaseTests(unittest.TestCase):
    def test_archives_checksums_package_and_formula(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "input"
            artifacts = root / "dist"
            for target in release.TARGETS:
                binary.write_bytes(target.encode())
                release.package(target, binary, artifacts)
            with patch.object(release, "ROOT", root), patch.object(release, "version", return_value="1.2.3"):
                release.prepare(artifacts)
                formula = root / "stst.rb"
                release.formula(artifacts, formula)
            checksums = (artifacts / "SHA256SUMS").read_text()
            for target in release.TARGETS:
                archive = artifacts / release.archive_name(target)
                expected = hashlib.sha256(archive.read_bytes()).hexdigest()
                self.assertIn(f"{expected}  {archive.name}\n", checksums)
                name = "stst.exe" if "windows" in target else "stst"
                self.assertEqual((root / "npm/platforms" / target / name).read_bytes(), target.encode())
                if "apple" in target:
                    self.assertIn(expected, formula.read_text())
            self.assertIn("/v1.2.3/", formula.read_text())

    def test_missing_archive_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaises(FileNotFoundError):
                release.prepare(Path(directory))

    def test_unknown_target_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaises(ValueError):
                release.package("unsupported", Path(directory) / "binary", Path(directory))


if __name__ == "__main__":
    unittest.main()
