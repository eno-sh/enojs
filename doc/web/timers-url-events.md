# Timers, URL, Events, Encoding & Performance Globals

Eagerly (or lazily for `PerformanceObserver*`) installed on `globalThis`:

- **Timers & Microtasks**: `setTimeout`, `clearTimeout`, `setInterval`, `clearInterval`, `setImmediate`, `clearImmediate`, `queueMicrotask`.
- **URL**: `URL`, `URLSearchParams`.
- **Events & Cancellation**: `Event`, `EventTarget`, `CustomEvent`, `AbortController`, `AbortSignal`, `DOMException`.
- **Encoding & Cloning**: `TextEncoder`, `TextDecoder`, `atob`, `btoa`, `Buffer`, `structuredClone`.
- **`navigator`**: `{ userAgent: "Eno/1.0", language: "en-US", languages: ["en-US"], platform, hardwareConcurrency, storage }`.
- **`Error` stack trace helpers**: `Error.stackTraceLimit` (default `10`), `Error.captureStackTrace`, `Error.prepareStackTrace` (`CallSite`).
- **Performance**: `performance.now()`, `performance.timeOrigin`, plus lazy `PerformanceObserver`, `PerformanceEntry`, `PerformanceMark`, `PerformanceMeasure`, `PerformanceResourceTiming`, `PerformanceObserverEntryList`, `Performance`.
