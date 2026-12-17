# `eno:cron`

Cron expression parser and recurring job scheduler (`crates/eno-api/src/cron_api.rs`). Supports 5-field (auto-prepends `"0 "` seconds), 6/7-field expressions, and aliases (`@yearly`, `@annually`, `@monthly`, `@weekly`, `@daily`, `@midnight`, `@hourly`, `@minutely`, `@secondly`), with `"UTC"`/`"Z"`/`"GMT"`, `"local"`, or fixed offset timezones (`"+05:30"`).

```ts
import { validate, parse, next, schedule, list, stopAll } from "eno:cron";
```

---

## Functions

| Function | Signature | Description |
|---|---|---|
| `validate(expr)` | `(expr: string) => { valid: true, normalized } \| { valid: false, error }` | Validates and normalizes cron syntax. |
| `parse(expr, opts?)` | `(expr, { timezone? }) => CronSchedule` | Returns `{ expression, normalized, next(count?, from?), prev(count?, before?), matches(date) }`. |
| `next(expr, countOrOpts?, from?)` | `(expr, n \| { count?, timezone?, from? }, from?) => string \| null \| string[]` | Computes next RFC 3339 trigger timestamp(s). |
| `schedule(exprOrName, exprOrCb, cbOrOpts?, opts?)` | `([name,] expr, cb, opts?) => CronJob` | Starts recurring job (`opts`: `{ timezone?, maxRuns?, immediate?, unref?, onError? }`). Callback receives `{ name, expression, scheduledAt?, firedAt, runCount }`. |
| `list()` | `() => CronJobStatus[]` | Lists `{ id, name, expression, normalized, running, paused, runCount, lastRun, nextRun }`. |
| `stopAll()` | `() => number` | Stops all scheduled jobs and returns count stopped. |

### `CronJob` Object
- Properties: `id: number`, `name: string`, `expression: string`
- Methods: `status()`, `pause()`, `resume()`, `trigger()`, `stop()`, `unref()`, `ref()`

```ts
console.log(next("*/5 * * * *"));
const job = schedule("heartbeat", "0 */10 * * * *", (ctx) => {
  console.log("Fired #", ctx.runCount, ctx.firedAt);
});
job.stop();
```
