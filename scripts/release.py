#!/usr/bin/env python3
"""Prepare release artifacts, the npm package, and the Homebrew formula."""

import hashlib
import re
from pathlib import Path
import shutil
import sys
import tarfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parent.parent
TARGETS = (
    "x86_64-pc-windows-msvc",
    "x86_64-apple-darwin",
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
)


def version():
    with (ROOT / "Cargo.toml").open("rb") as f:
        return tomllib.load(f)["package"]["version"]


def archive_name(target):
    extension = "zip" if "windows" in target else "tar.gz"
    return f"stst-{target}.{extension}"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def package(target, binary, output):
    if target not in TARGETS:
        raise ValueError(f"unsupported target: {target}")
    output.mkdir(parents=True, exist_ok=True)
    name = "stst.exe" if "windows" in target else "stst"
    archive = output / archive_name(target)
    if name.endswith(".exe"):
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as z:
            z.write(binary, name)
    else:
        with tarfile.open(archive, "w:gz") as tar:
            info = tar.gettarinfo(str(binary), arcname=name)
            info.mode = 0o755
            with binary.open("rb") as f:
                tar.addfile(info, f)


def prepare(artifacts):
    archives = [artifacts / archive_name(target) for target in TARGETS]
    for archive in archives:
        if not archive.is_file():
            raise FileNotFoundError(archive)
    (artifacts / "SHA256SUMS").write_text(
        "".join(f"{digest(p)}  {p.name}\n" for p in archives), encoding="utf-8"
    )
    platforms = ROOT / "npm" / "platforms"
    if platforms.exists():
        shutil.rmtree(platforms)
    for target, archive in zip(TARGETS, archives):
        destination = platforms / target
        destination.mkdir(parents=True)
        name = "stst.exe" if "windows" in target else "stst"
        if name.endswith(".exe"):
            with zipfile.ZipFile(archive) as z:
                data = z.read(name)
        else:
            with tarfile.open(archive) as tar:
                with tar.extractfile(name) as f:
                    data = f.read()
        binary = destination / name
        binary.write_bytes(data)
        binary.chmod(0o755)


def formula(artifacts, output):
    v = version()
    base = f"https://github.com/kattapik/Stop-This-Slop-Tho/releases/download/v{v}"
    arm = archive_name("aarch64-apple-darwin")
    intel = archive_name("x86_64-apple-darwin")
    output.write_text(f'''class Stst < Formula
  desc "Static checks for people and coding agents"
  homepage "https://github.com/kattapik/Stop-This-Slop-Tho"
  version "{v}"

  on_macos do
    if Hardware::CPU.arm?
      url "{base}/{arm}"
      sha256 "{digest(artifacts / arm)}"
    else
      url "{base}/{intel}"
      sha256 "{digest(artifacts / intel)}"
    end
  end

  def install
    bin.install "stst"
  end

  test do
    assert_match "stst", shell_output("#{{bin}}/stst --help").downcase
  end
end
''', encoding="utf-8")


if __name__ == "__main__":
    command, *args = sys.argv[1:]
    if command == "check":
        import json
        with (ROOT / "npm/package.json").open(encoding="utf-8") as f:
            npm_version = json.load(f)["version"]
        if not re.fullmatch(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)", version()):
            sys.exit("Only stable X.Y.Z release versions are supported")
        if args[0] != f"v{version()}" or npm_version != version():
            sys.exit("Tag, Cargo.toml, and npm/package.json versions must match")
    elif command == "package":
        package(args[0], Path(args[1]), Path(args[2]))
    elif command == "prepare":
        prepare(Path(args[0]))
    elif command == "formula":
        formula(Path(args[0]), Path(args[1]))
    else:
        sys.exit(f"Unknown command: {command}")
