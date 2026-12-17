use eno_console::ColorMode;
use eno_ext::{JsCallbackTask, RuntimeHost, SubsystemMetadata};
use eno_js::{JsValue, JsVm};
use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use tokio::sync::{Notify, mpsc};

static NEXT_HANDLE_ID: AtomicU64 = AtomicU64::new(1);

type RequireHook = Box<dyn Fn(&JsVm, &str, &str) -> Result<JsValue, JsValue>>;
type ResolveHook = Box<dyn Fn(&JsVm, &str, &str) -> Result<String, JsValue>>;

pub struct EnoRuntimeHost {
    handles: RefCell<HashMap<u64, bool>>,
    task_tx: mpsc::UnboundedSender<JsCallbackTask>,
    task_rx: RefCell<Option<mpsc::UnboundedReceiver<JsCallbackTask>>>,
    wake: Rc<Notify>,
    cli_args: Vec<String>,
    exit_code: RefCell<Option<i32>>,
    exit_requested: RefCell<bool>,
    start_time: Instant,
    color_mode: ColorMode,
    subsystems: RefCell<Vec<SubsystemMetadata>>,
    builtin_specifiers: RefCell<Vec<String>>,
    require_hook: RefCell<Option<Rc<RequireHook>>>,
    resolve_hook: RefCell<Option<Rc<ResolveHook>>>,
    local_tasks: RefCell<Vec<tokio::task::AbortHandle>>,
}

impl EnoRuntimeHost {
    pub fn new(cli_args: Vec<String>, color_mode: ColorMode) -> Self {
        let (task_tx, task_rx) = mpsc::unbounded_channel();
        Self {
            handles: RefCell::new(HashMap::new()),
            task_tx,
            task_rx: RefCell::new(Some(task_rx)),
            wake: Rc::new(Notify::new()),
            cli_args,
            exit_code: RefCell::new(None),
            exit_requested: RefCell::new(false),
            start_time: Instant::now(),
            color_mode,
            subsystems: RefCell::new(Vec::new()),
            builtin_specifiers: RefCell::new(Vec::new()),
            require_hook: RefCell::new(None),
            resolve_hook: RefCell::new(None),
            local_tasks: RefCell::new(Vec::new()),
        }
    }

    pub fn set_registry_snapshot(
        &self,
        subsystems: Vec<SubsystemMetadata>,
        builtins: Vec<String>,
    ) {
        *self.subsystems.borrow_mut() = subsystems;
        *self.builtin_specifiers.borrow_mut() = builtins;
    }

    pub fn set_require_hook<F>(&self, f: F)
    where
        F: Fn(&JsVm, &str, &str) -> Result<JsValue, JsValue> + 'static,
    {
        *self.require_hook.borrow_mut() = Some(Rc::new(Box::new(f)));
    }

    pub fn set_resolve_hook<F>(&self, f: F)
    where
        F: Fn(&JsVm, &str, &str) -> Result<String, JsValue> + 'static,
    {
        *self.resolve_hook.borrow_mut() = Some(Rc::new(Box::new(f)));
    }

    pub fn clear_hooks(&self) {
        *self.require_hook.borrow_mut() = None;
        *self.resolve_hook.borrow_mut() = None;
    }

    pub fn is_exit_requested(&self) -> bool {
        *self.exit_requested.borrow()
    }

    pub async fn run_until_idle(&self, vm: &JsVm) {
        self.run_until_idle_watching(vm, None).await;
    }

    pub async fn run_until_idle_watching(&self, vm: &JsVm, watch_promise: Option<JsValue>) {
        let mut rx = self
            .task_rx
            .borrow_mut()
            .take()
            .expect("run_until_idle cannot run re-entrantly");

        loop {
            while let Ok(task) = rx.try_recv() {
                task(vm);
                vm.drain_microtasks();
            }
            vm.drain_microtasks();

            let top_rejected = watch_promise
                .is_some_and(|p| matches!(vm.promise_state(p), Some(eno_js::PromiseState::Rejected(_))));
            if *self.exit_requested.borrow() || top_rejected {
                break;
            }

            if !self.has_active_handles() && !vm.has_pending_microtasks() {
                tokio::task::yield_now().await;
                let mut had_more = false;
                while let Ok(task) = rx.try_recv() {
                    had_more = true;
                    task(vm);
                    vm.drain_microtasks();
                }
                let top_rejected_after = watch_promise
                    .is_some_and(|p| matches!(vm.promise_state(p), Some(eno_js::PromiseState::Rejected(_))));
                if *self.exit_requested.borrow() || top_rejected_after {
                    break;
                }
                if !had_more && !self.has_active_handles() && !vm.has_pending_microtasks() {
                    break;
                }
                continue;
            }

            tokio::select! {
                maybe_task = rx.recv() => {
                    if let Some(task) = maybe_task {
                        task(vm);
                        vm.drain_microtasks();
                    }
                }
                _ = self.wake.notified() => {}
            }
        }

        *self.task_rx.borrow_mut() = Some(rx);
    }

    pub async fn shutdown(&self) {
        let handles: Vec<tokio::task::AbortHandle> = self.local_tasks.borrow_mut().drain(..).collect();
        for h in handles {
            h.abort();
        }
        // Let Tokio drop aborted LocalSet tasks while EnoRuntime & JsVm are still alive.
        tokio::task::yield_now().await;
        self.clear_hooks();
        self.handles.borrow_mut().clear();
    }

    pub fn drain_ready_tasks(&self, vm: &JsVm) {
        if let Some(rx) = self.task_rx.borrow_mut().as_mut() {
            while let Ok(task) = rx.try_recv() {
                task(vm);
                vm.drain_microtasks();
            }
        }
        vm.drain_microtasks();
    }
}

impl RuntimeHost for EnoRuntimeHost {
    fn alloc_handle(&self, refd: bool) -> u64 {
        let id = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        self.handles.borrow_mut().insert(id, refd);
        self.wake.notify_one();
        id
    }

    fn release_handle(&self, id: u64) {
        self.handles.borrow_mut().remove(&id);
        self.wake.notify_one();
    }

    fn set_handle_ref(&self, id: u64, refd: bool) {
        if let Some(v) = self.handles.borrow_mut().get_mut(&id) {
            *v = refd;
        }
        self.wake.notify_one();
    }

    fn has_active_handles(&self) -> bool {
        self.handles.borrow().values().any(|&refd| refd)
    }

    fn post_task(&self, task: JsCallbackTask) {
        let _ = self.task_tx.send(task);
        self.wake.notify_one();
    }

    fn spawn_local(&self, fut: Pin<Box<dyn Future<Output = ()>>>) {
        let mut tasks = self.local_tasks.borrow_mut();
        tasks.retain(|h| !h.is_finished());
        tasks.push(tokio::task::spawn_local(fut).abort_handle());
    }

    fn require_module(&self, parent_path: &str, specifier: &str) -> Result<JsValue, JsValue> {
        let hook = self.require_hook.borrow().clone();
        let Some(hook_fn) = hook else {
            return Err(JsValue::undefined());
        };
        let vm = RUNTIME_ACTIVE_VM.with(|c| c.borrow().clone()).expect("active VM during require");
        hook_fn(&vm, parent_path, specifier)
    }

    fn resolve_module(&self, parent_path: &str, specifier: &str) -> Result<String, JsValue> {
        let hook = self.resolve_hook.borrow().clone();
        let Some(hook_fn) = hook else {
            return Err(JsValue::undefined());
        };
        let vm = RUNTIME_ACTIVE_VM.with(|c| c.borrow().clone()).expect("active VM during resolve");
        hook_fn(&vm, parent_path, specifier)
    }

    fn cli_args(&self) -> Vec<String> {
        self.cli_args.clone()
    }

    fn exit_code(&self) -> Option<i32> {
        *self.exit_code.borrow()
    }

    fn set_exit_code(&self, code: Option<i32>) {
        *self.exit_code.borrow_mut() = code;
    }

    fn request_exit(&self, code: i32) {
        *self.exit_code.borrow_mut() = Some(code);
        *self.exit_requested.borrow_mut() = true;
        self.wake.notify_one();
    }

    fn start_time_instant(&self) -> Instant {
        self.start_time
    }

    fn color_mode_code(&self) -> u8 {
        match self.color_mode {
            ColorMode::Auto => 0,
            ColorMode::Always => 1,
            ColorMode::Never => 2,
        }
    }

    fn subsystem_metadata(&self) -> Vec<SubsystemMetadata> {
        self.subsystems.borrow().clone()
    }

    fn builtin_specifiers(&self) -> Vec<String> {
        self.builtin_specifiers.borrow().clone()
    }
}

thread_local! {
    static RUNTIME_ACTIVE_VM: RefCell<Option<JsVm>> = RefCell::new(None);
}

pub fn set_thread_vm(vm: Option<JsVm>) {
    RUNTIME_ACTIVE_VM.with(|c| {
        *c.borrow_mut() = vm;
    });
}
