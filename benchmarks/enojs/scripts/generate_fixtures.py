import hashlib, json, random, re
from pathlib import Path

SEED = 20261229
ROOT = Path("/var/tmp/enojs-benchmark-pack-20261229/scratch/fixtures")
ROOT.mkdir(parents=True, exist_ok=True)
rng = random.Random(SEED)
oracle = {"seed": SEED, "fixtures": {}}

def record(path, data):
    p = ROOT / path
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(data)
    oracle["fixtures"][path] = {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}

def record_json(path, obj):
    data = json.dumps(obj, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    record(path, data)
    return data

products = [{"id": i, "name": f"product-{i}", "price_cents": rng.randrange(100, 100000),
             "stock": rng.randrange(0, 500), "category": i % 100} for i in range(1000)]
record_json("products.json", products)

records = [{"id": i, "category": i % 100, "enabled": bool(rng.randrange(2)),
            "kind": ("sale", "refund", "view")[rng.randrange(3)],
            "score": rng.randrange(10000), "name": f"item-{i}"}
           for i in range(10000)]
c01 = json.dumps(records, separators=(",", ":"), ensure_ascii=False).encode()
record("c01.json", c01)
record("c01.sha256", (hashlib.sha256(c01).hexdigest() + "\n").encode())

numbers = [rng.randrange(1_000_000) for _ in range(100000)]
c02_records = [{"enabled": bool(rng.randrange(2)),
                "kind": ("sale", "refund", "view")[rng.randrange(3)],
                "score": rng.randrange(10000), "category": rng.randrange(100)}
               for _ in range(100000)]
selected = [x for x in c02_records if x["enabled"] and x["kind"] == "sale"]
c02 = {"numbers": numbers, "records": c02_records,
       "expected": {"filtered_count": len(selected),
                    "mapped_sum": sum(x["score"] + x["category"] for x in selected)}}
record_json("c02.json", c02)

# Python's seeded MT19937 randbytes, generated once outside timed regions.
i01 = rng.randbytes(64 * 1024 * 1024)
record("i01.bin", i01)
record("i01.sha256", (hashlib.sha256(i01).hexdigest() + "\n").encode())

line_rng = random.Random(SEED ^ 0xC05)
parts = []
size = 0
services = ["auth", "api", "worker", "cache", "billing", "search"]
levels = ["INFO", "WARN", "ERROR", "DEBUG"]
while size < 4 * 1024 * 1024 + 2048:
    level = line_rng.choice(levels)
    service = line_rng.choice(services)
    line = f"2026-12-29T12:34:{line_rng.randrange(60):02d}Z {level} {service}: request={line_rng.randrange(10**9)} latency_ms={line_rng.randrange(1,5000)}\n"
    parts.append(line); size += len(line)
c05_text = "".join(parts).encode("ascii")[:4 * 1024 * 1024]
matches = re.findall(rb"(?:ERROR|WARN)\s+\w+:", c05_text)
replaced = re.sub(rb"\b(?:ERROR|WARN)\b", b"LEVEL", c05_text)
record("c05.log", c05_text)
record_json("c05.json", {"matches": len(matches), "sha256": hashlib.sha256(replaced).hexdigest()})

pattern = "Hello 世界 🌍 café 漢字 مرحبا Καλημέρα こんにちは\n"
target = 4 * 1024 * 1024
buf = bytearray()
encoded_pattern = pattern.encode("utf-8")
while len(buf) + len(encoded_pattern) <= target:
    buf.extend(encoded_pattern)
buf.extend(b"a" * (target - len(buf)))
c06_text = bytes(buf).decode("utf-8")
record("c06.txt", c06_text.encode("utf-8"))
record("c06.sha256", (hashlib.sha256(c06_text.encode()).hexdigest() + "\n").encode())

# A 16 MiB deterministic log fixture. Deliberately compressible, same bytes for every runtime.
base = (c05_text * 4)[:4 * 1024 * 1024]
c08 = (base * 4)[:16 * 1024 * 1024]
record("c08.log", c08)

matrix_rng = random.Random(SEED ^ 0xC03)
N = 128
a = [matrix_rng.random() for _ in range(N*N)]
b = [matrix_rng.random() for _ in range(N*N)]
c00 = sum(a[k] * b[k*N] for k in range(N))
record_json("matrix.json", {"a": a, "b": b, "expected": 10.0 * c00})

cache_module = b"export const init = 7;\n"
record("module-cache.mjs", cache_module)

# 10,000 independent 4 KiB files; identical block contents are valid workload inputs.
payload = bytearray(4096)
payload[:16] = b"enojs-fixture-v1"
for i in range(16, 4096):
    payload[i] = (i * 31 + SEED) & 255
for root_name in ("i02", "i04"):
    for d in range(100):
        for f in range(100):
            p = ROOT / root_name / f"d{d:03d}" / f"f{f:03d}"
            p.parent.mkdir(parents=True, exist_ok=True)
            if root_name == "i04":
                source = ROOT / "i02" / f"d{d:03d}" / f"f{f:03d}"
                if source.exists():
                    p.hardlink_to(source)
                else:
                    p.write_bytes(payload)
            else:
                p.write_bytes(payload)
oracle["fixtures"]["i02_tree"] = {"files": 10000, "bytes": 40960000, "sha256_each": hashlib.sha256(payload).hexdigest()}
oracle["fixtures"]["i04_tree"] = {"files": 10000, "bytes": 40960000, "sha256_each": hashlib.sha256(payload).hexdigest()}

record_json("oracle.json", oracle)
print(json.dumps({"fixture_count": len(oracle["fixtures"]), "root": str(ROOT),
                  "oracle_sha256": hashlib.sha256((ROOT/"oracle.json").read_bytes()).hexdigest(),
                  "disk_tree_files": 20000}, sort_keys=True))
