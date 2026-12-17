use crate::sqlite::{RawSqlite, SqlParam};
use crate::web_codec::{
    decode_js_value, decode_kv_key, encode_js_value, encode_kv_key, prefix_upper_bound,
    resolve_storage_subdir, resolve_storage_file,
};
use eno_js::{ErrorKind, JsValue, JsVm, ValueKind};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn ensure_kv_schema(conn: &RawSqlite) -> Result<(), String> {
    conn.exec(
        "CREATE TABLE IF NOT EXISTS _kv_meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            seq INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS _kv (
            key_blob BLOB PRIMARY KEY,
            value_blob BLOB NOT NULL,
            u64_val BLOB,
            versionstamp TEXT NOT NULL,
            expires_at_ms INTEGER
        );
        CREATE INDEX IF NOT EXISTS _idx_kv_expires ON _kv (expires_at_ms);
        INSERT OR IGNORE INTO _kv_meta (id, seq) VALUES (1, 0);",
    )
}

fn next_versionstamp(conn: &RawSqlite) -> Result<String, String> {
    conn.execute("UPDATE _kv_meta SET seq = seq + 1 WHERE id = 1", &[])?;
    let row = conn
        .query_one("SELECT seq FROM _kv_meta WHERE id = 1", &[])?
        .ok_or_else(|| "Missing _kv_meta row".to_string())?;
    let seq = row[0].as_i64().unwrap_or(1).max(1) as u64;
    Ok(format!("{seq:016x}0000"))
}

fn prune_expired_kv(conn: &RawSqlite) {
    let ts = now_ms();
    let _ = conn.execute(
        "DELETE FROM _kv WHERE expires_at_ms IS NOT NULL AND expires_at_ms <= ?",
        &[SqlParam::Int(ts)],
    );
}

fn is_kvu64(vm: &JsVm, val: JsValue, kvu64_ctor: Option<JsValue>) -> Option<u64> {
    let ctor = kvu64_ctor?;
    if !ctor.is_function() || !vm.instance_of(val, ctor).unwrap_or(false) {
        return None;
    }
    let big = vm.get(val, "value").ok()?;
    if big.kind() != ValueKind::BigInt {
        return None;
    }
    let (neg, count) = vm.bigint_to_words(big, None)?;
    if neg {
        return None;
    }
    if count == 0 {
        return Some(0);
    }
    let mut words = vec![0u64; count];
    let _ = vm.bigint_to_words(big, Some(&mut words));
    Some(words[0])
}

fn make_kvu64(vm: &JsVm, n: u64, kvu64_ctor: Option<JsValue>) -> Result<JsValue, JsValue> {
    let big = vm.bigint_u64(n);
    if let Some(ctor) = kvu64_ctor.filter(|c| c.is_function()) {
        return vm.construct(ctor, &[big]);
    }
    Ok(big)
}

fn decode_kv_value(
    vm: &JsVm,
    val_blob: &[u8],
    u64_blob: Option<&[u8]>,
    kvu64_ctor: Option<JsValue>,
) -> Result<JsValue, JsValue> {
    if let Some(bytes) = u64_blob.filter(|b| b.len() == 8) {
        let val = u64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]);
        return make_kvu64(vm, val, kvu64_ctor);
    }
    decode_js_value(vm, val_blob)
}

fn extract_u64_arg(vm: &JsVm, val: JsValue, kvu64_ctor: Option<JsValue>) -> Result<u64, JsValue> {
    if let Some(u) = is_kvu64(vm, val, kvu64_ctor) {
        return Ok(u);
    }
    if val.kind() == ValueKind::BigInt {
        let (neg, count) = vm.bigint_to_words(val, None).unwrap_or((false, 0));
        if neg || count > 1 {
            return vm.throw_range_error("KvU64 requires an unsigned 64-bit integer");
        }
        if count == 0 {
            return Ok(0);
        }
        let mut words = vec![0u64; count];
        let _ = vm.bigint_to_words(val, Some(&mut words));
        return Ok(words[0]);
    }
    if val.is_number() {
        let n = val.as_f64().unwrap_or(f64::NAN);
        if n.is_finite() && n >= 0.0 && n.fract() == 0.0 && n <= u64::MAX as f64 {
            return Ok(n as u64);
        }
    }
    vm.throw_type_error("Mutation value must be a Deno.KvU64 or unsigned 64-bit bigint")
}

fn parse_expire_at(vm: &JsVm, opts: Option<JsValue>) -> Result<Option<i64>, JsValue> {
    let Some(o) = opts.filter(|v| v.is_object_like()) else {
        return Ok(None);
    };
    let Ok(exp) = vm.get(o, "expireIn") else {
        return Ok(None);
    };
    if exp.is_undefined() || exp.is_null() {
        return Ok(None);
    }
    let ms = exp.as_f64().unwrap_or(f64::NAN);
    if !ms.is_finite() || ms < 0.0 {
        return vm.throw_type_error("expireIn must be a non-negative number");
    }
    Ok(Some(now_ms().saturating_add(ms as i64)))
}

enum KvMutation {
    Set {
        key: Vec<u8>,
        val: Vec<u8>,
        u64_bytes: Option<[u8; 8]>,
        expires_at: Option<i64>,
    },
    Delete {
        key: Vec<u8>,
    },
    Sum {
        key: Vec<u8>,
        operand: u64,
    },
    Min {
        key: Vec<u8>,
        operand: u64,
    },
    Max {
        key: Vec<u8>,
        operand: u64,
    },
}

pub fn register_eno_kv(vm: &JsVm) -> Result<JsValue, JsValue> {
    let g = vm.global();
    if let Ok(existing) = vm.get(g, "__enoKvModule") {
        if existing.is_object_like() {
            return Ok(existing);
        }
    }

    let native = vm.create_object();
    let conns: Rc<RefCell<HashMap<u64, RawSqlite>>> = Rc::new(RefCell::new(HashMap::new()));
    let next_id: Rc<RefCell<u64>> = Rc::new(RefCell::new(1));

    let c_open = conns.clone();
    let id_open = next_id.clone();
    vm.set_method(native, "open", 1, move |vm, _, args| {
        let path_str = match args.first().filter(|v| !v.is_undefined() && !v.is_null()) {
            Some(&p) => vm.to_utf8(p)?,
            None => resolve_storage_file(Some(vm), "ENO_KV_PATH", "kv.sqlite")
                .to_string_lossy()
                .into_owned(),
        };
        let conn = RawSqlite::open(&path_str)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        ensure_kv_schema(&conn).map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        let mut id_g = id_open.borrow_mut();
        let id = *id_g;
        *id_g += 1;
        c_open.borrow_mut().insert(id, conn);
        Ok(vm.number(id as f64))
    })?;

    let c_close = conns.clone();
    vm.set_method(native, "close", 1, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        c_close.borrow_mut().remove(&id);
        Ok(vm.undefined())
    })?;

    let c_get = conns.clone();
    vm.set_method(native, "get", 3, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let key_arr = args[1];
        let kvu64_ctor = args.get(2).copied();
        let k_blob = encode_kv_key(vm, key_arr)?;
        let guard = c_get.borrow();
        let Some(conn) = guard.get(&id) else {
            return vm.throw_error("Kv connection is closed");
        };
        prune_expired_kv(conn);
        let row = conn
            .query_one(
                "SELECT value_blob, u64_val, versionstamp FROM _kv WHERE key_blob = ?",
                &[SqlParam::Blob(&k_blob)],
            )
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        let out = vm.create_object();
        vm.set(out, "key", decode_kv_key(vm, &k_blob)?)?;
        if let Some(r) = row {
            let vb = r[0].clone().into_blob().unwrap_or_default();
            let u64b = r[1].clone().into_blob();
            let vs = r[2].as_str().unwrap_or("00000000000000000000");
            let js_val = decode_kv_value(vm, &vb, u64b.as_deref(), kvu64_ctor)?;
            vm.set(out, "value", js_val)?;
            vm.set_str(out, "versionstamp", vs)?;
        } else {
            vm.set(out, "value", vm.null())?;
            vm.set(out, "versionstamp", vm.null())?;
        }
        Ok(out)
    })?;

    let c_set = conns.clone();
    vm.set_method(native, "set", 5, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let k_blob = encode_kv_key(vm, args[1])?;
        let val = args[2];
        let opts = args.get(3).copied();
        let kvu64_ctor = args.get(4).copied();
        let expires_at = parse_expire_at(vm, opts)?;
        let u64_bytes = is_kvu64(vm, val, kvu64_ctor).map(u64::to_be_bytes);
        let val_blob = if let Some(b) = u64_bytes {
            b.to_vec()
        } else {
            encode_js_value(vm, val)?
        };

        let guard = c_set.borrow();
        let Some(conn) = guard.get(&id) else {
            return vm.throw_error("Kv connection is closed");
        };
        let vs = conn
            .with_tx(true, |tx| {
                prune_expired_kv(tx);
                let vs = next_versionstamp(tx)?;
                tx.execute(
                    "INSERT OR REPLACE INTO _kv (key_blob, value_blob, u64_val, versionstamp, expires_at_ms) VALUES (?, ?, ?, ?, ?)",
                    &[
                        SqlParam::Blob(&k_blob),
                        SqlParam::Blob(&val_blob),
                        match u64_bytes.as_ref() {
                            Some(b) => SqlParam::Blob(b),
                            None => SqlParam::Null,
                        },
                        SqlParam::Text(&vs),
                        match expires_at {
                            Some(ts) => SqlParam::Int(ts),
                            None => SqlParam::Null,
                        },
                    ],
                )?;
                Ok(vs)
            })
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;

        let out = vm.create_object();
        vm.set(out, "ok", vm.bool(true))?;
        vm.set_str(out, "versionstamp", &vs)?;
        Ok(out)
    })?;

    let c_del = conns.clone();
    vm.set_method(native, "delete", 2, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let k_blob = encode_kv_key(vm, args[1])?;
        let guard = c_del.borrow();
        let Some(conn) = guard.get(&id) else {
            return vm.throw_error("Kv connection is closed");
        };
        conn.execute("DELETE FROM _kv WHERE key_blob = ?", &[SqlParam::Blob(&k_blob)])
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        Ok(vm.undefined())
    })?;

    // listQuery(id, selector, options, kvu64Ctor) -> [{ key, value, versionstamp, cursorHex }, ...]
    let c_list = conns.clone();
    vm.set_method(native, "listQuery", 4, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let selector = args[1];
        let options = args.get(2).copied().filter(|v| v.is_object_like());
        let kvu64_ctor = args.get(3).copied();

        if !selector.is_object_like() {
            return vm.throw_type_error("Kv.list selector must be an object");
        }
        let prefix = vm
            .get(selector, "prefix")
            .ok()
            .filter(|v| !v.is_undefined() && !v.is_null())
            .map(|v| encode_kv_key(vm, v))
            .transpose()?;
        let start = vm
            .get(selector, "start")
            .ok()
            .filter(|v| !v.is_undefined() && !v.is_null())
            .map(|v| encode_kv_key(vm, v))
            .transpose()?;
        let end = vm
            .get(selector, "end")
            .ok()
            .filter(|v| !v.is_undefined() && !v.is_null())
            .map(|v| encode_kv_key(vm, v))
            .transpose()?;

        let mut lower: Option<Vec<u8>> = prefix.clone();
        let mut lower_open = false;
        if let Some(s) = start {
            lower = Some(match lower {
                Some(p) if p > s => p,
                _ => s,
            });
        }
        let mut upper: Option<Vec<u8>> = prefix.as_deref().map(prefix_upper_bound);
        if let Some(e) = end {
            upper = Some(match upper {
                Some(u) if u < e => u,
                _ => e,
            });
        }

        let reverse = options
            .and_then(|o| vm.get(o, "reverse").ok())
            .is_some_and(JsValue::to_bool);
        let limit = options
            .and_then(|o| vm.get(o, "limit").ok())
            .filter(|v| !v.is_undefined() && !v.is_null())
            .and_then(|v| v.as_f64())
            .map(|n| n.max(0.0) as usize);
        let cursor_hex = options
            .and_then(|o| vm.get(o, "cursor").ok())
            .filter(|v| !v.is_undefined() && !v.is_null())
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty());

        if let Some(ch) = cursor_hex {
            let cur_bytes = hex::decode(&ch)
                .map_err(|_| vm.create_error(ErrorKind::TypeError, "Invalid KV list cursor", None))?;
            if reverse {
                upper = Some(match upper {
                    Some(u) if u <= cur_bytes => u,
                    _ => cur_bytes,
                });
            } else {
                let take_cur = match lower {
                    Some(ref l) => cur_bytes >= *l,
                    None => true,
                };
                if take_cur {
                    lower = Some(cur_bytes);
                    lower_open = true;
                }
            }
        }

        let guard = c_list.borrow();
        let Some(conn) = guard.get(&id) else {
            return vm.throw_error("Kv connection is closed");
        };
        prune_expired_kv(conn);

        let mut clauses = Vec::new();
        let mut blobs = Vec::new();
        if let Some(ref l) = lower {
            clauses.push(format!("key_blob {} ?", if lower_open { ">" } else { ">=" }));
            blobs.push(l.clone());
        }
        if let Some(ref u) = upper {
            clauses.push("key_blob < ?".to_string());
            blobs.push(u.clone());
        }
        let where_clause = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        let order = if reverse { "DESC" } else { "ASC" };
        let limit_clause = limit.map_or(String::new(), |n| format!("LIMIT {n}"));
        let sql = format!(
            "SELECT key_blob, value_blob, u64_val, versionstamp FROM _kv {where_clause} ORDER BY key_blob {order} {limit_clause}"
        );
        let params: Vec<SqlParam<'_>> = blobs.iter().map(|b| SqlParam::Blob(b)).collect();
        let rows = conn
            .query(&sql, &params)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let kb = r[0].clone().into_blob().unwrap_or_default();
            let vb = r[1].clone().into_blob().unwrap_or_default();
            let u64b = r[2].clone().into_blob();
            let vs = r[3].as_str().unwrap_or("");
            let item = vm.create_object();
            vm.set(item, "key", decode_kv_key(vm, &kb)?)?;
            vm.set(item, "value", decode_kv_value(vm, &vb, u64b.as_deref(), kvu64_ctor)?)?;
            vm.set_str(item, "versionstamp", vs)?;
            vm.set_str(item, "cursorHex", &hex::encode(&kb))?;
            out.push(item);
        }
        Ok(vm.create_array(&out))
    })?;

    // atomicCommit(id, checksArr, mutsArr, kvu64Ctor) -> { ok, versionstamp? }
    let c_atomic = conns;
    vm.set_method(native, "atomicCommit", 4, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let checks_arr = args[1];
        let muts_arr = args[2];
        let kvu64_ctor = args.get(3).copied();

        let check_len = vm.array_len(checks_arr).unwrap_or(0);
        let mut checks: Vec<(Vec<u8>, Option<String>)> = Vec::with_capacity(check_len);
        for i in 0..check_len {
            let c = vm.get_index(checks_arr, i as u32)?;
            let key_arr = vm.get(c, "key")?;
            let vs_v = vm.get(c, "versionstamp")?;
            let vs = if vs_v.is_null() || vs_v.is_undefined() {
                None
            } else {
                Some(vm.to_utf8(vs_v)?)
            };
            checks.push((encode_kv_key(vm, key_arr)?, vs));
        }

        let mut_len = vm.array_len(muts_arr).unwrap_or(0);
        let mut mutations: Vec<KvMutation> = Vec::with_capacity(mut_len);
        for i in 0..mut_len {
            let m = vm.get_index(muts_arr, i as u32)?;
            let kind = vm.to_utf8(vm.get(m, "type")?)?;
            let key_blob = encode_kv_key(vm, vm.get(m, "key")?)?;
            match kind.as_str() {
                "set" => {
                    let val = vm.get(m, "value")?;
                    let expire_v = vm.get(m, "expireIn").ok();
                    let expires_at = expire_v
                        .filter(|v| !v.is_undefined() && !v.is_null())
                        .and_then(|v| v.as_f64())
                        .filter(|n| n.is_finite() && *n >= 0.0)
                        .map(|n| now_ms().saturating_add(n as i64));
                    let u64_bytes = is_kvu64(vm, val, kvu64_ctor).map(u64::to_be_bytes);
                    let val_blob = if let Some(b) = u64_bytes {
                        b.to_vec()
                    } else {
                        encode_js_value(vm, val)?
                    };
                    mutations.push(KvMutation::Set {
                        key: key_blob,
                        val: val_blob,
                        u64_bytes,
                        expires_at,
                    });
                }
                "delete" => mutations.push(KvMutation::Delete { key: key_blob }),
                "sum" => {
                    let op = extract_u64_arg(vm, vm.get(m, "value")?, kvu64_ctor)?;
                    mutations.push(KvMutation::Sum {
                        key: key_blob,
                        operand: op,
                    });
                }
                "min" => {
                    let op = extract_u64_arg(vm, vm.get(m, "value")?, kvu64_ctor)?;
                    mutations.push(KvMutation::Min {
                        key: key_blob,
                        operand: op,
                    });
                }
                "max" => {
                    let op = extract_u64_arg(vm, vm.get(m, "value")?, kvu64_ctor)?;
                    mutations.push(KvMutation::Max {
                        key: key_blob,
                        operand: op,
                    });
                }
                other => {
                    return vm.throw_type_error(&format!("Unknown KV mutation type '{other}'"));
                }
            }
        }

        let guard = c_atomic.borrow();
        let Some(conn) = guard.get(&id) else {
            return vm.throw_error("Kv connection is closed");
        };

        let commit_res: Result<Option<String>, String> = conn.with_tx(true, |tx| {
            prune_expired_kv(tx);
            for (kb, expected_vs) in &checks {
                let cur = tx
                    .query_one("SELECT versionstamp FROM _kv WHERE key_blob = ?", &[SqlParam::Blob(kb)])?
                    .and_then(|r| r[0].as_str().map(str::to_string));
                if cur.as_deref() != expected_vs.as_deref() {
                    return Ok(None);
                }
            }
            let vs = next_versionstamp(tx)?;
            for m in &mutations {
                match m {
                    KvMutation::Set {
                        key,
                        val,
                        u64_bytes,
                        expires_at,
                    } => {
                        tx.execute(
                            "INSERT OR REPLACE INTO _kv (key_blob, value_blob, u64_val, versionstamp, expires_at_ms) VALUES (?, ?, ?, ?, ?)",
                            &[
                                SqlParam::Blob(key),
                                SqlParam::Blob(val),
                                match u64_bytes.as_ref() {
                                    Some(b) => SqlParam::Blob(b),
                                    None => SqlParam::Null,
                                },
                                SqlParam::Text(&vs),
                                match *expires_at {
                                    Some(ts) => SqlParam::Int(ts),
                                    None => SqlParam::Null,
                                },
                            ],
                        )?;
                    }
                    KvMutation::Delete { key } => {
                        tx.execute("DELETE FROM _kv WHERE key_blob = ?", &[SqlParam::Blob(key)])?;
                    }
                    KvMutation::Sum { key, operand }
                    | KvMutation::Min { key, operand }
                    | KvMutation::Max { key, operand } => {
                        let existing_row = tx.query_one(
                            "SELECT u64_val FROM _kv WHERE key_blob = ?",
                            &[SqlParam::Blob(key)],
                        )?;
                        let cur_u64 = match existing_row {
                            None => 0u64,
                            Some(row) => match row[0].clone().into_blob() {
                                Some(b) if b.len() == 8 => {
                                    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
                                }
                                _ => return Err("Cannot apply atomic numeric mutation to non-KvU64 key".to_string()),
                            },
                        };
                        let next_u64 = match m {
                            KvMutation::Sum { .. } => cur_u64.wrapping_add(*operand),
                            KvMutation::Min { .. } => cur_u64.min(*operand),
                            KvMutation::Max { .. } => cur_u64.max(*operand),
                            _ => unreachable!(),
                        };
                        let bytes = next_u64.to_be_bytes();
                        tx.execute(
                            "INSERT OR REPLACE INTO _kv (key_blob, value_blob, u64_val, versionstamp, expires_at_ms) VALUES (?, ?, ?, ?, NULL)",
                            &[
                                SqlParam::Blob(key),
                                SqlParam::Blob(&bytes),
                                SqlParam::Blob(&bytes),
                                SqlParam::Text(&vs),
                            ],
                        )?;
                    }
                }
            }
            Ok(Some(vs))
        });

        let out = vm.create_object();
        match commit_res.map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))? {
            Some(vs) => {
                vm.set(out, "ok", vm.bool(true))?;
                vm.set_str(out, "versionstamp", &vs)?;
            }
            None => {
                vm.set(out, "ok", vm.bool(false))?;
            }
        }
        Ok(out)
    })?;

    let init_fn = vm.eval_script(
        r#"(function(g, native) {
          class KvU64 {
            constructor(value) {
              if (typeof value !== "bigint" || value < 0n || value > 0xffffffffffffffffn) {
                throw new RangeError("KvU64 value must be a bigint between 0n and 2^64-1");
              }
              this.value = value;
              Object.freeze(this);
            }
            valueOf() { return this.value; }
            toString() { return this.value.toString(); }
            toJSON() { return this.value.toString(); }
            get [Symbol.toStringTag]() { return "KvU64"; }
          }

          class KvListIterator {
            constructor(kv, selector, options) {
              this._kv = kv;
              this._selector = selector;
              this._options = options || {};
              this._cursor = this._options.cursor || "";
              this._rows = null;
              this._idx = 0;
            }
            get cursor() { return this._cursor; }
            _load() {
              if (this._rows === null) {
                this._kv._ensureOpen();
                this._rows = native.listQuery(this._kv._id, this._selector, this._options, KvU64);
              }
            }
            async next() {
              this._load();
              if (this._idx >= this._rows.length) {
                return { value: undefined, done: true };
              }
              const row = this._rows[this._idx++];
              this._cursor = row.cursorHex;
              return {
                value: { key: row.key, value: row.value, versionstamp: row.versionstamp },
                done: false
              };
            }
            [Symbol.asyncIterator]() { return this; }
          }

          class AtomicOperation {
            constructor(kv) {
              this._kv = kv;
              this._checks = [];
              this._mutations = [];
              this._enqueues = [];
            }
            check(...checks) {
              for (const c of checks) {
                this._checks.push({ key: c.key, versionstamp: c.versionstamp ?? null });
              }
              return this;
            }
            mutate(...mutations) {
              for (const m of mutations) {
                this._mutations.push({
                  type: m.type,
                  key: m.key,
                  value: m.value,
                  expireIn: m.expireIn
                });
              }
              return this;
            }
            set(key, value, options) {
              this._mutations.push({ type: "set", key, value, expireIn: options?.expireIn });
              return this;
            }
            delete(key) {
              this._mutations.push({ type: "delete", key });
              return this;
            }
            sum(key, value) {
              this._mutations.push({ type: "sum", key, value });
              return this;
            }
            min(key, value) {
              this._mutations.push({ type: "min", key, value });
              return this;
            }
            max(key, value) {
              this._mutations.push({ type: "max", key, value });
              return this;
            }
            enqueue(value, options) {
              this._enqueues.push({ value, options });
              return this;
            }
            async commit() {
              this._kv._ensureOpen();
              const res = native.atomicCommit(this._kv._id, this._checks, this._mutations, KvU64);
              if (res.ok && this._enqueues.length > 0) {
                for (const q of this._enqueues) {
                  await this._kv.enqueue(q.value, q.options);
                }
              }
              return res;
            }
          }

          class Kv {
            constructor(id) {
              this._id = id;
              this._closed = false;
              this._queueHandlers = [];
              this._pendingQueue = [];
            }
            _ensureOpen() {
              if (this._closed) throw new TypeError("Kv database is closed");
            }
            async get(key) {
              this._ensureOpen();
              return native.get(this._id, key, KvU64);
            }
            async getMany(keys) {
              this._ensureOpen();
              const out = [];
              for (const k of keys) out.push(native.get(this._id, k, KvU64));
              return out;
            }
            async set(key, value, options) {
              this._ensureOpen();
              return native.set(this._id, key, value, options, KvU64);
            }
            async delete(key) {
              this._ensureOpen();
              native.delete(this._id, key);
            }
            list(selector, options) {
              this._ensureOpen();
              return new KvListIterator(this, selector, options);
            }
            atomic() {
              this._ensureOpen();
              return new AtomicOperation(this);
            }
            async enqueue(value, options = {}) {
              this._ensureOpen();
              const delay = Math.max(0, Number(options?.delay ?? 0) || 0);
              const payload = g.structuredClone ? g.structuredClone(value) : value;
              const dispatch = () => {
                if (this._closed) return;
                if (this._queueHandlers.length > 0) {
                  for (const h of this._queueHandlers) {
                    Promise.resolve(h(payload)).catch(() => {});
                  }
                } else {
                  this._pendingQueue.push(payload);
                }
              };
              if (delay > 0) setTimeout(dispatch, delay);
              else queueMicrotask(dispatch);
              return { ok: true, versionstamp: "00000000000000000000" };
            }
            listenQueue(handler) {
              this._ensureOpen();
              this._queueHandlers.push(handler);
              while (this._pendingQueue.length > 0) {
                const msg = this._pendingQueue.shift();
                queueMicrotask(() => Promise.resolve(handler(msg)).catch(() => {}));
              }
              return Promise.resolve();
            }
            close() {
              if (this._closed) return;
              this._closed = true;
              native.close(this._id);
            }
            get [Symbol.toStringTag]() { return "Kv"; }
          }

          async function openKv(path) {
            const id = native.open(path);
            return new Kv(id);
          }

          return { openKv, Kv, KvU64, KvListIterator, AtomicOperation };
        })"#,
        "<eno-kv>",
    )?;
    let mod_obj = vm.call(init_fn, vm.undefined(), &[g, native])?;
    let _ = vm.set(g, "__enoKvModule", mod_obj);
    Ok(mod_obj)
}

// ============================================================================
// Web Storage (`localStorage`, `sessionStorage`) & Cache API (`caches`)
// ============================================================================

fn with_lazy_db<T>(
    vm: &JsVm,
    slot: &Rc<RefCell<Option<(String, RawSqlite)>>>,
    path_fn: impl FnOnce(&JsVm) -> String,
    init_fn: impl FnOnce(&RawSqlite) -> Result<(), String>,
    f: impl FnOnce(&RawSqlite) -> Result<T, String>,
) -> Result<T, JsValue> {
    let desired = path_fn(vm);
    let mut guard = slot.borrow_mut();
    if guard.as_ref().is_none_or(|(p, _)| p != &desired) {
        let conn = RawSqlite::open(&desired)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        init_fn(&conn).map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        *guard = Some((desired, conn));
    }
    f(&guard.as_ref().unwrap().1).map_err(|e| vm.create_error(ErrorKind::Error, &e, None))
}

pub fn install_web_storage_and_caches(vm: &JsVm) -> Result<(), JsValue> {
    let g = vm.global();
    let ls_native = vm.create_object();
    let ls_slot: Rc<RefCell<Option<(String, RawSqlite)>>> = Rc::new(RefCell::new(None));
    let ls_path_fn = |vm: &JsVm| {
        resolve_storage_file(Some(vm), "ENO_LOCALSTORAGE_PATH", "localstorage.sqlite")
            .to_string_lossy()
            .into_owned()
    };
    let init_ls = |conn: &RawSqlite| {
        conn.exec(
            "CREATE TABLE IF NOT EXISTS _ls (
                idx INTEGER PRIMARY KEY AUTOINCREMENT,
                k TEXT UNIQUE NOT NULL,
                v TEXT NOT NULL
            );",
        )
    };

    let c1 = ls_slot.clone();
    vm.set_method(ls_native, "len", 0, move |vm, _, _| {
        let r = with_lazy_db(vm, &c1, ls_path_fn, init_ls, |conn| {
            conn.query_one("SELECT COUNT(*) FROM _ls", &[])
        })?;
        Ok(vm.int32(r.and_then(|v| v[0].as_i64()).unwrap_or(0) as i32))
    })?;

    let c2 = ls_slot.clone();
    vm.set_method(ls_native, "key", 1, move |vm, _, args| {
        let idx = args[0].as_f64().unwrap_or(-1.0) as i64;
        if idx < 0 {
            return Ok(vm.null());
        }
        let r = with_lazy_db(vm, &c2, ls_path_fn, init_ls, |conn| {
            conn.query_one(
                "SELECT k FROM _ls ORDER BY idx ASC LIMIT 1 OFFSET ?",
                &[SqlParam::Int(idx)],
            )
        })?;
        Ok(match r.and_then(|v| v[0].as_str().map(str::to_string)) {
            Some(k) => vm.string(&k),
            None => vm.null(),
        })
    })?;

    let c3 = ls_slot.clone();
    vm.set_method(ls_native, "keys", 0, move |vm, _, _| {
        let rows = with_lazy_db(vm, &c3, ls_path_fn, init_ls, |conn| {
            conn.query("SELECT k FROM _ls ORDER BY idx ASC", &[])
        })?;
        let arr: Vec<JsValue> = rows
            .into_iter()
            .filter_map(|r| r[0].as_str().map(|s| vm.string(s)))
            .collect();
        Ok(vm.create_array(&arr))
    })?;

    let c4 = ls_slot.clone();
    vm.set_method(ls_native, "getItem", 1, move |vm, _, args| {
        let k = vm.to_utf8(args[0])?;
        let r = with_lazy_db(vm, &c4, ls_path_fn, init_ls, |conn| {
            conn.query_one("SELECT v FROM _ls WHERE k = ?", &[SqlParam::Text(&k)])
        })?;
        Ok(match r.and_then(|v| v[0].as_str().map(str::to_string)) {
            Some(v) => vm.string(&v),
            None => vm.null(),
        })
    })?;

    let c5 = ls_slot.clone();
    vm.set_method(ls_native, "setItem", 2, move |vm, _, args| {
        let k = vm.to_utf8(args[0])?;
        let v = vm.to_utf8(args[1])?;
        with_lazy_db(vm, &c5, ls_path_fn, init_ls, |conn| {
            conn.execute(
                "INSERT INTO _ls (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                &[SqlParam::Text(&k), SqlParam::Text(&v)],
            )
        })?;
        Ok(vm.undefined())
    })?;

    let c6 = ls_slot.clone();
    vm.set_method(ls_native, "removeItem", 1, move |vm, _, args| {
        let k = vm.to_utf8(args[0])?;
        with_lazy_db(vm, &c6, ls_path_fn, init_ls, |conn| {
            conn.execute("DELETE FROM _ls WHERE k = ?", &[SqlParam::Text(&k)])
        })?;
        Ok(vm.undefined())
    })?;

    let c7 = ls_slot;
    vm.set_method(ls_native, "clear", 0, move |vm, _, _| {
        with_lazy_db(vm, &c7, ls_path_fn, init_ls, |conn| conn.execute("DELETE FROM _ls", &[]))?;
        Ok(vm.undefined())
    })?;

    // CacheStorage SQLite backend (lazy init)
    let cache_native = vm.create_object();
    let cache_slot: Rc<RefCell<Option<(String, RawSqlite)>>> = Rc::new(RefCell::new(None));
    let cache_path_fn = |vm: &JsVm| {
        resolve_storage_subdir(Some(vm), "ENO_CACHE_DIR", "caches")
            .join("caches.sqlite")
            .to_string_lossy()
            .into_owned()
    };
    let init_cache = |conn: &RawSqlite| {
        conn.exec(
            "CREATE TABLE IF NOT EXISTS _caches (name TEXT PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS _cache_entries (
                cache_name TEXT NOT NULL,
                url TEXT NOT NULL,
                method TEXT NOT NULL,
                req_headers TEXT NOT NULL,
                status INTEGER NOT NULL,
                status_text TEXT NOT NULL,
                res_headers TEXT NOT NULL,
                body BLOB NOT NULL,
                PRIMARY KEY (cache_name, url, method),
                FOREIGN KEY (cache_name) REFERENCES _caches(name) ON DELETE CASCADE
            );",
        )
    };

    let cc1 = cache_slot.clone();
    vm.set_method(cache_native, "openCache", 1, move |vm, _, args| {
        let name = vm.to_utf8(args[0])?;
        with_lazy_db(vm, &cc1, cache_path_fn, init_cache, |conn| {
            conn.execute("INSERT OR IGNORE INTO _caches (name) VALUES (?)", &[SqlParam::Text(&name)])
        })?;
        Ok(vm.undefined())
    })?;

    let cc2 = cache_slot.clone();
    vm.set_method(cache_native, "hasCache", 1, move |vm, _, args| {
        let name = vm.to_utf8(args[0])?;
        let r = with_lazy_db(vm, &cc2, cache_path_fn, init_cache, |conn| {
            conn.query_one("SELECT 1 FROM _caches WHERE name = ?", &[SqlParam::Text(&name)])
        })?;
        Ok(vm.bool(r.is_some()))
    })?;

    let cc3 = cache_slot.clone();
    vm.set_method(cache_native, "deleteCache", 1, move |vm, _, args| {
        let name = vm.to_utf8(args[0])?;
        let n = with_lazy_db(vm, &cc3, cache_path_fn, init_cache, |conn| {
            conn.execute("DELETE FROM _caches WHERE name = ?", &[SqlParam::Text(&name)])
        })?;
        Ok(vm.bool(n > 0))
    })?;

    let cc4 = cache_slot.clone();
    vm.set_method(cache_native, "listCaches", 0, move |vm, _, _| {
        let rows = with_lazy_db(vm, &cc4, cache_path_fn, init_cache, |conn| {
            conn.query("SELECT name FROM _caches ORDER BY rowid ASC", &[])
        })?;
        let arr: Vec<JsValue> = rows
            .into_iter()
            .filter_map(|r| r[0].as_str().map(|s| vm.string(s)))
            .collect();
        Ok(vm.create_array(&arr))
    })?;

    let cc5 = cache_slot.clone();
    vm.set_method(cache_native, "putEntry", 8, move |vm, _, args| {
        let cname = vm.to_utf8(args[0])?;
        let url = vm.to_utf8(args[1])?;
        let method = vm.to_utf8(args[2])?;
        let req_h = vm.to_utf8(args[3])?;
        let status = args[4].as_f64().unwrap_or(200.0) as i64;
        let status_text = vm.to_utf8(args[5])?;
        let res_h = vm.to_utf8(args[6])?;
        let body = vm.extract_bytes(args[7]).unwrap_or_default();
        with_lazy_db(vm, &cc5, cache_path_fn, init_cache, |conn| {
            conn.execute("INSERT OR IGNORE INTO _caches (name) VALUES (?)", &[SqlParam::Text(&cname)])?;
            conn.execute(
                "INSERT OR REPLACE INTO _cache_entries (cache_name, url, method, req_headers, status, status_text, res_headers, body) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                &[
                    SqlParam::Text(&cname),
                    SqlParam::Text(&url),
                    SqlParam::Text(&method),
                    SqlParam::Text(&req_h),
                    SqlParam::Int(status),
                    SqlParam::Text(&status_text),
                    SqlParam::Text(&res_h),
                    SqlParam::Blob(&body),
                ],
            )
        })?;
        Ok(vm.undefined())
    })?;

    let cc6 = cache_slot.clone();
    vm.set_method(cache_native, "getEntries", 1, move |vm, _, args| {
        let cname = args
            .first()
            .filter(|v| !v.is_undefined() && !v.is_null())
            .map(|v| vm.to_utf8(*v))
            .transpose()?;
        let rows = with_lazy_db(vm, &cc6, cache_path_fn, init_cache, |conn| match cname.as_deref() {
            Some(c) => conn.query(
                "SELECT url, method, req_headers, status, status_text, res_headers, body FROM _cache_entries WHERE cache_name = ? ORDER BY rowid ASC",
                &[SqlParam::Text(c)],
            ),
            None => conn.query(
                "SELECT url, method, req_headers, status, status_text, res_headers, body FROM _cache_entries ORDER BY rowid ASC",
                &[],
            ),
        })?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let item = vm.create_object();
            vm.set_str(item, "url", r[0].as_str().unwrap_or(""))?;
            vm.set_str(item, "method", r[1].as_str().unwrap_or("GET"))?;
            vm.set_str(item, "reqHeaders", r[2].as_str().unwrap_or("[]"))?;
            vm.set(item, "status", vm.int32(r[3].as_i64().unwrap_or(200) as i32))?;
            vm.set_str(item, "statusText", r[4].as_str().unwrap_or(""))?;
            vm.set_str(item, "resHeaders", r[5].as_str().unwrap_or("[]"))?;
            let b = r[6].clone().into_blob().unwrap_or_default();
            vm.set(item, "body", vm.create_uint8_array(&b)?)?;
            out.push(item);
        }
        Ok(vm.create_array(&out))
    })?;

    let cc7 = cache_slot;
    vm.set_method(cache_native, "deleteEntry", 3, move |vm, _, args| {
        let cname = vm.to_utf8(args[0])?;
        let url = vm.to_utf8(args[1])?;
        let method = args
            .get(2)
            .filter(|v| !v.is_undefined() && !v.is_null())
            .map(|v| vm.to_utf8(*v))
            .transpose()?;
        let n = with_lazy_db(vm, &cc7, cache_path_fn, init_cache, |conn| match method.as_deref() {
            Some(m) => conn.execute(
                "DELETE FROM _cache_entries WHERE cache_name = ? AND url = ? AND method = ?",
                &[SqlParam::Text(&cname), SqlParam::Text(&url), SqlParam::Text(m)],
            ),
            None => conn.execute(
                "DELETE FROM _cache_entries WHERE cache_name = ? AND url = ?",
                &[SqlParam::Text(&cname), SqlParam::Text(&url)],
            ),
        })?;
        Ok(vm.bool(n > 0))
    })?;

    let install_js = vm.eval_script(
        r#"(function(g, lsNative, cacheNative) {
          class Storage {
            constructor(backend) { this._backend = backend; }
            get length() { return this._backend.len(); }
            key(index) { return this._backend.key(Number(index)); }
            getItem(k) { return this._backend.getItem(String(k)); }
            setItem(k, v) { this._backend.setItem(String(k), String(v)); }
            removeItem(k) { this._backend.removeItem(String(k)); }
            clear() { this._backend.clear(); }
            get [Symbol.toStringTag]() { return "Storage"; }
          }

          function wrapStorageProxy(backend) {
            const target = new Storage(backend);
            const reserved = new Set(["length", "key", "getItem", "setItem", "removeItem", "clear", "_backend"]);
            return new Proxy(target, {
              get(t, prop, receiver) {
                if (typeof prop === "symbol" || reserved.has(prop)) {
                  const val = Reflect.get(t, prop, t);
                  return typeof val === "function" ? val.bind(t) : val;
                }
                const item = t._backend.getItem(String(prop));
                return item === null ? undefined : item;
              },
              set(t, prop, val) {
                if (typeof prop === "symbol" || reserved.has(prop)) return Reflect.set(t, prop, val);
                t._backend.setItem(String(prop), String(val));
                return true;
              },
              deleteProperty(t, prop) {
                if (typeof prop === "symbol" || reserved.has(prop)) return Reflect.deleteProperty(t, prop);
                t._backend.removeItem(String(prop));
                return true;
              },
              has(t, prop) {
                if (typeof prop === "symbol" || reserved.has(prop)) return prop in t;
                return t._backend.getItem(String(prop)) !== null;
              },
              ownKeys(t) { return t._backend.keys(); },
              getOwnPropertyDescriptor(t, prop) {
                if (typeof prop === "symbol" || reserved.has(prop)) return Reflect.getOwnPropertyDescriptor(t, prop);
                const val = t._backend.getItem(String(prop));
                if (val === null) return undefined;
                return { value: val, writable: true, enumerable: true, configurable: true };
              }
            });
          }

          const memMap = new Map();
          const memBackend = {
            len: () => memMap.size,
            key: (i) => {
              if (!Number.isInteger(i) || i < 0 || i >= memMap.size) return null;
              let idx = 0;
              for (const k of memMap.keys()) { if (idx++ === i) return k; }
              return null;
            },
            keys: () => Array.from(memMap.keys()),
            getItem: (k) => memMap.has(k) ? memMap.get(k) : null,
            setItem: (k, v) => { memMap.set(k, v); },
            removeItem: (k) => { memMap.delete(k); },
            clear: () => { memMap.clear(); }
          };

          g.Storage = Storage;
          g.localStorage = wrapStorageProxy(lsNative);
          g.sessionStorage = wrapStorageProxy(memBackend);

          function stripSearch(u) {
            const idx = String(u).indexOf("?");
            return idx === -1 ? String(u) : String(u).slice(0, idx);
          }

          function normalizeReq(req) {
            if (req instanceof g.Request) return req;
            return new g.Request(String(req));
          }

          function matchUrl(entryUrl, reqUrl, ignoreSearch) {
            return ignoreSearch ? stripSearch(entryUrl) === stripSearch(reqUrl) : entryUrl === reqUrl;
          }

          function entryToResponse(e) {
            const r = new g.Response(e.body.byteLength > 0 ? e.body : null, {
              status: e.status,
              statusText: e.statusText,
              headers: JSON.parse(e.resHeaders)
            });
            r.url = e.url;
            return r;
          }

          class Cache {
            constructor(name) { this._name = name; }
            async put(request, response) {
              const req = normalizeReq(request);
              if (req.method !== "GET") {
                throw new TypeError("Cache.put only supports GET requests");
              }
              if (!(response instanceof g.Response)) {
                throw new TypeError("Cache.put requires a Response");
              }
              if (response.status === 206) {
                throw new TypeError("Cache.put cannot store 206 Partial Content");
              }
              const clone = response.clone();
              const bytes = await clone.bytes();
              const reqHdrs = Array.from(req.headers.entries());
              const resHdrs = Array.from(response.headers.entries());
              cacheNative.putEntry(
                this._name,
                req.url,
                req.method,
                JSON.stringify(reqHdrs),
                response.status,
                response.statusText || "",
                JSON.stringify(resHdrs),
                bytes
              );
            }
            async matchAll(request, options = {}) {
              const entries = cacheNative.getEntries(this._name);
              if (request === undefined) {
                return entries.map(entryToResponse);
              }
              const req = normalizeReq(request);
              const ignoreSearch = Boolean(options?.ignoreSearch);
              const ignoreMethod = Boolean(options?.ignoreMethod);
              const out = [];
              for (const e of entries) {
                if (!ignoreMethod && e.method !== req.method) continue;
                if (matchUrl(e.url, req.url, ignoreSearch)) out.push(entryToResponse(e));
              }
              return out;
            }
            async match(request, options = {}) {
              const res = await this.matchAll(request, options);
              return res.length > 0 ? res[0] : undefined;
            }
            async add(request) {
              const req = normalizeReq(request);
              const resp = await g.fetch(req);
              if (!resp.ok) throw new TypeError(`Cache.add failed with status ${resp.status}`);
              await this.put(req, resp);
            }
            async addAll(requests) {
              for (const r of requests) await this.add(r);
            }
            async delete(request, options = {}) {
              const req = normalizeReq(request);
              const ignoreSearch = Boolean(options?.ignoreSearch);
              const ignoreMethod = Boolean(options?.ignoreMethod);
              const entries = cacheNative.getEntries(this._name);
              let deleted = false;
              for (const e of entries) {
                if (!ignoreMethod && e.method !== req.method) continue;
                if (matchUrl(e.url, req.url, ignoreSearch)) {
                  if (cacheNative.deleteEntry(this._name, e.url, e.method)) deleted = true;
                }
              }
              return deleted;
            }
            async keys(request, options = {}) {
              const entries = cacheNative.getEntries(this._name);
              const filtered = request === undefined
                ? entries
                : entries.filter((e) => {
                    const req = normalizeReq(request);
                    if (!options?.ignoreMethod && e.method !== req.method) return false;
                    return matchUrl(e.url, req.url, Boolean(options?.ignoreSearch));
                  });
              return filtered.map((e) => new g.Request(e.url, { method: e.method, headers: JSON.parse(e.reqHeaders) }));
            }
            get [Symbol.toStringTag]() { return "Cache"; }
          }

          class CacheStorage {
            async open(cacheName) {
              const name = String(cacheName);
              cacheNative.openCache(name);
              return new Cache(name);
            }
            async has(cacheName) { return cacheNative.hasCache(String(cacheName)); }
            async delete(cacheName) { return cacheNative.deleteCache(String(cacheName)); }
            async keys() { return cacheNative.listCaches(); }
            async match(request, options = {}) {
              if (options?.cacheName !== undefined) {
                const name = String(options.cacheName);
                if (!cacheNative.hasCache(name)) return undefined;
                return new Cache(name).match(request, options);
              }
              for (const name of cacheNative.listCaches()) {
                const found = await new Cache(name).match(request, options);
                if (found !== undefined) return found;
              }
              return undefined;
            }
            get [Symbol.toStringTag]() { return "CacheStorage"; }
          }

          g.Cache = Cache;
          g.CacheStorage = CacheStorage;
          g.caches = new CacheStorage();
        })"#,
        "<eno-storage-caches>",
    )?;
    vm.call(install_js, vm.undefined(), &[g, ls_native, cache_native])?;
    Ok(())
}
