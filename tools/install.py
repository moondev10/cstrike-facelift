"""The game built and laid out in a folder, as it runs: its programs, the engine's library with
Rust's own beside it, and the plugins in `plugins`, each let run as it is.

    python tools/install.py DIR [--target DIR] [--no-build]

What the folder has besides stays: the player's order of the plugins and what they switched off
(`plugins/plugins.txt`), and plugins of theirs. A file in use is moved out of the way
(`*.running-old`), and removed by the next install.
"""
import argparse
import hashlib
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WINDOWS, MAC = sys.platform == "win32", sys.platform == "darwin"
# The plugins' packages, in the order they run.
PLUGINS = ["cs2-plugin", "csgo-netgraph", "texture-upscale"]
PROGRAMS = ["cstrike-game", "cstrike-launcher"]
# What is built together. The launcher by itself: what its window asks of the crates it shares
# with the game would make the engine another one than the plugins find when they are built by
# themselves.
BUILDS = [["cstrike-client", *PLUGINS], ["cstrike-launcher"]]


def program(name: str) -> str:
    return f"{name}.exe" if WINDOWS else name


def library(name: str) -> str:
    name = name.replace("-", "_")
    return f"{name}.dll" if WINDOWS else f"lib{name}.dylib" if MAC else f"lib{name}.so"


def build(target: Path, env: dict[str, str] | None = None) -> None:
    for packages in BUILDS:
        cargo = ["cargo", "build", "--release", "--target-dir", str(target), *(arg for p in packages for arg in ("-p", p))]
        print(" ".join(cargo), flush=True)
        subprocess.run(cargo, cwd=ROOT, check=True, env=env)


def rust_library() -> Path:
    """Rust's standard library, which the program, the engine and the plugins share."""
    folder = Path(subprocess.run(["rustc", "--print", "target-libdir"], cwd=ROOT, check=True, capture_output=True, text=True).stdout.strip())
    found = [f for f in folder.glob("std-*.dll" if WINDOWS else "libstd-*") if f.suffix == Path(library("std")).suffix]
    if len(found) != 1:
        sys.exit(f"{folder}: {len(found)} standard libraries")
    return found[0]


def files(release: Path) -> dict[str, Path]:
    """What is laid out of a build (its `release` folder), by its place."""
    out = {name: release / name for name in (*map(program, PROGRAMS), library("cstrike-engine"))}
    std = rust_library()
    out[std.name] = std
    out.update({f"plugins/{library(p)}": release / library(p) for p in PLUGINS})
    missing = [str(f) for f in out.values() if not f.is_file()]
    if missing:
        sys.exit("not built: " + ", ".join(missing))
    return out


def symbols(release: Path) -> list[Path]:
    """Their debug symbols (Windows), for reading crashes here."""
    names = [*PROGRAMS, "cstrike-engine", *PLUGINS]
    return [f for f in (release / f"{n.replace('-', '_')}.pdb" for n in names) if f.is_file()]


def put(file: Path, place: Path) -> None:
    """`file` at `place`, which is never left half written; one in use there goes aside."""
    place.parent.mkdir(parents=True, exist_ok=True)
    for old in place.parent.glob(place.name + ".running-old*"):
        try:
            old.unlink()
        except OSError:
            pass
    part = place.with_name(place.name + ".part")
    shutil.copy2(file, part)
    try:
        os.replace(part, place)
    except PermissionError:
        aside = next(p for p in (place.with_name(f"{place.name}.running-old{n or ''}") for n in range(1000)) if not p.exists())
        os.replace(place, aside)
        os.replace(part, place)


def let_run(folder: Path, names: list[str]) -> str:
    """The plugins' list of `folder`, in which its files `names` run as they are now: those it
    knows in their place and on or off as they were, new ones after the others."""
    kept = folder / "plugins.txt"
    lines = [line.split(" ", 2) for line in (kept.read_text("utf-8").splitlines() if kept.is_file() else [])]
    entries = {line[2]: line for line in lines if len(line) == 3}
    for name in names:
        digest = hashlib.sha256((folder / name).read_bytes()).hexdigest()
        entries[name] = [entries[name][0] if name in entries else "on", digest, name]
    return "".join(" ".join(entry) + "\n" for entry in entries.values())


def lay_out(release: Path, folder: Path) -> list[Path]:
    """A build laid out in `folder`; its files there."""
    laid = files(release)
    for place, file in laid.items():
        put(file, folder / place)
    listed = folder / "plugins" / "plugins.txt"
    listed.parent.mkdir(exist_ok=True)
    part = listed.with_name("plugins.txt.part")
    part.write_text(let_run(folder / "plugins", [library(p) for p in PLUGINS]), encoding="utf-8", newline="\n")
    os.replace(part, listed)
    return [*(folder / place for place in laid), listed]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--target", type=Path, default=ROOT / "target", help="Cargo's target folder")
    parser.add_argument("--no-build", action="store_true", help="lay out what is built")
    args = parser.parse_args()
    target = args.target.resolve()
    if not args.no_build:
        build(target)
    laid = lay_out(target / "release", args.folder)
    for pdb in symbols(target / "release"):
        put(pdb, args.folder / ("plugins" if pdb.stem.replace("_", "-") in PLUGINS else "") / pdb.name)
    print(f"{args.folder}: {', '.join(str(f.relative_to(args.folder)) for f in laid)}")


if __name__ == "__main__":
    main()
