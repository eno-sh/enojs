use crate::ssh_api::spawn_api_promise;
use crate::tls_api::ensure_rustls_ring_provider;
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsValue, JsVm, ValueKind};
use sqlx::any::{Any, AnyPoolOptions, AnyQueryResult, AnyRow, AnyTypeInfoKind};
use sqlx::{Column, Executor, Pool, Row, Transaction, ValueRef};
use std::sync::{Arc, Once};
use std::time::Duration;
use tokio::sync::Mutex;

fn ensure_sqlx_drivers() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        ensure_rustls_ring_provider();
        sqlx::any::install_default_drivers();
    });
}

#[derive(Clone, Debug)]
enum SqlParam {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Blob(Vec<u8>),
}

#[derive(Clone, Debug)]
enum OwnedVal {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Blob(Vec<u8>),
}

#[derive(Clone, Debug)]
struct OwnedRow {
    cols: Vec<(String, OwnedVal)>,
}

fn extract_params(vm: &JsVm, val: JsValue) -> Result<Vec<SqlParam>, JsValue> {
    if val.is_nullish() {
        return Ok(Vec::new());
    }
    if val.kind() != ValueKind::Array {
        return vm.throw_type_error("sqlx query params must be an array");
    }
    let len = vm.array_len(val).unwrap_or(0);
    let mut params = Vec::with_capacity(len);
    for i in 0..len {
        let item = vm.get_index(val, i as u32)?;
        if item.is_nullish() {
            params.push(SqlParam::Null);
        } else if item.kind() == ValueKind::Boolean {
            params.push(SqlParam::Bool(item.to_bool()));
        } else if let Some(f) = item.as_f64() {
            if f.is_finite() && f.fract() == 0.0 && f >= (i64::MIN as f64) && f <= (i64::MAX as f64)
            {
                params.push(SqlParam::Int(f as i64));
            } else {
                params.push(SqlParam::Float(f));
            }
        } else if let Some(bytes) = vm.extract_bytes(item) {
            params.push(SqlParam::Blob(bytes));
        } else if item.is_string() {
            params.push(SqlParam::Text(vm.to_utf8(item)?));
        } else {
            let json = vm.to_utf8(vm.json_stringify(item, vm.undefined(), vm.undefined())?)?;
            params.push(SqlParam::Text(json));
        }
    }
    Ok(params)
}

fn bind_params<'q>(
    mut q: sqlx::query::Query<'q, Any, sqlx::any::AnyArguments<'q>>,
    params: &'q [SqlParam],
) -> sqlx::query::Query<'q, Any, sqlx::any::AnyArguments<'q>> {
    for p in params {
        q = match p {
            SqlParam::Null => q.bind(Option::<String>::None),
            SqlParam::Bool(b) => q.bind(*b),
            SqlParam::Int(i) => q.bind(*i),
            SqlParam::Float(f) => q.bind(*f),
            SqlParam::Text(s) => q.bind(s.as_str()),
            SqlParam::Blob(b) => q.bind(b.as_slice()),
        };
    }
    q
}

fn convert_row(row: &AnyRow) -> Result<OwnedRow, String> {
    let cols_meta = row.columns();
    let mut cols = Vec::with_capacity(cols_meta.len());
    for (idx, col) in cols_meta.iter().enumerate() {
        let name = col.name().to_string();
        let val_ref = row
            .try_get_raw(idx)
            .map_err(|e| format!("sqlx column '{name}' read failed: {e}"))?;
        let val = if val_ref.is_null() {
            OwnedVal::Null
        } else {
            match val_ref.type_info().kind() {
                AnyTypeInfoKind::Null => OwnedVal::Null,
                AnyTypeInfoKind::Bool => OwnedVal::Bool(
                    row.try_get::<bool, _>(idx)
                        .map_err(|e| format!("sqlx decode bool '{name}': {e}"))?,
                ),
                AnyTypeInfoKind::SmallInt => OwnedVal::Int(i64::from(
                    row.try_get::<i16, _>(idx)
                        .map_err(|e| format!("sqlx decode i16 '{name}': {e}"))?,
                )),
                AnyTypeInfoKind::Integer => OwnedVal::Int(i64::from(
                    row.try_get::<i32, _>(idx)
                        .map_err(|e| format!("sqlx decode i32 '{name}': {e}"))?,
                )),
                AnyTypeInfoKind::BigInt => OwnedVal::Int(
                    row.try_get::<i64, _>(idx)
                        .map_err(|e| format!("sqlx decode i64 '{name}': {e}"))?,
                ),
                AnyTypeInfoKind::Real => OwnedVal::Float(f64::from(
                    row.try_get::<f32, _>(idx)
                        .map_err(|e| format!("sqlx decode f32 '{name}': {e}"))?,
                )),
                AnyTypeInfoKind::Double => OwnedVal::Float(
                    row.try_get::<f64, _>(idx)
                        .map_err(|e| format!("sqlx decode f64 '{name}': {e}"))?,
                ),
                AnyTypeInfoKind::Text => OwnedVal::Text(
                    row.try_get::<String, _>(idx)
                        .map_err(|e| format!("sqlx decode text '{name}': {e}"))?,
                ),
                AnyTypeInfoKind::Blob => OwnedVal::Blob(
                    row.try_get::<Vec<u8>, _>(idx)
                        .map_err(|e| format!("sqlx decode blob '{name}': {e}"))?,
                ),
            }
        };
        cols.push((name, val));
    }
    Ok(OwnedRow { cols })
}

fn owned_val_to_js(vm: &JsVm, val: &OwnedVal) -> Result<JsValue, JsValue> {
    match val {
        OwnedVal::Null => Ok(vm.null()),
        OwnedVal::Bool(b) => Ok(vm.bool(*b)),
        OwnedVal::Int(i) => Ok(vm.number(*i as f64)),
        OwnedVal::Float(f) => Ok(vm.number(*f)),
        OwnedVal::Text(s) => Ok(vm.string(s)),
        OwnedVal::Blob(b) => vm.create_uint8_array(b),
    }
}

fn owned_row_to_js(vm: &JsVm, row: &OwnedRow) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    for (k, v) in &row.cols {
        let jv = owned_val_to_js(vm, v)?;
        vm.set(obj, k, jv)?;
    }
    Ok(obj)
}

fn query_result_to_js(vm: &JsVm, res: &AnyQueryResult) -> Result<JsValue, JsValue> {
    let out = vm.create_object();
    vm.set(out, "rowsAffected", vm.number(res.rows_affected() as f64))?;
    let last_id = res
        .last_insert_id()
        .map_or_else(|| vm.null(), |id| vm.number(id as f64));
    vm.set(out, "lastInsertId", last_id)?;
    Ok(out)
}

fn detect_driver_name(url: &str) -> &'static str {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("sqlite:") {
        "sqlite"
    } else if lower.starts_with("postgres:") || lower.starts_with("postgresql:") {
        "postgres"
    } else if lower.starts_with("mysql:") || lower.starts_with("mariadb:") {
        "mysql"
    } else {
        "unknown"
    }
}

async fn exec_with<'e, E>(
    executor: E,
    sql: &str,
    params: &[SqlParam],
) -> Result<AnyQueryResult, String>
where
    E: Executor<'e, Database = Any>,
{
    let q = bind_params(sqlx::query::<Any>(sql), params);
    q.execute(executor)
        .await
        .map_err(|e| format!("sqlx execute failed: {e}"))
}

async fn fetch_all_with<'e, E>(
    executor: E,
    sql: &str,
    params: &[SqlParam],
) -> Result<Vec<OwnedRow>, String>
where
    E: Executor<'e, Database = Any>,
{
    let q = bind_params(sqlx::query::<Any>(sql), params);
    let rows = q
        .fetch_all(executor)
        .await
        .map_err(|e| format!("sqlx query failed: {e}"))?;
    rows.iter().map(convert_row).collect()
}

fn build_tx_object(vm: &JsVm, tx: Transaction<'static, Any>) -> Result<JsValue, JsValue> {
    let tx_obj = vm.create_object();
    let tx_arc: Arc<Mutex<Option<Transaction<'static, Any>>>> = Arc::new(Mutex::new(Some(tx)));

    let t_exec = tx_arc.clone();
    vm.set_method(tx_obj, "execute", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let sql = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let params = extract_params(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let t = t_exec.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = t.lock().await;
            let tx = guard
                .as_mut()
                .ok_or_else(|| "Transaction already committed or rolled back".to_string())?;
            let res = exec_with(&mut **tx, &sql, &params).await?;
            Ok(move |vm: &JsVm| query_result_to_js(vm, &res))
        })
    })?;

    for method_name in ["query", "fetchAll"] {
        let t_q = tx_arc.clone();
        vm.set_method(tx_obj, method_name, 1, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let sql = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
            let params =
                extract_params(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
            let t = t_q.clone();
            spawn_api_promise(vm, &host, async move {
                let mut guard = t.lock().await;
                let tx = guard
                    .as_mut()
                    .ok_or_else(|| "Transaction already committed or rolled back".to_string())?;
                let rows = fetch_all_with(&mut **tx, &sql, &params).await?;
                Ok(move |vm: &JsVm| {
                    let mut arr = Vec::with_capacity(rows.len());
                    for r in &rows {
                        arr.push(owned_row_to_js(vm, r)?);
                    }
                    Ok(vm.create_array(&arr))
                })
            })
        })?;
    }

    let t_one = tx_arc.clone();
    vm.set_method(tx_obj, "fetchOne", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let sql = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let params = extract_params(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let t = t_one.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = t.lock().await;
            let tx = guard
                .as_mut()
                .ok_or_else(|| "Transaction already committed or rolled back".to_string())?;
            let rows = fetch_all_with(&mut **tx, &sql, &params).await?;
            let first = rows
                .into_iter()
                .next()
                .ok_or_else(|| "sqlx fetchOne returned no rows".to_string())?;
            Ok(move |vm: &JsVm| owned_row_to_js(vm, &first))
        })
    })?;

    for method_name in ["fetchOptional", "queryOne"] {
        let t_opt = tx_arc.clone();
        vm.set_method(tx_obj, method_name, 1, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let sql = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
            let params =
                extract_params(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
            let t = t_opt.clone();
            spawn_api_promise(vm, &host, async move {
                let mut guard = t.lock().await;
                let tx = guard
                    .as_mut()
                    .ok_or_else(|| "Transaction already committed or rolled back".to_string())?;
                let rows = fetch_all_with(&mut **tx, &sql, &params).await?;
                let first = rows.into_iter().next();
                Ok(move |vm: &JsVm| match first {
                    Some(ref r) => owned_row_to_js(vm, r),
                    None => Ok(vm.null()),
                })
            })
        })?;
    }

    let t_scalar = tx_arc.clone();
    vm.set_method(tx_obj, "fetchScalar", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let sql = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let params = extract_params(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let t = t_scalar.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = t.lock().await;
            let tx = guard
                .as_mut()
                .ok_or_else(|| "Transaction already committed or rolled back".to_string())?;
            let rows = fetch_all_with(&mut **tx, &sql, &params).await?;
            let val = rows
                .into_iter()
                .next()
                .and_then(|r| r.cols.into_iter().next().map(|(_, v)| v))
                .unwrap_or(OwnedVal::Null);
            Ok(move |vm: &JsVm| owned_val_to_js(vm, &val))
        })
    })?;

    let t_commit = tx_arc.clone();
    vm.set_method(tx_obj, "commit", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let t = t_commit.clone();
        spawn_api_promise(vm, &host, async move {
            let tx = t
                .lock()
                .await
                .take()
                .ok_or_else(|| "Transaction already committed or rolled back".to_string())?;
            tx.commit()
                .await
                .map_err(|e| format!("sqlx commit failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let t_rb = tx_arc;
    vm.set_method(tx_obj, "rollback", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let t = t_rb.clone();
        spawn_api_promise(vm, &host, async move {
            let tx = t
                .lock()
                .await
                .take()
                .ok_or_else(|| "Transaction already committed or rolled back".to_string())?;
            tx.rollback()
                .await
                .map_err(|e| format!("sqlx rollback failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    Ok(tx_obj)
}

fn build_pool_object(
    vm: &JsVm,
    pool: Pool<Any>,
    driver: &str,
) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    vm.set_str(obj, "driver", driver)?;

    let p_exec = pool.clone();
    vm.set_method(obj, "execute", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let sql = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let params = extract_params(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let p = p_exec.clone();
        spawn_api_promise(vm, &host, async move {
            let res = exec_with(&p, &sql, &params).await?;
            Ok(move |vm: &JsVm| query_result_to_js(vm, &res))
        })
    })?;

    for method_name in ["query", "fetchAll"] {
        let p_q = pool.clone();
        vm.set_method(obj, method_name, 1, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let sql = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
            let params =
                extract_params(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
            let p = p_q.clone();
            spawn_api_promise(vm, &host, async move {
                let rows = fetch_all_with(&p, &sql, &params).await?;
                Ok(move |vm: &JsVm| {
                    let mut arr = Vec::with_capacity(rows.len());
                    for r in &rows {
                        arr.push(owned_row_to_js(vm, r)?);
                    }
                    Ok(vm.create_array(&arr))
                })
            })
        })?;
    }

    let p_one = pool.clone();
    vm.set_method(obj, "fetchOne", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let sql = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let params = extract_params(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let p = p_one.clone();
        spawn_api_promise(vm, &host, async move {
            let rows = fetch_all_with(&p, &sql, &params).await?;
            let first = rows
                .into_iter()
                .next()
                .ok_or_else(|| "sqlx fetchOne returned no rows".to_string())?;
            Ok(move |vm: &JsVm| owned_row_to_js(vm, &first))
        })
    })?;

    for method_name in ["fetchOptional", "queryOne"] {
        let p_opt = pool.clone();
        vm.set_method(obj, method_name, 1, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let sql = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
            let params =
                extract_params(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
            let p = p_opt.clone();
            spawn_api_promise(vm, &host, async move {
                let rows = fetch_all_with(&p, &sql, &params).await?;
                let first = rows.into_iter().next();
                Ok(move |vm: &JsVm| match first {
                    Some(ref r) => owned_row_to_js(vm, r),
                    None => Ok(vm.null()),
                })
            })
        })?;
    }

    let p_scalar = pool.clone();
    vm.set_method(obj, "fetchScalar", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let sql = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let params = extract_params(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let p = p_scalar.clone();
        spawn_api_promise(vm, &host, async move {
            let rows = fetch_all_with(&p, &sql, &params).await?;
            let val = rows
                .into_iter()
                .next()
                .and_then(|r| r.cols.into_iter().next().map(|(_, v)| v))
                .unwrap_or(OwnedVal::Null);
            Ok(move |vm: &JsVm| owned_val_to_js(vm, &val))
        })
    })?;

    let p_begin = pool.clone();
    vm.set_method(obj, "begin", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let p = p_begin.clone();
        spawn_api_promise(vm, &host, async move {
            let tx = p
                .begin()
                .await
                .map_err(|e| format!("sqlx begin transaction failed: {e}"))?;
            Ok(move |vm: &JsVm| build_tx_object(vm, tx))
        })
    })?;

    if let Ok(tx_fn) = vm.eval_script(
        "(async function(fn) { const tx = await this.begin(); try { const r = await fn(tx); await tx.commit(); return r; } catch (e) { try { await tx.rollback(); } catch (_) {} throw e; } })",
        "<eno:sqlx>",
    ) {
        vm.set(obj, "transaction", tx_fn)?;
    }

    let p_stats = pool.clone();
    vm.set_method(obj, "stats", 0, move |vm, _, _| {
        let st = vm.create_object();
        vm.set(st, "size", vm.number(f64::from(p_stats.size())))?;
        vm.set(st, "numIdle", vm.number(p_stats.num_idle() as f64))?;
        vm.set(st, "isClosed", vm.bool(p_stats.is_closed()))?;
        Ok(st)
    })?;

    let p_close = pool;
    vm.set_method(obj, "close", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let p = p_close.clone();
        spawn_api_promise(vm, &host, async move {
            p.close().await;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    Ok(obj)
}

pub fn register_eno_sqlx(vm: &JsVm) -> Result<JsValue, JsValue> {
    ensure_sqlx_drivers();
    let obj = vm.create_object();

    for fn_name in ["connect", "createPool", "open"] {
        vm.set_method(obj, fn_name, 1, |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let arg = args.first().copied().unwrap_or_else(JsValue::undefined);
            let mut max_conns: u32 = 10;
            let mut min_conns: u32 = 0;
            let mut acquire_timeout_ms: u64 = 30_000;

            let url = if arg.is_string() {
                vm.to_utf8(arg)?
            } else if arg.is_object_like() {
                let u = vm.get(arg, "url")?;
                if u.is_nullish() {
                    return vm.throw_type_error("sqlx connect options require a 'url' string");
                }
                if let Ok(m) = vm.get(arg, "maxConnections") {
                    if let Some(n) = m.as_f64() {
                        max_conns = (n as u32).max(1);
                    }
                }
                if let Ok(m) = vm.get(arg, "minConnections") {
                    if let Some(n) = m.as_f64() {
                        min_conns = n.max(0.0) as u32;
                    }
                }
                if let Ok(t) = vm.get(arg, "acquireTimeoutMs") {
                    if let Some(n) = t.as_f64() {
                        acquire_timeout_ms = (n as u64).max(100);
                    }
                }
                vm.to_utf8(u)?
            } else {
                return vm.throw_type_error("sqlx connect requires a database URL or options object");
            };

            let driver = detect_driver_name(&url).to_string();
            let is_mem = url.contains(":memory:");
            if is_mem {
                max_conns = 1;
                min_conns = 1;
            }
            spawn_api_promise(vm, &host, async move {
                ensure_sqlx_drivers();
                let mut opts = AnyPoolOptions::new()
                    .max_connections(max_conns)
                    .min_connections(min_conns)
                    .acquire_timeout(Duration::from_millis(acquire_timeout_ms));
                if is_mem {
                    opts = opts.idle_timeout(None).max_lifetime(None);
                }
                let pool = opts
                    .connect(&url)
                    .await
                    .map_err(|e| format!("sqlx connect failed: {e}"))?;
                Ok(move |vm: &JsVm| build_pool_object(vm, pool, &driver))
            })
        })?;
    }

    Ok(obj)
}
