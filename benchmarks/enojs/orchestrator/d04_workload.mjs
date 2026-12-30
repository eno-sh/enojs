import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { performance } from "node:perf_hooks";

const env = (k, d = "") => (globalThis.Deno && !process?.versions?.eno ? Deno.env.get(k) : process.env[k]) ?? d;
const workDir = env("WORK_DIR", "/tmp");
const track = env("TRACK", "portable");
const isEno = Boolean(process?.versions?.eno);
const isBun = !isEno && Boolean(globalThis.Bun && globalThis.Bun.revision !== "eno");

async function openSqlite(dbPath) {
  if (isBun && track === "native") {
    const { Database } = await import("bun:sqlite");
    const db = new Database(dbPath);
    return {
      exec: (sql) => db.exec(sql),
      prepareGet: (sql) => {
        const stmt = db.query(sql);
        return (...args) => stmt.get(...args);
      },
      prepareRun: (sql) => {
        const stmt = db.query(sql);
        return (...args) => stmt.run(...args);
      },
      close: () => db.close(),
    };
  }
  const mod = await import("node:sqlite");
  const db = new mod.DatabaseSync(dbPath);
  return {
    exec: (sql) => db.exec(sql),
    prepareGet: (sql) => {
      const stmt = db.prepare(sql);
      return (...args) => stmt.get(...args);
    },
    prepareRun: (sql) => {
      const stmt = db.prepare(sql);
      return (...args) => stmt.run(...args);
    },
    close: () => db.close(),
  };
}

async function main() {
  const dbPath = path.join(workDir, `d04-${process.pid}-${Date.now()}.sqlite`);
  let db;
  try {
    db = await openSqlite(dbPath);
  } catch (err) {
    console.log("RESULT " + JSON.stringify({ case: "D04", status: "UNSUPPORTED", reason: String(err) }));
    return;
  }

  try {
    db.exec("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;");
    db.exec("CREATE TABLE products (id INTEGER PRIMARY KEY, category INTEGER, name TEXT, price_cents INTEGER, stock INTEGER);");
    db.exec("CREATE INDEX idx_products_cat ON products(category);");
    const insert = db.prepareRun("INSERT INTO products (id, category, name, price_cents, stock) VALUES (?, ?, ?, ?, ?)");
    db.exec("BEGIN;");
    for (let i = 0; i < 100000; i++) {
      insert(i, i % 100, `product-${i}`, 100 + (i % 9000), 1000);
    }
    db.exec("COMMIT;");

    const modeRow = db.prepareGet("PRAGMA journal_mode;")();
    const journalMode = String(Object.values(modeRow || {})[0] || "").toLowerCase();

    const sel = db.prepareGet("SELECT id, category, name, price_cents, stock FROM products WHERE id = ?");
    const upd = db.prepareRun("UPDATE products SET stock = stock - 1 WHERE id = ?");

    const ops = 5000;
    let txCount = 0;
    let selectSum = 0;
    const t0 = performance.now();
    for (let i = 0; i < ops; i++) {
      const rowId = (i * 7919) % 100000;
      if (i % 10 === 0) {
        db.exec("BEGIN;");
        upd(rowId);
        db.exec("COMMIT;");
        txCount++;
      } else {
        const row = sel(rowId);
        if (!row || row.id !== rowId) throw Error("missing row " + rowId);
        selectSum += row.category;
      }
    }
    const elapsedSeconds = (performance.now() - t0) / 1000;
    const checkRow = sel(0);
    const valid = journalMode === "wal" && txCount === 500 && checkRow && checkRow.stock === 999 && selectSum > 0;
    console.log(
      "RESULT " +
        JSON.stringify({
          case: "D04",
          track,
          operations: ops,
          elapsed_seconds: elapsedSeconds,
          primary_value: ops / elapsedSeconds,
          valid,
          metrics: { tx_count: txCount, journal_mode: journalMode },
        })
    );
  } finally {
    try { db.close(); } catch {}
    for (const suffix of ("", "-wal", "-shm")) {
      try { fs.unlinkSync(dbPath + suffix); } catch {}
    }
  }
}

main().catch((err) => {
  console.error(err?.stack || String(err));
  process.exitCode = 1;
});
