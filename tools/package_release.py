#!/usr/bin/env python3
"""Puts a release together in out/release/ from what README.md's Build section made:

- truekeys-<version>-windows.zip: truekeys.exe (the app: installer and bindings editor),
  truekeys.dll (the stand-in DLL) and truekeys.asi (the native-host ASI DLL, both read by the app
  from beside itself), LICENSE and THIRD-PARTY;
- truekeys: the Linux app (one file: it carries the DLL);
- LICENSE.txt and THIRD-PARTY.txt, to publish beside the Linux installer;

and prints every file's SHA-256 for the release notes (the zip's contents too, so people can check
the files they extracted).
"""
import argparse
import hashlib
import re
import shutil
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WIN_EXE = ROOT / "installer/target/x86_64-pc-windows-msvc/release/truekeys.exe"
LINUX_EXE = ROOT / "installer/target/x86_64-unknown-linux-gnu/release/truekeys"
DLL = ROOT / "target/standin/x86_64-pc-windows-msvc/release/truekeys_runtime.dll"
ASI = ROOT / "target/asi/x86_64-pc-windows-msvc/release/truekeys_runtime.dll"
VERSION_RE = re.compile(r"^[0-9]+(\.[0-9]+){2,3}([+-][0-9A-Za-z._-]+)?$")


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--windows-only",
        action="store_true",
        help="Package only the Windows release zip without requiring the Linux binary.",
    )
    parser.add_argument(
        "--version",
        default=None,
        help="Override release version (e.g. 0.6.3.1) instead of reading installer/Cargo.toml.",
    )
    args = parser.parse_args()

    if args.version is not None:
        if not VERSION_RE.fullmatch(args.version) or ".." in args.version:
            print(
                f"invalid --version {args.version!r}: expected 3- or 4-part numeric version (e.g. 0.6.3 or 0.6.3.1)",
                file=sys.stderr,
            )
            return 1
        version = args.version
    else:
        version = re.search(
            r'^version = "([^"]+)"',
            (ROOT / "installer/Cargo.toml").read_text(encoding="utf-8"),
            re.M,
        ).group(1)
    required = (WIN_EXE, DLL, ASI) if args.windows_only else (WIN_EXE, LINUX_EXE, DLL, ASI)
    missing = [p for p in required if not p.is_file()]
    if missing:
        print("missing (build them first, README.md Build):", *missing, sep="\n  ", file=sys.stderr)
        return 1
    # The Windows app must have been built against these DLLs (it checks their SHA-256).
    if DLL.stat().st_mtime > WIN_EXE.stat().st_mtime:
        print("the DLL is newer than the Windows app: rebuild it", file=sys.stderr)
        return 1
    if ASI.stat().st_mtime > WIN_EXE.stat().st_mtime:
        print("the ASI DLL is newer than the Windows app: rebuild it", file=sys.stderr)
        return 1
    out = ROOT / "out/release"
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    zip_path = out / f"truekeys-{version}-windows.zip"
    folder = f"truekeys-{version}"
    with zipfile.ZipFile(zip_path, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        z.write(WIN_EXE, f"{folder}/truekeys.exe")
        z.write(DLL, f"{folder}/truekeys.dll")
        z.write(ASI, f"{folder}/truekeys.asi")
        z.write(ROOT / "LICENSE", f"{folder}/LICENSE.txt")
        z.write(ROOT / "THIRD-PARTY.md", f"{folder}/THIRD-PARTY.txt")
    if not args.windows_only:
        shutil.copy2(LINUX_EXE, out / "truekeys")
        shutil.copy2(ROOT / "LICENSE", out / "LICENSE.txt")
        shutil.copy2(ROOT / "THIRD-PARTY.md", out / "THIRD-PARTY.txt")
    print(f"out/release ({version}):\n")
    print("```")
    print(f"{sha256(zip_path)}  {zip_path.name}")
    print(f"{sha256(WIN_EXE)}  {folder}/truekeys.exe  (in the zip)")
    print(f"{sha256(DLL)}  {folder}/truekeys.dll  (in the zip)")
    print(f"{sha256(ASI)}  {folder}/truekeys.asi  (in the zip)")
    if not args.windows_only:
        print(f"{sha256(out / 'truekeys')}  truekeys  (Linux)")
    print("```")
    return 0


if __name__ == "__main__":
    sys.exit(main())
