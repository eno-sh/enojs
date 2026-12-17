use eno_js::{ErrorKind, JsValue, JsVm};
use shodh_redb::backends::InMemoryBackend;
use shodh_redb::{
    Builder, Database, DistanceMetric, DynVec, MetadataFilter, MetadataMap, MetadataValue,
    ReadableDatabase, ReadableTable, TableDefinition, cosine_distance, cosine_similarity,
    dot_product, euclidean_distance_sq, hamming_distance, l2_normalized, manhattan_distance,
    nearest_k, quantize_binary,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const VECTORS_TABLE: TableDefinition<&str, DynVec> = TableDefinition::new("eno_vectors");
const META_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("eno_vector_meta");
const JSON_META_TABLE: TableDefinition<&str, &str> = TableDefinition::new("eno_vector_json");

fn composite_key(collection: &str, id: &str) -> String {
    format!("{collection}\0{id}")
}

fn collection_bounds(collection: &str) -> (String, String) {
    let start = format!("{collection}\0");
    let end = format!("{collection}\x01");
    (start, end)
}

fn extract_f32_vec(vm: &JsVm, val: JsValue, label: &str) -> Result<Vec<f32>, JsValue> {
    if val.kind() != eno_js::ValueKind::Array {
        return vm.throw_type_error(&format!("{label} expects a numeric array"));
    }
    let len = vm.array_len(val).unwrap_or(0);
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let elem = vm.get_index(val, i as u32)?;
        let n = elem
            .as_f64()
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, &format!("{label}[{i}] must be a number"), None))?;
        out.push(n as f32);
    }
    Ok(out)
}

fn f32_slice_to_js_array(vm: &JsVm, slice: &[f32]) -> Result<JsValue, JsValue> {
    let vals: Vec<JsValue> = slice.iter().map(|&x| vm.number(f64::from(x))).collect();
    Ok(vm.create_array(&vals))
}

fn json_to_metadata_map(val: &serde_json::Value) -> MetadataMap {
    let mut map = MetadataMap::new();
    let Some(obj) = val.as_object() else {
        return map;
    };
    for (k, v) in obj {
        match v {
            serde_json::Value::String(s) => map.insert(k, MetadataValue::String(s.clone())),
            serde_json::Value::Bool(b) => map.insert(k, MetadataValue::Bool(*b)),
            serde_json::Value::Number(n) => {
                if let Some(u) = n.as_u64() {
                    map.insert(k, MetadataValue::U64(u));
                } else if let Some(f) = n.as_f64() {
                    map.insert(k, MetadataValue::F64(f));
                }
            }
            _ => {}
        }
    }
    map
}

fn json_to_metadata_value(v: &serde_json::Value) -> Option<MetadataValue> {
    match v {
        serde_json::Value::String(s) => Some(MetadataValue::String(s.clone())),
        serde_json::Value::Bool(b) => Some(MetadataValue::Bool(*b)),
        serde_json::Value::Number(n) => n
            .as_u64()
            .map(MetadataValue::U64)
            .or_else(|| n.as_f64().map(MetadataValue::F64)),
        _ => None,
    }
}

fn parse_metadata_filter(val: &serde_json::Value) -> Option<MetadataFilter> {
    let obj = val.as_object()?;
    let mut clauses: Vec<MetadataFilter> = Vec::new();
    for (k, cond) in obj {
        if let Some(cond_obj) = cond.as_object() {
            for (op, target) in cond_obj {
                let Some(mv) = json_to_metadata_value(target) else {
                    continue;
                };
                match op.as_str() {
                    "$eq" | "eq" => clauses.push(MetadataFilter::Eq(k.clone(), mv)),
                    "$ne" | "ne" => clauses.push(MetadataFilter::Ne(k.clone(), mv)),
                    "$lt" | "lt" => clauses.push(MetadataFilter::Lt(k.clone(), mv)),
                    "$lte" | "$le" | "lte" | "le" => clauses.push(MetadataFilter::Le(k.clone(), mv)),
                    "$gt" | "gt" => clauses.push(MetadataFilter::Gt(k.clone(), mv)),
                    "$gte" | "$ge" | "gte" | "ge" => clauses.push(MetadataFilter::Ge(k.clone(), mv)),
                    _ => {}
                }
            }
        } else if let Some(mv) = json_to_metadata_value(cond) {
            clauses.push(MetadataFilter::Eq(k.clone(), mv));
        }
    }
    if clauses.is_empty() {
        return None;
    }
    let mut iter = clauses.into_iter();
    let mut acc = iter.next()?;
    for next in iter {
        acc = MetadataFilter::And(Box::new(acc), Box::new(next));
    }
    Some(acc)
}

fn parse_distance_metric(s: Option<&str>) -> Result<DistanceMetric, String> {
    match s.unwrap_or("cosine").to_ascii_lowercase().as_str() {
        "cosine" | "cos" => Ok(DistanceMetric::Cosine),
        "euclidean" | "l2" | "euclidean_sq" | "euclideansq" => Ok(DistanceMetric::EuclideanSq),
        "dot" | "dot_product" | "dotproduct" => Ok(DistanceMetric::DotProduct),
        "manhattan" | "l1" => Ok(DistanceMetric::Manhattan),
        other => Err(format!("Unsupported distance metric '{other}'")),
    }
}

fn distance_to_score(metric: DistanceMetric, distance: f32) -> f64 {
    match metric {
        DistanceMetric::Cosine => f64::from(1.0 - distance),
        DistanceMetric::DotProduct => f64::from(-distance),
        DistanceMetric::EuclideanSq | DistanceMetric::Manhattan => f64::from(1.0 / (1.0 + distance.max(0.0))),
    }
}

fn init_tables(db: &Database) -> Result<(), String> {
    let tx = db.begin_write().map_err(|e| format!("shodh-redb write_txn failed: {e}"))?;
    {
        let _ = tx.open_table(VECTORS_TABLE).map_err(|e| e.to_string())?;
        let _ = tx.open_table(META_TABLE).map_err(|e| e.to_string())?;
        let _ = tx.open_table(JSON_META_TABLE).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| format!("shodh-redb commit failed: {e}"))?;
    Ok(())
}

fn open_db_from_arg(vm: &JsVm, arg: JsValue) -> Result<(Database, bool, Option<String>), String> {
    let raw_path = if arg.is_string() {
        Some(arg.as_string().unwrap_or_default())
    } else if arg.is_object_like() {
        vm.get(arg, "path")
            .ok()
            .filter(|v| !v.is_nullish())
            .and_then(|v| v.as_string())
    } else {
        None
    };

    if raw_path.as_deref().is_none_or(|p| p.is_empty() || p == ":memory:") {
        let db = Builder::new()
            .create_with_backend(InMemoryBackend::new())
            .map_err(|e| format!("shodh-redb memory init failed: {e}"))?;
        init_tables(&db)?;
        return Ok((db, false, None));
    }

    let path_str = raw_path.unwrap();
    let p = PathBuf::from(&path_str);
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating vector DB directory: {e}"))?;
        }
    }
    let db = Database::create(&p).map_err(|e| format!("shodh-redb create failed: {e}"))?;
    init_tables(&db)?;
    Ok((db, true, Some(path_str)))
}

fn serialize_js_metadata(vm: &JsVm, meta_val: JsValue) -> Result<Option<(Vec<u8>, String)>, JsValue> {
    if meta_val.is_undefined() || meta_val.is_null() {
        return Ok(None);
    }
    let s_val = vm.json_stringify(meta_val, vm.null(), vm.null())?;
    if s_val.is_undefined() {
        return Ok(None);
    }
    let json_str = vm.to_utf8(s_val)?;
    let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap_or(serde_json::Value::Null);
    let encoded = json_to_metadata_map(&parsed).encode();
    Ok(Some((encoded, json_str)))
}

fn upsert_one_in_db(
    db: &Database,
    items: &[(String, Vec<f32>, Option<(Vec<u8>, String)>)],
) -> Result<(), String> {
    let tx = db.begin_write().map_err(|e| e.to_string())?;
    {
        let mut vecs = tx.open_table(VECTORS_TABLE).map_err(|e| e.to_string())?;
        let mut meta = tx.open_table(META_TABLE).map_err(|e| e.to_string())?;
        let mut jmeta = tx.open_table(JSON_META_TABLE).map_err(|e| e.to_string())?;
        for (ckey, vec, m_opt) in items {
            vecs.insert(ckey.as_str(), vec).map_err(|e| e.to_string())?;
            if let Some((encoded, json_str)) = m_opt {
                meta.insert(ckey.as_str(), encoded.as_slice())
                    .map_err(|e| e.to_string())?;
                jmeta
                    .insert(ckey.as_str(), json_str.as_str())
                    .map_err(|e| e.to_string())?;
            } else {
                let _ = meta.remove(ckey.as_str());
                let _ = jmeta.remove(ckey.as_str());
            }
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

fn wrap_vector_collection(
    vm: &JsVm,
    db_arc: Arc<Mutex<Option<Database>>>,
    collection: String,
    persistent: bool,
    path_str: Option<String>,
) -> Result<JsValue, JsValue> {
    let store = vm.create_object();
    vm.set_str(store, "collectionName", &collection)?;
    vm.set(store, "persistent", vm.bool(persistent))?;
    vm.set(
        store,
        "path",
        path_str
            .as_deref()
            .map_or_else(|| vm.null(), |p| vm.string(p)),
    )?;

    macro_rules! with_db {
        ($arc:expr, $vm:expr) => {{
            let guard = $arc
                .lock()
                .map_err(|_| $vm.create_error(ErrorKind::Error, "Vector store lock poisoned", None))?;
            if guard.is_none() {
                return Err($vm.create_error(ErrorKind::Error, "Vector store is closed", None));
            }
            guard
        }};
    }

    // collection(name) -> scoped VectorCollection view on the same shodh-redb DB
    let db_col = db_arc.clone();
    let path_col = path_str.clone();
    vm.set_method(store, "collection", 1, move |vm, _, args| {
        let name = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        if name.is_empty() {
            return vm.throw_type_error("Collection name must not be empty");
        }
        wrap_vector_collection(vm, db_col.clone(), name, persistent, path_col.clone())
    })?;

    // upsert(id, vector, metadata?) / insert / put
    let db_up = db_arc.clone();
    let col_up = collection.clone();
    vm.set_method(store, "upsert", 2, move |vm, _, args| {
        let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let vec = extract_f32_vec(
            vm,
            args.get(1).copied().unwrap_or_else(JsValue::undefined),
            "vector",
        )?;
        let m_opt = args
            .get(2)
            .copied()
            .map(|m| serialize_js_metadata(vm, m))
            .transpose()?
            .flatten();
        let ckey = composite_key(&col_up, &id);
        let guard = with_db!(db_up, vm);
        upsert_one_in_db(guard.as_ref().unwrap(), &[(ckey, vec, m_opt)])
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        Ok(vm.undefined())
    })?;
    let upsert_fn = vm.get(store, "upsert")?;
    vm.set(store, "insert", upsert_fn)?;
    vm.set(store, "put", upsert_fn)?;

    // upsertBatch(entries) where entry = { id, vector, metadata? }
    let db_batch = db_arc.clone();
    let col_batch = collection.clone();
    vm.set_method(store, "upsertBatch", 1, move |vm, _, args| {
        let arr = args.first().copied().unwrap_or_else(JsValue::undefined);
        if arr.kind() != eno_js::ValueKind::Array {
            return vm.throw_type_error("upsertBatch expects an array of { id, vector, metadata? }");
        }
        let len = vm.array_len(arr).unwrap_or(0);
        let mut items = Vec::with_capacity(len);
        for i in 0..len {
            let entry = vm.get_index(arr, i as u32)?;
            let id = vm.to_utf8(vm.get(entry, "id")?)?;
            let vec = extract_f32_vec(vm, vm.get(entry, "vector")?, "vector")?;
            let m_opt = vm
                .get(entry, "metadata")
                .ok()
                .map(|m| serialize_js_metadata(vm, m))
                .transpose()?
                .flatten();
            items.push((composite_key(&col_batch, &id), vec, m_opt));
        }
        let guard = with_db!(db_batch, vm);
        let inserted = items.len();
        upsert_one_in_db(guard.as_ref().unwrap(), &items)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        Ok(vm.number(inserted as f64))
    })?;

    // get(id) -> { id, vector, metadata } | null
    let db_get = db_arc.clone();
    let col_get = collection.clone();
    vm.set_method(store, "get", 1, move |vm, _, args| {
        let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let ckey = composite_key(&col_get, &id);
        let guard = with_db!(db_get, vm);
        let db = guard.as_ref().unwrap();
        let tx = db
            .begin_read()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let vecs = tx
            .open_table(VECTORS_TABLE)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let Some(v_guard) = vecs
            .get(ckey.as_str())
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?
        else {
            return Ok(vm.null());
        };
        let vec = v_guard.value();
        let jmeta = tx
            .open_table(JSON_META_TABLE)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let meta_val = if let Some(m_guard) = jmeta
            .get(ckey.as_str())
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?
        {
            vm.json_parse(m_guard.value())?
        } else {
            vm.null()
        };
        let out = vm.create_object();
        vm.set_str(out, "id", &id)?;
        vm.set(out, "vector", f32_slice_to_js_array(vm, &vec)?)?;
        vm.set(out, "metadata", meta_val)?;
        Ok(out)
    })?;

    // has(id) -> boolean
    let db_has = db_arc.clone();
    let col_has = collection.clone();
    vm.set_method(store, "has", 1, move |vm, _, args| {
        let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let ckey = composite_key(&col_has, &id);
        let guard = with_db!(db_has, vm);
        let db = guard.as_ref().unwrap();
        let tx = db
            .begin_read()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let vecs = tx
            .open_table(VECTORS_TABLE)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let exists = vecs
            .get(ckey.as_str())
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?
            .is_some();
        Ok(vm.bool(exists))
    })?;

    // delete(id) -> boolean
    let db_del = db_arc.clone();
    let col_del = collection.clone();
    vm.set_method(store, "delete", 1, move |vm, _, args| {
        let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let ckey = composite_key(&col_del, &id);
        let guard = with_db!(db_del, vm);
        let db = guard.as_ref().unwrap();
        let tx = db
            .begin_write()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let existed = {
            let mut vecs = tx
                .open_table(VECTORS_TABLE)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            let mut meta = tx
                .open_table(META_TABLE)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            let mut jmeta = tx
                .open_table(JSON_META_TABLE)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            let was_there = vecs
                .remove(ckey.as_str())
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?
                .is_some();
            let _ = meta.remove(ckey.as_str());
            let _ = jmeta.remove(ckey.as_str());
            was_there
        };
        tx.commit()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        Ok(vm.bool(existed))
    })?;

    // count() -> number of vectors in this collection
    let db_cnt = db_arc.clone();
    let col_cnt = collection.clone();
    vm.set_method(store, "count", 0, move |vm, _, _| {
        let (start, end) = collection_bounds(&col_cnt);
        let guard = with_db!(db_cnt, vm);
        let db = guard.as_ref().unwrap();
        let tx = db
            .begin_read()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let vecs = tx
            .open_table(VECTORS_TABLE)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let mut n = 0usize;
        for entry in vecs
            .range(start.as_str()..end.as_str())
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?
        {
            let _ = entry.map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            n += 1;
        }
        Ok(vm.number(n as f64))
    })?;

    // clear() -> removes all vectors in this collection
    let db_clr = db_arc.clone();
    let col_clr = collection.clone();
    vm.set_method(store, "clear", 0, move |vm, _, _| {
        let (start, end) = collection_bounds(&col_clr);
        let guard = with_db!(db_clr, vm);
        let db = guard.as_ref().unwrap();
        let keys: Vec<String> = {
            let rtx = db
                .begin_read()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            let vecs = rtx
                .open_table(VECTORS_TABLE)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            vecs.range(start.as_str()..end.as_str())
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?
                .filter_map(|r| r.ok().map(|(k, _)| k.value().to_string()))
                .collect()
        };
        let removed = keys.len();
        let wtx = db
            .begin_write()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        {
            let mut vecs = wtx
                .open_table(VECTORS_TABLE)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            let mut meta = wtx
                .open_table(META_TABLE)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            let mut jmeta = wtx
                .open_table(JSON_META_TABLE)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            for k in &keys {
                let _ = vecs.remove(k.as_str());
                let _ = meta.remove(k.as_str());
                let _ = jmeta.remove(k.as_str());
            }
        }
        wtx.commit()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        Ok(vm.number(removed as f64))
    })?;

    // search(queryVector, opts?) / nearest(queryVector, opts?) -> Array<{ id, distance, score, vector?, metadata? }>
    let db_search = db_arc.clone();
    let col_search = collection.clone();
    vm.set_method(store, "search", 1, move |vm, _, args| {
        let query = extract_f32_vec(
            vm,
            args.first().copied().unwrap_or_else(JsValue::undefined),
            "query",
        )?;
        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let top_k = if opts.is_object_like() {
            vm.get(opts, "k")
                .ok()
                .or_else(|| vm.get(opts, "topK").ok())
                .or_else(|| vm.get(opts, "limit").ok())
                .and_then(|v| v.as_f64())
                .unwrap_or(10.0)
                .max(0.0) as usize
        } else if let Some(n) = opts.as_f64() {
            n.max(0.0) as usize
        } else {
            10
        };
        let metric_str = opts
            .is_object_like()
            .then(|| vm.get(opts, "metric").ok().filter(|v| !v.is_nullish()))
            .flatten()
            .and_then(|v| vm.to_utf8(v).ok());
        let metric = parse_distance_metric(metric_str.as_deref())
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
        let include_vectors = opts
            .is_object_like()
            .then(|| vm.get(opts, "includeVectors").ok().is_some_and(|v| v.to_bool()))
            .unwrap_or(false);
        let include_meta = opts
            .is_object_like()
            .then(|| vm.get(opts, "includeMetadata").ok().filter(|v| !v.is_undefined()))
            .flatten()
            .map_or(true, |v| v.to_bool());
        let filter: Option<MetadataFilter> = if opts.is_object_like() {
            match vm.get(opts, "filter") {
                Ok(f_val) if f_val.is_object_like() => {
                    let s_val = vm.json_stringify(f_val, vm.null(), vm.null())?;
                    let s = vm.to_utf8(s_val)?;
                    serde_json::from_str::<serde_json::Value>(&s)
                        .ok()
                        .and_then(|jv| parse_metadata_filter(&jv))
                }
                _ => None,
            }
        } else {
            None
        };

        let (start, end) = collection_bounds(&col_search);
        let prefix_len = start.len();

        let guard = with_db!(db_search, vm);
        let db = guard.as_ref().unwrap();
        let tx = db
            .begin_read()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let vecs = tx
            .open_table(VECTORS_TABLE)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let meta_tbl = tx
            .open_table(META_TABLE)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let jmeta_tbl = tx
            .open_table(JSON_META_TABLE)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;

        let iter = vecs
            .range(start.as_str()..end.as_str())
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?
            .filter_map(|r| {
                let (k_guard, v_guard) = r.ok()?;
                let full_k = k_guard.value();
                if let Some(ref f) = filter {
                    let meta_ok = meta_tbl
                        .get(full_k)
                        .ok()
                        .flatten()
                        .and_then(|mg| MetadataMap::decode(mg.value()))
                        .is_some_and(|map| f.matches(&map));
                    if !meta_ok {
                        return None;
                    }
                }
                let vec = v_guard.value();
                if vec.len() != query.len() {
                    return None;
                }
                Some((full_k.to_string(), vec))
            });

        let neighbors = nearest_k(iter, &query, top_k, |a, b| metric.compute(a, b));

        let mut results = Vec::with_capacity(neighbors.len());
        for nb in neighbors {
            let short_id = &nb.key[prefix_len..];
            let item = vm.create_object();
            vm.set_str(item, "id", short_id)?;
            vm.set(item, "distance", vm.number(f64::from(nb.distance)))?;
            vm.set(item, "score", vm.number(distance_to_score(metric, nb.distance)))?;
            if include_vectors {
                if let Some(vg) = vecs.get(nb.key.as_str()).ok().flatten() {
                    vm.set(item, "vector", f32_slice_to_js_array(vm, &vg.value())?)?;
                }
            }
            if include_meta {
                if let Some(jg) = jmeta_tbl.get(nb.key.as_str()).ok().flatten() {
                    vm.set(item, "metadata", vm.json_parse(jg.value())?)?;
                } else {
                    vm.set(item, "metadata", vm.null())?;
                }
            }
            results.push(item);
        }
        Ok(vm.create_array(&results))
    })?;
    let search_fn = vm.get(store, "search")?;
    vm.set(store, "nearest", search_fn)?;

    // stats() -> { persistent, path, totalVectors, collections }
    let db_stats = db_arc.clone();
    let path_stats = path_str;
    vm.set_method(store, "stats", 0, move |vm, _, _| {
        let guard = with_db!(db_stats, vm);
        let db = guard.as_ref().unwrap();
        let tx = db
            .begin_read()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let vecs = tx
            .open_table(VECTORS_TABLE)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut total = 0usize;
        for entry in vecs
            .iter()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?
        {
            if let Ok((k_guard, _)) = entry {
                let k = k_guard.value();
                if let Some((col, _)) = k.split_once('\0') {
                    *counts.entry(col.to_string()).or_insert(0) += 1;
                }
                total += 1;
            }
        }
        let cols_obj = vm.create_object();
        for (c, n) in counts {
            vm.set(cols_obj, &c, vm.number(n as f64))?;
        }
        let out = vm.create_object();
        vm.set(out, "persistent", vm.bool(persistent))?;
        vm.set(
            out,
            "path",
            path_stats
                .as_deref()
                .map_or_else(|| vm.null(), |p| vm.string(p)),
        )?;
        vm.set(out, "totalVectors", vm.number(total as f64))?;
        vm.set(out, "collections", cols_obj)?;
        Ok(out)
    })?;

    // compact() -> boolean
    let db_cmp = db_arc.clone();
    vm.set_method(store, "compact", 0, move |vm, _, _| {
        let mut guard = with_db!(db_cmp, vm);
        let changed = guard
            .as_mut()
            .unwrap()
            .compact()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        Ok(vm.bool(changed))
    })?;

    // close()
    let db_close = db_arc;
    vm.set_method(store, "close", 0, move |vm, _, _| {
        if let Ok(mut g) = db_close.lock() {
            *g = None;
        }
        Ok(vm.undefined())
    })?;

    Ok(store)
}

pub fn register_eno_vector(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    // open(pathOrOpts?) -> VectorStore backed by shodh-redb
    vm.set_method(obj, "open", 0, |vm, _, args| {
        let arg = args.first().copied().unwrap_or_else(JsValue::undefined);
        let collection = if arg.is_object_like() {
            vm.get(arg, "collection")
                .ok()
                .filter(|v| !v.is_nullish())
                .and_then(|v| vm.to_utf8(v).ok())
                .unwrap_or_else(|| "default".to_string())
        } else {
            "default".to_string()
        };
        let (db, persistent, path_str) = open_db_from_arg(vm, arg)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        wrap_vector_collection(vm, Arc::new(Mutex::new(Some(db))), collection, persistent, path_str)
    })?;
    let open_fn = vm.get(obj, "open")?;
    vm.set(obj, "createIndex", open_fn)?;

    // Static SIMD/scalar vector math utilities from shodh-redb
    vm.set_method(obj, "cosineSimilarity", 2, |vm, _, args| {
        let a = extract_f32_vec(vm, args.first().copied().unwrap_or_else(JsValue::undefined), "a")?;
        let b = extract_f32_vec(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined), "b")?;
        if a.len() != b.len() {
            return vm.throw_type_error("Vector dimensions must match");
        }
        Ok(vm.number(f64::from(cosine_similarity(&a, &b))))
    })?;

    vm.set_method(obj, "cosineDistance", 2, |vm, _, args| {
        let a = extract_f32_vec(vm, args.first().copied().unwrap_or_else(JsValue::undefined), "a")?;
        let b = extract_f32_vec(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined), "b")?;
        if a.len() != b.len() {
            return vm.throw_type_error("Vector dimensions must match");
        }
        Ok(vm.number(f64::from(cosine_distance(&a, &b))))
    })?;

    vm.set_method(obj, "dotProduct", 2, |vm, _, args| {
        let a = extract_f32_vec(vm, args.first().copied().unwrap_or_else(JsValue::undefined), "a")?;
        let b = extract_f32_vec(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined), "b")?;
        if a.len() != b.len() {
            return vm.throw_type_error("Vector dimensions must match");
        }
        Ok(vm.number(f64::from(dot_product(&a, &b))))
    })?;

    vm.set_method(obj, "euclideanDistanceSq", 2, |vm, _, args| {
        let a = extract_f32_vec(vm, args.first().copied().unwrap_or_else(JsValue::undefined), "a")?;
        let b = extract_f32_vec(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined), "b")?;
        if a.len() != b.len() {
            return vm.throw_type_error("Vector dimensions must match");
        }
        Ok(vm.number(f64::from(euclidean_distance_sq(&a, &b))))
    })?;

    vm.set_method(obj, "manhattanDistance", 2, |vm, _, args| {
        let a = extract_f32_vec(vm, args.first().copied().unwrap_or_else(JsValue::undefined), "a")?;
        let b = extract_f32_vec(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined), "b")?;
        if a.len() != b.len() {
            return vm.throw_type_error("Vector dimensions must match");
        }
        Ok(vm.number(f64::from(manhattan_distance(&a, &b))))
    })?;

    vm.set_method(obj, "l2Normalize", 1, |vm, _, args| {
        let a = extract_f32_vec(vm, args.first().copied().unwrap_or_else(JsValue::undefined), "v")?;
        let norm = l2_normalized(&a);
        f32_slice_to_js_array(vm, &norm)
    })?;

    vm.set_method(obj, "quantizeBinary", 1, |vm, _, args| {
        let a = extract_f32_vec(vm, args.first().copied().unwrap_or_else(JsValue::undefined), "v")?;
        let bytes = quantize_binary(&a);
        vm.create_uint8_array(&bytes)
    })?;

    vm.set_method(obj, "hammingDistance", 2, |vm, _, args| {
        let a = vm
            .extract_bytes(args.first().copied().unwrap_or_else(JsValue::undefined))
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Expected binary vector bytes", None))?;
        let b = vm
            .extract_bytes(args.get(1).copied().unwrap_or_else(JsValue::undefined))
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Expected binary vector bytes", None))?;
        Ok(vm.number(f64::from(hamming_distance(&a, &b))))
    })?;

    Ok(obj)
}
