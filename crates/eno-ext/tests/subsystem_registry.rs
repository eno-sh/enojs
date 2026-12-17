use eno_ext::{EnoSubsystem, SubsystemId, SubsystemMetadata, SubsystemRegistry};
use eno_js::JsVm;

struct DummySubsystem;

impl EnoSubsystem for DummySubsystem {
    fn metadata(&self) -> SubsystemMetadata {
        SubsystemMetadata {
            id: SubsystemId::Core,
            name: "dummy",
            specifier: "eno:dummy",
            phase: 1,
            engine: "test",
            feature_flag: None,
            compile_enabled: true,
            implemented: true,
            summary: "test subsystem",
        }
    }
}

#[test]
fn registry_registers_future_stubs_and_metadata() {
    let mut reg = SubsystemRegistry::new();
    reg.register(Box::new(DummySubsystem));
    reg.register_future_stubs();

    assert!(reg.has_builtin("eno:vm"));
    assert!(reg.has_builtin("eno:container"));
    assert!(reg.has_builtin("eno:llm"));
    assert!(reg.has_builtin("eno:wasm"));

    let meta = reg.metadata_list();
    assert_eq!(meta.len(), 5);
    assert!(meta.iter().any(|m| m.specifier == "eno:vm" && m.phase == 2 && !m.implemented));
    assert!(meta.iter().any(|m| m.specifier == "eno:wasm" && m.phase == 5 && !m.implemented));

    let vm = JsVm::new().expect("create LibJS VM");
    let inst = reg
        .instantiate_builtin(&vm, "eno:vm")
        .expect("registered")
        .expect("instantiate stub");
    let exports = inst.exports.value();
    assert_eq!(vm.get(exports, "phase").unwrap().as_i32(), Some(2));
    assert!(!vm.get(exports, "available").unwrap().to_bool());

    let create_fn = vm.get(exports, "createVM").unwrap();
    let call_err = vm.call(create_fn, exports, &[]).unwrap_err();
    let code = vm
        .get(call_err, "code")
        .unwrap()
        .as_string()
        .unwrap_or_default();
    assert!(
        code == "ERR_ENO_FEATURE_DISABLED" || code == "ERR_ENO_NOT_IMPLEMENTED",
        "unexpected stub error code: {code} ({})",
        vm.format_error(call_err)
    );
}
