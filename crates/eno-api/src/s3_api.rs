use crate::ssh_api::spawn_api_promise;
use crate::tls_api::ensure_rustls_ring_provider;
use chrono::SecondsFormat;
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsValue, JsVm};
use futures::stream::{self, BoxStream};
use futures::{StreamExt, TryStreamExt};
use object_store::aws::AmazonS3Builder;
use object_store::azure::MicrosoftAzureBuilder;
use object_store::gcp::GoogleCloudStorageBuilder;
use object_store::http::HttpBuilder;
use object_store::local::LocalFileSystem;
use object_store::memory::InMemory;
use object_store::path::Path as ObjectPath;
use object_store::signer::Signer;
use object_store::{
    Attribute, Attributes, CopyMode, CopyOptions, GetOptions, ObjectMeta, ObjectStore,
    ObjectStoreExt, PutMode, PutOptions, PutPayload, RenameOptions, RenameTargetMode, TagSet,
    parse_url_opts,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

fn object_meta_to_js(vm: &JsVm, meta: &ObjectMeta) -> Result<JsValue, JsValue> {
    let o = vm.create_object();
    vm.set_str(o, "key", meta.location.as_ref())?;
    vm.set_str(o, "location", meta.location.as_ref())?;
    vm.set(o, "size", vm.number(meta.size as f64))?;
    vm.set_str(
        o,
        "lastModified",
        &meta.last_modified.to_rfc3339_opts(SecondsFormat::Millis, true),
    )?;
    vm.set(
        o,
        "eTag",
        meta.e_tag
            .as_deref()
            .map_or_else(|| vm.null(), |s| vm.string(s)),
    )?;
    vm.set(
        o,
        "version",
        meta.version
            .as_deref()
            .map_or_else(|| vm.null(), |s| vm.string(s)),
    )?;
    Ok(o)
}

fn build_object_store_from_opts(
    vm: &JsVm,
    opts: JsValue,
) -> Result<(Arc<dyn ObjectStore>, Option<Arc<dyn Signer>>, String), JsValue> {
    ensure_rustls_ring_provider();

    let mut provider: Option<String> = None;
    let mut url_str: Option<String> = None;
    let mut root_dir: Option<String> = None;
    let mut bucket: Option<String> = None;
    let mut region: Option<String> = None;
    let mut endpoint: Option<String> = None;
    let mut access_key_id: Option<String> = None;
    let mut secret_access_key: Option<String> = None;
    let mut session_token: Option<String> = None;
    let mut allow_http = false;
    let mut path_style = true;
    let mut service_account_path: Option<String> = None;
    let mut azure_account: Option<String> = None;
    let mut azure_key: Option<String> = None;
    let mut extra_opts: Vec<(String, String)> = Vec::new();

    if opts.is_string() {
        let s = vm.to_utf8(opts)?;
        if s == "memory" || s == "memory://" || s == ":memory:" {
            provider = Some("memory".to_string());
        } else if s.contains("://") {
            url_str = Some(s);
        } else {
            provider = Some("local".to_string());
            root_dir = Some(s);
        }
    } else if opts.is_object_like() {
        let get_s = |k: &str| {
            vm.get(opts, k)
                .ok()
                .filter(|v| !v.is_nullish())
                .and_then(|v| vm.to_utf8(v).ok())
        };
        provider = get_s("provider").or_else(|| get_s("driver"));
        url_str = get_s("url");
        root_dir = get_s("rootDir").or_else(|| get_s("prefix")).or_else(|| get_s("path"));
        bucket = get_s("bucket").or_else(|| get_s("bucketName"));
        region = get_s("region");
        endpoint = get_s("endpoint");
        access_key_id = get_s("accessKeyId").or_else(|| get_s("accessKey"));
        secret_access_key = get_s("secretAccessKey").or_else(|| get_s("secretKey"));
        session_token = get_s("sessionToken").or_else(|| get_s("token"));
        allow_http = vm
            .get(opts, "allowHttp")
            .ok()
            .is_some_and(|v| v.to_bool());
        if let Ok(ps) = vm.get(opts, "pathStyle") {
            if !ps.is_undefined() {
                path_style = ps.to_bool();
            }
        }
        if let Ok(vh) = vm.get(opts, "virtualHostedStyle") {
            if !vh.is_undefined() {
                path_style = !vh.to_bool();
            }
        }
        service_account_path = get_s("serviceAccountPath");
        azure_account = get_s("accountName");
        azure_key = get_s("accountKey");
        if let Ok(cfg_obj) = vm.get(opts, "config") {
            if cfg_obj.is_object_like() {
                if let Ok(keys) = vm.keys(cfg_obj) {
                    for k in keys {
                        if let Ok(v) = vm.get(cfg_obj, &k) {
                            if !v.is_nullish() {
                                if let Ok(vs) = vm.to_utf8(v) {
                                    extra_opts.push((k, vs));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(ref raw_url) = url_str {
        if raw_url == "memory://" || raw_url == ":memory:" {
            return Ok((Arc::new(InMemory::new()), None, "memory".to_string()));
        }
        let parsed = Url::parse(raw_url)
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &format!("Invalid store URL '{raw_url}': {e}"), None))?;
        let mut opts_map: Vec<(String, String)> = extra_opts;
        if let Some(ref e) = endpoint {
            opts_map.push(("endpoint".to_string(), e.clone()));
        }
        if let Some(ref r) = region {
            opts_map.push(("region".to_string(), r.clone()));
        }
        if let Some(ref ak) = access_key_id {
            opts_map.push(("aws_access_key_id".to_string(), ak.clone()));
        }
        if let Some(ref sk) = secret_access_key {
            opts_map.push(("aws_secret_access_key".to_string(), sk.clone()));
        }
        if allow_http {
            opts_map.push(("allow_http".to_string(), "true".to_string()));
        }
        let (store_box, _prefix) = parse_url_opts(&parsed, opts_map)
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("object_store parse_url_opts failed: {e}"), None))?;
        let store: Arc<dyn ObjectStore> = Arc::from(store_box);
        return Ok((store, None, parsed.scheme().to_string()));
    }

    let kind = provider.unwrap_or_else(|| {
        if root_dir.is_some() && bucket.is_none() && endpoint.is_none() {
            "local".to_string()
        } else if bucket.is_some() || endpoint.is_some() {
            "s3".to_string()
        } else {
            "memory".to_string()
        }
    });

    match kind.to_ascii_lowercase().as_str() {
        "memory" | "mem" => Ok((Arc::new(InMemory::new()), None, "memory".to_string())),
        "local" | "fs" | "file" => {
            let dir = root_dir.unwrap_or_else(|| ".".to_string());
            let pb = PathBuf::from(&dir);
            std::fs::create_dir_all(&pb)
                .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Failed preparing local store dir '{dir}': {e}"), None))?;
            let local = LocalFileSystem::new_with_prefix(&pb)
                .map_err(|e| vm.create_error(ErrorKind::Error, &format!("LocalFileSystem init failed: {e}"), None))?;
            Ok((Arc::new(local), None, "local".to_string()))
        }
        "s3" | "aws" | "r2" | "minio" => {
            let mut b = AmazonS3Builder::from_env();
            if let Some(bk) = bucket {
                b = b.with_bucket_name(bk);
            }
            if let Some(rg) = region {
                b = b.with_region(rg);
            }
            if let Some(ep) = endpoint {
                if ep.starts_with("http://") {
                    b = b.with_allow_http(true);
                }
                b = b.with_endpoint(ep);
            }
            if allow_http {
                b = b.with_allow_http(true);
            }
            b = b.with_virtual_hosted_style_request(!path_style);
            if let Some(ak) = access_key_id {
                b = b.with_access_key_id(ak);
            }
            if let Some(sk) = secret_access_key {
                b = b.with_secret_access_key(sk);
            }
            if let Some(tok) = session_token {
                b = b.with_token(tok);
            }
            let s3 = Arc::new(
                b.build()
                    .map_err(|e| vm.create_error(ErrorKind::Error, &format!("AmazonS3Builder failed: {e}"), None))?,
            );
            Ok((s3.clone(), Some(s3), "s3".to_string()))
        }
        "gcs" | "gcp" => {
            let mut b = GoogleCloudStorageBuilder::from_env();
            if let Some(bk) = bucket {
                b = b.with_bucket_name(bk);
            }
            if let Some(sa) = service_account_path {
                b = b.with_service_account_path(sa);
            }
            let gcs = Arc::new(
                b.build()
                    .map_err(|e| vm.create_error(ErrorKind::Error, &format!("GoogleCloudStorageBuilder failed: {e}"), None))?,
            );
            Ok((gcs.clone(), Some(gcs), "gcs".to_string()))
        }
        "azure" => {
            let mut b = MicrosoftAzureBuilder::from_env();
            if let Some(bk) = bucket {
                b = b.with_container_name(bk);
            }
            if let Some(acc) = azure_account {
                b = b.with_account(acc);
            }
            if let Some(k) = azure_key {
                b = b.with_access_key(k);
            }
            if let Some(ep) = endpoint {
                b = b.with_endpoint(ep);
            }
            if allow_http {
                b = b.with_allow_http(true);
            }
            let az = Arc::new(
                b.build()
                    .map_err(|e| vm.create_error(ErrorKind::Error, &format!("MicrosoftAzureBuilder failed: {e}"), None))?,
            );
            Ok((az.clone(), Some(az), "azure".to_string()))
        }
        "http" | "https" | "webdav" => {
            let mut b = HttpBuilder::new();
            if let Some(ep) = endpoint {
                b = b.with_url(ep);
            }
            let hs = Arc::new(
                b.build()
                    .map_err(|e| vm.create_error(ErrorKind::Error, &format!("HttpBuilder failed: {e}"), None))?,
            );
            Ok((hs, None, "http".to_string()))
        }
        other => vm.throw_type_error(&format!("Unsupported object_store provider '{other}'")),
    }
}

fn to_object_path(raw: &str) -> Result<ObjectPath, String> {
    ObjectPath::parse(raw.trim_start_matches('/')).map_err(|e| format!("Invalid object key '{raw}': {e}"))
}

fn wrap_object_store_client(
    vm: &JsVm,
    store: Arc<dyn ObjectStore>,
    signer: Option<Arc<dyn Signer>>,
    provider: &str,
) -> Result<JsValue, JsValue> {
    let client = vm.create_object();
    vm.set_str(client, "provider", provider)?;

    // put(key, data, opts?) -> Promise<{ eTag, version, key }>
    let st_put = store.clone();
    vm.set_method(client, "put", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let key = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let data_val = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let bytes = vm
            .extract_bytes(data_val)
            .unwrap_or_else(|| vm.to_utf8(data_val).unwrap_or_default().into_bytes());
        let opts = args.get(2).copied().unwrap_or_else(JsValue::undefined);

        let mut put_opts = PutOptions::default();
        if opts.is_object_like() {
            if let Ok(ct) = vm.get(opts, "contentType") {
                if !ct.is_nullish() {
                    let mut attrs = Attributes::new();
                    attrs.insert(Attribute::ContentType, vm.to_utf8(ct)?.into());
                    put_opts.attributes = attrs;
                }
            }
            if let Ok(mode_val) = vm.get(opts, "mode") {
                if !mode_val.is_nullish() && vm.to_utf8(mode_val)?.eq_ignore_ascii_case("create") {
                    put_opts.mode = PutMode::Create;
                }
            } else if vm
                .get(opts, "ifNoneMatch")
                .ok()
                .is_some_and(|v| v.as_string().as_deref() == Some("*"))
            {
                put_opts.mode = PutMode::Create;
            }
            if let Ok(tags_val) = vm.get(opts, "tags") {
                if tags_val.is_object_like() {
                    let mut tags = TagSet::default();
                    for tk in vm.keys(tags_val)? {
                        if let Ok(tv) = vm.get(tags_val, &tk) {
                            if !tv.is_nullish() {
                                tags.push(&tk, &vm.to_utf8(tv)?);
                            }
                        }
                    }
                    put_opts.tags = tags;
                }
            }
        }

        let st = st_put.clone();
        spawn_api_promise(vm, &host, async move {
            let loc = to_object_path(&key)?;
            let payload = PutPayload::from(bytes);
            let res = match st.put_opts(&loc, payload.clone(), put_opts.clone()).await {
                Ok(r) => r,
                Err(object_store::Error::NotImplemented { .. })
                    if !put_opts.attributes.is_empty() =>
                {
                    put_opts.attributes = Attributes::new();
                    st.put_opts(&loc, payload, put_opts)
                        .await
                        .map_err(|e| format!("S3 put failed: {e}"))?
                }
                Err(e) => return Err(format!("S3 put failed: {e}")),
            };
            let etag = res.e_tag;
            let version = res.version;
            Ok(move |vm: &JsVm| {
                let o = vm.create_object();
                vm.set_str(o, "key", loc.as_ref())?;
                vm.set(
                    o,
                    "eTag",
                    etag.as_deref().map_or_else(|| vm.null(), |s| vm.string(s)),
                )?;
                vm.set(
                    o,
                    "version",
                    version.as_deref().map_or_else(|| vm.null(), |s| vm.string(s)),
                )?;
                Ok(o)
            })
        })
    })?;

    // putJson(key, value, opts?) -> Promise<PutResult>
    let put_ref = vm.get(client, "put")?;
    vm.set_method(client, "putJson", 2, move |vm, this, args| {
        let key = args.first().copied().unwrap_or_else(JsValue::undefined);
        let val = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let s_val = vm.json_stringify(val, vm.null(), vm.null())?;
        let opts = vm.create_object();
        vm.set_str(opts, "contentType", "application/json")?;
        vm.call(put_ref, this, &[key, s_val, opts])
    })?;

    // get(key, opts?) -> Promise<{ key, data, text, json, size, eTag, version, lastModified }>
    let st_get = store.clone();
    vm.set_method(client, "get", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let key = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let mut get_opts = GetOptions::default();
        if opts.is_object_like() {
            if let Ok(r) = vm.get(opts, "range") {
                if r.kind() == eno_js::ValueKind::Array && vm.array_len(r).unwrap_or(0) >= 2 {
                    let s = vm.get_index(r, 0)?.as_f64().unwrap_or(0.0).max(0.0) as u64;
                    let e = vm.get_index(r, 1)?.as_f64().unwrap_or(0.0).max(0.0) as u64;
                    get_opts = get_opts.with_range(Some(s..e));
                }
            }
            if let Ok(em) = vm.get(opts, "ifMatch") {
                if !em.is_nullish() {
                    get_opts = get_opts.with_if_match(Some(vm.to_utf8(em)?));
                }
            }
            if let Ok(enm) = vm.get(opts, "ifNoneMatch") {
                if !enm.is_nullish() {
                    get_opts = get_opts.with_if_none_match(Some(vm.to_utf8(enm)?));
                }
            }
        }
        let st = st_get.clone();
        spawn_api_promise(vm, &host, async move {
            let loc = to_object_path(&key)?;
            let gr = st
                .get_opts(&loc, get_opts)
                .await
                .map_err(|e| format!("S3 get '{key}' failed: {e}"))?;
            let meta = gr.meta.clone();
            let bytes = gr
                .bytes()
                .await
                .map_err(|e| format!("S3 read bytes failed: {e}"))?;
            Ok(move |vm: &JsVm| {
                let out = object_meta_to_js(vm, &meta)?;
                let u8_arr = vm.create_uint8_array(&bytes)?;
                let utf8 = String::from_utf8_lossy(&bytes).into_owned();
                vm.set(out, "data", u8_arr)?;
                vm.set(out, "bytes", u8_arr)?;
                let u_text = utf8.clone();
                vm.set_method(out, "text", 0, move |vm, _, _| Ok(vm.string(&u_text)))?;
                let u_json = utf8;
                vm.set_method(out, "json", 0, move |vm, _, _| vm.json_parse(&u_json))?;
                Ok(out)
            })
        })
    })?;

    // getText(key) / getBytes(key) / getJson(key)
    let st_gt = store.clone();
    vm.set_method(client, "getText", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let key = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let st = st_gt.clone();
        spawn_api_promise(vm, &host, async move {
            let loc = to_object_path(&key)?;
            let bytes = st
                .get(&loc)
                .await
                .map_err(|e| format!("S3 getText failed: {e}"))?
                .bytes()
                .await
                .map_err(|e| format!("S3 read failed: {e}"))?;
            let text = String::from_utf8_lossy(&bytes).into_owned();
            Ok(move |vm: &JsVm| Ok(vm.string(&text)))
        })
    })?;

    let st_gb = store.clone();
    vm.set_method(client, "getBytes", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let key = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let st = st_gb.clone();
        spawn_api_promise(vm, &host, async move {
            let loc = to_object_path(&key)?;
            let bytes = st
                .get(&loc)
                .await
                .map_err(|e| format!("S3 getBytes failed: {e}"))?
                .bytes()
                .await
                .map_err(|e| format!("S3 read failed: {e}"))?;
            Ok(move |vm: &JsVm| vm.create_uint8_array(&bytes))
        })
    })?;

    let st_gj = store.clone();
    vm.set_method(client, "getJson", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let key = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let st = st_gj.clone();
        spawn_api_promise(vm, &host, async move {
            let loc = to_object_path(&key)?;
            let bytes = st
                .get(&loc)
                .await
                .map_err(|e| format!("S3 getJson failed: {e}"))?
                .bytes()
                .await
                .map_err(|e| format!("S3 read failed: {e}"))?;
            let text = String::from_utf8(bytes.to_vec())
                .map_err(|e| format!("Invalid UTF-8 in S3 JSON object: {e}"))?;
            Ok(move |vm: &JsVm| vm.json_parse(&text))
        })
    })?;

    // head(key) -> Promise<ObjectMeta | null> & exists(key) -> Promise<boolean>
    let st_head = store.clone();
    vm.set_method(client, "head", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let key = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let st = st_head.clone();
        spawn_api_promise(vm, &host, async move {
            let loc = to_object_path(&key)?;
            let opt = match st.head(&loc).await {
                Ok(meta) => Some(meta),
                Err(object_store::Error::NotFound { .. }) => None,
                Err(e) => return Err(format!("S3 head failed: {e}")),
            };
            Ok(move |vm: &JsVm| match opt {
                Some(meta) => object_meta_to_js(vm, &meta),
                None => Ok(vm.null()),
            })
        })
    })?;

    let st_exists = store.clone();
    vm.set_method(client, "exists", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let key = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let st = st_exists.clone();
        spawn_api_promise(vm, &host, async move {
            let loc = to_object_path(&key)?;
            let found = match st.head(&loc).await {
                Ok(_) => true,
                Err(object_store::Error::NotFound { .. }) => false,
                Err(e) => return Err(format!("S3 exists failed: {e}")),
            };
            Ok(move |vm: &JsVm| Ok(vm.bool(found)))
        })
    })?;

    // delete(key) & deleteMany(keys[])
    let st_del = store.clone();
    vm.set_method(client, "delete", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let key = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let st = st_del.clone();
        spawn_api_promise(vm, &host, async move {
            let loc = to_object_path(&key)?;
            st.delete(&loc)
                .await
                .map_err(|e| format!("S3 delete failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let st_del_many = store.clone();
    vm.set_method(client, "deleteMany", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let arr = args.first().copied().unwrap_or_else(JsValue::undefined);
        if arr.kind() != eno_js::ValueKind::Array {
            return vm.throw_type_error("deleteMany expects an array of keys");
        }
        let arr_len = vm.array_len(arr).unwrap_or(0);
        let mut keys = Vec::with_capacity(arr_len);
        for i in 0..arr_len {
            keys.push(vm.to_utf8(vm.get_index(arr, i as u32)?)?);
        }
        let st = st_del_many.clone();
        spawn_api_promise(vm, &host, async move {
            let mut parsed = Vec::with_capacity(keys.len());
            for k in &keys {
                parsed.push(Ok(to_object_path(k)?));
            }
            let stream_paths: BoxStream<'static, object_store::Result<ObjectPath>> =
                stream::iter(parsed).boxed();
            let deleted = st
                .delete_stream(stream_paths)
                .try_collect::<Vec<ObjectPath>>()
                .await
                .map_err(|e| format!("S3 deleteMany failed: {e}"))?;
            let n = deleted.len();
            Ok(move |vm: &JsVm| Ok(vm.number(n as f64)))
        })
    })?;

    // copy(from, to, opts?) & rename(from, to, opts?)
    let st_cp = store.clone();
    vm.set_method(client, "copy", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let from = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let to = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let if_not_exists = args
            .get(2)
            .is_some_and(|v| v.is_object_like() && vm.get(*v, "ifNotExists").ok().is_some_and(|b| b.to_bool()));
        let st = st_cp.clone();
        spawn_api_promise(vm, &host, async move {
            let from_p = to_object_path(&from)?;
            let to_p = to_object_path(&to)?;
            let opts = CopyOptions::new().with_mode(if if_not_exists {
                CopyMode::Create
            } else {
                CopyMode::Overwrite
            });
            st.copy_opts(&from_p, &to_p, opts)
                .await
                .map_err(|e| format!("S3 copy failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let st_rn = store.clone();
    vm.set_method(client, "rename", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let from = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let to = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let if_not_exists = args
            .get(2)
            .is_some_and(|v| v.is_object_like() && vm.get(*v, "ifNotExists").ok().is_some_and(|b| b.to_bool()));
        let st = st_rn.clone();
        spawn_api_promise(vm, &host, async move {
            let from_p = to_object_path(&from)?;
            let to_p = to_object_path(&to)?;
            let opts = RenameOptions::new().with_target_mode(if if_not_exists {
                RenameTargetMode::Create
            } else {
                RenameTargetMode::Overwrite
            });
            st.rename_opts(&from_p, &to_p, opts)
                .await
                .map_err(|e| format!("S3 rename failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    // list(opts?) -> Promise<{ objects, prefixes }>
    let st_list = store.clone();
    vm.set_method(client, "list", 0, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let arg = args.first().copied().unwrap_or_else(JsValue::undefined);
        let mut prefix: Option<String> = None;
        let mut delimiter = false;
        let mut limit = usize::MAX;
        if arg.is_string() {
            prefix = arg.as_string();
        } else if arg.is_object_like() {
            prefix = vm
                .get(arg, "prefix")
                .ok()
                .filter(|v| !v.is_nullish())
                .and_then(|v| vm.to_utf8(v).ok());
            delimiter = vm
                .get(arg, "delimiter")
                .ok()
                .is_some_and(|v| !v.is_nullish() && (!v.is_bool() || v.to_bool()));
            if let Ok(l) = vm.get(arg, "limit") {
                if let Some(n) = l.as_f64() {
                    limit = n.max(0.0) as usize;
                }
            }
        }
        let st = st_list.clone();
        spawn_api_promise(vm, &host, async move {
            let pref = match prefix.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(p) => Some(to_object_path(p)?),
                None => None,
            };
            let (objects, prefixes) = if delimiter {
                let lr = st
                    .list_with_delimiter(pref.as_ref())
                    .await
                    .map_err(|e| format!("S3 list_with_delimiter failed: {e}"))?;
                let mut objs = lr.objects;
                if objs.len() > limit {
                    objs.truncate(limit);
                }
                let prefs: Vec<String> = lr.common_prefixes.into_iter().map(|p| p.to_string()).collect();
                (objs, prefs)
            } else {
                let mut objs = Vec::new();
                let mut s = st.list(pref.as_ref());
                while let Some(item) = s.next().await {
                    let meta = item.map_err(|e| format!("S3 list failed: {e}"))?;
                    objs.push(meta);
                    if objs.len() >= limit {
                        break;
                    }
                }
                (objs, Vec::new())
            };
            Ok(move |vm: &JsVm| {
                let mut js_objs = Vec::with_capacity(objects.len());
                for m in &objects {
                    js_objs.push(object_meta_to_js(vm, m)?);
                }
                let mut js_prefs = Vec::with_capacity(prefixes.len());
                for p in prefixes {
                    js_prefs.push(vm.string(&p));
                }
                let out = vm.create_object();
                vm.set(out, "objects", vm.create_array(&js_objs))?;
                vm.set(out, "prefixes", vm.create_array(&js_prefs))?;
                Ok(out)
            })
        })
    })?;

    // signedUrl(method, key, expiresInSecs?) -> Promise<string>
    let sig_ref = signer;
    vm.set_method(client, "signedUrl", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let method_s = vm
            .to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?
            .to_ascii_uppercase();
        let key = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let expires_secs = args
            .get(2)
            .and_then(|v| v.as_f64())
            .unwrap_or(3600.0)
            .clamp(1.0, 604_800.0) as u64;
        let signer_opt = sig_ref.clone();
        spawn_api_promise(vm, &host, async move {
            let Some(signer) = signer_opt else {
                return Err("signedUrl requires a cloud object store with signing credentials (s3, gcs, azure)".to_string());
            };
            let method = object_store::signer::Method::from_bytes(method_s.as_bytes())
                .map_err(|e| format!("Invalid HTTP method '{method_s}': {e}"))?;
            let loc = to_object_path(&key)?;
            let url = signer
                .signed_url(method, &loc, Duration::from_secs(expires_secs))
                .await
                .map_err(|e| format!("signed_url failed: {e}"))?;
            let url_s = url.to_string();
            Ok(move |vm: &JsVm| Ok(vm.string(&url_s)))
        })
    })?;

    let signed_fn = vm.get(client, "signedUrl")?;
    vm.set_method(client, "presignGet", 1, move |vm, this, args| {
        let key = args.first().copied().unwrap_or_else(JsValue::undefined);
        let exp = args.get(1).copied().unwrap_or_else(|| vm.number(3600.0));
        vm.call(signed_fn, this, &[vm.string("GET"), key, exp])
    })?;
    vm.set_method(client, "presignPut", 1, move |vm, this, args| {
        let key = args.first().copied().unwrap_or_else(JsValue::undefined);
        let exp = args.get(1).copied().unwrap_or_else(|| vm.number(3600.0));
        vm.call(signed_fn, this, &[vm.string("PUT"), key, exp])
    })?;

    let _ = store;
    let _ = HashMap::<String, String>::new();
    Ok(client)
}

pub fn register_eno_s3(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set_method(obj, "open", 0, |vm, _, args| {
        let arg = args.first().copied().unwrap_or_else(JsValue::undefined);
        let (store, signer, provider) = build_object_store_from_opts(vm, arg)?;
        wrap_object_store_client(vm, store, signer, &provider)
    })?;

    let open_fn = vm.get(obj, "open")?;
    vm.set(obj, "createClient", open_fn)?;
    vm.set(obj, "connect", open_fn)?;

    Ok(obj)
}
