use crate::mem::*;
use crate::wasi::{WasiState, WASI_EXIT_TRAP_PREFIX};
use base64::Engine as _;
use hmac::{Hmac, Mac};
#[cfg(feature = "libgc")]
use libwasm_engine::runtime::heap::Visitor as StoreVisitor;
use libwasm_engine::runtime::{
    ExternValue, HostFunction, HostOutcome, MarkedValues, Store, Trap, Value as WasmValue,
};
use libwasm_engine::types::FuncType;
use rand::RngCore;
use sha2::{Digest, Sha256};
use sqlx::{Column, Row};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct EnoHostState {
    pub wasi: Rc<RefCell<WasiState>>,
    pub result_buf: Vec<u8>,
    pub kv: HashMap<String, Vec<u8>>,
    pub vectors: Vec<(String, Vec<f32>, serde_json::Value)>,
}

impl EnoHostState {
    pub fn new(wasi: Rc<RefCell<WasiState>>) -> Self {
        Self {
            wasi,
            result_buf: Vec::new(),
            kv: HashMap::new(),
            vectors: Vec::new(),
        }
    }
}

struct EnoHostFn {
    state: Rc<RefCell<EnoHostState>>,
    name: &'static str,
}

impl HostFunction for EnoHostFn {
    #[cfg(feature = "libgc")]
    fn visit_edges(&self, _visitor: &StoreVisitor) {}

    fn user_data(&self) -> *mut c_void {
        std::ptr::null_mut()
    }

    fn call(&self, store: &mut Store, args: &[WasmValue]) -> Result<HostOutcome, Trap> {
        dispatch_eno(&self.state, self.name, store, args)
    }
}

fn canonical_eno_op(module_name: &str, import_name: &str) -> Option<&'static str> {
    let qualified = match module_name {
        "eno" => import_name.to_string(),
        "eno:ai" => format!("ai_{import_name}"),
        "eno:cron" => format!("cron_{import_name}"),
        "eno:vector" => format!("vector_{import_name}"),
        "eno:sqlx" => format!("sql_{import_name}"),
        "eno:s3" => format!("s3_{import_name}"),
        "eno:websearch" => format!("web_{import_name}"),
        "eno:uds" | "eno:ipc" => format!("uds_{import_name}"),
        "eno:router" => format!("router_{import_name}"),
        "eno:tui" => format!("tui_{import_name}"),
        "eno:ssh" => format!("ssh_{import_name}"),
        "eno:sftp" => format!("sftp_{import_name}"),
        "eno:container" | "eno:con" => format!("container_{import_name}"),
        "eno:tls" => format!("tls_{import_name}"),
        "eno:fs" => format!("fs_{import_name}"),
        "eno:http" => format!("http_{import_name}"),
        "eno:kv" => format!("kv_{import_name}"),
        "eno:env" => format!("env_{import_name}"),
        "eno:crypto" => import_name.to_string(),
        _ => import_name.to_string(),
    };

    Some(match qualified.as_str() {
        "log" => "log",
        "warn" => "warn",
        "error" => "error",
        "env_get" => "env_get",
        "env_set" => "env_set",
        "cwd" => "cwd",
        "exit" => "exit",
        "now_ms" => "now_ms",
        "sleep_ms" => "sleep_ms",
        "fs_read" => "fs_read",
        "fs_write" => "fs_write",
        "fs_exists" => "fs_exists",
        "fs_remove" => "fs_remove",
        "fs_mkdir" => "fs_mkdir",
        "fs_readdir" => "fs_readdir",
        "http_fetch" => "http_fetch",
        "web_search" | "websearch" => "web_search",
        "sha256" => "sha256",
        "blake3" => "blake3",
        "hmac_sha256" => "hmac_sha256",
        "random_bytes" => "random_bytes",
        "kv_get" => "kv_get",
        "kv_set" => "kv_set",
        "kv_del" => "kv_del",
        "cron_next" => "cron_next",
        "vector_upsert" => "vector_upsert",
        "vector_query" => "vector_query",
        "sql_query" => "sql_query",
        "sql_exec" => "sql_exec",
        "s3_get" => "s3_get",
        "s3_put" => "s3_put",
        "s3_delete" => "s3_delete",
        "uds_send" => "uds_send",
        "router_match" => "router_match",
        "ai_devices" => "ai_devices",
        "ai_stats" => "ai_stats",
        "ai_configure" => "ai_configure",
        "ai_load" => "ai_load",
        "ai_unload" => "ai_unload",
        "ai_run" => "ai_run",
        "tui_size" => "tui_size",
        "tui_render_box" => "tui_render_box",
        "tui_clear" => "tui_clear",
        "tui_raw_enable" => "tui_raw_enable",
        "tui_raw_disable" => "tui_raw_disable",
        "tui_print_at" => "tui_print_at",
        "ssh_exec" => "ssh_exec",
        "sftp_read" => "sftp_read",
        "sftp_write" => "sftp_write",
        "container_op" | "container_ps" => "container_op",
        "tls_check" => "tls_check",
        "result_len" => "result_len",
        "result_read" => "result_read",
        _ => return None,
    })
}

pub fn bind_eno_import(
    store: &mut Store,
    state: &Rc<RefCell<EnoHostState>>,
    module_name: &str,
    import_name: &str,
    ty: FuncType,
) -> Option<ExternValue> {
    let static_name = canonical_eno_op(module_name, import_name)?;
    let cb = Rc::new(EnoHostFn {
        state: state.clone(),
        name: static_name,
    });
    let addr = store.allocate_host_function(ty, cb);
    Some(ExternValue::Function(addr))
}

fn arg_u32(args: &[WasmValue], idx: usize) -> u32 {
    match args.get(idx) {
        Some(WasmValue::I32(v)) => *v as u32,
        Some(WasmValue::I64(v)) => *v as u32,
        _ => 0,
    }
}

fn arg_i32(args: &[WasmValue], idx: usize) -> i32 {
    match args.get(idx) {
        Some(WasmValue::I32(v)) => *v,
        Some(WasmValue::I64(v)) => *v as i32,
        _ => 0,
    }
}

fn ret_i32(v: i32) -> Result<HostOutcome, Trap> {
    Ok(HostOutcome::Return(MarkedValues::without_references(&[
        WasmValue::I32(v),
    ])))
}

fn ret_void() -> Result<HostOutcome, Trap> {
    Ok(HostOutcome::Return(MarkedValues::default()))
}

fn set_result_bytes(state_rc: &Rc<RefCell<EnoHostState>>, data: Vec<u8>) -> Result<HostOutcome, Trap> {
    let len = data.len() as i32;
    state_rc.borrow_mut().result_buf = data;
    ret_i32(len)
}

fn shared_wasm_rt() -> Result<&'static tokio::runtime::Runtime, Trap> {
    static RT: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    match RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
    }) {
        Ok(rt) => Ok(rt),
        Err(e) => Err(Trap::Host(e.clone())),
    }
}

fn run_async<F, T>(fut: F) -> Result<T, Trap>
where
    F: std::future::Future<Output = T> + Send,
    T: Send,
{
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        if matches!(
            handle.runtime_flavor(),
            tokio::runtime::RuntimeFlavor::MultiThread
        ) {
            return Ok(tokio::task::block_in_place(|| handle.block_on(fut)));
        }
        let rt = shared_wasm_rt()?;
        return std::thread::scope(|s| {
            let j = s.spawn(move || rt.block_on(fut));
            j.join()
                .map_err(|_| Trap::Host("async host task panicked".to_string()))
        });
    }
    let rt = shared_wasm_rt()?;
    Ok(rt.block_on(fut))
}

fn dispatch_eno(
    state_rc: &Rc<RefCell<EnoHostState>>,
    name: &str,
    store: &mut Store,
    args: &[WasmValue],
) -> Result<HostOutcome, Trap> {
    if name == "exit" {
        let code = arg_i32(args, 0);
        state_rc.borrow().wasi.borrow().exit_code.set(Some(code));
        return Err(Trap::Host(format!("{WASI_EXIT_TRAP_PREFIX}{code}")));
    }
    if name == "now_ms" {
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(0.0);
        return Ok(HostOutcome::Return(MarkedValues::without_references(&[
            WasmValue::F64(ms.to_bits()),
        ])));
    }
    if name == "sleep_ms" {
        let ms = arg_u32(args, 0) as u64;
        std::thread::sleep(std::time::Duration::from_millis(ms));
        return ret_void();
    }
    if name == "result_len" {
        return ret_i32(state_rc.borrow().result_buf.len() as i32);
    }

    let mem_cell = state_rc.borrow().wasi.borrow().memory.clone();
    let Ok(mem) = get_mem(&mem_cell) else {
        return ret_i32(-1);
    };

    match name {
        "result_read" => {
            let dst = arg_u32(args, 0);
            let max_len = arg_u32(args, 1) as usize;
            let buf = state_rc.borrow().result_buf.clone();
            let n = buf.len().min(max_len);
            if write_bytes(store, mem, dst, &buf[..n]).is_err() {
                return ret_i32(-1);
            }
            ret_i32(n as i32)
        }
        "log" | "warn" | "error" => {
            if let Ok(s) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) {
                if name == "error" || name == "warn" {
                    eprintln!("{s}");
                } else {
                    println!("{s}");
                }
            }
            ret_void()
        }
        "env_get" => {
            let Ok(k) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            match std::env::var(&k) {
                Ok(val) => set_result_bytes(state_rc, val.into_bytes()),
                Err(_) => ret_i32(-1),
            }
        }
        "env_set" => {
            let Ok(k) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(v) = read_str(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            unsafe { std::env::set_var(&k, &v) };
            ret_i32(0)
        }
        "cwd" => match std::env::current_dir() {
            Ok(p) => set_result_bytes(state_rc, p.to_string_lossy().into_owned().into_bytes()),
            Err(_) => ret_i32(-1),
        },
        "fs_read" => {
            let Ok(path) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            match std::fs::read(&path) {
                Ok(data) => set_result_bytes(state_rc, data),
                Err(_) => ret_i32(-1),
            }
        }
        "fs_write" => {
            let Ok(path) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(data) = read_bytes(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            ret_i32(if std::fs::write(&path, &data).is_ok() { 0 } else { -1 })
        }
        "fs_exists" => {
            let Ok(path) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(0);
            };
            ret_i32(i32::from(std::path::Path::new(&path).exists()))
        }
        "fs_remove" => {
            let Ok(path) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let p = std::path::Path::new(&path);
            let res = if p.is_dir() {
                std::fs::remove_dir_all(p)
            } else {
                std::fs::remove_file(p)
            };
            ret_i32(if res.is_ok() { 0 } else { -1 })
        }
        "fs_mkdir" => {
            let Ok(path) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            ret_i32(if std::fs::create_dir_all(&path).is_ok() { 0 } else { -1 })
        }
        "fs_readdir" => {
            let Ok(path) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(rd) = std::fs::read_dir(&path) else {
                return ret_i32(-1);
            };
            let names: Vec<String> = rd
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            let json = serde_json::to_vec(&names).unwrap_or_else(|_| b"[]".to_vec());
            set_result_bytes(state_rc, json)
        }
        "http_fetch" => {
            let Ok(method) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(url) = read_str(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            let Ok(body) = read_bytes(store, mem, arg_u32(args, 4), arg_u32(args, 5)) else {
                return ret_i32(-1);
            };
            match run_async(wasm_http_request(&url, &method, &body))? {
                Ok((status, headers, resp_body)) => {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&resp_body);
                    let json = serde_json::to_vec(&serde_json::json!({
                        "status": status,
                        "headers": headers,
                        "bodyBase64": b64,
                    }))
                    .unwrap_or_default();
                    set_result_bytes(state_rc, json)
                }
                Err(_) => ret_i32(-1),
            }
        }
        "web_search" => {
            let Ok(q) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let url = format!(
                "https://api.duckduckgo.com/?q={}&format=json&no_html=1&skip_disambig=1",
                url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>()
            );
            match run_async(wasm_http_request(&url, "GET", &[]))? {
                Ok((_, _, body)) => set_result_bytes(state_rc, body),
                Err(_) => ret_i32(-1),
            }
        }
        "sha256" => {
            let Ok(data) = read_bytes(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let digest = Sha256::digest(&data);
            if write_bytes(store, mem, arg_u32(args, 2), &digest).is_err() {
                return ret_i32(-1);
            }
            ret_i32(0)
        }
        "blake3" => {
            let Ok(data) = read_bytes(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let digest = blake3::hash(&data);
            if write_bytes(store, mem, arg_u32(args, 2), digest.as_bytes()).is_err() {
                return ret_i32(-1);
            }
            ret_i32(0)
        }
        "hmac_sha256" => {
            let Ok(key) = read_bytes(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(data) = read_bytes(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(&key) else {
                return ret_i32(-1);
            };
            mac.update(&data);
            let out = mac.finalize().into_bytes();
            if write_bytes(store, mem, arg_u32(args, 4), &out).is_err() {
                return ret_i32(-1);
            }
            ret_i32(0)
        }
        "random_bytes" => {
            let ptr = arg_u32(args, 0);
            let len = arg_u32(args, 1) as usize;
            let mut buf = vec![0u8; len];
            rand::rng().fill_bytes(&mut buf);
            if write_bytes(store, mem, ptr, &buf).is_err() {
                return ret_i32(-1);
            }
            ret_i32(0)
        }
        "kv_get" => {
            let Ok(k) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let val_opt = state_rc.borrow().kv.get(&k).cloned();
            match val_opt {
                Some(v) => set_result_bytes(state_rc, v),
                None => ret_i32(-1),
            }
        }
        "kv_set" => {
            let Ok(k) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(v) = read_bytes(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            state_rc.borrow_mut().kv.insert(k, v);
            ret_i32(0)
        }
        "kv_del" => {
            let Ok(k) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let removed = state_rc.borrow_mut().kv.remove(&k).is_some();
            ret_i32(i32::from(removed))
        }
        "cron_next" => {
            let Ok(expr) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let normalized = if expr.split_whitespace().count() == 5 {
                format!("0 {expr}")
            } else {
                expr
            };
            let Ok(sched) = cron::Schedule::from_str(&normalized) else {
                return ret_i32(-1);
            };
            let Some(next) = sched.upcoming(chrono::Utc).next() else {
                return ret_i32(-1);
            };
            set_result_bytes(state_rc, next.to_rfc3339().into_bytes())
        }
        "vector_upsert" => {
            let Ok(id) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(vec_json) = read_str(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            let Ok(vec) = serde_json::from_str::<Vec<f32>>(&vec_json) else {
                return ret_i32(-1);
            };
            let mut st = state_rc.borrow_mut();
            if let Some(existing) = st.vectors.iter_mut().find(|(eid, _, _)| eid == &id) {
                existing.1 = vec;
            } else {
                st.vectors.push((id, vec, serde_json::Value::Null));
            }
            ret_i32(0)
        }
        "vector_query" => {
            let Ok(vec_json) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let top_k = arg_u32(args, 2).max(1) as usize;
            let Ok(q) = serde_json::from_str::<Vec<f32>>(&vec_json) else {
                return ret_i32(-1);
            };
            let mut scored: Vec<(String, f32)> = {
                let st = state_rc.borrow();
                st.vectors
                    .iter()
                    .map(|(id, v, _)| (id.clone(), cosine_sim(&q, v)))
                    .collect()
            };
            scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            scored.truncate(top_k);
            let out: Vec<serde_json::Value> = scored
                .into_iter()
                .map(|(id, score)| serde_json::json!({ "id": id, "score": score }))
                .collect();
            set_result_bytes(state_rc, serde_json::to_vec(&out).unwrap_or_else(|_| b"[]".to_vec()))
        }
        "sql_query" | "sql_exec" => {
            let Ok(dsn) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(sql) = read_str(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            sqlx::any::install_default_drivers();
            let is_query = name == "sql_query";
            let res = run_async(async move {
                let pool = sqlx::AnyPool::connect(&dsn).await.map_err(|e| e.to_string())?;
                if is_query {
                    let rows = sqlx::query(&sql).fetch_all(&pool).await.map_err(|e| e.to_string())?;
                    let mut json_rows = Vec::with_capacity(rows.len());
                    for r in rows {
                        let mut map = serde_json::Map::new();
                        for col in r.columns() {
                            let cname = col.name().to_string();
                            let val = if let Ok(v) = r.try_get::<i64, _>(col.ordinal()) {
                                serde_json::json!(v)
                            } else if let Ok(v) = r.try_get::<f64, _>(col.ordinal()) {
                                serde_json::json!(v)
                            } else if let Ok(v) = r.try_get::<bool, _>(col.ordinal()) {
                                serde_json::json!(v)
                            } else if let Ok(v) = r.try_get::<String, _>(col.ordinal()) {
                                serde_json::json!(v)
                            } else {
                                serde_json::Value::Null
                            };
                            map.insert(cname, val);
                        }
                        json_rows.push(serde_json::Value::Object(map));
                    }
                    Ok::<Vec<u8>, String>(serde_json::to_vec(&json_rows).unwrap_or_else(|_| b"[]".to_vec()))
                } else {
                    let done = sqlx::query(&sql).execute(&pool).await.map_err(|e| e.to_string())?;
                    Ok::<Vec<u8>, String>(
                        serde_json::to_vec(&serde_json::json!({ "rowsAffected": done.rows_affected() }))
                            .unwrap_or_default(),
                    )
                }
            })?;
            match res {
                Ok(bytes) => set_result_bytes(state_rc, bytes),
                Err(_) => ret_i32(-1),
            }
        }
        "s3_get" | "s3_delete" => {
            let Ok(bucket_url) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(key) = read_str(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            let is_get = name == "s3_get";
            let res = run_async(async move {
                use object_store::ObjectStoreExt;
                let (store_impl, obj_path) = open_wasm_object_store(&bucket_url, &key)?;
                if is_get {
                    let g = store_impl.get(&obj_path).await.map_err(|e| e.to_string())?;
                    let b = g.bytes().await.map_err(|e| e.to_string())?;
                    Ok::<Vec<u8>, String>(b.to_vec())
                } else {
                    store_impl.delete(&obj_path).await.map_err(|e| e.to_string())?;
                    Ok::<Vec<u8>, String>(b"ok".to_vec())
                }
            })?;
            match res {
                Ok(bytes) => set_result_bytes(state_rc, bytes),
                Err(_) => ret_i32(-1),
            }
        }
        "s3_put" => {
            let Ok(bucket_url) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(key) = read_str(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            let Ok(data) = read_bytes(store, mem, arg_u32(args, 4), arg_u32(args, 5)) else {
                return ret_i32(-1);
            };
            let res = run_async(async move {
                use object_store::ObjectStoreExt;
                let (store_impl, obj_path) = open_wasm_object_store(&bucket_url, &key)?;
                store_impl
                    .put(&obj_path, bytes::Bytes::from(data).into())
                    .await
                    .map_err(|e| e.to_string())?;
                Ok::<(), String>(())
            })?;
            ret_i32(if res.is_ok() { 0 } else { -1 })
        }
        "uds_send" => {
            let Ok(sock_path) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(payload) = read_bytes(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            #[cfg(unix)]
            {
                let res = run_async(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let mut stream = tokio::net::UnixStream::connect(&sock_path)
                        .await
                        .map_err(|e| e.to_string())?;
                    stream.write_all(&payload).await.map_err(|e| e.to_string())?;
                    stream.shutdown().await.map_err(|e| e.to_string())?;
                    let mut out = Vec::new();
                    stream.read_to_end(&mut out).await.map_err(|e| e.to_string())?;
                    Ok::<Vec<u8>, String>(out)
                })?;
                match res {
                    Ok(bytes) => set_result_bytes(state_rc, bytes),
                    Err(_) => ret_i32(-1),
                }
            }
            #[cfg(not(unix))]
            {
                let _ = (sock_path, payload);
                ret_i32(-1)
            }
        }
        "router_match" => {
            let Ok(dir) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(req_path) = read_str(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            let out = serde_json::json!({ "dir": dir, "pathname": req_path });
            set_result_bytes(state_rc, serde_json::to_vec(&out).unwrap_or_default())
        }
        "ai_devices" => {
            #[cfg(feature = "ai")]
            {
                let devs = eno_ai::AiRouter::global().devices();
                let bytes = serde_json::to_vec(&devs).unwrap_or_else(|_| b"[]".to_vec());
                return set_result_bytes(state_rc, bytes);
            }
            #[cfg(not(feature = "ai"))]
            ret_i32(-1)
        }
        "ai_stats" => {
            #[cfg(feature = "ai")]
            {
                let stats = eno_ai::AiRouter::global().stats();
                let bytes = serde_json::to_vec(&stats).unwrap_or_else(|_| b"{}".to_vec());
                return set_result_bytes(state_rc, bytes);
            }
            #[cfg(not(feature = "ai"))]
            ret_i32(-1)
        }
        "ai_configure" => {
            #[cfg(feature = "ai")]
            {
                let Ok(s) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                    return ret_i32(-1);
                };
                let Ok(val) = serde_json::from_str::<serde_json::Value>(&s) else {
                    return ret_i32(-1);
                };
                let cfg = eno_ai::configure_from_json(&val);
                let bytes = serde_json::to_vec(&cfg).unwrap_or_default();
                return set_result_bytes(state_rc, bytes);
            }
            #[cfg(not(feature = "ai"))]
            ret_i32(-1)
        }
        "ai_load" => {
            #[cfg(feature = "ai")]
            {
                let Ok(model) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                    return ret_i32(-1);
                };
                let opts = read_str(store, mem, arg_u32(args, 2), arg_u32(args, 3))
                    .ok()
                    .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                    .unwrap_or_else(|| serde_json::json!({}));
                return match eno_ai::load_from_json(&model, &opts) {
                    Ok(ids) => set_result_bytes(
                        state_rc,
                        serde_json::to_vec(&serde_json::json!({ "model": model, "worker_ids": ids }))
                            .unwrap_or_default(),
                    ),
                    Err(_) => ret_i32(-1),
                };
            }
            #[cfg(not(feature = "ai"))]
            ret_i32(-1)
        }
        "ai_unload" => {
            #[cfg(feature = "ai")]
            {
                let Ok(model) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                    return ret_i32(-1);
                };
                return ret_i32(i32::from(eno_ai::AiRouter::global().unload(&model)));
            }
            #[cfg(not(feature = "ai"))]
            ret_i32(-1)
        }
        "ai_run" => {
            #[cfg(feature = "ai")]
            {
                let Ok(model) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                    return ret_i32(-1);
                };
                let Ok(input_str) = read_str(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                    return ret_i32(-1);
                };
                let Ok(input_val) = serde_json::from_str::<serde_json::Value>(&input_str) else {
                    return ret_i32(-1);
                };
                let res = run_async(eno_ai::run_from_json(model, input_val, None))?;
                return match res {
                    Ok(out) => set_result_bytes(state_rc, serde_json::to_vec(&out).unwrap_or_default()),
                    Err(_) => ret_i32(-1),
                };
            }
            #[cfg(not(feature = "ai"))]
            ret_i32(-1)
        }
        "tui_size" => {
            let (cols, rows) = eno_console::tui_render::terminal_dimensions();
            let json = serde_json::to_vec(&serde_json::json!({ "cols": cols, "rows": rows }))
                .unwrap_or_default();
            set_result_bytes(state_rc, json)
        }
        "tui_render_box" => {
            let Ok(title) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(body) = read_str(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            let node = eno_console::tui_render::UiNode::Paragraph {
                title: if title.is_empty() { None } else { Some(title) },
                lines: body.lines().map(ToString::to_string).collect(),
                color: ratatui::style::Color::Reset,
                border: Some(ratatui::widgets::BorderType::Rounded),
                border_color: ratatui::style::Color::Cyan,
                align: ratatui::layout::Alignment::Left,
                padding_x: 1,
                padding_y: 0,
            };
            let (cols, _) = eno_console::tui_render::terminal_dimensions();
            let rendered = eno_console::tui_render::render_node_inline(
                &node,
                Some(cols.max(20)),
                None,
                eno_console::should_color_stdout(eno_console::ColorMode::Auto),
            );
            set_result_bytes(state_rc, rendered.into_bytes())
        }
        "tui_clear" => {
            use ratatui::crossterm::ExecutableCommand as _;
            let mut out = std::io::stdout();
            let _ = out.execute(ratatui::crossterm::terminal::Clear(
                ratatui::crossterm::terminal::ClearType::All,
            ));
            let _ = out.execute(ratatui::crossterm::cursor::MoveTo(0, 0));
            ret_i32(0)
        }
        "tui_raw_enable" => {
            ret_i32(if ratatui::crossterm::terminal::enable_raw_mode().is_ok() { 0 } else { -1 })
        }
        "tui_raw_disable" => {
            ret_i32(if ratatui::crossterm::terminal::disable_raw_mode().is_ok() { 0 } else { -1 })
        }
        "tui_print_at" => {
            use ratatui::crossterm::ExecutableCommand as _;
            use std::io::Write as _;
            let x = arg_u32(args, 0) as u16;
            let y = arg_u32(args, 1) as u16;
            let Ok(text) = read_str(store, mem, arg_u32(args, 2), arg_u32(args, 3)) else {
                return ret_i32(-1);
            };
            let mut out = std::io::stdout();
            let _ = out.execute(ratatui::crossterm::cursor::MoveTo(x, y));
            let _ = out.write_all(text.as_bytes());
            let _ = out.flush();
            ret_i32(0)
        }
        "ssh_exec" => {
            let Ok(cfg_str) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(cfg) = serde_json::from_str::<serde_json::Value>(&cfg_str) else {
                return ret_i32(-1);
            };
            let res = run_async(wasm_ssh_exec(cfg))?;
            match res {
                Ok(out) => set_result_bytes(state_rc, out),
                Err(_) => ret_i32(-1),
            }
        }
        "sftp_read" | "sftp_write" => {
            let Ok(cfg_str) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let Ok(cfg) = serde_json::from_str::<serde_json::Value>(&cfg_str) else {
                return ret_i32(-1);
            };
            let is_write = name == "sftp_write";
            let res = run_async(wasm_sftp_op(cfg, is_write))?;
            match res {
                Ok(out) => set_result_bytes(state_rc, out),
                Err(_) => ret_i32(-1),
            }
        }
        "container_op" => {
            let Ok(req_str) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let sock = std::env::var("ENO_CONTAINER_SOCKET")
                .unwrap_or_else(|_| "/run/kiri/kiri.sock".to_string());
            #[cfg(unix)]
            {
                let res = run_async(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let mut stream = tokio::net::UnixStream::connect(&sock)
                        .await
                        .map_err(|e| e.to_string())?;
                    let payload = req_str.into_bytes();
                    let len_hdr = (payload.len() as u32).to_be_bytes();
                    stream.write_all(&len_hdr).await.map_err(|e| e.to_string())?;
                    stream.write_all(&payload).await.map_err(|e| e.to_string())?;
                    stream.flush().await.map_err(|e| e.to_string())?;
                    let mut rlen = [0u8; 4];
                    stream.read_exact(&mut rlen).await.map_err(|e| e.to_string())?;
                    let n = u32::from_be_bytes(rlen) as usize;
                    let mut buf = vec![0u8; n.min(4 * 1024 * 1024)];
                    stream.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
                    Ok::<Vec<u8>, String>(buf)
                })?;
                match res {
                    Ok(bytes) => set_result_bytes(state_rc, bytes),
                    Err(err) => {
                        let json = serde_json::to_vec(&serde_json::json!({ "ok": false, "error": err }))
                            .unwrap_or_default();
                        set_result_bytes(state_rc, json)
                    }
                }
            }
            #[cfg(not(unix))]
            {
                let _ = (req_str, sock);
                ret_i32(-1)
            }
        }
        "tls_check" => {
            let Ok(host) = read_str(store, mem, arg_u32(args, 0), arg_u32(args, 1)) else {
                return ret_i32(-1);
            };
            let port = arg_u32(args, 2) as u16;
            let res = run_async(async move {
                use openssl::ssl::{SslConnector, SslMethod};
                use std::pin::Pin;
                let tcp = tokio::net::TcpStream::connect((host.as_str(), port))
                    .await
                    .map_err(|e| e.to_string())?;
                let connector = SslConnector::builder(SslMethod::tls())
                    .map_err(|e| e.to_string())?
                    .build();
                let cfg = connector.configure().map_err(|e| e.to_string())?;
                let ssl = cfg.into_ssl(&host).map_err(|e| e.to_string())?;
                let mut tls = tokio_openssl::SslStream::new(ssl, tcp).map_err(|e| e.to_string())?;
                Pin::new(&mut tls).connect().await.map_err(|e| e.to_string())?;
                let alpn = tls
                    .ssl()
                    .selected_alpn_protocol()
                    .map(|b| String::from_utf8_lossy(b).into_owned());
                let cipher = tls.ssl().current_cipher().map(|c| c.name().to_string());
                Ok::<Vec<u8>, String>(
                    serde_json::to_vec(&serde_json::json!({
                        "ok": true,
                        "alpn": alpn,
                        "cipher": cipher,
                    }))
                    .unwrap_or_default(),
                )
            })?;
            match res {
                Ok(bytes) => set_result_bytes(state_rc, bytes),
                Err(_) => ret_i32(-1),
            }
        }
        _ => ret_i32(-1),
    }
}

fn open_wasm_object_store(
    bucket_url: &str,
    key: &str,
) -> Result<(Box<dyn object_store::ObjectStore>, object_store::path::Path), String> {
    let parsed = url::Url::parse(bucket_url).map_err(|e| e.to_string())?;
    if parsed.scheme() == "file" {
        let dir = parsed
            .to_file_path()
            .map_err(|_| format!("invalid file:// path in '{bucket_url}'"))?;
        let local = object_store::local::LocalFileSystem::new_with_prefix(dir)
            .map_err(|e| e.to_string())?;
        return Ok((Box::new(local), object_store::path::Path::from(key)));
    }
    let (store_impl, prefix) = object_store::parse_url(&parsed).map_err(|e| e.to_string())?;
    let obj_path = if prefix.as_ref().is_empty() {
        object_store::path::Path::from(key)
    } else {
        let joined = format!(
            "{}/{}",
            prefix.as_ref().trim_end_matches('/'),
            key.trim_start_matches('/')
        );
        object_store::path::Path::from(joined)
    };
    Ok((store_impl, obj_path))
}

fn cosine_sim(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    if n == 0 {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for i in 0..n {
        dot += a[i] * b[i];
        na += a[i] * a[i];
        nb += b[i] * b[i];
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom == 0.0 { 0.0 } else { dot / denom }
}

async fn wasm_http_request(
    url_str: &str,
    method: &str,
    body: &[u8],
) -> Result<(u16, Vec<(String, String)>, Vec<u8>), String> {
    use openssl::ssl::{SslConnector, SslMethod};
    use std::pin::Pin;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let parsed = url::Url::parse(url_str).map_err(|e| e.to_string())?;
    let scheme = parsed.scheme();
    let host = parsed.host_str().ok_or_else(|| "missing host".to_string())?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| "missing port".to_string())?;
    let path_q = match parsed.query() {
        Some(q) => format!("{}?{}", parsed.path(), q),
        None => parsed.path().to_string(),
    };
    let req_bytes = {
        let mut head = format!(
            "{method} {path_q} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        head.extend_from_slice(body);
        head
    };

    let tcp = TcpStream::connect((host, port))
        .await
        .map_err(|e| e.to_string())?;
    let mut raw_resp = Vec::new();
    if scheme == "https" {
        let connector = SslConnector::builder(SslMethod::tls())
            .map_err(|e| e.to_string())?
            .build();
        let cfg = connector.configure().map_err(|e| e.to_string())?;
        let ssl = cfg.into_ssl(host).map_err(|e| e.to_string())?;
        let mut tls = tokio_openssl::SslStream::new(ssl, tcp).map_err(|e| e.to_string())?;
        Pin::new(&mut tls).connect().await.map_err(|e| e.to_string())?;
        tls.write_all(&req_bytes).await.map_err(|e| e.to_string())?;
        tls.read_to_end(&mut raw_resp)
            .await
            .map_err(|e| e.to_string())?;
    } else {
        let mut s = tcp;
        s.write_all(&req_bytes).await.map_err(|e| e.to_string())?;
        s.read_to_end(&mut raw_resp)
            .await
            .map_err(|e| e.to_string())?;
    }

    let mut hdrs = [httparse::EMPTY_HEADER; 64];
    let mut parsed_res = httparse::Response::new(&mut hdrs);
    let body_offset = match parsed_res.parse(&raw_resp) {
        Ok(httparse::Status::Complete(n)) => n,
        _ => return Err("invalid HTTP response".to_string()),
    };
    let status = parsed_res.code.unwrap_or(200);
    let headers = parsed_res
        .headers
        .iter()
        .map(|h| {
            (
                h.name.to_ascii_lowercase(),
                String::from_utf8_lossy(h.value).trim().to_string(),
            )
        })
        .collect();
    Ok((status, headers, raw_resp[body_offset..].to_vec()))
}

struct WasmSshHandler;

impl russh::client::Handler for WasmSshHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

async fn connect_wasm_ssh(
    cfg: &serde_json::Value,
) -> Result<russh::client::Handle<WasmSshHandler>, String> {
    let host = cfg.get("host").and_then(|v| v.as_str()).unwrap_or("127.0.0.1");
    let port = cfg.get("port").and_then(|v| v.as_u64()).unwrap_or(22) as u16;
    let user = cfg
        .get("username")
        .or_else(|| cfg.get("user"))
        .and_then(|v| v.as_str())
        .unwrap_or("root");
    let config = std::sync::Arc::new(russh::client::Config::default());
    let mut session = russh::client::connect(config, format!("{host}:{port}"), WasmSshHandler)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(pw) = cfg.get("password").and_then(|v| v.as_str()) {
        let auth = session
            .authenticate_password(user, pw)
            .await
            .map_err(|e| e.to_string())?;
        if !auth.success() {
            return Err("SSH auth rejected".to_string());
        }
    } else if let Some(pem) = cfg.get("privateKey").and_then(|v| v.as_str()) {
        let pass = cfg.get("passphrase").and_then(|v| v.as_str());
        let kp = russh::keys::decode_secret_key(pem, pass).map_err(|e| e.to_string())?;
        let auth = session
            .authenticate_publickey(
                user,
                russh::keys::PrivateKeyWithHashAlg::new(std::sync::Arc::new(kp), None),
            )
            .await
            .map_err(|e| e.to_string())?;
        if !auth.success() {
            return Err("SSH key auth rejected".to_string());
        }
    }
    Ok(session)
}

async fn wasm_ssh_exec(cfg: serde_json::Value) -> Result<Vec<u8>, String> {
    let cmd = cfg
        .get("command")
        .or_else(|| cfg.get("cmd"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing command".to_string())?;
    let session = connect_wasm_ssh(&cfg).await?;
    let mut channel = session
        .channel_open_session()
        .await
        .map_err(|e| e.to_string())?;
    channel.exec(true, cmd).await.map_err(|e| e.to_string())?;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut exit_code: i32 = 0;
    while let Some(msg) = channel.wait().await {
        match msg {
            russh::ChannelMsg::Data { data } => stdout.extend_from_slice(&data),
            russh::ChannelMsg::ExtendedData { data, ext } => {
                if ext == 1 {
                    stderr.extend_from_slice(&data);
                }
            }
            russh::ChannelMsg::ExitStatus { exit_status } => exit_code = exit_status as i32,
            russh::ChannelMsg::Eof | russh::ChannelMsg::Close => break,
            _ => {}
        }
    }
    let _ = session
        .disconnect(russh::Disconnect::ByApplication, "", "en")
        .await;
    Ok(serde_json::to_vec(&serde_json::json!({
        "code": exit_code,
        "stdout": String::from_utf8_lossy(&stdout),
        "stderr": String::from_utf8_lossy(&stderr),
    }))
    .unwrap_or_default())
}

async fn wasm_sftp_op(cfg: serde_json::Value, is_write: bool) -> Result<Vec<u8>, String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let remote_path = cfg
        .get("path")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing path".to_string())?;
    let session = connect_wasm_ssh(&cfg).await?;
    let channel = session
        .channel_open_session()
        .await
        .map_err(|e| e.to_string())?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|e| e.to_string())?;
    let sftp = russh_sftp::client::SftpSession::new(channel.into_stream())
        .await
        .map_err(|e| e.to_string())?;
    if is_write {
        let content = cfg
            .get("data")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .as_bytes();
        let mut f = sftp.create(remote_path).await.map_err(|e| e.to_string())?;
        f.write_all(content).await.map_err(|e| e.to_string())?;
        f.flush().await.map_err(|e| e.to_string())?;
        Ok(b"ok".to_vec())
    } else {
        let mut f = sftp.open(remote_path).await.map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        f.read_to_end(&mut out).await.map_err(|e| e.to_string())?;
        Ok(out)
    }
}
