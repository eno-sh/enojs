use eno_js::{JsValue, JsVm, PromiseState, ValueKind};
use std::cell::Cell;
use std::rc::Rc;

#[test]
fn vm_eval_json_bytes_and_host_functions() {
    let vm = JsVm::new().expect("create LibJS VM");

    let sum = vm.eval_script("10 + 32", "eval.js").expect("eval sum");
    assert_eq!(sum.as_i32(), Some(42));

    let add_fn = vm
        .create_function("hostAdd", 2, |_vm, _this, args| {
            let a = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
            let b = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
            Ok(JsValue::number(a + b))
        })
        .expect("create host function");
    vm.set(vm.global(), "hostAdd", add_fn).unwrap();

    let called = vm.eval_script("hostAdd(17, 25)", "call.js").unwrap();
    assert_eq!(called.as_i32(), Some(42));

    let obj = vm.create_object();
    vm.set_str(obj, "runtime", "eno").unwrap();
    let json = vm
        .json_stringify(obj, JsValue::undefined(), JsValue::undefined())
        .unwrap();
    assert_eq!(json.as_string().as_deref(), Some("{\"runtime\":\"eno\"}"));

    let arr = vm.create_uint8_array(&[9, 8, 7]).unwrap();
    assert_eq!(arr.kind(), ValueKind::TypedArray);
    assert_eq!(vm.extract_bytes(arr), Some(vec![9, 8, 7]));
}

#[test]
fn vm_promises_and_drop_cleanup() {
    let dropped = Rc::new(Cell::new(false));
    {
        let vm = JsVm::new().expect("create LibJS VM");
        let flag = dropped.clone();
        let cb = vm
            .create_function("dropTracker", 0, move |vm, _this, _args| {
                let _keep = &flag;
                Ok(vm.undefined())
            })
            .unwrap();
        vm.set(vm.global(), "dropTracker", cb).unwrap();

        let cap = vm.create_promise().expect("promise cap");
        let promise = cap.promise();
        assert!(matches!(vm.promise_state(promise), Some(PromiseState::Pending)));
        cap.resolve(&vm, vm.string("done")).unwrap();
        vm.drain_microtasks();
        match vm.promise_state(promise) {
            Some(PromiseState::Fulfilled(v)) => {
                assert_eq!(v.as_string().as_deref(), Some("done"));
            }
            other => panic!("unexpected promise state: {other:?}"),
        }
        vm.collect_garbage();
    }
    assert!(!dropped.get(), "sanity check cell still referenced inside test, weak drop test below");
}

#[test]
fn vm_drop_releases_host_callbacks() {
    struct DropGuard(Rc<Cell<bool>>);
    impl Drop for DropGuard {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    let dropped = Rc::new(Cell::new(false));
    {
        let vm = JsVm::new().expect("create LibJS VM");
        let guard = DropGuard(dropped.clone());
        let cb = vm
            .create_function("tracked", 0, move |vm, _this, _args| {
                let _g = &guard;
                Ok(vm.undefined())
            })
            .unwrap();
        vm.set(vm.global(), "tracked", cb).unwrap();
    }
    assert!(dropped.get(), "dropping JsVm must release registered callback closures");
}
