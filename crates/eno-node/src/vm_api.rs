use eno_js::{JsValue, JsVm};

pub fn register_vm(vm: &JsVm) -> Result<JsValue, JsValue> {
    let script = r#"
(function () {
  const CONTEXTS = new WeakSet();
  const PROXIES = new WeakMap();

  function getProxy(sandbox) {
    if (PROXIES.has(sandbox)) return PROXIES.get(sandbox);
    const proxy = new Proxy(sandbox, {
      has(_target, prop) {
        if (prop === Symbol.unscopables || prop === "eval" || prop === "__enoVmEvalCode") {
          return false;
        }
        return true;
      },
      get(target, prop, receiver) {
        if (Reflect.has(target, prop)) {
          return Reflect.get(target, prop, receiver);
        }
        if (Reflect.has(globalThis, prop)) {
          const val = globalThis[prop];
          if (typeof val === "function" && prop === "eval") return val;
          return val;
        }
        return undefined;
      },
      set(target, prop, value) {
        return Reflect.set(target, prop, value, target);
      },
      deleteProperty(target, prop) {
        return Reflect.deleteProperty(target, prop);
      },
    });
    PROXIES.set(sandbox, proxy);
    return proxy;
  }

  function createContext(contextObject, _options) {
    const sandbox = contextObject === undefined ? {} : contextObject;
    if (typeof sandbox !== "object" || sandbox === null) {
      throw new TypeError("contextObject must be an object");
    }
    CONTEXTS.add(sandbox);
    getProxy(sandbox);
    return sandbox;
  }

  function isContext(obj) {
    return typeof obj === "object" && obj !== null && CONTEXTS.has(obj);
  }

  function runInThisContext(code, _options) {
    if (typeof code !== "string") {
      throw new TypeError("code must be a string");
    }
    return (0, eval)(code);
  }

  function runInContext(code, contextifiedObject, _options) {
    if (typeof code !== "string") {
      throw new TypeError("code must be a string");
    }
    if (!isContext(contextifiedObject)) {
      throw new TypeError("contextifiedObject must be a context created with vm.createContext()");
    }
    const proxy = getProxy(contextifiedObject);
    const runner = new Function(
      "__enoScope",
      "__enoVmEvalCode",
      "with (__enoScope) { return eval(__enoVmEvalCode); }",
    );
    return runner.call(contextifiedObject, proxy, code);
  }

  function runInNewContext(code, contextObject, options) {
    const ctx = createContext(contextObject === undefined ? {} : contextObject, options);
    return runInContext(code, ctx, options);
  }

  class Script {
    constructor(code, options = {}) {
      if (typeof code !== "string") {
        throw new TypeError("code must be a string");
      }
      this.code = code;
      this.filename = (options && options.filename) || "evalmachine.<anonymous>";
      this.cachedData = undefined;
      this.cachedDataRejected = undefined;
      this.cachedDataProduced = false;
    }

    runInThisContext(options) {
      return runInThisContext(this.code, options);
    }

    runInContext(contextifiedObject, options) {
      return runInContext(this.code, contextifiedObject, options);
    }

    runInNewContext(contextObject, options) {
      return runInNewContext(this.code, contextObject, options);
    }

    createCachedData() {
      return new Uint8Array(0);
    }
  }

  function compileFunction(code, params = [], options = {}) {
    if (typeof code !== "string") {
      throw new TypeError("code must be a string");
    }
    const argList = Array.isArray(params) ? params : [];
    const ctx = options && options.parsingContext;
    const ext = options && options.contextExtensions;
    if (ctx) {
      const targetCtx = isContext(ctx) ? ctx : createContext(ctx);
      const proxy = getProxy(targetCtx);
      return function (...callArgs) {
        const bound = Object.create(null);
        for (let i = 0; i < argList.length; i++) {
          bound[argList[i]] = callArgs[i];
        }
        const scoped = Array.isArray(ext) && ext.length > 0 ? Object.assign({}, ...ext, bound) : bound;
        const wrap = new Function(
          "__ctxProxy",
          "__fnArgs",
          "__fnBody",
          "with (__ctxProxy) { with (__fnArgs) { return (function() { " + __fnBody + " }).call(this); } }",
        );
        return wrap.call(this, proxy, scoped, code);
      };
    }
    if (Array.isArray(ext) && ext.length > 0) {
      const merged = Object.assign({}, ...ext);
      const fn = new Function(...argList, "with (this) { " + code + " }");
      return function (...args) {
        return fn.apply(merged, args);
      };
    }
    return new Function(...argList, code);
  }

  return {
    Script,
    createContext,
    isContext,
    runInThisContext,
    runInContext,
    runInNewContext,
    compileFunction,
    measureMemory: async () => ({
      total: { jsMemoryEstimate: 0, jsMemoryRange: [0, 0] },
    }),
    constants: {
      USE_MAIN_CONTEXT_DEFAULT_LOADER: Symbol("vm.USE_MAIN_CONTEXT_DEFAULT_LOADER"),
      DONT_CONTEXTIFY: Symbol("vm.DONT_CONTEXTIFY"),
    },
  };
})()
"#;
    vm.eval_script(script, "<node:vm>")
}
