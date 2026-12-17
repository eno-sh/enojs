use eno_ext::host::runtime_host;
use eno_js::{JsValue, JsVm};

pub fn register_test_runner(vm: &JsVm) -> Result<JsValue, JsValue> {
    let assert_mod = crate::util_assert::register_assert(vm, true)?;

    // Ensure host stays alive while scheduled tests run, then reports cleanly.
    let g = vm.global();
    vm.set(g, "__enoTestAssert", assert_mod)?;

    let alloc_fn = vm.create_function("__enoTestAlloc", 0, |vm, _, _| {
        let id = runtime_host(vm).map_or(0, |h| h.alloc_handle(true));
        Ok(vm.number(id as f64))
    })?;
    let rel_fn = vm.create_function("__enoTestRel", 1, |vm, _, args| {
        if let Some(id) = args.first().and_then(|v| v.as_f64()).map(|n| n as u64) {
            if let Some(host) = runtime_host(vm) {
                host.release_handle(id);
            }
        }
        Ok(vm.undefined())
    })?;
    vm.set(g, "__enoTestAllocHandle", alloc_fn)?;
    vm.set(g, "__enoTestReleaseHandle", rel_fn)?;

    let script = r#"
(function () {
  const assertStrict = globalThis.__enoTestAssert;
  delete globalThis.__enoTestAssert;
  const allocH = globalThis.__enoTestAllocHandle;
  const relH = globalThis.__enoTestReleaseHandle;
  delete globalThis.__enoTestAllocHandle;
  delete globalThis.__enoTestReleaseHandle;

  const stats = { total: 0, passed: 0, failed: 0, skipped: 0, todo: 0 };
  const rootQueue = [];
  let flushScheduled = false;
  let rootHandleId = 0;

  const hooksStack = [{ before: [], after: [], beforeEach: [], afterEach: [] }];
  const activeMocks = [];

  function currentHooks() {
    return hooksStack[hooksStack.length - 1];
  }

  function makeMockFn(impl) {
    let curImpl = typeof impl === "function" ? impl : () => undefined;
    const origImpl = curImpl;
    const calls = [];
    const fn = function (...args) {
      const entry = { arguments: args, this: this, result: undefined, error: undefined };
      calls.push(entry);
      try {
        const res = curImpl.apply(this, args);
        entry.result = res;
        return res;
      } catch (err) {
        entry.error = err;
        throw err;
      }
    };
    fn.mock = {
      get calls() {
        return calls;
      },
      callCount() {
        return calls.length;
      },
      mockImplementation(next) {
        curImpl = next;
      },
      mockImplementationOnce(next) {
        const prev = curImpl;
        curImpl = function (...args) {
          curImpl = prev;
          return next.apply(this, args);
        };
      },
      resetCalls() {
        calls.length = 0;
      },
      restore() {
        curImpl = origImpl;
      },
    };
    activeMocks.push(fn.mock);
    return fn;
  }

  const mock = {
    fn(original) {
      return makeMockFn(original);
    },
    method(object, methodName, implementation) {
      const orig = object[methodName];
      const wrapped = makeMockFn(implementation || orig);
      const restoreOrig = wrapped.mock.restore;
      wrapped.mock.restore = () => {
        restoreOrig();
        object[methodName] = orig;
      };
      object[methodName] = wrapped;
      return wrapped;
    },
    reset() {
      for (const m of activeMocks.splice(0)) {
        if (typeof m.restore === "function") m.restore();
      }
    },
    restoreAll() {
      mock.reset();
    },
  };

  function normalizeArgs(nameOrFn, optsOrFn, maybeFn) {
    let name = "<anonymous>";
    let options = {};
    let fn = undefined;
    if (typeof nameOrFn === "function") {
      fn = nameOrFn;
      name = fn.name || "<anonymous>";
    } else {
      if (nameOrFn !== undefined) name = String(nameOrFn);
      if (typeof optsOrFn === "function") {
        fn = optsOrFn;
      } else {
        if (optsOrFn && typeof optsOrFn === "object") options = optsOrFn;
        if (typeof maybeFn === "function") fn = maybeFn;
      }
    }
    return { name, options, fn };
  }

  async function executeSingleTest(name, options, fn, depth = 0) {
    const pad = "  ".repeat(depth);
    stats.total++;
    if (options.skip || !fn) {
      stats.skipped++;
      const reason = typeof options.skip === "string" ? ` # SKIP ${options.skip}` : " # SKIP";
      console.log(`${pad}- ${name}${reason}`);
      return;
    }
    if (options.todo) {
      stats.todo++;
      const reason = typeof options.todo === "string" ? ` # TODO ${options.todo}` : " # TODO";
      console.log(`${pad}- ${name}${reason}`);
      return;
    }

    const subtests = [];
    const afterFns = [];
    let skippedRuntime = false;
    let skipReason = "";
    let planned = null;
    let assertCount = 0;

    const ctx = {
      name,
      assert: assertStrict,
      diagnostic(msg) {
        console.log(`${pad}  # ${msg}`);
      },
      skip(reason) {
        skippedRuntime = true;
        skipReason = reason ? String(reason) : "";
      },
      todo(reason) {
        skippedRuntime = true;
        skipReason = reason ? `TODO ${reason}` : "TODO";
      },
      plan(n) {
        planned = n;
      },
      after(hookFn) {
        if (typeof hookFn === "function") afterFns.push(hookFn);
      },
      test(subName, subOpts, subFn) {
        const parsed = normalizeArgs(subName, subOpts, subFn);
        const p = new Promise((resolve) => {
          subtests.push({ ...parsed, resolve });
        });
        return p;
      },
    };

    const t0 = performance.now();
    let failure = null;
    try {
      for (const h of hooksStack) {
        for (const be of h.beforeEach) await be(ctx);
      }
      await fn(ctx);
      for (const sub of subtests) {
        await executeSingleTest(sub.name, sub.options, sub.fn, depth + 1);
        sub.resolve();
      }
      if (planned !== null && assertCount > planned) {
        throw new Error(`Expected ${planned} assertions`);
      }
    } catch (err) {
      failure = err;
    } finally {
      for (const af of afterFns.reverse()) {
        try {
          await af(ctx);
        } catch (err) {
          if (!failure) failure = err;
        }
      }
      for (const h of hooksStack) {
        for (const ae of h.afterEach) {
          try {
            await ae(ctx);
          } catch (err) {
            if (!failure) failure = err;
          }
        }
      }
    }

    const ms = (performance.now() - t0).toFixed(2);
    if (skippedRuntime) {
      stats.skipped++;
      console.log(`${pad}- ${name}${skipReason ? ` (${skipReason})` : ""}`);
    } else if (failure) {
      stats.failed++;
      console.error(`${pad}✖ ${name} (${ms}ms)`);
      console.error(failure);
    } else {
      stats.passed++;
      console.info(`${pad}✔ ${name} (${ms}ms)`);
    }
  }

  function scheduleFlush() {
    if (flushScheduled) return;
    flushScheduled = true;
    if (!rootHandleId && allocH) rootHandleId = allocH();
    Promise.resolve().then(async () => {
      flushScheduled = false;
      while (rootQueue.length > 0) {
        const item = rootQueue.shift();
        await item.run();
      }
      if (stats.total > 0) {
        console.log(
          `\n# tests ${stats.total}\n# pass ${stats.passed}\n# fail ${stats.failed}\n# skipped ${stats.skipped}`,
        );
      }
      if (stats.failed > 0 && globalThis.process) {
        globalThis.process.exitCode = 1;
      }
      if (rootHandleId && relH) {
        const id = rootHandleId;
        rootHandleId = 0;
        relH(id);
      }
    });
  }

  function test(nameOrFn, optsOrFn, maybeFn) {
    const { name, options, fn } = normalizeArgs(nameOrFn, optsOrFn, maybeFn);
    let resolveFn;
    const p = new Promise((res) => {
      resolveFn = res;
    });
    rootQueue.push({
      async run() {
        await executeSingleTest(name, options, fn, 0);
        resolveFn();
      },
    });
    scheduleFlush();
    return p;
  }

  function suite(nameOrFn, optsOrFn, maybeFn) {
    const { name, options, fn } = normalizeArgs(nameOrFn, optsOrFn, maybeFn);
    let resolveFn;
    const p = new Promise((res) => {
      resolveFn = res;
    });
    rootQueue.push({
      async run() {
        console.group(name);
        const frame = { before: [], after: [], beforeEach: [], afterEach: [] };
        hooksStack.push(frame);
        const savedQueue = rootQueue.splice(0);
        try {
          if (typeof fn === "function") await fn();
          for (const b of frame.before) await b();
          const nested = rootQueue.splice(0);
          for (const item of nested) await item.run();
          for (const a of frame.after.reverse()) await a();
        } finally {
          rootQueue.unshift(...savedQueue);
          hooksStack.pop();
          console.groupEnd();
          resolveFn();
        }
      },
    });
    scheduleFlush();
    return p;
  }

  test.skip = (n, o, f) => test(n, { ...(typeof o === "object" ? o : {}), skip: true }, typeof o === "function" ? o : f);
  test.todo = (n, o, f) => test(n, { ...(typeof o === "object" ? o : {}), todo: true }, typeof o === "function" ? o : f);
  test.only = test;

  const before = (fn) => currentHooks().before.push(fn);
  const after = (fn) => currentHooks().after.push(fn);
  const beforeEach = (fn) => currentHooks().beforeEach.push(fn);
  const afterEach = (fn) => currentHooks().afterEach.push(fn);

  test.test = test;
  test.describe = suite;
  test.suite = suite;
  test.it = test;
  test.before = before;
  test.after = after;
  test.beforeEach = beforeEach;
  test.afterEach = afterEach;
  test.mock = mock;
  test.assert = assertStrict;

  return test;
})()
"#;
    vm.eval_script(script, "<node:test>")
}
