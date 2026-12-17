use crate::SubsystemMetadata;
use eno_js::{ErrorKind, JsPromiseCap, JsValue, JsVm};
use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Instant;

pub type JsCallbackTask = Box<dyn FnOnce(&JsVm)>;

pub trait RuntimeHost: 'static {
    fn alloc_handle(&self, refd: bool) -> u64;
    fn release_handle(&self, id: u64);
    fn set_handle_ref(&self, id: u64, refd: bool);
    fn has_active_handles(&self) -> bool;

    fn post_task(&self, task: JsCallbackTask);
    fn spawn_local(&self, fut: Pin<Box<dyn Future<Output = ()>>>);
    fn require_module(&self, parent_path: &str, specifier: &str) -> Result<JsValue, JsValue>;
    fn resolve_module(&self, parent_path: &str, specifier: &str) -> Result<String, JsValue>;

    fn cli_args(&self) -> Vec<String>;
    fn exit_code(&self) -> Option<i32>;
    fn set_exit_code(&self, code: Option<i32>);
    fn request_exit(&self, code: i32);

    fn start_time_instant(&self) -> Instant;
    fn color_mode_code(&self) -> u8;
    fn subsystem_metadata(&self) -> Vec<SubsystemMetadata>;
    fn builtin_specifiers(&self) -> Vec<String>;
}

thread_local! {
    static HOSTS_BY_GLOBAL: RefCell<HashMap<u64, Rc<dyn RuntimeHost>>> = RefCell::new(HashMap::new());
}

pub fn attach_runtime_host(vm: &JsVm, host: Rc<dyn RuntimeHost>) {
    let key = vm.global().raw_bits();
    HOSTS_BY_GLOBAL.with(|map| {
        map.borrow_mut().insert(key, host);
    });
}

pub fn detach_runtime_host(vm: &JsVm) {
    let key = vm.global().raw_bits();
    HOSTS_BY_GLOBAL.with(|map| {
        map.borrow_mut().remove(&key);
    });
}

pub fn runtime_host(vm: &JsVm) -> Option<Rc<dyn RuntimeHost>> {
    let key = vm.global().raw_bits();
    HOSTS_BY_GLOBAL.with(|map| map.borrow().get(&key).cloned())
}

/// Runs a `!Send` async task on the current Tokio `LocalSet`, keeping an active handle while in flight
/// and settling the returned JavaScript Promise on completion.
pub fn spawn_promise<Fut>(
    vm: &JsVm,
    host: &Rc<dyn RuntimeHost>,
    fut: Fut,
) -> Result<JsValue, JsValue>
where
    Fut: Future<
            Output = Result<
                Box<dyn FnOnce(&JsVm) -> Result<JsValue, JsValue>>,
                (Option<String>, String),
            >,
        > + 'static,
{
    let cap: JsPromiseCap = vm.create_promise()?;
    let promise = cap.promise();
    let handle_id = host.alloc_handle(true);
    let vm_ref = vm.clone();
    let host_ref = host.clone();

    host.spawn_local(Box::pin(async move {
        let outcome = fut.await;
        host_ref.release_handle(handle_id);
        match outcome {
            Ok(build_val) => match build_val(&vm_ref) {
                Ok(js_val) => {
                    let _ = cap.resolve(&vm_ref, js_val);
                }
                Err(js_err) => {
                    let _ = cap.reject(&vm_ref, js_err);
                }
            },
            Err((code, msg)) => {
                let err = vm_ref.create_error(ErrorKind::Error, &msg, code.as_deref());
                let _ = cap.reject(&vm_ref, err);
            }
        }
        vm_ref.drain_microtasks();
    }));

    Ok(promise)
}

pub fn create_require_function(vm: &JsVm, parent_dir: String) -> Result<JsValue, JsValue> {
    let dir_req = parent_dir.clone();
    let req_fn = vm.create_function("require", 1, move |vm, _, args| {
        let spec = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        host.require_module(&dir_req, &spec)
    })?;

    let dir_res = parent_dir.clone();
    let resolve_fn = vm.create_function("resolve", 1, move |vm, _, args| {
        let spec = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        if let Some(opts) = args.get(1).copied().filter(|v| v.is_object_like()) {
            if let Ok(paths) = vm.get(opts, "paths") {
                if paths.is_array() {
                    let len = vm.array_len(paths).unwrap_or(0);
                    let mut last_err = None;
                    for i in 0..len {
                        let base = vm.to_utf8(vm.get_index(paths, i as u32)?)?;
                        match host.resolve_module(&base, &spec) {
                            Ok(resolved) => return Ok(vm.string(&resolved)),
                            Err(err) => last_err = Some(err),
                        }
                    }
                    return Err(last_err.unwrap_or_else(|| {
                        vm.create_error(
                            ErrorKind::Error,
                            &format!("Cannot find module '{spec}'"),
                            Some("MODULE_NOT_FOUND"),
                        )
                    }));
                }
            }
        }
        let resolved = host.resolve_module(&dir_res, &spec)?;
        Ok(vm.string(&resolved))
    })?;

    let dir_paths = parent_dir;
    vm.set_method(resolve_fn, "paths", 1, move |vm, _, args| {
        let spec = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let builtins = host.builtin_specifiers();
        if spec.starts_with("node:")
            || builtins.iter().any(|b| b == &spec || b.strip_prefix("node:") == Some(spec.as_str()))
        {
            return Ok(vm.null());
        }
        let mut out = Vec::new();
        let mut cur = Some(std::path::PathBuf::from(&dir_paths));
        while let Some(d) = cur {
            if d.file_name().and_then(|s| s.to_str()) != Some("node_modules") {
                out.push(vm.string(&d.join("node_modules").to_string_lossy()));
            }
            cur = d.parent().map(std::path::Path::to_path_buf);
        }
        Ok(vm.create_array(&out))
    })?;

    vm.set(req_fn, "resolve", resolve_fn)?;
    vm.set(req_fn, "cache", vm.create_object())?;
    vm.set(req_fn, "extensions", vm.create_object())?;
    vm.set(req_fn, "main", vm.undefined())?;
    Ok(req_fn)
}
