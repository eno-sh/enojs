use eno_js::{JsValue, JsVm};

/// Installs and enriches `globalThis.performance` and Web Performance APIs (`PerformanceObserver`, etc.).
pub fn install_perf_globals(vm: &JsVm) -> Result<(), JsValue> {
    let script = r#"
(function (g) {
  if (g.__enoPerfInstalled && g.performance && typeof g.performance.markResourceTiming === "function") {
    return;
  }
  const basePerf = g.performance || {
    timeOrigin: Date.now(),
    now: () => Date.now(),
  };

  const entries = [];
  const marksMap = new Map();
  const observers = new Set();

  function makeEntry(name, entryType, startTime, duration, detail) {
    return { name, entryType, startTime, duration, detail };
  }

  function notifyObservers(entry) {
    for (const obs of observers) {
      if (obs._types.size === 0 || obs._types.has(entry.entryType)) {
        obs._records.push(entry);
        if (!obs._scheduled) {
          obs._scheduled = true;
          Promise.resolve().then(() => {
            obs._scheduled = false;
            const list = obs._records.splice(0);
            if (list.length > 0 && typeof obs._cb === "function") {
              obs._cb(
                {
                  getEntries: () => list.slice(),
                  getEntriesByName: (n, t) =>
                    list.filter((e) => e.name === n && (!t || e.entryType === t)),
                  getEntriesByType: (t) => list.filter((e) => e.entryType === t),
                },
                obs,
              );
            }
          });
        }
      }
    }
  }

  const targetPerf = g.performance && typeof g.performance === "object" ? g.performance : basePerf;
  const origNow = typeof targetPerf.now === "function" ? targetPerf.now.bind(targetPerf) : () => Date.now();
  if (typeof targetPerf.timeOrigin !== "number") {
    targetPerf.timeOrigin = Date.now();
  }
  targetPerf.mark = function mark(name, options = {}) {
    const startTime =
      options && typeof options.startTime === "number" ? options.startTime : origNow();
    const entry = makeEntry(String(name), "mark", startTime, 0, options && options.detail);
    marksMap.set(entry.name, entry);
    entries.push(entry);
    notifyObservers(entry);
    return entry;
  };
  targetPerf.measure = function measure(name, startOrOpts, endMark) {
    let startMark = startOrOpts;
    let end = endMark;
    let detail = undefined;
    if (startOrOpts && typeof startOrOpts === "object") {
      startMark = startOrOpts.start;
      end = startOrOpts.end;
      detail = startOrOpts.detail;
    }
    const startTime =
      typeof startMark === "number"
        ? startMark
        : typeof startMark === "string"
          ? (marksMap.get(startMark)?.startTime ?? 0)
          : 0;
    const endTime =
      typeof end === "number"
        ? end
        : typeof end === "string"
          ? (marksMap.get(end)?.startTime ?? origNow())
          : origNow();
    const entry = makeEntry(
      String(name),
      "measure",
      startTime,
      Math.max(0, endTime - startTime),
      detail,
    );
    entries.push(entry);
    notifyObservers(entry);
    return entry;
  };
  targetPerf.getEntries = function getEntries() {
    return entries.slice();
  };
  targetPerf.getEntriesByName = function getEntriesByName(name, type) {
    return entries.filter((e) => e.name === name && (!type || e.entryType === type));
  };
  targetPerf.getEntriesByType = function getEntriesByType(type) {
    return entries.filter((e) => e.entryType === type);
  };
  targetPerf.clearMarks = function clearMarks(name) {
    if (name === undefined) {
      marksMap.clear();
      for (let i = entries.length - 1; i >= 0; i--) {
        if (entries[i].entryType === "mark") entries.splice(i, 1);
      }
    } else {
      marksMap.delete(name);
      for (let i = entries.length - 1; i >= 0; i--) {
        if (entries[i].entryType === "mark" && entries[i].name === name) entries.splice(i, 1);
      }
    }
  };
  targetPerf.clearMeasures = function clearMeasures(name) {
    for (let i = entries.length - 1; i >= 0; i--) {
      if (entries[i].entryType === "measure" && (name === undefined || entries[i].name === name)) {
        entries.splice(i, 1);
      }
    }
  };
  targetPerf.markResourceTiming = function markResourceTiming(
    timingInfo,
    requestedUrl,
    initiatorType,
    _global,
    _cacheState,
    _bodyInfo,
    responseStatus,
  ) {
    const startTime = timingInfo && typeof timingInfo.startTime === "number" ? timingInfo.startTime : origNow();
    const endTime = timingInfo && typeof timingInfo.endTime === "number" ? timingInfo.endTime : origNow();
    const entry = {
      name: String(requestedUrl || ""),
      entryType: "resource",
      startTime,
      duration: Math.max(0, endTime - startTime),
      initiatorType: String(initiatorType || "fetch"),
      responseStatus: Number(responseStatus || 0),
    };
    entries.push(entry);
    notifyObservers(entry);
    return entry;
  };
  targetPerf.timerify = function timerify(fn) {
    return function (...args) {
      const t0 = origNow();
      try {
        return fn.apply(this, args);
      } finally {
        const t1 = origNow();
        const entry = makeEntry(fn.name || "<anonymous>", "function", t0, Math.max(0, t1 - t0));
        entries.push(entry);
        notifyObservers(entry);
      }
    };
  };
  targetPerf.eventLoopUtilization = function eventLoopUtilization() {
    return { idle: 0, active: origNow(), utilization: 1 };
  };
  targetPerf.nodeTiming = {
    name: "node",
    entryType: "node",
    startTime: 0,
    duration: origNow(),
    nodeStart: 0,
    v8Start: 0,
    bootstrapComplete: 1,
    environment: 0.5,
    loopStart: 1,
    loopExit: -1,
    idleTime: 0,
  };
  targetPerf.toJSON = function toJSON() {
    return {
      timeOrigin: targetPerf.timeOrigin,
      nodeTiming: targetPerf.nodeTiming,
    };
  };

  class PerformanceObserver {
    constructor(callback) {
      if (typeof callback !== "function") {
        throw new TypeError("PerformanceObserver callback must be a function");
      }
      this._cb = callback;
      this._types = new Set();
      this._records = [];
      this._scheduled = false;
    }
    observe(options = {}) {
      if (Array.isArray(options.entryTypes)) {
        for (const t of options.entryTypes) this._types.add(t);
      } else if (typeof options.type === "string") {
        this._types.add(options.type);
      }
      observers.add(this);
    }
    disconnect() {
      observers.delete(this);
      this._records = [];
    }
    takeRecords() {
      return this._records.splice(0);
    }
  }

  class PerformanceEntry {
    constructor(name, entryType, startTime, duration) {
      this.name = name;
      this.entryType = entryType;
      this.startTime = startTime;
      this.duration = duration;
    }
  }

  class Performance {
    get timeOrigin() { return targetPerf.timeOrigin; }
    now() { return targetPerf.now(); }
    mark(...args) { return targetPerf.mark(...args); }
    measure(...args) { return targetPerf.measure(...args); }
    getEntries() { return targetPerf.getEntries(); }
    getEntriesByName(...args) { return targetPerf.getEntriesByName(...args); }
    getEntriesByType(...args) { return targetPerf.getEntriesByType(...args); }
    clearMarks(...args) { return targetPerf.clearMarks(...args); }
    clearMeasures(...args) { return targetPerf.clearMeasures(...args); }
    markResourceTiming(...args) { return targetPerf.markResourceTiming(...args); }
    toJSON() { return targetPerf.toJSON(); }
  }

  class PerformanceObserverEntryList {
    constructor(entriesList = []) {
      this._entries = entriesList;
    }
    getEntries() { return this._entries.slice(); }
    getEntriesByName(n, t) { return this._entries.filter((e) => e.name === n && (!t || e.entryType === t)); }
    getEntriesByType(t) { return this._entries.filter((e) => e.entryType === t); }
  }

  g.performance = targetPerf;
  g.Performance = Performance;
  g.PerformanceEntry = PerformanceEntry;
  g.PerformanceMark = PerformanceEntry;
  g.PerformanceMeasure = PerformanceEntry;
  g.PerformanceResourceTiming = PerformanceEntry;
  g.PerformanceObserver = PerformanceObserver;
  g.PerformanceObserverEntryList = PerformanceObserverEntryList;
  g.__enoPerfInstalled = true;
})(globalThis)
"#;
    vm.eval_script(script, "<perf_globals>")?;
    Ok(())
}

pub fn register_perf_hooks(vm: &JsVm) -> Result<JsValue, JsValue> {
    install_perf_globals(vm)?;
    let script = r#"
(function (g) {
  function monitorEventLoopDelay(options = {}) {
    const res = (options && options.resolution) || 10;
    let enabled = false;
    return {
      enable() { enabled = true; return true; },
      disable() { enabled = false; return true; },
      reset() {},
      percentile() { return 0; },
      get min() { return 0; },
      get max() { return 0; },
      get mean() { return 0; },
      get stddev() { return 0; },
      get resolution() { return res; },
      get enabled() { return enabled; },
      percentiles: new Map(),
      exceeds: 0,
    };
  }

  return {
    performance: g.performance,
    Performance: g.Performance,
    PerformanceObserver: g.PerformanceObserver,
    PerformanceObserverEntryList: g.PerformanceObserverEntryList,
    PerformanceEntry: g.PerformanceEntry,
    PerformanceMark: g.PerformanceMark,
    PerformanceMeasure: g.PerformanceMeasure,
    PerformanceResourceTiming: g.PerformanceResourceTiming,
    monitorEventLoopDelay,
    constants: {
      NODE_PERFORMANCE_GC_MAJOR: 4,
      NODE_PERFORMANCE_GC_MINOR: 1,
      NODE_PERFORMANCE_GC_INCREMENTAL: 8,
      NODE_PERFORMANCE_GC_WEAKCB: 16,
    },
  };
})(globalThis)
"#;
    vm.eval_script(script, "<node:perf_hooks>")
}

pub fn register_diagnostics_channel(vm: &JsVm) -> Result<JsValue, JsValue> {
    let script = r#"
(function () {
  const channels = new Map();

  class Channel {
    constructor(name) {
      this.name = String(name);
      this._subs = [];
      this._stores = [];
    }
    get hasSubscribers() {
      return this._subs.length > 0 || this._stores.length > 0;
    }
    subscribe(fn) {
      if (typeof fn !== "function") throw new TypeError("subscriber must be a function");
      if (!this._subs.includes(fn)) this._subs.push(fn);
    }
    unsubscribe(fn) {
      const idx = this._subs.indexOf(fn);
      if (idx === -1) return false;
      this._subs.splice(idx, 1);
      return true;
    }
    publish(message) {
      for (const fn of this._subs.slice()) {
        fn(message, this.name);
      }
    }
    bindStore(store, transform) {
      this._stores.push({ store, transform });
    }
    unbindStore(store) {
      const idx = this._stores.findIndex((s) => s.store === store);
      if (idx === -1) return false;
      this._stores.splice(idx, 1);
      return true;
    }
    runStores(context, fn, thisArg, ...args) {
      let runFn = () => fn.apply(thisArg, args);
      for (const entry of this._stores) {
        const nextFn = runFn;
        const val = typeof entry.transform === "function" ? entry.transform(context) : context;
        runFn = () => entry.store.run(val, nextFn);
      }
      this.publish(context);
      return runFn();
    }
  }

  function channel(name) {
    const key = String(name);
    let ch = channels.get(key);
    if (!ch) {
      ch = new Channel(key);
      channels.set(key, ch);
    }
    return ch;
  }

  function hasSubscribers(name) {
    const ch = channels.get(String(name));
    return ch ? ch.hasSubscribers : false;
  }

  function subscribe(name, fn) {
    channel(name).subscribe(fn);
  }

  function unsubscribe(name, fn) {
    const ch = channels.get(String(name));
    return ch ? ch.unsubscribe(fn) : false;
  }

  class TracingChannel {
    constructor(nameOrChannels) {
      if (typeof nameOrChannels === "string") {
        this.start = channel(`tracing:${nameOrChannels}:start`);
        this.end = channel(`tracing:${nameOrChannels}:end`);
        this.asyncStart = channel(`tracing:${nameOrChannels}:asyncStart`);
        this.asyncEnd = channel(`tracing:${nameOrChannels}:asyncEnd`);
        this.error = channel(`tracing:${nameOrChannels}:error`);
      } else {
        Object.assign(this, nameOrChannels);
      }
    }
    get hasSubscribers() {
      return (
        this.start.hasSubscribers ||
        this.end.hasSubscribers ||
        this.asyncStart.hasSubscribers ||
        this.asyncEnd.hasSubscribers ||
        this.error.hasSubscribers
      );
    }
    subscribe(handlers) {
      if (handlers.start) this.start.subscribe(handlers.start);
      if (handlers.end) this.end.subscribe(handlers.end);
      if (handlers.asyncStart) this.asyncStart.subscribe(handlers.asyncStart);
      if (handlers.asyncEnd) this.asyncEnd.subscribe(handlers.asyncEnd);
      if (handlers.error) this.error.subscribe(handlers.error);
    }
    unsubscribe(handlers) {
      if (handlers.start) this.start.unsubscribe(handlers.start);
      if (handlers.end) this.end.unsubscribe(handlers.end);
      if (handlers.asyncStart) this.asyncStart.unsubscribe(handlers.asyncStart);
      if (handlers.asyncEnd) this.asyncEnd.unsubscribe(handlers.asyncEnd);
      if (handlers.error) this.error.unsubscribe(handlers.error);
    }
    traceSync(fn, context = {}, thisArg, ...args) {
      this.start.publish(context);
      try {
        const res = fn.apply(thisArg, args);
        context.result = res;
        this.end.publish(context);
        return res;
      } catch (err) {
        context.error = err;
        this.error.publish(context);
        throw err;
      }
    }
    tracePromise(fn, context = {}, thisArg, ...args) {
      this.start.publish(context);
      let promise;
      try {
        promise = Promise.resolve(fn.apply(thisArg, args));
      } catch (err) {
        context.error = err;
        this.error.publish(context);
        throw err;
      }
      this.end.publish(context);
      return promise.then(
        (res) => {
          context.result = res;
          this.asyncStart.publish(context);
          this.asyncEnd.publish(context);
          return res;
        },
        (err) => {
          context.error = err;
          this.error.publish(context);
          this.asyncEnd.publish(context);
          throw err;
        },
      );
    }
  }

  return {
    Channel,
    TracingChannel,
    channel,
    hasSubscribers,
    subscribe,
    unsubscribe,
    tracingChannel: (arg) => new TracingChannel(arg),
  };
})()
"#;
    vm.eval_script(script, "<node:diagnostics_channel>")
}

pub fn register_async_hooks(vm: &JsVm) -> Result<JsValue, JsValue> {
    let get_ctx_fn = vm.create_function("__enoGetAsyncCtx", 0, |vm, _, _| {
        Ok(vm.number(vm.async_context_id() as f64))
    })?;
    let set_ctx_fn = vm.create_function("__enoSetAsyncCtx", 1, |vm, _, args| {
        let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
        vm.set_async_context_id(id);
        Ok(vm.undefined())
    })?;

    let script = r#"
(function (__getCtx, __setCtx) {
  let nextAsyncId = 1;
  let currentId = 1;
  let triggerId = 0;

  let nextCtxId = 1;
  const ctxFrames = new Map();

  class AsyncLocalStorage {
    constructor() {
      this._enabled = true;
      this._gen = 1;
    }
    disable() {
      this._enabled = false;
      this._gen++;
    }
    getStore() {
      if (!this._enabled) return undefined;
      const frame = ctxFrames.get(__getCtx());
      if (!frame) return undefined;
      const entry = frame.get(this);
      if (!entry || entry.gen !== this._gen) return undefined;
      return entry.value;
    }
    enterWith(store) {
      this._enabled = true;
      const curId = __getCtx();
      const curFrame = ctxFrames.get(curId);
      const nextFrame = new Map(curFrame || undefined);
      nextFrame.set(this, { gen: this._gen, value: store });
      const newId = nextCtxId++;
      ctxFrames.set(newId, nextFrame);
      __setCtx(newId);
    }
    run(store, fn, ...args) {
      if (typeof fn !== "function") throw new TypeError("fn must be a function");
      this._enabled = true;
      const prevId = __getCtx();
      const prevFrame = ctxFrames.get(prevId);
      const nextFrame = new Map(prevFrame || undefined);
      nextFrame.set(this, { gen: this._gen, value: store });
      const newId = nextCtxId++;
      ctxFrames.set(newId, nextFrame);
      __setCtx(newId);
      try {
        return fn(...args);
      } finally {
        __setCtx(prevId);
      }
    }
    exit(fn, ...args) {
      if (typeof fn !== "function") throw new TypeError("fn must be a function");
      const prevId = __getCtx();
      const prevFrame = ctxFrames.get(prevId);
      if (!prevFrame || !prevFrame.has(this)) {
        return fn(...args);
      }
      const nextFrame = new Map(prevFrame);
      nextFrame.delete(this);
      let nextId = 0;
      if (nextFrame.size > 0) {
        nextId = nextCtxId++;
        ctxFrames.set(nextId, nextFrame);
      }
      __setCtx(nextId);
      try {
        return fn(...args);
      } finally {
        __setCtx(prevId);
      }
    }
    static bind(fn) {
      if (typeof fn !== "function") throw new TypeError("fn must be a function");
      const capturedId = __getCtx();
      return function (...args) {
        const prevId = __getCtx();
        __setCtx(capturedId);
        try {
          return fn.apply(this, args);
        } finally {
          __setCtx(prevId);
        }
      };
    }
    static snapshot() {
      return AsyncLocalStorage.bind((fn, ...args) => fn(...args));
    }
  }

  class AsyncResource {
    constructor(type, opts = {}) {
      this.type = String(type);
      this._asyncId = ++nextAsyncId;
      this._triggerId =
        typeof opts === "number" ? opts : (opts && opts.triggerAsyncId) || currentId;
      this._alsCtxId = __getCtx();
    }
    asyncId() {
      return this._asyncId;
    }
    triggerAsyncId() {
      return this._triggerId;
    }
    runInAsyncScope(fn, thisArg, ...args) {
      const prevCur = currentId;
      const prevTrig = triggerId;
      const prevCtx = __getCtx();
      currentId = this._asyncId;
      triggerId = this._triggerId;
      __setCtx(this._alsCtxId);
      try {
        return fn.apply(thisArg, args);
      } finally {
        currentId = prevCur;
        triggerId = prevTrig;
        __setCtx(prevCtx);
      }
    }
    bind(fn, thisArg) {
      const self = this;
      return function (...args) {
        return self.runInAsyncScope(fn, thisArg !== undefined ? thisArg : this, ...args);
      };
    }
    emitDestroy() {
      return this;
    }
    static bind(fn, type = "bound-anonymous-fn", thisArg) {
      return new AsyncResource(type).bind(fn, thisArg);
    }
  }

  return {
    AsyncLocalStorage,
    AsyncResource,
    executionAsyncId: () => currentId,
    triggerAsyncId: () => triggerId,
    executionAsyncResource: () => ({}),
    createHook: (_callbacks) => ({
      enable() { return this; },
      disable() { return this; },
    }),
  };
})
"#;
    let factory = vm.eval_script(script, "<node:async_hooks>")?;
    vm.call(factory, vm.undefined(), &[get_ctx_fn, set_ctx_fn])
}
