#!/usr/bin/env python3
"""Pin the registry launchers to an existing, checksummed Eno runtime release."""

import argparse
import json
import pathlib
import re
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[1]
EDITIONS = ("go", "wasm", "core-ai", "core-container", "epic")
TARGETS = (
    "linux-x86_64",
    "linux-aarch64",
    "macos-x86_64",
    "macos-aarch64",
)


def replace_once(text: str, old: str, new: str, path: pathlib.Path) -> str:
    count = text.count(old)
    if count != 1:
        raise ValueError(f"{path}: expected one occurrence of {old!r}, found {count}")
    return text.replace(old, new)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sums", type=pathlib.Path, required=True)
    parser.add_argument("--runtime-version", required=True)
    parser.add_argument("--package-version", required=True)
    args = parser.parse_args()
    sums = {}
    for line in args.sums.read_text().splitlines():
        digest, filename = line.split(None, 1)
        sums[filename] = digest.lower()

    for edition in EDITIONS:
        for target in TARGETS:
            filename = f"eno-{args.runtime_version}-{edition}-{target}.tar.gz"
            if not re.fullmatch(r"[0-9a-f]{64}", sums.get(filename, "")):
                raise ValueError(f"missing verified release checksum: {filename}")
    win = f"eno-{args.runtime_version}-wasm-windows-x86_64.exe"
    if not re.fullmatch(r"[0-9a-f]{64}", sums.get(win, "")):
        raise ValueError(f"missing verified release checksum: {win}")

    for group in ("npm", "cargo-launchers"):
        folders = sorted((ROOT / "packaging" / group).glob("enojs*"))
        if len(folders) != 6:
            raise ValueError(f"expected six {group} packages, got {len(folders)}")
        for folder in folders:
            script = folder / "eno.sh"
            content = script.read_text()
            content, count = re.subn(
                r"(?m)^version=0\.1\.0$",
                f"version={args.runtime_version}",
                content,
            )
            if count != 1:
                raise ValueError(f"{script}: expected one runtime version pin")
            for edition in EDITIONS:
                for target in TARGETS:
                    filename = f"eno-{args.runtime_version}-{edition}-{target}.tar.gz"
                    pattern = rf"({edition}:{target}\)\s+variant={edition}-{target}\s+digest=)[0-9a-f]{{64}}"
                    content, count = re.subn(
                        pattern, lambda m: m.group(1) + sums[filename], content
                    )
                    if count != 1:
                        raise ValueError(f"{script}: missing {edition}:{target} pin")
            content, count = re.subn(
                r"variant=wasm-experimental-windows-x86_64\s+digest=[0-9a-f]{64}",
                f"variant=wasm-windows-x86_64\n    digest={sums[win]}",
                content,
            )
            if count != 1:
                raise ValueError(f"{script}: missing Windows Wasm pin")
            script.write_text(content)

            if group == "npm":
                js = folder / "eno.js"
                content = js.read_text()
                content = replace_once(
                    content,
                    "const RUNTIME_VERSION = '0.1.0';",
                    f"const RUNTIME_VERSION = '{args.runtime_version}';",
                    js,
                )
                content = replace_once(
                    content,
                    "wasm-experimental-windows-x86_64.exe",
                    "wasm-windows-x86_64.exe",
                    js,
                )
                content = replace_once(
                    content,
                    "cef53c298c4c3d03494e34f48faac7d82628091d724004e8a251a2726788ee96",
                    sums[win],
                    js,
                )
                js.write_text(content)
                manifest = folder / "package.json"
                info = json.loads(manifest.read_text())
                if info["version"] != "0.1.1-alpha":
                    raise ValueError(f"{manifest}: unexpected original version")
                info["version"] = args.package_version
                info["description"] = info["description"].replace(
                    "0.1.1-alpha", args.package_version, 1
                )
                manifest.write_text(json.dumps(info, indent=2) + "\n")
            else:
                rs = folder / "main.rs"
                content = rs.read_text()
                content = replace_once(
                    content, 'const RUNTIME_VERSION: &str = "0.1.0";',
                    f'const RUNTIME_VERSION: &str = "{args.runtime_version}";', rs
                )
                content = replace_once(
                    content, 'releases/tag/v0.1.0";',
                    f'releases/tag/v{args.runtime_version}";', rs
                )
                old_win = "eno-0.1.0-wasm-experimental-windows-x86_64.exe"
                if content.count(old_win) != 2:
                    raise ValueError(f"{rs}: expected two Windows asset references")
                content = content.replace(old_win, win)
                content = replace_once(
                    content,
                    "cef53c298c4c3d03494e34f48faac7d82628091d724004e8a251a2726788ee96",
                    sums[win], rs
                )
                content = replace_once(
                    content,
                    "releases/download/v0.1.0/",
                    f"releases/download/v{args.runtime_version}/", rs
                )
                rs.write_text(content)
                manifest = folder / "Cargo.toml"
                text = manifest.read_text()
                if tomllib.loads(text)["package"]["version"] != "0.1.1-alpha":
                    raise ValueError(f"{manifest}: unexpected original version")
                text = replace_once(
                    text, 'version = "0.1.1-alpha"',
                    f'version = "{args.package_version}"', manifest
                )
                manifest.write_text(text)
                lockfile = folder / "Cargo.lock"
                text = lockfile.read_text()
                text = replace_once(
                    text, 'version = "0.1.1-alpha"',
                    f'version = "{args.package_version}"', lockfile
                )
                lockfile.write_text(text)

            readme = folder / "README.md"
            content = readme.read_text().replace(
                "@0.1.1-alpha`", f"@{args.package_version}`"
            ).replace(
                "--version 0.1.1-alpha`", f"--version {args.package_version}`"
            )
            readme.write_text(content)

    print(
        f"Updated 12 registry launchers to {args.package_version}, "
        f"pinned to runtime {args.runtime_version}"
    )


if __name__ == "__main__":
    main()
