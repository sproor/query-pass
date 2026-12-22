#!/usr/bin/env python3
"""Collects the licence texts of everything from others that goes into the package.

Usage: scripts/third-party-licenses.py FILE

Rust crates are what the two programs link, by `cargo tree` and `cargo metadata`: without build
tools, macros and tests. JavaScript packages come from the source maps of a separate build of the frontend, so a
package counts only when its code is really in there.

A dependency without a text is named on stderr and at the top of the file.
"""

import json
import re
import subprocess
import sys
import tempfile
from collections import defaultdict
from pathlib import Path
from typing import NamedTuple

ROOT = Path(__file__).resolve().parent.parent
PROGRAMS = ("query-pass", "query-pass-mcp")
TARGET = "x86_64-unknown-linux-gnu"
NAMES = re.compile(r"(licen[cs]es?|copying|copyright|notice|unlicense)([-_. ].*)?", re.IGNORECASE)
LINE = "=" * 80


class Package(NamedTuple):
    name: str
    version: str
    licence: str
    repository: str
    folder: Path
    # Named by the package itself.
    file: str | None = None

    def title(self) -> str:
        return f"{self.name} {self.version}"


def output(*command: str) -> str:
    done = subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True)
    return done.stdout


def crates() -> list[Package]:
    metadata = json.loads(
        output("cargo", "metadata", "--format-version=1", "--locked", f"--filter-platform={TARGET}")
    )
    # The metadata alone lists too much: it mixes in what build tools and macros need.
    tree = output(
        "cargo", "tree", "--locked", "--target", TARGET, "--edges", "normal,no-proc-macro",
        "--prefix", "none", "--format", "{p}", *(f"--package={name}" for name in PROGRAMS),
    )  # fmt: skip
    linked = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    own = set(metadata["workspace_members"])
    return [
        Package(
            package["name"],
            package["version"],
            package["license"] or "no licence named",
            (package["repository"] or "").removesuffix(".git").rstrip("/"),
            Path(package["manifest_path"]).parent,
            package["license_file"],
        )
        for package in metadata["packages"]
        if (package["name"], f"v{package['version']}") in linked and package["id"] not in own
    ]


def npm_packages() -> list[Package]:
    modules = ROOT / "ui/node_modules"
    if not modules.is_dir():
        sys.exit("third-party-licenses: run `npm --prefix ui ci` first")
    folders = set()
    with tempfile.TemporaryDirectory() as built:
        output(
            "npm", "--prefix", "ui", "exec", "--no", "--",
            "vite", "build", "ui", "--config", "ui/vite.config.ts",
            "--sourcemap", "--emptyOutDir", "--outDir", built, "--logLevel", "error",
        )  # fmt: skip
        maps = list(Path(built).rglob("*.js.map"))
        for map in maps:
            for source in json.loads(map.read_text())["sources"]:
                _, found, inside = source.rpartition("node_modules/")
                if found:
                    parts = inside.split("/")
                    folders.add(modules.joinpath(*parts[: 2 if inside[0] == "@" else 1]))
    if not folders:
        sys.exit("third-party-licenses: the build of the frontend names no packages")

    packages = []
    for folder in folders:
        about = json.loads((folder / "package.json").read_text())
        repository = about.get("repository", "")
        if isinstance(repository, dict):
            repository = repository.get("url", "")
        repository = repository.removeprefix("git+").removesuffix(".git")
        licence = about.get("license", "no licence named")
        packages.append(Package(about["name"], about["version"], licence, repository, folder))
    return packages


def rust_library() -> Package:
    """Both programs hold parts of the standard library."""
    version = output("rustc", "--version").split()[1]
    folder = Path(output("rustc", "--print", "sysroot").strip()) / "share/doc/rust"
    repository = "https://github.com/rust-lang/rust"
    return Package("Rust standard library", version, "MIT OR Apache-2.0", repository, folder)


def texts(package: Package) -> list[str]:
    if not package.folder.is_dir():
        return []
    files = [file for file in package.folder.iterdir() if NAMES.fullmatch(file.name)]
    if package.file:
        files.append(package.folder / package.file)
    # A folder with this name holds one file for each licence.
    files += [inner for file in files if file.is_dir() for inner in file.rglob("*")]
    found = (
        file.read_text(encoding="utf-8", errors="replace").strip()
        for file in sorted(set(files))
        if file.is_file() and file.suffix not in {".rs", ".js", ".ts", ".html"}
    )
    return [text.replace("\r\n", "\n") for text in found if text]


def main() -> None:
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    packages = sorted({*crates(), *npm_packages(), rust_library()})
    found = {package: texts(package) for package in packages}

    users = defaultdict(list)
    missing = []
    for package, own in found.items():
        for text in own:
            users[text].append(package)
        if not own:
            missing.append(package)

    parts = ["Software of others in query-pass, with its licences.\n"]
    if missing:
        parts.append("These packages come without the text of their licence:\n")
        parts += [f"- {p.title()}: {p.licence}, {p.repository or 'no repository named'}" for p in missing]
        parts.append("")
    parts.append("All packages:\n")
    parts += [f"- {p.title()}: {p.licence}" for p in packages]
    for text, those in users.items():
        parts += ["", LINE, ", ".join(p.title() for p in those), LINE, "", text]
    Path(sys.argv[1]).write_text("\n".join(parts) + "\n", encoding="utf-8")

    print(f"{len(packages)} packages, {len(users)} different texts", file=sys.stderr)
    for package in missing:
        print(f"no licence text: {package.title()} ({package.licence})", file=sys.stderr)


if __name__ == "__main__":
    main()
