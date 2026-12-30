#!/usr/bin/env python3
import argparse
import hashlib
import json
import pathlib


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--output", type=pathlib.Path,
                    default=pathlib.Path(__file__).parents[1] / "fixtures/quick-startup")
    root = ap.parse_args().output
    t01 = root / "t01"
    t01.mkdir(parents=True, exist_ok=True)
    (root / "p01.mjs").write_text('console.log("P01_OK");\n')
    (root / "m01.mjs").write_text(
        'console.log("READY_M01");\n'
        'const handle = setInterval(() => {}, 1000);\n'
        'setTimeout(() => { clearInterval(handle); console.log("M01_DONE"); }, 30000);\n'
    )
    imports = []
    for i in range(99):
        name = f"mod{i:03d}"
        (t01 / f"{name}.ts").write_text(f"export const value{i:03d}: number = {i};\n")
        imports.append(f'import {{ value{i:03d} }} from "./{name}.ts";')
    (t01 / "main.ts").write_text(
        "\n".join(imports) + "\nconst total = " +
        " + ".join(f"value{i:03d}" for i in range(99)) +
        ';\nconsole.log("T01_OK", total);\n'
    )
    files = []
    for path in sorted(root.rglob("*")):
        if path.is_file() and path.name != "fixture-manifest.json":
            data = path.read_bytes()
            files.append({
                "path": path.relative_to(root).as_posix(),
                "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(),
            })
    manifest = {
        "schema_version": "1.0",
        "t01_file_count": 100,
        "t01_expected_total": sum(range(99)),
        "files": files,
    }
    manifest["tree_sha256"] = hashlib.sha256(
        json.dumps(files, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()
    (root / "fixture-manifest.json").write_text(
        json.dumps(manifest, indent=2, sort_keys=True) + "\n"
    )
    print(json.dumps({
        "output": str(root),
        "file_count": len(files),
        "tree_sha256": manifest["tree_sha256"],
    }, sort_keys=True))


if __name__ == "__main__":
    main()
