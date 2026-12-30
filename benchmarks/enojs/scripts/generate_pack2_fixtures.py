#!/usr/bin/env python3
import argparse
import hashlib
import json
import pathlib
import random


def write_tree_manifest(root: pathlib.Path) -> dict:
    files = []
    for p in sorted(root.rglob("*")):
        if p.is_file() and p.name not in ("fixture-manifest.json", "oracle.json"):
            b = p.read_bytes()
            files.append({
                "path": p.relative_to(root).as_posix(),
                "bytes": len(b),
                "sha256": hashlib.sha256(b).hexdigest(),
            })
    manifest = {
        "schema_version": "1.0",
        "files": files,
        "tree_sha256": hashlib.sha256(
            json.dumps(files, sort_keys=True, separators=(",", ":")).encode()
        ).hexdigest(),
    }
    (root / "fixture-manifest.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    return manifest


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--output",
        type=pathlib.Path,
        default=pathlib.Path(__file__).resolve().parents[1] / "fixtures/pack2",
    )
    out = ap.parse_args().output
    out.mkdir(parents=True, exist_ok=True)

    # 1. T01 prebuilt JS mirror (100 files) for T01 JS vs TS comparison
    t01_js = out / "t01_js"
    t01_js.mkdir(parents=True, exist_ok=True)
    imports = []
    for i in range(99):
        name = f"mod{i:03d}"
        (t01_js / f"{name}.mjs").write_text(f"export const value{i:03d} = {i};\n")
        imports.append(f'import {{ value{i:03d} }} from "./{name}.mjs";')
    (t01_js / "main.mjs").write_text(
        "\n".join(imports)
        + "\nconst total = "
        + " + ".join(f"value{i:03d}" for i in range(99))
        + ';\nconsole.log("T01_OK", total);\n'
    )

    # 2. B01: 200-file TS graph for browser ESM bundling (no minify, no map)
    b01 = out / "b01"
    b01.mkdir(parents=True, exist_ok=True)
    b_imports = []
    expected_b01 = 0
    for i in range(199):
        val = (i * 13 + 7) % 997
        expected_b01 += val
        (b01 / f"mod{i:03d}.ts").write_text(
            f"export interface Item{i:03d} {{ id: number; value: number; }}\n"
            f"export function compute{i:03d}(x: number): number {{ return x + {val}; }}\n"
        )
        b_imports.append(f'import {{ compute{i:03d} }} from "./mod{i:03d}.ts";')
    (b01 / "entry.ts").write_text(
        "\n".join(b_imports)
        + "\nlet acc: number = 0;\n"
        + "\n".join(f"acc = compute{i:03d}(acc);" for i in range(199))
        + '\nconsole.log("B01_OK", acc);\n'
    )

    # 3. P03: 500-file local ESM graph
    p03 = out / "p03"
    p03.mkdir(parents=True, exist_ok=True)
    p3_imports = []
    expected_p03 = 0
    for i in range(499):
        val = (i * 7 + 3) % 1009
        expected_p03 += val
        (p03 / f"m{i:03d}.mjs").write_text(f"export const v{i:03d} = {val};\n")
        p3_imports.append(f'import {{ v{i:03d} }} from "./m{i:03d}.mjs";')
    (p03 / "entry.mjs").write_text(
        "\n".join(p3_imports)
        + "\nconst sum = "
        + " + ".join(f"v{i:03d}" for i in range(499))
        + ';\nconsole.log("P03_OK", sum);\n'
    )

    # 4. Q01: 20 test files x 50 deterministic assertions = 1000 assertions + intentional failure control
    q01_node = out / "q01_node"
    q01_node.mkdir(parents=True, exist_ok=True)
    for fidx in range(20):
        lines = ['import test from "node:test";', 'import assert from "node:assert/strict";', ""]
        for aidx in range(50):
            lhs = (fidx * 50 + aidx) * 3 + 1
            rhs = (fidx * 50 + aidx) * 3 + 1
            lines.append(
                f'test("f{fidx:02d}_t{aidx:02d}", () => {{ assert.strictEqual({lhs}, {rhs}); }});'
            )
        (q01_node / f"suite_{fidx:02d}.test.mjs").write_text("\n".join(lines) + "\n")
    # Single aggregator entrypoint (for runtimes whose test runner executes one file or script)
    agg_lines = [f'import "./suite_{fidx:02d}.test.mjs";' for fidx in range(20)]
    (q01_node / "all.test.mjs").write_text("\n".join(agg_lines) + "\n")
    (q01_node / "control_fail.test.mjs").write_text(
        'import test from "node:test";\nimport assert from "node:assert/strict";\n'
        'test("intentional_failure_control", () => { assert.strictEqual(1, 2); });\n'
    )

    q01_bun = out / "q01_bun"
    q01_bun.mkdir(parents=True, exist_ok=True)
    for fidx in range(20):
        lines = ['import { test, expect } from "bun:test";', ""]
        for aidx in range(50):
            lhs = (fidx * 50 + aidx) * 3 + 1
            rhs = (fidx * 50 + aidx) * 3 + 1
            lines.append(f'test("f{fidx:02d}_t{aidx:02d}", () => {{ expect({lhs}).toBe({rhs}); }});')
        (q01_bun / f"suite_{fidx:02d}.test.mjs").write_text("\n".join(lines) + "\n")
    (q01_bun / "control_fail.test.mjs").write_text(
        'import { test, expect } from "bun:test";\n'
        'test("intentional_failure_control", () => { expect(1).toBe(2); });\n'
    )

    q01_deno = out / "q01_deno"
    q01_deno.mkdir(parents=True, exist_ok=True)
    for fidx in range(20):
        lines = ['import assert from "node:assert/strict";', ""]
        for aidx in range(50):
            lhs = (fidx * 50 + aidx) * 3 + 1
            rhs = (fidx * 50 + aidx) * 3 + 1
            lines.append(f'Deno.test("f{fidx:02d}_t{aidx:02d}", () => {{ assert.strictEqual({lhs}, {rhs}); }});')
        (q01_deno / f"suite_{fidx:02d}.test.mjs").write_text("\n".join(lines) + "\n")
    (q01_deno / "control_fail.test.mjs").write_text(
        'import assert from "node:assert/strict";\n'
        'Deno.test("intentional_failure_control", () => { assert.strictEqual(1, 2); });\n'
    )

    # T04: 500-file TS graph for transpilation benchmark
    t04 = out / "t04"
    t04.mkdir(parents=True, exist_ok=True)
    t4_imports = []
    for i in range(499):
        (t04 / f"m{i:03d}.ts").write_text(
            f"export interface Rec{i:03d} {{ id: number; }}\n"
            f"export const fn{i:03d} = (x: number): number => x + {i % 97};\n"
        )
        t4_imports.append(f'import {{ fn{i:03d} }} from "./m{i:03d}.js";')
    (t04 / "entry.ts").write_text(
        "\n".join(t4_imports)
        + "\nlet acc = 0;\n"
        + "\n".join(f"acc = fn{i:03d}(acc);" for i in range(499))
        + '\nconsole.log("T04_OK", acc);\n'
    )

    # 5. R02: 100 dynamic ESM modules + JSON import attribute + subpath fixture
    r02 = out / "r02"
    r02.mkdir(parents=True, exist_ok=True)
    for i in range(100):
        (r02 / f"dyn{i:03d}.mjs").write_text(f"export const id = {i}; export const val = {i * 17 + 5};\n")
    (r02 / "data.json").write_text('{"marker":"R02_JSON","count":42}\n')
    r02_pkg = r02 / "node_modules/subpath-fixture"
    (r02_pkg / "sub").mkdir(parents=True, exist_ok=True)
    (r02_pkg / "package.json").write_text(
        json.dumps(
            {
                "name": "subpath-fixture",
                "version": "1.0.0",
                "type": "module",
                "exports": {".": "./index.mjs", "./feat": "./sub/feat.mjs"},
            },
            indent=2,
        )
        + "\n"
    )
    (r02_pkg / "index.mjs").write_text('export const rootVal = "root-ok";\n')
    (r02_pkg / "sub/feat.mjs").write_text('export const featVal = "feat-ok";\n')
    (r02 / "package.json").write_text(
        json.dumps(
            {
                "name": "r02-subpath-fixture-root",
                "private": True,
                "type": "module",
                "dependencies": {"subpath-fixture": "file:./node_modules/subpath-fixture"},
            },
            indent=2,
        )
        + "\n"
    )
    (r02 / "subpath_entry.mjs").write_text('export { featVal } from "subpath-fixture/feat";\n')

    # 6. T02 & T04 TS fixtures
    t02 = out / "t02"
    t02.mkdir(parents=True, exist_ok=True)
    (t02 / "enum.ts").write_text(
        'enum Color { Red = 1, Green = 2, Blue = 4 }\n'
        'console.log("ENUM_OK", Color.Red + Color.Blue, Color[2]);\n'
    )
    (t02 / "param_prop.ts").write_text(
        'class Box { constructor(public readonly id: number, private tag: string) {} label() { return `${this.tag}:${this.id}`; } }\n'
        'console.log("PARAM_OK", new Box(7, "ok").label());\n'
    )
    (t02 / "sample.tsx").write_text(
        '/** @jsxRuntime classic */\n'
        '/** @jsx h */\n'
        'const h = (tag: any, props: any, ...children: any[]) => ({ tag, props: props || {}, children });\n'
        'const el = <div id="x">hello {40 + 2}</div>;\n'
        'console.log("TSX_OK", JSON.stringify(el));\n'
    )

    # 7. APP07 product cards fixture (100 items)
    rng = random.Random(20261229 ^ 0xA77)
    cards = [
        {
            "id": i,
            "title": f"Item Card #{i} <safe & tested>",
            "price": f"${(100 + i * 17) / 100:.2f}",
            "category": ["core", "net", "fs", "wasm"][i % 4],
        }
        for i in range(100)
    ]
    (out / "app07_cards.json").write_text(json.dumps(cards, separators=(",", ":")) + "\n")

    # 8. Expected oracles
    oracle = {
        "seed": 20261229,
        "b01_expected": expected_b01,
        "p03_expected": expected_p03,
        "q01_expected_assertions": 1000,
        "r02_expected_sum": sum(i * 17 + 5 for i in range(100)),
    }
    manifest = write_tree_manifest(out)
    oracle["tree_sha256"] = manifest["tree_sha256"]
    (out / "oracle.json").write_text(json.dumps(oracle, indent=2, sort_keys=True) + "\n")
    print(json.dumps(oracle, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
