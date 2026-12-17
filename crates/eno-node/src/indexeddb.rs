use crate::sqlite::{RawSqlite, SqlParam, SqlVal};
use crate::web_codec::{
    decode_idb_key, decode_js_value, encode_idb_key, encode_js_value, make_dom_exception,
    resolve_storage_subdir, throw_dom_exception,
};
use eno_js::{ErrorKind, JsValue, JsVm};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

fn idb_dir(vm: &JsVm) -> Result<PathBuf, String> {
    let dir = resolve_storage_subdir(Some(vm), "ENO_IDB_DIR", "indexeddb");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn db_file_name(name: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(name.as_bytes());
    let hex_digest = hex::encode(hasher.finalize());
    format!("idb-{}.sqlite", &hex_digest[..24])
}

fn open_catalog(vm: &JsVm) -> Result<RawSqlite, String> {
    let dir = idb_dir(vm)?;
    let cat_path = dir.join("_catalog.sqlite");
    let conn = RawSqlite::open(&cat_path.to_string_lossy())?;
    conn.exec(
        "CREATE TABLE IF NOT EXISTS _databases (
            name TEXT PRIMARY KEY,
            version INTEGER NOT NULL,
            file_name TEXT NOT NULL
        );",
    )?;
    Ok(conn)
}

fn ensure_db_schema(conn: &RawSqlite, name: &str, default_version: i64) -> Result<i64, String> {
    conn.exec(
        "CREATE TABLE IF NOT EXISTS _meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            name TEXT NOT NULL,
            version INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS _stores (
            name TEXT PRIMARY KEY,
            key_path TEXT,
            auto_increment INTEGER NOT NULL,
            next_id INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS _indexes (
            store_name TEXT NOT NULL,
            name TEXT NOT NULL,
            key_path TEXT NOT NULL,
            unique_flag INTEGER NOT NULL,
            multi_entry INTEGER NOT NULL,
            PRIMARY KEY (store_name, name),
            FOREIGN KEY (store_name) REFERENCES _stores(name) ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS _records (
            store_name TEXT NOT NULL,
            primary_key BLOB NOT NULL,
            value_blob BLOB NOT NULL,
            PRIMARY KEY (store_name, primary_key),
            FOREIGN KEY (store_name) REFERENCES _stores(name) ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS _index_entries (
            store_name TEXT NOT NULL,
            index_name TEXT NOT NULL,
            index_key BLOB NOT NULL,
            primary_key BLOB NOT NULL,
            FOREIGN KEY (store_name) REFERENCES _stores(name) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS _idx_entries_lookup
            ON _index_entries (store_name, index_name, index_key, primary_key);
        CREATE INDEX IF NOT EXISTS _idx_entries_pk
            ON _index_entries (store_name, primary_key);",
    )?;

    if let Some(row) = conn.query_one("SELECT version FROM _meta WHERE id = 1", &[])? {
        return Ok(row[0].as_i64().unwrap_or(0));
    }
    conn.execute(
        "INSERT INTO _meta (id, name, version) VALUES (1, ?, ?)",
        &[SqlParam::Text(name), SqlParam::Int(default_version)],
    )?;
    Ok(default_version)
}

struct IdbConnEntry {
    name: String,
    conn: RawSqlite,
    in_tx: bool,
}

#[derive(Clone, Debug)]
enum KeyPathSpec {
    Single(String),
    Compound(Vec<String>),
}

impl KeyPathSpec {
    fn from_json(raw: &str) -> Result<Self, String> {
        let v: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        match v {
            serde_json::Value::String(s) => Ok(Self::Single(s)),
            serde_json::Value::Array(arr) => {
                let mut parts = Vec::with_capacity(arr.len());
                for item in arr {
                    let Some(s) = item.as_str() else {
                        return Err("Invalid compound keyPath entry".to_string());
                    };
                    parts.push(s.to_string());
                }
                Ok(Self::Compound(parts))
            }
            _ => Err("Invalid keyPath JSON".to_string()),
        }
    }
}

fn parse_key_path_arg(vm: &JsVm, arg: JsValue) -> Result<Option<String>, JsValue> {
    if arg.is_undefined() || arg.is_null() {
        return Ok(None);
    }
    if arg.is_string() {
        let s = vm.to_utf8(arg)?;
        return Ok(Some(serde_json::to_string(&s).unwrap()));
    }
    if arg.is_array() {
        let len = vm.array_len(arg).unwrap_or(0);
        if len == 0 {
            return throw_dom_exception(vm, "SyntaxError", "Compound keyPath array cannot be empty");
        }
        let mut parts = Vec::with_capacity(len);
        for i in 0..len {
            let s = vm.to_utf8(vm.get_index(arg, i as u32)?)?;
            parts.push(s);
        }
        return Ok(Some(serde_json::to_string(&parts).unwrap()));
    }
    throw_dom_exception(vm, "SyntaxError", "Invalid keyPath")
}

fn evaluate_single_path(vm: &JsVm, root: JsValue, path: &str) -> Option<JsValue> {
    if path.is_empty() {
        return Some(root);
    }
    let mut cur = root;
    for seg in path.split('.') {
        if cur.is_nullish() {
            return None;
        }
        if !cur.is_object_like() && cur.kind() != eno_js::ValueKind::String {
            return None;
        }
        if let Ok(v) = vm.get(cur, seg) {
            if v.is_undefined() && !vm.has_own(cur, seg).unwrap_or(false) && seg != "length" {
                return None;
            }
            cur = v;
        } else {
            return None;
        }
    }
    (!cur.is_undefined()).then_some(cur)
}

fn evaluate_key_path(vm: &JsVm, root: JsValue, spec: &KeyPathSpec) -> Option<JsValue> {
    match spec {
        KeyPathSpec::Single(p) => evaluate_single_path(vm, root, p),
        KeyPathSpec::Compound(parts) => {
            let mut vals = Vec::with_capacity(parts.len());
            for p in parts {
                vals.push(evaluate_single_path(vm, root, p)?);
            }
            Some(vm.create_array(&vals))
        }
    }
}

fn inject_auto_key(vm: &JsVm, target: JsValue, path: &str, key_val: JsValue) -> Result<(), JsValue> {
    if !target.is_object_like() {
        return throw_dom_exception(vm, "DataError", "Cannot inject autoIncrement key onto non-object value");
    }
    let segs: Vec<&str> = path.split('.').collect();
    if segs.is_empty() || segs.iter().any(|s| s.is_empty()) {
        return throw_dom_exception(vm, "DataError", "Cannot inject generated key on empty keyPath");
    }
    let mut cur = target;
    for &seg in &segs[..segs.len() - 1] {
        let next = match vm.get(cur, seg) {
            Ok(v) if !v.is_undefined() => {
                if !v.is_object_like() {
                    return throw_dom_exception(vm, "DataError", "Intermediate keyPath value is not an object");
                }
                v
            }
            _ => {
                let obj = vm.create_object();
                vm.set(cur, seg, obj)?;
                obj
            }
        };
        cur = next;
    }
    vm.set(cur, segs[segs.len() - 1], key_val)?;
    Ok(())
}

struct KeyBounds {
    lower: Option<(Vec<u8>, bool)>,
    upper: Option<(Vec<u8>, bool)>,
}

fn parse_key_bounds(vm: &JsVm, arg: Option<JsValue>) -> Result<Option<KeyBounds>, JsValue> {
    let Some(val) = arg else {
        return Ok(None);
    };
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    let kr_ctor = vm.get(vm.global(), "IDBKeyRange")?;
    if kr_ctor.is_function() && vm.instance_of(val, kr_ctor).unwrap_or(false) {
        let low_v = vm.get(val, "lower")?;
        let up_v = vm.get(val, "upper")?;
        let low_open = vm.get(val, "lowerOpen")?.to_bool();
        let up_open = vm.get(val, "upperOpen")?.to_bool();
        let lower = if !low_v.is_undefined() {
            Some((encode_idb_key(vm, low_v)?, low_open))
        } else {
            None
        };
        let upper = if !up_v.is_undefined() {
            Some((encode_idb_key(vm, up_v)?, up_open))
        } else {
            None
        };
        return Ok(Some(KeyBounds { lower, upper }));
    }
    let single = encode_idb_key(vm, val)?;
    Ok(Some(KeyBounds {
        lower: Some((single.clone(), false)),
        upper: Some((single, false)),
    }))
}

fn build_bounds_sql(
    col: &str,
    bounds: Option<&KeyBounds>,
    clauses: &mut Vec<String>,
    params: &mut Vec<Vec<u8>>,
) {
    let Some(b) = bounds else {
        return;
    };
    if let Some((ref low, open)) = b.lower {
        clauses.push(format!("{col} {} ?", if open { ">" } else { ">=" }));
        params.push(low.clone());
    }
    if let Some((ref up, open)) = b.upper {
        clauses.push(format!("{col} {} ?", if open { "<" } else { "<=" }));
        params.push(up.clone());
    }
}

fn write_record_and_indexes(
    vm: &JsVm,
    conn: &RawSqlite,
    store: &str,
    mut value: JsValue,
    explicit_key: Option<JsValue>,
    no_overwrite: bool,
) -> Result<Vec<u8>, JsValue> {
    let store_row = conn
        .query_one(
            "SELECT key_path, auto_increment, next_id FROM _stores WHERE name = ?",
            &[SqlParam::Text(store)],
        )
        .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?
        .ok_or_else(|| make_dom_exception(vm, "NotFoundError", &format!("Object store '{store}' not found")))?;

    let key_path_raw = store_row[0].as_str().map(str::to_string);
    let auto_inc = store_row[1].as_i64().unwrap_or(0) != 0;
    let mut next_id = store_row[2].as_i64().unwrap_or(1);

    let pk_bytes: Vec<u8>;
    if let Some(ref kp_json) = key_path_raw {
        if explicit_key.is_some_and(|v| !v.is_undefined()) {
            return throw_dom_exception(
                vm,
                "DataError",
                "Cannot provide an explicit key when object store uses in-line keyPath",
            );
        }
        let spec = KeyPathSpec::from_json(kp_json)
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        if let Some(extracted) = evaluate_key_path(vm, value, &spec) {
            pk_bytes = encode_idb_key(vm, extracted)?;
            if auto_inc && extracted.is_number() {
                if let Some(n) = extracted.as_f64() {
                    if n >= 1.0 && n.is_finite() {
                        let floored = n.floor() as i64;
                        if floored >= next_id {
                            next_id = floored.saturating_add(1);
                        }
                    }
                }
            }
        } else if auto_inc {
            let gen_num = next_id;
            next_id = next_id.saturating_add(1);
            let gen_val = vm.number(gen_num as f64);
            // Clone first so caller's input isn't left mutated if anything fails downstream, or per spec set keyPath directly on cloned object
            let cloned_bytes = encode_js_value(vm, value)?;
            value = decode_js_value(vm, &cloned_bytes)?;
            match &spec {
                KeyPathSpec::Single(p) => inject_auto_key(vm, value, p, gen_val)?,
                KeyPathSpec::Compound(_) => {
                    return throw_dom_exception(
                        vm,
                        "DataError",
                        "Cannot use autoIncrement with compound keyPath missing a component",
                    );
                }
            }
            pk_bytes = encode_idb_key(vm, gen_val)?;
        } else {
            return throw_dom_exception(vm, "DataError", "Evaluating object store keyPath yielded no key");
        }
    } else if let Some(ek) = explicit_key.filter(|v| !v.is_undefined()) {
        pk_bytes = encode_idb_key(vm, ek)?;
        if auto_inc && ek.is_number() {
            if let Some(n) = ek.as_f64() {
                if n >= 1.0 && n.is_finite() {
                    let floored = n.floor() as i64;
                    if floored >= next_id {
                        next_id = floored.saturating_add(1);
                    }
                }
            }
        }
    } else if auto_inc {
        let gen_num = next_id;
        next_id = next_id.saturating_add(1);
        pk_bytes = encode_idb_key(vm, vm.number(gen_num as f64))?;
    } else {
        return throw_dom_exception(vm, "DataError", "Object store requires a key");
    }

    let val_blob = encode_js_value(vm, value)?;

    // Check key uniqueness BEFORE deleting/updating
    if no_overwrite {
        let exists = conn
            .query_one(
                "SELECT 1 FROM _records WHERE store_name = ? AND primary_key = ?",
                &[SqlParam::Text(store), SqlParam::Blob(&pk_bytes)],
            )
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        if exists.is_some() {
            return throw_dom_exception(vm, "ConstraintError", "Key already exists in object store");
        }
    }

    // Recompute index entries from cloned value semantics
    let decoded_for_idx = decode_js_value(vm, &val_blob)?;
    let idx_rows = conn
        .query(
            "SELECT name, key_path, unique_flag, multi_entry FROM _indexes WHERE store_name = ?",
            &[SqlParam::Text(store)],
        )
        .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;

    let mut new_index_entries: Vec<(String, Vec<u8>)> = Vec::new();
    for ir in &idx_rows {
        let idx_name = ir[0].as_str().unwrap_or("").to_string();
        let idx_kp_json = ir[1].as_str().unwrap_or("\"\"");
        let unique = ir[2].as_i64().unwrap_or(0) != 0;
        let multi = ir[3].as_i64().unwrap_or(0) != 0;
        let spec = KeyPathSpec::from_json(idx_kp_json)
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        let Some(extracted) = evaluate_key_path(vm, decoded_for_idx, &spec) else {
            continue;
        };

        let mut keys_for_idx: Vec<Vec<u8>> = Vec::new();
        if multi && extracted.is_array() {
            let len = vm.array_len(extracted).unwrap_or(0);
            let mut seen_keys: HashSet<Vec<u8>> = HashSet::new();
            for i in 0..len {
                if let Ok(elem) = vm.get_index(extracted, i as u32) {
                    if let Ok(k_bytes) = encode_idb_key(vm, elem) {
                        if seen_keys.insert(k_bytes.clone()) {
                            keys_for_idx.push(k_bytes);
                        }
                    }
                }
            }
        } else if let Ok(k_bytes) = encode_idb_key(vm, extracted) {
            keys_for_idx.push(k_bytes);
        }

        if unique {
            for k_bytes in &keys_for_idx {
                let conflict = conn
                    .query_one(
                        "SELECT 1 FROM _index_entries WHERE store_name = ? AND index_name = ? AND index_key = ? AND primary_key != ?",
                        &[
                            SqlParam::Text(store),
                            SqlParam::Text(&idx_name),
                            SqlParam::Blob(k_bytes),
                            SqlParam::Blob(&pk_bytes),
                        ],
                    )
                    .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
                if conflict.is_some() {
                    return throw_dom_exception(
                        vm,
                        "ConstraintError",
                        &format!("Unable to add key to index '{idx_name}': at least one key does not satisfy the uniqueness requirements."),
                    );
                }
            }
        }

        for k_bytes in keys_for_idx {
            new_index_entries.push((idx_name.clone(), k_bytes));
        }
    }

    if auto_inc {
        conn.execute(
            "UPDATE _stores SET next_id = ? WHERE name = ?",
            &[SqlParam::Int(next_id), SqlParam::Text(store)],
        )
        .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
    }

    conn.execute(
        "DELETE FROM _index_entries WHERE store_name = ? AND primary_key = ?",
        &[SqlParam::Text(store), SqlParam::Blob(&pk_bytes)],
    )
    .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;

    conn.execute(
        "INSERT OR REPLACE INTO _records (store_name, primary_key, value_blob) VALUES (?, ?, ?)",
        &[
            SqlParam::Text(store),
            SqlParam::Blob(&pk_bytes),
            SqlParam::Blob(&val_blob),
        ],
    )
    .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;

    for (idx_name, idx_key) in &new_index_entries {
        conn.execute(
            "INSERT INTO _index_entries (store_name, index_name, index_key, primary_key) VALUES (?, ?, ?, ?)",
            &[
                SqlParam::Text(store),
                SqlParam::Text(idx_name),
                SqlParam::Blob(idx_key),
                SqlParam::Blob(&pk_bytes),
            ],
        )
        .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
    }

    Ok(pk_bytes)
}

pub fn install_indexeddb_globals(vm: &JsVm) -> Result<(), JsValue> {
    let native = vm.create_object();
    let conns: Rc<RefCell<HashMap<u64, IdbConnEntry>>> = Rc::new(RefCell::new(HashMap::new()));
    let next_conn_id: Rc<RefCell<u64>> = Rc::new(RefCell::new(1));

    // dbOpen(name, versionOpt) -> { connId, oldVersion, newVersion, stores: [{ name, keyPathJson, autoIncrement, indexes: [...] }] }
    let c_open = conns.clone();
    let id_open = next_conn_id.clone();
    vm.set_method(native, "dbOpen", 2, move |vm, _, args| {
        let name = vm.to_utf8(args[0])?;
        let requested_ver = args
            .get(1)
            .filter(|v| !v.is_undefined() && !v.is_null())
            .map(|v| {
                let n = v.as_f64().unwrap_or(f64::NAN);
                if !n.is_finite() || n < 1.0 || n > 9_007_199_254_740_991.0 || n.fract() != 0.0 {
                    return Err(vm.create_error(ErrorKind::TypeError, "IndexedDB version must be a positive integer", None));
                }
                Ok(n as i64)
            })
            .transpose()?;

        let dir = idb_dir(vm).map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        let fname = db_file_name(&name);
        let db_path = dir.join(&fname);
        let existed = db_path.exists();
        let conn = RawSqlite::open(&db_path.to_string_lossy())
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;

        let old_version = ensure_db_schema(&conn, &name, 0)
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        let effective_old = if existed { old_version } else { 0 };
        let new_version = match requested_ver {
            Some(req_v) => {
                if req_v < effective_old {
                    return throw_dom_exception(
                        vm,
                        "VersionError",
                        &format!("Requested version ({req_v}) is less than existing version ({effective_old})"),
                    );
                }
                req_v
            }
            None => {
                if effective_old == 0 { 1 } else { effective_old }
            }
        };

        let cat = open_catalog(vm).map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        cat.execute(
            "INSERT OR REPLACE INTO _databases (name, version, file_name) VALUES (?, ?, ?)",
            &[
                SqlParam::Text(&name),
                SqlParam::Int(effective_old.max(new_version)),
                SqlParam::Text(&fname),
            ],
        )
        .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;

        let stores = conn
            .query("SELECT name, key_path, auto_increment FROM _stores ORDER BY name ASC", &[])
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        let mut store_vals = Vec::with_capacity(stores.len());
        for s in stores {
            let sname = s[0].as_str().unwrap_or("");
            let kp = s[1].as_str();
            let auto_inc = s[2].as_i64().unwrap_or(0) != 0;
            let idx_rows = conn
                .query(
                    "SELECT name, key_path, unique_flag, multi_entry FROM _indexes WHERE store_name = ? ORDER BY name ASC",
                    &[SqlParam::Text(sname)],
                )
                .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
            let mut idx_vals = Vec::with_capacity(idx_rows.len());
            for ir in idx_rows {
                let io = vm.create_object();
                vm.set_str(io, "name", ir[0].as_str().unwrap_or(""))?;
                vm.set_str(io, "keyPathJson", ir[1].as_str().unwrap_or("\"\""))?;
                vm.set(io, "unique", vm.bool(ir[2].as_i64().unwrap_or(0) != 0))?;
                vm.set(io, "multiEntry", vm.bool(ir[3].as_i64().unwrap_or(0) != 0))?;
                idx_vals.push(io);
            }
            let so = vm.create_object();
            vm.set_str(so, "name", sname)?;
            match kp {
                Some(k) => vm.set_str(so, "keyPathJson", k)?,
                None => vm.set(so, "keyPathJson", vm.null())?,
            }
            vm.set(so, "autoIncrement", vm.bool(auto_inc))?;
            vm.set(so, "indexes", vm.create_array(&idx_vals))?;
            store_vals.push(so);
        }

        let mut id_g = id_open.borrow_mut();
        let cid = *id_g;
        *id_g += 1;
        c_open.borrow_mut().insert(
            cid,
            IdbConnEntry {
                name,
                conn,
                in_tx: false,
            },
        );

        let out = vm.create_object();
        vm.set(out, "connId", vm.number(cid as f64))?;
        vm.set(out, "oldVersion", vm.number(effective_old as f64))?;
        vm.set(out, "newVersion", vm.number(new_version as f64))?;
        vm.set(out, "stores", vm.create_array(&store_vals))?;
        Ok(out)
    })?;

    let c_close = conns.clone();
    vm.set_method(native, "dbClose", 1, move |vm, _, args| {
        let cid = args[0].as_f64().unwrap_or(0.0) as u64;
        if let Some(mut entry) = c_close.borrow_mut().remove(&cid) {
            if entry.in_tx {
                let _ = entry.conn.exec("ROLLBACK;");
                entry.in_tx = false;
            }
        }
        Ok(vm.undefined())
    })?;

    vm.set_method(native, "dbDelete", 1, |vm, _, args| {
        let name = vm.to_utf8(args[0])?;
        let cat = open_catalog(vm).map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        let old_ver = cat
            .query_one("SELECT version, file_name FROM _databases WHERE name = ?", &[SqlParam::Text(&name)])
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        let ver = old_ver.as_ref().and_then(|r| r[0].as_i64()).unwrap_or(0);
        let dir = idb_dir(vm).map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        let fname = db_file_name(&name);
        let p = dir.join(&fname);
        for suffix in ["", "-wal", "-shm"] {
            let candidate = PathBuf::from(format!("{}{suffix}", p.to_string_lossy()));
            if candidate.exists() {
                let _ = std::fs::remove_file(candidate);
            }
        }
        cat.execute("DELETE FROM _databases WHERE name = ?", &[SqlParam::Text(&name)])
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        Ok(vm.number(ver as f64))
    })?;

    vm.set_method(native, "listDatabases", 0, |vm, _, _| {
        let cat = open_catalog(vm).map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        let rows = cat
            .query("SELECT name, version FROM _databases WHERE version > 0 ORDER BY name ASC", &[])
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let item = vm.create_object();
            vm.set_str(item, "name", r[0].as_str().unwrap_or(""))?;
            vm.set(item, "version", vm.number(r[1].as_i64().unwrap_or(1) as f64))?;
            out.push(item);
        }
        Ok(vm.create_array(&out))
    })?;

    vm.set_method(native, "cmp", 2, |vm, _, args| {
        let a = encode_idb_key(vm, args[0])?;
        let b = encode_idb_key(vm, args[1])?;
        Ok(vm.int32(match a.cmp(&b) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        }))
    })?;

    // Transaction lifecycle
    let c_tx_begin = conns.clone();
    vm.set_method(native, "txBegin", 2, move |vm, _, args| {
        let cid = args[0].as_f64().unwrap_or(0.0) as u64;
        let write_mode = args.get(1).is_some_and(|v| v.to_bool());
        let mut guard = c_tx_begin.borrow_mut();
        let Some(entry) = guard.get_mut(&cid) else {
            return throw_dom_exception(vm, "InvalidStateError", "Database connection closed");
        };
        if !entry.in_tx {
            entry
                .conn
                .exec(if write_mode { "BEGIN IMMEDIATE;" } else { "BEGIN;" })
                .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
            entry.in_tx = true;
        }
        Ok(vm.undefined())
    })?;

    let c_tx_commit = conns.clone();
    vm.set_method(native, "txCommit", 2, move |vm, _, args| {
        let cid = args[0].as_f64().unwrap_or(0.0) as u64;
        let set_ver = args
            .get(1)
            .filter(|v| !v.is_undefined() && !v.is_null())
            .and_then(|v| v.as_f64())
            .map(|n| n as i64);
        let mut guard = c_tx_commit.borrow_mut();
        let Some(entry) = guard.get_mut(&cid) else {
            return Ok(vm.undefined());
        };
        if let Some(v) = set_ver {
            entry
                .conn
                .execute("UPDATE _meta SET version = ? WHERE id = 1", &[SqlParam::Int(v)])
                .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
            if let Ok(cat) = open_catalog(vm) {
                let _ = cat.execute(
                    "UPDATE _databases SET version = ? WHERE name = ?",
                    &[SqlParam::Int(v), SqlParam::Text(&entry.name)],
                );
            }
        }
        if entry.in_tx {
            entry
                .conn
                .exec("COMMIT;")
                .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
            entry.in_tx = false;
        }
        Ok(vm.undefined())
    })?;

    let c_tx_abort = conns.clone();
    vm.set_method(native, "txAbort", 1, move |vm, _, args| {
        let cid = args[0].as_f64().unwrap_or(0.0) as u64;
        let mut guard = c_tx_abort.borrow_mut();
        if let Some(entry) = guard.get_mut(&cid) {
            if entry.in_tx {
                let _ = entry.conn.exec("ROLLBACK;");
                entry.in_tx = false;
            }
        }
        Ok(vm.undefined())
    })?;

    // Schema mutations (versionchange)
    let c_create_store = conns.clone();
    vm.set_method(native, "createStore", 4, move |vm, _, args| {
        let cid = args[0].as_f64().unwrap_or(0.0) as u64;
        let store_name = vm.to_utf8(args[1])?;
        let kp_json = parse_key_path_arg(vm, args[2])?;
        let auto_inc = args.get(3).is_some_and(|v| v.to_bool());
        let guard = c_create_store.borrow();
        let Some(entry) = guard.get(&cid) else {
            return throw_dom_exception(vm, "InvalidStateError", "Database closed");
        };
        let exists = entry
            .conn
            .query_one("SELECT 1 FROM _stores WHERE name = ?", &[SqlParam::Text(&store_name)])
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        if exists.is_some() {
            return throw_dom_exception(vm, "ConstraintError", &format!("Object store '{store_name}' already exists"));
        }
        entry
            .conn
            .execute(
                "INSERT INTO _stores (name, key_path, auto_increment, next_id) VALUES (?, ?, ?, 1)",
                &[
                    SqlParam::Text(&store_name),
                    match kp_json.as_deref() {
                        Some(s) => SqlParam::Text(s),
                        None => SqlParam::Null,
                    },
                    SqlParam::Int(i64::from(auto_inc)),
                ],
            )
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        Ok(match kp_json {
            Some(s) => vm.string(&s),
            None => vm.null(),
        })
    })?;

    let c_del_store = conns.clone();
    vm.set_method(native, "deleteStore", 2, move |vm, _, args| {
        let cid = args[0].as_f64().unwrap_or(0.0) as u64;
        let store_name = vm.to_utf8(args[1])?;
        let guard = c_del_store.borrow();
        let Some(entry) = guard.get(&cid) else {
            return throw_dom_exception(vm, "InvalidStateError", "Database closed");
        };
        let n = entry
            .conn
            .execute("DELETE FROM _stores WHERE name = ?", &[SqlParam::Text(&store_name)])
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        if n == 0 {
            return throw_dom_exception(vm, "NotFoundError", &format!("Object store '{store_name}' does not exist"));
        }
        Ok(vm.undefined())
    })?;

    let c_create_idx = conns.clone();
    vm.set_method(native, "createIndex", 6, move |vm, _, args| {
        let cid = args[0].as_f64().unwrap_or(0.0) as u64;
        let store_name = vm.to_utf8(args[1])?;
        let idx_name = vm.to_utf8(args[2])?;
        let Some(kp_json) = parse_key_path_arg(vm, args[3])? else {
            return throw_dom_exception(vm, "SyntaxError", "Index keyPath is required");
        };
        let unique = args.get(4).is_some_and(|v| v.to_bool());
        let multi = args.get(5).is_some_and(|v| v.to_bool());
        let spec = KeyPathSpec::from_json(&kp_json)
            .map_err(|e| make_dom_exception(vm, "SyntaxError", &e))?;
        if multi && matches!(spec, KeyPathSpec::Compound(_)) {
            return throw_dom_exception(vm, "InvalidAccessError", "multiEntry cannot be true with compound keyPath");
        }
        let guard = c_create_idx.borrow();
        let Some(entry) = guard.get(&cid) else {
            return throw_dom_exception(vm, "InvalidStateError", "Database closed");
        };
        let exists = entry
            .conn
            .query_one(
                "SELECT 1 FROM _indexes WHERE store_name = ? AND name = ?",
                &[SqlParam::Text(&store_name), SqlParam::Text(&idx_name)],
            )
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        if exists.is_some() {
            return throw_dom_exception(vm, "ConstraintError", &format!("Index '{idx_name}' already exists"));
        }
        entry
            .conn
            .execute(
                "INSERT INTO _indexes (store_name, name, key_path, unique_flag, multi_entry) VALUES (?, ?, ?, ?, ?)",
                &[
                    SqlParam::Text(&store_name),
                    SqlParam::Text(&idx_name),
                    SqlParam::Text(&kp_json),
                    SqlParam::Int(i64::from(unique)),
                    SqlParam::Int(i64::from(multi)),
                ],
            )
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;

        // Backfill existing store records into new index
        let existing = entry
            .conn
            .query(
                "SELECT primary_key, value_blob FROM _records WHERE store_name = ?",
                &[SqlParam::Text(&store_name)],
            )
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        for row in existing {
            let pk = row[0].clone().into_blob().unwrap_or_default();
            let val_blob = row[1].clone().into_blob().unwrap_or_default();
            let val = decode_js_value(vm, &val_blob)?;
            let Some(extracted) = evaluate_key_path(vm, val, &spec) else {
                continue;
            };
            let mut keys = Vec::new();
            if multi && extracted.is_array() {
                let len = vm.array_len(extracted).unwrap_or(0);
                let mut seen = HashSet::new();
                for i in 0..len {
                    if let Ok(el) = vm.get_index(extracted, i as u32) {
                        if let Ok(kb) = encode_idb_key(vm, el) {
                            if seen.insert(kb.clone()) {
                                keys.push(kb);
                            }
                        }
                    }
                }
            } else if let Ok(kb) = encode_idb_key(vm, extracted) {
                keys.push(kb);
            }
            for kb in keys {
                if unique {
                    let dup = entry
                        .conn
                        .query_one(
                            "SELECT 1 FROM _index_entries WHERE store_name = ? AND index_name = ? AND index_key = ? AND primary_key != ?",
                            &[
                                SqlParam::Text(&store_name),
                                SqlParam::Text(&idx_name),
                                SqlParam::Blob(&kb),
                                SqlParam::Blob(&pk),
                            ],
                        )
                        .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
                    if dup.is_some() {
                        return throw_dom_exception(vm, "ConstraintError", "Unique index constraint failed");
                    }
                }
                entry
                    .conn
                    .execute(
                        "INSERT INTO _index_entries (store_name, index_name, index_key, primary_key) VALUES (?, ?, ?, ?)",
                        &[
                            SqlParam::Text(&store_name),
                            SqlParam::Text(&idx_name),
                            SqlParam::Blob(&kb),
                            SqlParam::Blob(&pk),
                        ],
                    )
                    .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
            }
        }
        Ok(vm.string(&kp_json))
    })?;

    let c_del_idx = conns.clone();
    vm.set_method(native, "deleteIndex", 3, move |vm, _, args| {
        let cid = args[0].as_f64().unwrap_or(0.0) as u64;
        let store_name = vm.to_utf8(args[1])?;
        let idx_name = vm.to_utf8(args[2])?;
        let guard = c_del_idx.borrow();
        let Some(entry) = guard.get(&cid) else {
            return throw_dom_exception(vm, "InvalidStateError", "Database closed");
        };
        let n = entry
            .conn
            .execute(
                "DELETE FROM _indexes WHERE store_name = ? AND name = ?",
                &[SqlParam::Text(&store_name), SqlParam::Text(&idx_name)],
            )
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        if n == 0 {
            return throw_dom_exception(vm, "NotFoundError", &format!("Index '{idx_name}' not found"));
        }
        let _ = entry.conn.execute(
            "DELETE FROM _index_entries WHERE store_name = ? AND index_name = ?",
            &[SqlParam::Text(&store_name), SqlParam::Text(&idx_name)],
        );
        Ok(vm.undefined())
    })?;

    // Store write/delete/clear
    let c_put = conns.clone();
    vm.set_method(native, "storePut", 5, move |vm, _, args| {
        let cid = args[0].as_f64().unwrap_or(0.0) as u64;
        let store = vm.to_utf8(args[1])?;
        let value = args[2];
        let explicit_key = args.get(3).copied();
        let no_overwrite = args.get(4).is_some_and(|v| v.to_bool());
        let guard = c_put.borrow();
        let Some(entry) = guard.get(&cid) else {
            return throw_dom_exception(vm, "InvalidStateError", "Database closed");
        };
        let pk_bytes = write_record_and_indexes(vm, &entry.conn, &store, value, explicit_key, no_overwrite)?;
        decode_idb_key(vm, &pk_bytes)
    })?;

    let c_del = conns.clone();
    vm.set_method(native, "storeDelete", 3, move |vm, _, args| {
        let cid = args[0].as_f64().unwrap_or(0.0) as u64;
        let store = vm.to_utf8(args[1])?;
        let Some(bounds) = parse_key_bounds(vm, args.get(2).copied())? else {
            return throw_dom_exception(vm, "DataError", "delete requires a valid key or IDBKeyRange");
        };
        let guard = c_del.borrow();
        let Some(entry) = guard.get(&cid) else {
            return throw_dom_exception(vm, "InvalidStateError", "Database closed");
        };
        let mut clauses = vec!["store_name = ?".to_string()];
        let mut blob_params: Vec<Vec<u8>> = Vec::new();
        build_bounds_sql("primary_key", Some(&bounds), &mut clauses, &mut blob_params);
        let where_sql = clauses.join(" AND ");
        let mut sql_params: Vec<SqlParam<'_>> = vec![SqlParam::Text(&store)];
        for b in &blob_params {
            sql_params.push(SqlParam::Blob(b));
        }
        entry
            .conn
            .execute(&format!("DELETE FROM _index_entries WHERE {where_sql}"), &sql_params)
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        entry
            .conn
            .execute(&format!("DELETE FROM _records WHERE {where_sql}"), &sql_params)
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        Ok(vm.undefined())
    })?;

    let c_clear = conns.clone();
    vm.set_method(native, "storeClear", 2, move |vm, _, args| {
        let cid = args[0].as_f64().unwrap_or(0.0) as u64;
        let store = vm.to_utf8(args[1])?;
        let guard = c_clear.borrow();
        let Some(entry) = guard.get(&cid) else {
            return throw_dom_exception(vm, "InvalidStateError", "Database closed");
        };
        entry
            .conn
            .execute("DELETE FROM _index_entries WHERE store_name = ?", &[SqlParam::Text(&store)])
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        entry
            .conn
            .execute("DELETE FROM _records WHERE store_name = ?", &[SqlParam::Text(&store)])
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        Ok(vm.undefined())
    })?;

    // Unified store/index query:
    // queryRows(cid, storeName, indexNameOrNull, rangeOrKey, direction, countLimitOrNull, wantValues, wantKeyCursor)
    // Returns JS array of { key, primaryKey, value? }
    let c_query = conns;
    vm.set_method(native, "queryRows", 8, move |vm, _, args| {
        let cid = args[0].as_f64().unwrap_or(0.0) as u64;
        let store = vm.to_utf8(args[1])?;
        let index_name = args
            .get(2)
            .filter(|v| !v.is_undefined() && !v.is_null())
            .map(|v| vm.to_utf8(*v))
            .transpose()?;
        let bounds = parse_key_bounds(vm, args.get(3).copied())?;
        let direction = args
            .get(4)
            .filter(|v| !v.is_undefined() && !v.is_null())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_else(|| "next".to_string());
        let limit = args
            .get(5)
            .filter(|v| !v.is_undefined() && !v.is_null())
            .and_then(|v| v.as_f64())
            .map(|n| n as i64)
            .filter(|&l| l > 0);
        let want_values = args.get(6).is_some_and(|v| v.to_bool());

        let guard = c_query.borrow();
        let Some(entry) = guard.get(&cid) else {
            return throw_dom_exception(vm, "InvalidStateError", "Database closed");
        };

        let is_prev = direction == "prev" || direction == "prevunique";
        let is_unique = direction == "nextunique" || direction == "prevunique";

        let rows: Vec<Vec<SqlVal>> = if let Some(ref idx) = index_name {
            let mut clauses = vec!["ie.store_name = ?".to_string(), "ie.index_name = ?".to_string()];
            let mut blob_params: Vec<Vec<u8>> = Vec::new();
            build_bounds_sql("ie.index_key", bounds.as_ref(), &mut clauses, &mut blob_params);
            let order = if direction == "prevunique" {
                "ORDER BY ie.index_key DESC, ie.primary_key ASC"
            } else if is_prev {
                "ORDER BY ie.index_key DESC, ie.primary_key DESC"
            } else {
                "ORDER BY ie.index_key ASC, ie.primary_key ASC"
            };
            let cols = if want_values {
                "ie.index_key, ie.primary_key, r.value_blob"
            } else {
                "ie.index_key, ie.primary_key"
            };
            let join = if want_values {
                "JOIN _records r ON r.store_name = ie.store_name AND r.primary_key = ie.primary_key"
            } else {
                ""
            };
            let sql = format!(
                "SELECT {cols} FROM _index_entries ie {join} WHERE {} {order}",
                clauses.join(" AND ")
            );
            let mut params = vec![SqlParam::Text(&store), SqlParam::Text(idx)];
            for b in &blob_params {
                params.push(SqlParam::Blob(b));
            }
            entry
                .conn
                .query(&sql, &params)
                .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?
        } else {
            let mut clauses = vec!["store_name = ?".to_string()];
            let mut blob_params: Vec<Vec<u8>> = Vec::new();
            build_bounds_sql("primary_key", bounds.as_ref(), &mut clauses, &mut blob_params);
            let order = if is_prev {
                "ORDER BY primary_key DESC"
            } else {
                "ORDER BY primary_key ASC"
            };
            let cols = if want_values {
                "primary_key, primary_key, value_blob"
            } else {
                "primary_key, primary_key"
            };
            let sql = format!("SELECT {cols} FROM _records WHERE {} {order}", clauses.join(" AND "));
            let mut params = vec![SqlParam::Text(&store)];
            for b in &blob_params {
                params.push(SqlParam::Blob(b));
            }
            entry
                .conn
                .query(&sql, &params)
                .map_err(|e| make_dom_exception(vm, "UnknownError", &e))?
        };

        let mut out = Vec::new();
        let mut last_unique_key: Option<Vec<u8>> = None;
        for row in rows {
            let k_bytes = row[0].clone().into_blob().unwrap_or_default();
            if is_unique {
                if last_unique_key.as_deref() == Some(k_bytes.as_slice()) {
                    continue;
                }
                last_unique_key = Some(k_bytes.clone());
            }
            let pk_bytes = row[1].clone().into_blob().unwrap_or_default();
            let item = vm.create_object();
            vm.set(item, "key", decode_idb_key(vm, &k_bytes)?)?;
            vm.set(item, "primaryKey", decode_idb_key(vm, &pk_bytes)?)?;
            if want_values {
                let val_blob = row[2].clone().into_blob().unwrap_or_default();
                vm.set(item, "value", decode_js_value(vm, &val_blob)?)?;
            }
            out.push(item);
            if let Some(lim) = limit {
                if (out.len() as i64) >= lim {
                    break;
                }
            }
        }
        Ok(vm.create_array(&out))
    })?;

    let install_js = vm.eval_script(
        r#"(function(g, native) {
          class DOMStringList extends Array {
            contains(str) { return this.includes(String(str)); }
            item(index) {
              const i = Number(index);
              return Number.isInteger(i) && i >= 0 && i < this.length ? this[i] : null;
            }
            get [Symbol.toStringTag]() { return "DOMStringList"; }
          }

          class IDBVersionChangeEvent extends g.Event {
            constructor(type, init = {}) {
              super(type, init);
              this.oldVersion = Number(init?.oldVersion ?? 0);
              this.newVersion = init?.newVersion === null ? null : Number(init?.newVersion ?? 0);
            }
            get [Symbol.toStringTag]() { return "IDBVersionChangeEvent"; }
          }

          function fireIdbEvent(target, ev) {
            try { Object.defineProperty(ev, "target", { value: target, configurable: true }); } catch {}
            try { Object.defineProperty(ev, "currentTarget", { value: target, configurable: true }); } catch {}
            const h = target["on" + ev.type];
            if (typeof h === "function") h.call(target, ev);
            target.dispatchEvent(ev);
          }

          class IDBRequest extends g.EventTarget {
            constructor(source = null, transaction = null) {
              super();
              this.source = source;
              this.transaction = transaction;
              this.result = undefined;
              this.error = null;
              this.readyState = "pending";
              this.onsuccess = null;
              this.onerror = null;
            }
            get [Symbol.toStringTag]() { return "IDBRequest"; }
          }

          class IDBOpenDBRequest extends IDBRequest {
            constructor() {
              super(null, null);
              this.onupgradeneeded = null;
              this.onblocked = null;
            }
            get [Symbol.toStringTag]() { return "IDBOpenDBRequest"; }
          }

          class IDBKeyRange {
            constructor(lower, upper, lowerOpen, upperOpen) {
              this.lower = lower;
              this.upper = upper;
              this.lowerOpen = Boolean(lowerOpen);
              this.upperOpen = Boolean(upperOpen);
            }
            includes(key) {
              native.cmp(key, key); // validate key
              if (this.lower !== undefined) {
                const c = native.cmp(key, this.lower);
                if (this.lowerOpen ? c <= 0 : c < 0) return false;
              }
              if (this.upper !== undefined) {
                const c = native.cmp(key, this.upper);
                if (this.upperOpen ? c >= 0 : c > 0) return false;
              }
              return true;
            }
            static only(value) {
              native.cmp(value, value);
              return new IDBKeyRange(value, value, false, false);
            }
            static lowerBound(lower, open = false) {
              native.cmp(lower, lower);
              return new IDBKeyRange(lower, undefined, Boolean(open), true);
            }
            static upperBound(upper, open = false) {
              native.cmp(upper, upper);
              return new IDBKeyRange(undefined, upper, true, Boolean(open));
            }
            static bound(lower, upper, lowerOpen = false, upperOpen = false) {
              const c = native.cmp(lower, upper);
              if (c > 0 || (c === 0 && (lowerOpen || upperOpen))) {
                throw new DOMException("Invalid IDBKeyRange bounds", "DataError");
              }
              return new IDBKeyRange(lower, upper, Boolean(lowerOpen), Boolean(upperOpen));
            }
            get [Symbol.toStringTag]() { return "IDBKeyRange"; }
          }

          class IDBCursor {
            constructor(source, transaction, request, rows, direction, hasValue) {
              this.source = source;
              this._tx = transaction;
              this.request = request;
              this._rows = rows;
              this._idx = 0;
              this.direction = direction;
              this._hasValue = hasValue;
              this._gotValue = true;
            }
            get key() { return this._rows[this._idx]?.key; }
            get primaryKey() { return this._rows[this._idx]?.primaryKey; }
            _ensureValid() {
              this._tx._ensureActive();
              if (!this._gotValue || this._idx >= this._rows.length) {
                throw new DOMException("Cursor has no current value", "InvalidStateError");
              }
            }
            _emitStep() {
              const req = this.request;
              this._tx._enqueue(() => {
                if (this._idx >= this._rows.length) {
                  this._gotValue = false;
                  return null;
                }
                this._gotValue = true;
                return this;
              }, req);
            }
            advance(count) {
              const n = Math.trunc(Number(count));
              if (!Number.isFinite(n) || n <= 0) {
                throw new TypeError("Cursor.advance count must be a positive integer");
              }
              this._ensureValid();
              this._gotValue = false;
              this._idx += n;
              this._emitStep();
            }
            continue(key) {
              this._ensureValid();
              this._gotValue = false;
              this._idx += 1;
              if (key !== undefined) {
                native.cmp(key, key);
                const isPrev = this.direction === "prev" || this.direction === "prevunique";
                while (this._idx < this._rows.length) {
                  const c = native.cmp(this._rows[this._idx].key, key);
                  if (isPrev ? c <= 0 : c >= 0) break;
                  this._idx++;
                }
              }
              this._emitStep();
            }
            continuePrimaryKey(key, primaryKey) {
              this._ensureValid();
              if (this.direction !== "next" && this.direction !== "prev") {
                throw new DOMException("continuePrimaryKey requires direction 'next' or 'prev'", "InvalidAccessError");
              }
              native.cmp(key, key);
              native.cmp(primaryKey, primaryKey);
              this._gotValue = false;
              this._idx += 1;
              const isPrev = this.direction === "prev";
              while (this._idx < this._rows.length) {
                const ck = native.cmp(this._rows[this._idx].key, key);
                const cpk = native.cmp(this._rows[this._idx].primaryKey, primaryKey);
                const ok = isPrev ? (ck < 0 || (ck === 0 && cpk <= 0)) : (ck > 0 || (ck === 0 && cpk >= 0));
                if (ok) break;
                this._idx++;
              }
              this._emitStep();
            }
            update(value) {
              this._ensureValid();
              if (this._tx.mode === "readonly") {
                throw new DOMException("Transaction is readonly", "ReadOnlyError");
              }
              const store = this.source instanceof IDBIndex ? this.source.objectStore : this.source;
              const pk = this.primaryKey;
              if (store.keyPath !== null) {
                return store.put(value);
              }
              return store.put(value, pk);
            }
            delete() {
              this._ensureValid();
              if (this._tx.mode === "readonly") {
                throw new DOMException("Transaction is readonly", "ReadOnlyError");
              }
              const store = this.source instanceof IDBIndex ? this.source.objectStore : this.source;
              const pk = this.primaryKey;
              return store.delete(pk);
            }
            get [Symbol.toStringTag]() { return "IDBCursor"; }
          }

          class IDBCursorWithValue extends IDBCursor {
            get value() { return this._rows[this._idx]?.value; }
            get [Symbol.toStringTag]() { return "IDBCursorWithValue"; }
          }

          function validateCursorDir(dir) {
            if (dir === undefined) return "next";
            const d = String(dir);
            if (d !== "next" && d !== "nextunique" && d !== "prev" && d !== "prevunique") {
              throw new TypeError(`Invalid cursor direction: ${d}`);
            }
            return d;
          }

          class IDBIndex {
            constructor(objectStore, meta) {
              this.objectStore = objectStore;
              this.name = meta.name;
              this.keyPath = meta.keyPathJson ? JSON.parse(meta.keyPathJson) : null;
              this.unique = Boolean(meta.unique);
              this.multiEntry = Boolean(meta.multiEntry);
              this._deleted = false;
            }
            _ensureAlive() {
              if (this._deleted || this.objectStore._deleted) {
                throw new DOMException("Index has been deleted", "InvalidStateError");
              }
              this.objectStore.transaction._ensureActive();
            }
            get(query) {
              this._ensureAlive();
              if (query === undefined) throw new TypeError("IDBIndex.get requires a key");
              return this.objectStore.transaction._enqueue(() => {
                const rows = native.queryRows(this.objectStore._connId, this.objectStore.name, this.name, query, "next", 1, true, false);
                return rows.length ? rows[0].value : undefined;
              }, null, this);
            }
            getKey(query) {
              this._ensureAlive();
              if (query === undefined) throw new TypeError("IDBIndex.getKey requires a key");
              return this.objectStore.transaction._enqueue(() => {
                const rows = native.queryRows(this.objectStore._connId, this.objectStore.name, this.name, query, "next", 1, false, false);
                return rows.length ? rows[0].primaryKey : undefined;
              }, null, this);
            }
            getAll(query, count) {
              this._ensureAlive();
              return this.objectStore.transaction._enqueue(() => {
                const rows = native.queryRows(this.objectStore._connId, this.objectStore.name, this.name, query ?? null, "next", count ?? null, true, false);
                return rows.map((r) => r.value);
              }, null, this);
            }
            getAllKeys(query, count) {
              this._ensureAlive();
              return this.objectStore.transaction._enqueue(() => {
                const rows = native.queryRows(this.objectStore._connId, this.objectStore.name, this.name, query ?? null, "next", count ?? null, false, false);
                return rows.map((r) => r.primaryKey);
              }, null, this);
            }
            count(query) {
              this._ensureAlive();
              return this.objectStore.transaction._enqueue(() => {
                const rows = native.queryRows(this.objectStore._connId, this.objectStore.name, this.name, query ?? null, "next", null, false, false);
                return rows.length;
              }, null, this);
            }
            openCursor(query, direction) {
              this._ensureAlive();
              const dir = validateCursorDir(direction);
              const req = new IDBRequest(this, this.objectStore.transaction);
              return this.objectStore.transaction._enqueue(() => {
                const rows = native.queryRows(this.objectStore._connId, this.objectStore.name, this.name, query ?? null, dir, null, true, false);
                if (!rows.length) return null;
                return new IDBCursorWithValue(this, this.objectStore.transaction, req, rows, dir, true);
              }, req, this);
            }
            openKeyCursor(query, direction) {
              this._ensureAlive();
              const dir = validateCursorDir(direction);
              const req = new IDBRequest(this, this.objectStore.transaction);
              return this.objectStore.transaction._enqueue(() => {
                const rows = native.queryRows(this.objectStore._connId, this.objectStore.name, this.name, query ?? null, dir, null, false, true);
                if (!rows.length) return null;
                return new IDBCursor(this, this.objectStore.transaction, req, rows, dir, false);
              }, req, this);
            }
            get [Symbol.toStringTag]() { return "IDBIndex"; }
          }

          class IDBObjectStore {
            constructor(transaction, meta) {
              this.transaction = transaction;
              this._connId = transaction.db._connId;
              this.name = meta.name;
              this.keyPath = meta.keyPathJson ? JSON.parse(meta.keyPathJson) : null;
              this.autoIncrement = Boolean(meta.autoIncrement);
              this._meta = meta;
              this._deleted = false;
              this._indexes = new Map();
              for (const im of meta.indexes || []) {
                this._indexes.set(im.name, new IDBIndex(this, im));
              }
            }
            get indexNames() {
              const list = new DOMStringList();
              for (const n of Array.from(this._indexes.keys()).sort()) list.push(n);
              return list;
            }
            _ensureAlive() {
              if (this._deleted) throw new DOMException("ObjectStore has been deleted", "InvalidStateError");
              this.transaction._ensureActive();
            }
            _ensureWritable() {
              this._ensureAlive();
              if (this.transaction.mode === "readonly") {
                throw new DOMException("Transaction is readonly", "ReadOnlyError");
              }
            }
            put(value, key) {
              this._ensureWritable();
              return this.transaction._enqueue(() => native.storePut(this._connId, this.name, value, key, false), null, this);
            }
            add(value, key) {
              this._ensureWritable();
              return this.transaction._enqueue(() => native.storePut(this._connId, this.name, value, key, true), null, this);
            }
            delete(query) {
              this._ensureWritable();
              return this.transaction._enqueue(() => {
                native.storeDelete(this._connId, this.name, query);
                return undefined;
              }, null, this);
            }
            clear() {
              this._ensureWritable();
              return this.transaction._enqueue(() => {
                native.storeClear(this._connId, this.name);
                return undefined;
              }, null, this);
            }
            get(query) {
              this._ensureAlive();
              if (query === undefined) throw new TypeError("IDBObjectStore.get requires a key");
              return this.transaction._enqueue(() => {
                const rows = native.queryRows(this._connId, this.name, null, query, "next", 1, true, false);
                return rows.length ? rows[0].value : undefined;
              }, null, this);
            }
            getKey(query) {
              this._ensureAlive();
              if (query === undefined) throw new TypeError("IDBObjectStore.getKey requires a key");
              return this.transaction._enqueue(() => {
                const rows = native.queryRows(this._connId, this.name, null, query, "next", 1, false, false);
                return rows.length ? rows[0].key : undefined;
              }, null, this);
            }
            getAll(query, count) {
              this._ensureAlive();
              return this.transaction._enqueue(() => {
                const rows = native.queryRows(this._connId, this.name, null, query ?? null, "next", count ?? null, true, false);
                return rows.map((r) => r.value);
              }, null, this);
            }
            getAllKeys(query, count) {
              this._ensureAlive();
              return this.transaction._enqueue(() => {
                const rows = native.queryRows(this._connId, this.name, null, query ?? null, "next", count ?? null, false, false);
                return rows.map((r) => r.key);
              }, null, this);
            }
            count(query) {
              this._ensureAlive();
              return this.transaction._enqueue(() => {
                const rows = native.queryRows(this._connId, this.name, null, query ?? null, "next", null, false, false);
                return rows.length;
              }, null, this);
            }
            openCursor(query, direction) {
              this._ensureAlive();
              const dir = validateCursorDir(direction);
              const req = new IDBRequest(this, this.transaction);
              return this.transaction._enqueue(() => {
                const rows = native.queryRows(this._connId, this.name, null, query ?? null, dir, null, true, false);
                if (!rows.length) return null;
                return new IDBCursorWithValue(this, this.transaction, req, rows, dir, true);
              }, req, this);
            }
            openKeyCursor(query, direction) {
              this._ensureAlive();
              const dir = validateCursorDir(direction);
              const req = new IDBRequest(this, this.transaction);
              return this.transaction._enqueue(() => {
                const rows = native.queryRows(this._connId, this.name, null, query ?? null, dir, null, false, true);
                if (!rows.length) return null;
                return new IDBCursor(this, this.transaction, req, rows, dir, false);
              }, req, this);
            }
            createIndex(name, keyPath, options = {}) {
              if (this.transaction.mode !== "versionchange") {
                throw new DOMException("createIndex requires a versionchange transaction", "InvalidStateError");
              }
              this.transaction._ensureActive();
              const idxName = String(name);
              const kpJson = native.createIndex(
                this._connId,
                this.name,
                idxName,
                keyPath,
                Boolean(options?.unique),
                Boolean(options?.multiEntry)
              );
              const meta = {
                name: idxName,
                keyPathJson: kpJson,
                unique: Boolean(options?.unique),
                multiEntry: Boolean(options?.multiEntry)
              };
              this._meta.indexes.push(meta);
              const idxObj = new IDBIndex(this, meta);
              this._indexes.set(idxName, idxObj);
              return idxObj;
            }
            deleteIndex(name) {
              if (this.transaction.mode !== "versionchange") {
                throw new DOMException("deleteIndex requires a versionchange transaction", "InvalidStateError");
              }
              this.transaction._ensureActive();
              const idxName = String(name);
              native.deleteIndex(this._connId, this.name, idxName);
              const existing = this._indexes.get(idxName);
              if (existing) existing._deleted = true;
              this._indexes.delete(idxName);
              this._meta.indexes = this._meta.indexes.filter((m) => m.name !== idxName);
            }
            index(name) {
              if (this._deleted) throw new DOMException("ObjectStore has been deleted", "InvalidStateError");
              if (this.transaction._state === "finished") {
                throw new DOMException("Transaction is finished", "InvalidStateError");
              }
              const idxObj = this._indexes.get(String(name));
              if (!idxObj) throw new DOMException(`Index '${name}' not found`, "NotFoundError");
              return idxObj;
            }
            get [Symbol.toStringTag]() { return "IDBObjectStore"; }
          }

          class IDBTransaction extends g.EventTarget {
            constructor(db, scopeNames, mode, setVersionOnCommit = null) {
              super();
              this.db = db;
              this.mode = mode;
              this.error = null;
              this.oncomplete = null;
              this.onabort = null;
              this.onerror = null;
              this._state = "inactive"; // inactive | active | committing | finished | aborted
              this._started = false;
              this._queuedOps = [];
              this._pending = 0;
              this._stores = new Map();
              this._setVersionOnCommit = setVersionOnCommit;
              this._onDone = null;
              const list = new DOMStringList();
              for (const n of Array.from(new Set(scopeNames)).sort()) list.push(n);
              this.objectStoreNames = list;
            }
            _ensureActive() {
              if (this._state !== "active") {
                throw new DOMException("Transaction is not active", "TransactionInactiveError");
              }
            }
            _start() {
              this._started = true;
              this._state = "active";
              native.txBegin(this.db._connId, this.mode !== "readonly");
              const queued = this._queuedOps.splice(0);
              for (const item of queued) {
                this._scheduleTask(item.opFn, item.req);
              }
              queueMicrotask(() => this._maybeAutoCommit());
            }
            _maybeAutoCommit() {
              if (this._started && this._state === "active" && this._pending === 0) {
                this.commit();
              }
            }
            _scheduleTask(opFn, req) {
              queueMicrotask(() => {
                if (this._state === "aborted" || this._state === "finished") {
                  this._pending--;
                  req.readyState = "done";
                  req.error = new DOMException("Transaction aborted", "AbortError");
                  fireIdbEvent(req, new g.Event("error"));
                  return;
                }
                const prevState = this._state;
                this._state = "active";
                try {
                  const res = opFn();
                  req.result = res;
                  req.readyState = "done";
                  fireIdbEvent(req, new g.Event("success"));
                } catch (err) {
                  req.error = err instanceof Error ? err : new DOMException(String(err), "UnknownError");
                  req.readyState = "done";
                  const ev = new g.Event("error", { cancelable: true });
                  fireIdbEvent(req, ev);
                  if (!ev.defaultPrevented && this._state !== "aborted") {
                    this.error = req.error;
                    this._abortInternal(req.error);
                    return;
                  }
                } finally {
                  this._pending--;
                  if (this._state === "active" && prevState !== "active") {
                    this._state = prevState;
                  }
                }
                queueMicrotask(() => this._maybeAutoCommit());
              });
            }
            _enqueue(opFn, existingReq = null, source = null) {
              const req = existingReq || new IDBRequest(source, this);
              req.readyState = "pending";
              req.error = null;
              this._pending++;
              if (!this._started) {
                this._queuedOps.push({ opFn, req });
              } else {
                this._scheduleTask(opFn, req);
              }
              return req;
            }
            objectStore(name) {
              if (this._state === "finished" || this._state === "aborted") {
                throw new DOMException("Transaction has finished", "InvalidStateError");
              }
              const sname = String(name);
              if (this.mode !== "versionchange" && !this.objectStoreNames.includes(sname)) {
                throw new DOMException(`Object store '${sname}' not in transaction scope`, "NotFoundError");
              }
              const meta = this.db._storeMetas.get(sname);
              if (!meta) throw new DOMException(`Object store '${sname}' not found`, "NotFoundError");
              let os = this._stores.get(sname);
              if (!os) {
                os = new IDBObjectStore(this, meta);
                this._stores.set(sname, os);
              }
              return os;
            }
            commit() {
              if (this._state !== "active") return;
              this._state = "committing";
              try {
                native.txCommit(this.db._connId, this._setVersionOnCommit);
                this._state = "finished";
                const doneCb = this._onDone;
                this._onDone = null;
                doneCb?.();
                fireIdbEvent(this, new g.Event("complete"));
              } catch (err) {
                this._abortInternal(err);
              }
            }
            _abortInternal(err) {
              if (this._state === "finished" || this._state === "aborted") return;
              this._state = "aborted";
              this.error = err || new DOMException("Transaction aborted", "AbortError");
              if (this._started) native.txAbort(this.db._connId);
              const doneCb = this._onDone;
              this._onDone = null;
              doneCb?.();
              fireIdbEvent(this, new g.Event("abort"));
            }
            abort() {
              if (this._state === "finished" || this._state === "aborted") {
                throw new DOMException("Cannot abort finished transaction", "InvalidStateError");
              }
              this._abortInternal(new DOMException("Transaction aborted", "AbortError"));
            }
            get [Symbol.toStringTag]() { return "IDBTransaction"; }
          }

          class IDBDatabase extends g.EventTarget {
            constructor(info) {
              super();
              this._connId = info.connId;
              this.name = info.name;
              this.version = info.version;
              this._closed = false;
              this.onversionchange = null;
              this.onclose = null;
              this.onerror = null;
              this.onabort = null;
              this._storeMetas = new Map();
              for (const m of info.stores || []) {
                this._storeMetas.set(m.name, m);
              }
              this._txQueue = [];
              this._activeTx = null;
            }
            get objectStoreNames() {
              const list = new DOMStringList();
              for (const n of Array.from(this._storeMetas.keys()).sort()) list.push(n);
              return list;
            }
            _pumpQueue() {
              if (this._activeTx || this._txQueue.length === 0) return;
              const nextTx = this._txQueue.shift();
              this._activeTx = nextTx;
              nextTx._onDone = () => {
                if (this._activeTx === nextTx) this._activeTx = null;
                this._pumpQueue();
              };
              nextTx._start();
            }
            createObjectStore(name, options = {}) {
              if (!this._activeTx || this._activeTx.mode !== "versionchange" || this._activeTx._state !== "active") {
                throw new DOMException("createObjectStore must be called inside an active versionchange transaction", "InvalidStateError");
              }
              const sname = String(name);
              const kpJson = native.createStore(
                this._connId,
                sname,
                options?.keyPath ?? null,
                Boolean(options?.autoIncrement)
              );
              const meta = {
                name: sname,
                keyPathJson: kpJson,
                autoIncrement: Boolean(options?.autoIncrement),
                indexes: []
              };
              this._storeMetas.set(sname, meta);
              if (!this._activeTx.objectStoreNames.includes(sname)) {
                this._activeTx.objectStoreNames.push(sname);
                this._activeTx.objectStoreNames.sort();
              }
              const store = new IDBObjectStore(this._activeTx, meta);
              this._activeTx._stores.set(sname, store);
              return store;
            }
            deleteObjectStore(name) {
              if (!this._activeTx || this._activeTx.mode !== "versionchange" || this._activeTx._state !== "active") {
                throw new DOMException("deleteObjectStore must be called inside an active versionchange transaction", "InvalidStateError");
              }
              const sname = String(name);
              native.deleteStore(this._connId, sname);
              this._storeMetas.delete(sname);
              const sObj = this._activeTx._stores.get(sname);
              if (sObj) sObj._deleted = true;
              this._activeTx._stores.delete(sname);
            }
            transaction(storeNames, mode = "readonly") {
              if (this._closed) throw new DOMException("Database connection is closed", "InvalidStateError");
              const m = String(mode);
              if (m !== "readonly" && m !== "readwrite") {
                throw new TypeError(`Invalid transaction mode: ${m}`);
              }
              const list = Array.isArray(storeNames) ? storeNames.map(String) : [String(storeNames)];
              if (list.length === 0) throw new DOMException("Transaction store list cannot be empty", "InvalidAccessError");
              for (const n of list) {
                if (!this._storeMetas.has(n)) {
                  throw new DOMException(`Object store '${n}' not found`, "NotFoundError");
                }
              }
              const tx = new IDBTransaction(this, list, m);
              if (!this._activeTx) {
                this._activeTx = tx;
                tx._onDone = () => {
                  if (this._activeTx === tx) this._activeTx = null;
                  this._pumpQueue();
                };
                tx._start();
              } else {
                tx._state = "active";
                this._txQueue.push(tx);
              }
              return tx;
            }
            close() {
              if (this._closed) return;
              this._closed = true;
              native.dbClose(this._connId);
            }
            get [Symbol.toStringTag]() { return "IDBDatabase"; }
          }

          class IDBFactory {
            open(name, version) {
              const req = new IDBOpenDBRequest();
              const dbName = String(name);
              queueMicrotask(() => {
                let info;
                try {
                  info = native.dbOpen(dbName, version);
                } catch (err) {
                  req.error = err instanceof Error ? err : new DOMException(String(err), "UnknownError");
                  req.readyState = "done";
                  fireIdbEvent(req, new g.Event("error"));
                  return;
                }
                const db = new IDBDatabase({
                  connId: info.connId,
                  name: dbName,
                  version: info.newVersion,
                  stores: info.stores
                });
                if (info.oldVersion < info.newVersion) {
                  const vtx = new IDBTransaction(db, Array.from(db._storeMetas.keys()), "versionchange", info.newVersion);
                  req.result = db;
                  req.transaction = vtx;
                  req.readyState = "done";
                  db._activeTx = vtx;
                  vtx._started = true;
                  vtx._state = "active";
                  native.txBegin(db._connId, true);
                  vtx._onDone = () => {
                    if (db._activeTx === vtx) db._activeTx = null;
                    db._pumpQueue();
                  };
                  try {
                    fireIdbEvent(
                      req,
                      new IDBVersionChangeEvent("upgradeneeded", {
                        oldVersion: info.oldVersion,
                        newVersion: info.newVersion
                      })
                    );
                    queueMicrotask(() => {
                      if (vtx._state === "active" && vtx._pending === 0) vtx.commit();
                    });
                    vtx.addEventListener("complete", () => {
                      req.transaction = null;
                      req.readyState = "done";
                      fireIdbEvent(req, new g.Event("success"));
                    });
                    vtx.addEventListener("abort", () => {
                      req.transaction = null;
                      req.result = undefined;
                      req.error = vtx.error || new DOMException("Upgrade aborted", "AbortError");
                      req.readyState = "done";
                      fireIdbEvent(req, new g.Event("error"));
                    });
                  } catch (upErr) {
                    vtx._abortInternal(upErr);
                  }
                } else {
                  req.result = db;
                  req.readyState = "done";
                  fireIdbEvent(req, new g.Event("success"));
                }
              });
              return req;
            }
            deleteDatabase(name) {
              const req = new IDBOpenDBRequest();
              const dbName = String(name);
              queueMicrotask(() => {
                try {
                  const oldVer = native.dbDelete(dbName);
                  req.result = undefined;
                  req.readyState = "done";
                  fireIdbEvent(req, new IDBVersionChangeEvent("success", { oldVersion: oldVer, newVersion: null }));
                } catch (err) {
                  req.error = err instanceof Error ? err : new DOMException(String(err), "UnknownError");
                  req.readyState = "done";
                  fireIdbEvent(req, new g.Event("error"));
                }
              });
              return req;
            }
            cmp(first, second) {
              return native.cmp(first, second);
            }
            async databases() {
              return native.listDatabases();
            }
            get [Symbol.toStringTag]() { return "IDBFactory"; }
          }

          g.DOMStringList = DOMStringList;
          g.IDBVersionChangeEvent = IDBVersionChangeEvent;
          g.IDBRequest = IDBRequest;
          g.IDBOpenDBRequest = IDBOpenDBRequest;
          g.IDBKeyRange = IDBKeyRange;
          g.IDBCursor = IDBCursor;
          g.IDBCursorWithValue = IDBCursorWithValue;
          g.IDBIndex = IDBIndex;
          g.IDBObjectStore = IDBObjectStore;
          g.IDBTransaction = IDBTransaction;
          g.IDBDatabase = IDBDatabase;
          g.IDBFactory = IDBFactory;
          g.indexedDB = new IDBFactory();
        })"#,
        "<eno-indexeddb>",
    )?;
    let g = vm.global();
    vm.call(install_js, vm.undefined(), &[g, native])?;
    Ok(())
}
