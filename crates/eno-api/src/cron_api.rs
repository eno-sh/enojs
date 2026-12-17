use chrono::{DateTime, FixedOffset, Local, SecondsFormat, TimeZone, Utc};
use cron::Schedule;
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsRoot, JsValue, JsVm};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::str::FromStr;
use std::time::Duration;
use tokio::sync::oneshot;

fn normalize_cron_expr(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "@yearly" | "@annually" => "0 0 0 1 1 *".to_string(),
        "@monthly" => "0 0 0 1 * *".to_string(),
        "@weekly" => "0 0 0 * * 0".to_string(),
        "@daily" | "@midnight" => "0 0 0 * * *".to_string(),
        "@hourly" => "0 0 * * * *".to_string(),
        "@minutely" => "0 * * * * *".to_string(),
        "@secondly" => "* * * * * *".to_string(),
        _ => {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.len() == 5 {
                format!("0 {}", parts.join(" "))
            } else {
                parts.join(" ")
            }
        }
    }
}

fn parse_cron_schedule(raw: &str) -> Result<(Schedule, String), String> {
    let normalized = normalize_cron_expr(raw);
    let schedule = Schedule::from_str(&normalized)
        .map_err(|e| format!("Invalid cron expression '{raw}': {e}"))?;
    Ok((schedule, normalized))
}

#[derive(Clone, Copy)]
enum CronZone {
    Utc,
    Local,
    Offset(FixedOffset),
}

fn parse_cron_zone(tz_opt: Option<&str>) -> Result<CronZone, String> {
    let Some(raw) = tz_opt.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(CronZone::Utc);
    };
    if raw.eq_ignore_ascii_case("utc") || raw.eq_ignore_ascii_case("z") || raw.eq_ignore_ascii_case("gmt") {
        return Ok(CronZone::Utc);
    }
    if raw.eq_ignore_ascii_case("local") {
        return Ok(CronZone::Local);
    }
    if let Ok(off) = FixedOffset::from_str(raw) {
        return Ok(CronZone::Offset(off));
    }
    Err(format!(
        "Unsupported cron timezone '{raw}' (expected 'UTC', 'local', or fixed offset like '+05:30')"
    ))
}

fn datetime_from_ms(ms: i64) -> Result<DateTime<Utc>, String> {
    DateTime::from_timestamp_millis(ms)
        .ok_or_else(|| format!("Timestamp out of range: {ms}"))
}

fn next_runs_ms(schedule: &Schedule, zone: CronZone, from_utc: DateTime<Utc>, count: usize) -> Vec<(i64, String)> {
    let cap = count.min(1000);
    match zone {
        CronZone::Utc => schedule
            .after(&from_utc)
            .take(cap)
            .map(|dt| (dt.timestamp_millis(), dt.to_rfc3339_opts(SecondsFormat::Millis, true)))
            .collect(),
        CronZone::Local => {
            let local_from = from_utc.with_timezone(&Local);
            schedule
                .after(&local_from)
                .take(cap)
                .map(|dt| (dt.timestamp_millis(), dt.to_rfc3339_opts(SecondsFormat::Millis, true)))
                .collect()
        }
        CronZone::Offset(off) => {
            let off_from = from_utc.with_timezone(&off);
            schedule
                .after(&off_from)
                .take(cap)
                .map(|dt| (dt.timestamp_millis(), dt.to_rfc3339_opts(SecondsFormat::Millis, true)))
                .collect()
        }
    }
}

fn prev_runs_ms(schedule: &Schedule, zone: CronZone, before_utc: DateTime<Utc>, count: usize) -> Vec<(i64, String)> {
    let cap = count.min(1000);
    match zone {
        CronZone::Utc => schedule
            .after(&before_utc)
            .rev()
            .take(cap)
            .map(|dt| (dt.timestamp_millis(), dt.to_rfc3339_opts(SecondsFormat::Millis, true)))
            .collect(),
        CronZone::Local => {
            let local_from = before_utc.with_timezone(&Local);
            schedule
                .after(&local_from)
                .rev()
                .take(cap)
                .map(|dt| (dt.timestamp_millis(), dt.to_rfc3339_opts(SecondsFormat::Millis, true)))
                .collect()
        }
        CronZone::Offset(off) => {
            let off_from = before_utc.with_timezone(&off);
            schedule
                .after(&off_from)
                .rev()
                .take(cap)
                .map(|dt| (dt.timestamp_millis(), dt.to_rfc3339_opts(SecondsFormat::Millis, true)))
                .collect()
        }
    }
}

fn parse_from_arg(vm: &JsVm, val: JsValue) -> Result<DateTime<Utc>, String> {
    if val.is_undefined() || val.is_null() {
        return Ok(Utc::now());
    }
    if let Some(n) = val.as_f64() {
        return datetime_from_ms(n as i64);
    }
    if val.is_object_like() {
        if let Ok(get_time) = vm.get(val, "getTime") {
            if get_time.is_function() {
                if let Ok(ms_val) = vm.call(get_time, val, &[]) {
                    if let Some(ms) = ms_val.as_f64() {
                        return datetime_from_ms(ms as i64);
                    }
                }
            }
        }
    }
    let s = vm.to_utf8(val).map_err(|e| vm.format_error(e))?;
    DateTime::parse_from_rfc3339(&s)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| format!("Invalid ISO date '{s}': {e}"))
}

fn build_parsed_schedule_obj(
    vm: &JsVm,
    raw_expr: &str,
    normalized: &str,
    schedule: Schedule,
    zone: CronZone,
) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    vm.set_str(obj, "expression", raw_expr)?;
    vm.set_str(obj, "normalized", normalized)?;

    let s_next = schedule.clone();
    vm.set_method(obj, "next", 0, move |vm, _, args| {
        let count = args
            .first()
            .filter(|v| !v.is_undefined())
            .and_then(|v| v.as_f64())
            .map(|n| n.max(1.0) as usize);
        let from = match args.get(1).copied() {
            Some(v) => parse_from_arg(vm, v).map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?,
            None => Utc::now(),
        };
        if let Some(c) = count {
            let items = next_runs_ms(&s_next, zone, from, c)
                .into_iter()
                .map(|(_, iso)| vm.string(&iso))
                .collect::<Vec<_>>();
            Ok(vm.create_array(&items))
        } else {
            match next_runs_ms(&s_next, zone, from, 1).into_iter().next() {
                Some((_, iso)) => Ok(vm.string(&iso)),
                None => Ok(vm.null()),
            }
        }
    })?;

    let s_prev = schedule.clone();
    vm.set_method(obj, "prev", 0, move |vm, _, args| {
        let count = args
            .first()
            .filter(|v| !v.is_undefined())
            .and_then(|v| v.as_f64())
            .map(|n| n.max(1.0) as usize);
        let before = match args.get(1).copied() {
            Some(v) => parse_from_arg(vm, v).map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?,
            None => Utc::now(),
        };
        if let Some(c) = count {
            let items = prev_runs_ms(&s_prev, zone, before, c)
                .into_iter()
                .map(|(_, iso)| vm.string(&iso))
                .collect::<Vec<_>>();
            Ok(vm.create_array(&items))
        } else {
            match prev_runs_ms(&s_prev, zone, before, 1).into_iter().next() {
                Some((_, iso)) => Ok(vm.string(&iso)),
                None => Ok(vm.null()),
            }
        }
    })?;

    let s_matches = schedule;
    vm.set_method(obj, "matches", 1, move |vm, _, args| {
        let dt_utc = parse_from_arg(vm, args.first().copied().unwrap_or_else(JsValue::undefined))
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
        let ok = match zone {
            CronZone::Utc => s_matches.includes(dt_utc),
            CronZone::Local => s_matches.includes(dt_utc.with_timezone(&Local)),
            CronZone::Offset(off) => s_matches.includes(dt_utc.with_timezone(&off)),
        };
        Ok(vm.bool(ok))
    })?;

    Ok(obj)
}

struct JobState {
    id: u64,
    name: String,
    expression: String,
    normalized: String,
    running: bool,
    paused: bool,
    run_count: u64,
    last_run: Option<String>,
    next_run: Option<String>,
    stop_tx: Option<oneshot::Sender<()>>,
    handle_id: Option<u64>,
}

fn job_status_to_js(vm: &JsVm, st: &JobState) -> Result<JsValue, JsValue> {
    let o = vm.create_object();
    vm.set(o, "id", vm.number(st.id as f64))?;
    vm.set_str(o, "name", &st.name)?;
    vm.set_str(o, "expression", &st.expression)?;
    vm.set_str(o, "normalized", &st.normalized)?;
    vm.set(o, "running", vm.bool(st.running))?;
    vm.set(o, "paused", vm.bool(st.paused))?;
    vm.set(o, "runCount", vm.number(st.run_count as f64))?;
    vm.set(
        o,
        "lastRun",
        st.last_run
            .as_deref()
            .map_or_else(|| vm.null(), |s| vm.string(s)),
    )?;
    vm.set(
        o,
        "nextRun",
        st.next_run
            .as_deref()
            .map_or_else(|| vm.null(), |s| vm.string(s)),
    )?;
    Ok(o)
}

fn spawn_cron_loop(
    vm: JsVm,
    host: Rc<dyn eno_ext::RuntimeHost>,
    registry: Rc<RefCell<HashMap<u64, Rc<RefCell<JobState>>>>>,
    job_id: u64,
    schedule: Schedule,
    zone: CronZone,
    callback: JsRoot,
    on_error: Option<JsRoot>,
    max_runs: Option<u64>,
    keep_alive: bool,
    job_state: Rc<RefCell<JobState>>,
) {
    let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
    let h_id = host.alloc_handle(keep_alive);
    {
        let mut st = job_state.borrow_mut();
        st.running = true;
        st.stop_tx = Some(stop_tx);
        st.handle_id = Some(h_id);
    }

    let host_async = host.clone();
    host.spawn_local(Box::pin(async move {
        let mut anchor_utc = Utc::now();
        loop {
            let next_opt = next_runs_ms(&schedule, zone, anchor_utc, 1).into_iter().next();
            let Some((next_ms, next_iso)) = next_opt else {
                break;
            };
            {
                let mut st = job_state.borrow_mut();
                st.next_run = Some(next_iso.clone());
            }

            let now_ms = Utc::now().timestamp_millis();
            let delay_ms = (next_ms - now_ms).max(1) as u64;

            tokio::select! {
                biased;
                _ = &mut stop_rx => {
                    break;
                }
                _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => {}
            }

            anchor_utc = Utc::now();
            let (should_stop, is_paused) = {
                let st = job_state.borrow();
                (!st.running, st.paused)
            };
            if should_stop {
                break;
            }
            if is_paused {
                continue;
            }

            let fire_iso = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
            let run_idx = {
                let mut st = job_state.borrow_mut();
                st.run_count += 1;
                st.last_run = Some(fire_iso.clone());
                st.run_count
            };

            let ctx = vm.create_object();
            let _ = vm.set_str(ctx, "name", &job_state.borrow().name);
            let _ = vm.set_str(ctx, "expression", &job_state.borrow().expression);
            let _ = vm.set_str(ctx, "scheduledAt", &next_iso);
            let _ = vm.set_str(ctx, "firedAt", &fire_iso);
            let _ = vm.set(ctx, "runCount", vm.number(run_idx as f64));

            if let Err(err) = vm.call(callback.value(), vm.undefined(), &[ctx]) {
                if let Some(ref on_err) = on_error {
                    let _ = vm.call(on_err.value(), vm.undefined(), &[err]);
                }
            }
            vm.drain_microtasks();

            if max_runs.is_some_and(|m| run_idx >= m) {
                break;
            }
        }

        let taken_handle = {
            let mut st = job_state.borrow_mut();
            st.running = false;
            st.stop_tx = None;
            st.next_run = None;
            st.handle_id.take()
        };
        if let Some(id) = taken_handle {
            host_async.release_handle(id);
        }
        registry.borrow_mut().remove(&job_id);
    }));
}

pub fn register_eno_cron(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    let jobs: Rc<RefCell<HashMap<u64, Rc<RefCell<JobState>>>>> = Rc::new(RefCell::new(HashMap::new()));
    let next_job_id: Rc<RefCell<u64>> = Rc::new(RefCell::new(1));

    // validate(expr) -> { valid, normalized?, error? }
    vm.set_method(obj, "validate", 1, |vm, _, args| {
        let raw = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let out = vm.create_object();
        match parse_cron_schedule(&raw) {
            Ok((_, norm)) => {
                vm.set(out, "valid", vm.bool(true))?;
                vm.set_str(out, "normalized", &norm)?;
            }
            Err(err) => {
                vm.set(out, "valid", vm.bool(false))?;
                vm.set_str(out, "error", &err)?;
            }
        }
        Ok(out)
    })?;

    // parse(expr, opts?) -> CronSchedule
    vm.set_method(obj, "parse", 1, |vm, _, args| {
        let raw = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let tz_opt = opts
            .is_object_like()
            .then(|| vm.get(opts, "timezone").ok().filter(|v| !v.is_nullish()))
            .flatten()
            .and_then(|v| vm.to_utf8(v).ok());
        let zone = parse_cron_zone(tz_opt.as_deref())
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
        let (schedule, normalized) = parse_cron_schedule(&raw)
            .map_err(|e| vm.create_error(ErrorKind::SyntaxError, &e, None))?;
        build_parsed_schedule_obj(vm, &raw, &normalized, schedule, zone)
    })?;

    // next(expr, countOrOpts?, from?) -> ISO string | ISO[]
    vm.set_method(obj, "next", 1, |vm, _, args| {
        let raw = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let second = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let mut count: Option<usize> = second.as_f64().map(|n| n.max(1.0) as usize);
        let mut from_val = args.get(2).copied().unwrap_or_else(JsValue::undefined);
        let mut tz_opt: Option<String> = None;

        if second.is_object_like() {
            if let Ok(c) = vm.get(second, "count") {
                if let Some(n) = c.as_f64() {
                    count = Some(n.max(1.0) as usize);
                }
            }
            if let Ok(tz) = vm.get(second, "timezone") {
                if !tz.is_nullish() {
                    tz_opt = vm.to_utf8(tz).ok();
                }
            }
            if from_val.is_undefined() {
                if let Ok(f) = vm.get(second, "from") {
                    from_val = f;
                }
            }
        }
        let zone = parse_cron_zone(tz_opt.as_deref())
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
        let (schedule, _) = parse_cron_schedule(&raw)
            .map_err(|e| vm.create_error(ErrorKind::SyntaxError, &e, None))?;
        let from_dt = parse_from_arg(vm, from_val)
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;

        if let Some(c) = count {
            let items: Vec<JsValue> = next_runs_ms(&schedule, zone, from_dt, c)
                .into_iter()
                .map(|(_, iso)| vm.string(&iso))
                .collect();
            Ok(vm.create_array(&items))
        } else {
            match next_runs_ms(&schedule, zone, from_dt, 1).into_iter().next() {
                Some((_, iso)) => Ok(vm.string(&iso)),
                None => Ok(vm.null()),
            }
        }
    })?;

    // schedule([name], expr, callback, opts?) -> CronJob
    let jobs_sched = jobs.clone();
    let id_sched = next_job_id;
    vm.set_method(obj, "schedule", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        if args.len() < 2 {
            return vm.throw_type_error("cron.schedule requires (expr, callback) or (name, expr, callback)");
        }

        let (name_opt, expr_idx, cb_idx, opts_idx) = if args
            .get(2)
            .is_some_and(|v| v.is_function())
        {
            (Some(vm.to_utf8(args[0])?), 1usize, 2usize, 3usize)
        } else {
            (None, 0usize, 1usize, 2usize)
        };

        let raw_expr = vm.to_utf8(args[expr_idx])?;
        let cb = args[cb_idx];
        if !cb.is_function() {
            return vm.throw_type_error("cron.schedule expects a callback function");
        }
        let opts = args.get(opts_idx).copied().unwrap_or_else(JsValue::undefined);

        let tz_opt = opts
            .is_object_like()
            .then(|| vm.get(opts, "timezone").ok().filter(|v| !v.is_nullish()))
            .flatten()
            .and_then(|v| vm.to_utf8(v).ok());
        let max_runs = opts
            .is_object_like()
            .then(|| vm.get(opts, "maxRuns").ok().and_then(|v| v.as_f64()))
            .flatten()
            .map(|n| n.max(1.0) as u64);
        let immediate = opts
            .is_object_like()
            .then(|| vm.get(opts, "immediate").ok().is_some_and(|v| v.to_bool()))
            .unwrap_or(false);
        let keep_alive = opts
            .is_object_like()
            .then(|| {
                vm.get(opts, "unref")
                    .ok()
                    .filter(|v| !v.is_undefined())
                    .map(|v| !v.to_bool())
            })
            .flatten()
            .unwrap_or(true);
        let on_error = opts
            .is_object_like()
            .then(|| vm.get(opts, "onError").ok().filter(|v| v.is_function()))
            .flatten()
            .map(|v| v.root());

        let zone = parse_cron_zone(tz_opt.as_deref())
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
        let (schedule, normalized) = parse_cron_schedule(&raw_expr)
            .map_err(|e| vm.create_error(ErrorKind::SyntaxError, &e, None))?;

        let job_id = {
            let mut n = id_sched.borrow_mut();
            let id = *n;
            *n += 1;
            id
        };
        let job_name = name_opt.unwrap_or_else(|| format!("cron-{job_id}"));
        let initial_next = next_runs_ms(&schedule, zone, Utc::now(), 1)
            .into_iter()
            .next()
            .map(|(_, iso)| iso);

        let state = Rc::new(RefCell::new(JobState {
            id: job_id,
            name: job_name.clone(),
            expression: raw_expr.clone(),
            normalized: normalized.clone(),
            running: false,
            paused: false,
            run_count: 0,
            last_run: None,
            next_run: initial_next,
            stop_tx: None,
            handle_id: None,
        }));
        jobs_sched.borrow_mut().insert(job_id, state.clone());

        let cb_root = cb.root();
        if immediate {
            let ctx = vm.create_object();
            vm.set_str(ctx, "name", &job_name)?;
            vm.set_str(ctx, "expression", &raw_expr)?;
            vm.set_str(ctx, "firedAt", &Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true))?;
            vm.set(ctx, "runCount", vm.number(0.0))?;
            let _ = vm.call(cb_root.value(), vm.undefined(), &[ctx]);
        }

        spawn_cron_loop(
            vm.clone(),
            host.clone(),
            jobs_sched.clone(),
            job_id,
            schedule.clone(),
            zone,
            cb_root.clone(),
            on_error.clone(),
            max_runs,
            keep_alive,
            state.clone(),
        );

        let job_obj = vm.create_object();
        vm.set(job_obj, "id", vm.number(job_id as f64))?;
        vm.set_str(job_obj, "name", &job_name)?;
        vm.set_str(job_obj, "expression", &raw_expr)?;

        let st_status = state.clone();
        vm.set_method(job_obj, "status", 0, move |vm, _, _| {
            job_status_to_js(vm, &st_status.borrow())
        })?;

        let st_pause = state.clone();
        vm.set_method(job_obj, "pause", 0, move |vm, _, _| {
            st_pause.borrow_mut().paused = true;
            Ok(vm.undefined())
        })?;

        let st_resume = state.clone();
        vm.set_method(job_obj, "resume", 0, move |vm, _, _| {
            st_resume.borrow_mut().paused = false;
            Ok(vm.undefined())
        })?;

        let st_trigger = state.clone();
        let cb_trig = cb_root;
        vm.set_method(job_obj, "trigger", 0, move |vm, _, _| {
            let now_iso = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
            let run_idx = {
                let mut st = st_trigger.borrow_mut();
                st.run_count += 1;
                st.last_run = Some(now_iso.clone());
                st.run_count
            };
            let ctx = vm.create_object();
            vm.set_str(ctx, "name", &st_trigger.borrow().name)?;
            vm.set_str(ctx, "expression", &st_trigger.borrow().expression)?;
            vm.set_str(ctx, "firedAt", &now_iso)?;
            vm.set(ctx, "runCount", vm.number(run_idx as f64))?;
            vm.call(cb_trig.value(), vm.undefined(), &[ctx])
        })?;

        let st_stop = state.clone();
        let reg_stop = jobs_sched.clone();
        vm.set_method(job_obj, "stop", 0, move |vm, _, _| {
            let (tx, h_id) = {
                let mut st = st_stop.borrow_mut();
                st.running = false;
                st.next_run = None;
                (st.stop_tx.take(), st.handle_id.take())
            };
            if let Some(stop) = tx {
                let _ = stop.send(());
            }
            if let (Some(id), Some(h)) = (h_id, runtime_host(vm)) {
                h.release_handle(id);
            }
            reg_stop.borrow_mut().remove(&job_id);
            Ok(vm.undefined())
        })?;

        let st_unref = state.clone();
        vm.set_method(job_obj, "unref", 0, move |vm, this, _| {
            if let (Some(id), Some(h)) = (st_unref.borrow().handle_id, runtime_host(vm)) {
                h.release_handle(id);
                st_unref.borrow_mut().handle_id = None;
            }
            Ok(this)
        })?;

        let st_ref = state;
        vm.set_method(job_obj, "ref", 0, move |vm, this, _| {
            let has_id = st_ref.borrow().handle_id.is_some();
            if !has_id && st_ref.borrow().running {
                if let Some(h) = runtime_host(vm) {
                    let id = h.alloc_handle(true);
                    st_ref.borrow_mut().handle_id = Some(id);
                }
            }
            Ok(this)
        })?;

        let _ = Utc.timestamp_millis_opt(0);
        Ok(job_obj)
    })?;

    // list() -> CronJobStatus[]
    let jobs_list = jobs.clone();
    vm.set_method(obj, "list", 0, move |vm, _, _| {
        let mut arr = Vec::new();
        for st in jobs_list.borrow().values() {
            arr.push(job_status_to_js(vm, &st.borrow())?);
        }
        Ok(vm.create_array(&arr))
    })?;

    // stopAll() -> number stopped
    let jobs_all = jobs;
    vm.set_method(obj, "stopAll", 0, move |vm, _, _| {
        let mut drained = Vec::new();
        {
            let mut map = jobs_all.borrow_mut();
            for (_, v) in map.drain() {
                drained.push(v);
            }
        }
        let count = drained.len();
        let host = runtime_host(vm);
        for st_rc in drained {
            let (tx, h_id) = {
                let mut st = st_rc.borrow_mut();
                st.running = false;
                st.next_run = None;
                (st.stop_tx.take(), st.handle_id.take())
            };
            if let Some(stop) = tx {
                let _ = stop.send(());
            }
            if let (Some(id), Some(h)) = (h_id, &host) {
                h.release_handle(id);
            }
        }
        Ok(vm.number(count as f64))
    })?;

    Ok(obj)
}
