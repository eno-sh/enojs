use eno_js::{ErrorKind, JsRoot, JsValue, JsVm, ValueKind};
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;
use std::rc::Rc;

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;

const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;

const SQLITE_INTEGER: c_int = 1;
const SQLITE_FLOAT: c_int = 2;
const SQLITE_TEXT: c_int = 3;
const SQLITE_BLOB: c_int = 4;
const SQLITE_NULL: c_int = 5;

const SQLITE_TRANSIENT: isize = -1;

#[repr(C)]
struct Sqlite3Db {
    _private: [u8; 0],
}

#[repr(C)]
struct Sqlite3Stmt {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn sqlite3_open_v2(
        filename: *const c_char,
        pp_db: *mut *mut Sqlite3Db,
        flags: c_int,
        z_vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close_v2(db: *mut Sqlite3Db) -> c_int;
    fn sqlite3_busy_timeout(db: *mut Sqlite3Db, ms: c_int) -> c_int;
    fn sqlite3_exec(
        db: *mut Sqlite3Db,
        sql: *const c_char,
        callback: *const c_void,
        arg: *mut c_void,
        errmsg: *mut *mut c_char,
    ) -> c_int;
    fn sqlite3_free(ptr: *mut c_void);
    fn sqlite3_errmsg(db: *mut Sqlite3Db) -> *const c_char;
    fn sqlite3_changes(db: *mut Sqlite3Db) -> c_int;
    fn sqlite3_last_insert_rowid(db: *mut Sqlite3Db) -> i64;
    fn sqlite3_get_autocommit(db: *mut Sqlite3Db) -> c_int;
    fn sqlite3_prepare_v2(
        db: *mut Sqlite3Db,
        z_sql: *const c_char,
        n_byte: c_int,
        pp_stmt: *mut *mut Sqlite3Stmt,
        pz_tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(p_stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_reset(p_stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_clear_bindings(p_stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_finalize(p_stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_sql(p_stmt: *mut Sqlite3Stmt) -> *const c_char;
    fn sqlite3_expanded_sql(p_stmt: *mut Sqlite3Stmt) -> *mut c_char;
    fn sqlite3_column_count(p_stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_column_name(p_stmt: *mut Sqlite3Stmt, n: c_int) -> *const c_char;
    fn sqlite3_column_type(p_stmt: *mut Sqlite3Stmt, col: c_int) -> c_int;
    fn sqlite3_column_int64(p_stmt: *mut Sqlite3Stmt, col: c_int) -> i64;
    fn sqlite3_column_double(p_stmt: *mut Sqlite3Stmt, col: c_int) -> f64;
    fn sqlite3_column_text(p_stmt: *mut Sqlite3Stmt, col: c_int) -> *const u8;
    fn sqlite3_column_blob(p_stmt: *mut Sqlite3Stmt, col: c_int) -> *const u8;
    fn sqlite3_column_bytes(p_stmt: *mut Sqlite3Stmt, col: c_int) -> c_int;
    fn sqlite3_bind_parameter_count(p_stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_bind_parameter_name(p_stmt: *mut Sqlite3Stmt, idx: c_int) -> *const c_char;
    fn sqlite3_bind_null(p_stmt: *mut Sqlite3Stmt, idx: c_int) -> c_int;
    fn sqlite3_bind_int64(p_stmt: *mut Sqlite3Stmt, idx: c_int, val: i64) -> c_int;
    fn sqlite3_bind_double(p_stmt: *mut Sqlite3Stmt, idx: c_int, val: f64) -> c_int;
    fn sqlite3_bind_text(
        p_stmt: *mut Sqlite3Stmt,
        idx: c_int,
        val: *const c_char,
        n: c_int,
        destructor: isize,
    ) -> c_int;
    fn sqlite3_bind_blob(
        p_stmt: *mut Sqlite3Stmt,
        idx: c_int,
        val: *const c_void,
        n: c_int,
        destructor: isize,
    ) -> c_int;
    fn sqlite3_libversion() -> *const c_char;
}

struct DbInner {
    ptr: *mut Sqlite3Db,
    location: String,
    read_only: bool,
    enable_fks: bool,
    read_bigints: bool,
}

impl DbInner {
    fn open(&mut self) -> Result<(), String> {
        if !self.ptr.is_null() {
            return Ok(());
        }
        let c_path = CString::new(self.location.as_str())
            .map_err(|_| "Invalid NUL byte in sqlite database path".to_string())?;
        let flags = if self.read_only {
            SQLITE_OPEN_READONLY
        } else {
            SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE
        };
        let mut db_ptr: *mut Sqlite3Db = ptr::null_mut();
        let rc = unsafe { sqlite3_open_v2(c_path.as_ptr(), &mut db_ptr, flags, ptr::null()) };
        if rc != SQLITE_OK {
            let msg = if !db_ptr.is_null() {
                let s = unsafe { CStr::from_ptr(sqlite3_errmsg(db_ptr)) }
                    .to_string_lossy()
                    .into_owned();
                unsafe { sqlite3_close_v2(db_ptr) };
                s
            } else {
                format!("sqlite3_open_v2 failed with code {rc}")
            };
            return Err(msg);
        }
        self.ptr = db_ptr;
        if self.enable_fks && !self.read_only {
            let pragma = CString::new("PRAGMA foreign_keys = ON;").unwrap();
            let mut errmsg: *mut c_char = ptr::null_mut();
            let _ = unsafe {
                sqlite3_exec(db_ptr, pragma.as_ptr(), ptr::null(), ptr::null_mut(), &mut errmsg)
            };
            if !errmsg.is_null() {
                unsafe { sqlite3_free(errmsg.cast()) };
            }
        }
        Ok(())
    }

    fn close(&mut self) {
        if !self.ptr.is_null() {
            unsafe { sqlite3_close_v2(self.ptr) };
            self.ptr = ptr::null_mut();
        }
    }

    fn last_error(&self) -> String {
        if self.ptr.is_null() {
            return "Database is not open".to_string();
        }
        unsafe { CStr::from_ptr(sqlite3_errmsg(self.ptr)) }
            .to_string_lossy()
            .into_owned()
    }
}

impl Drop for DbInner {
    fn drop(&mut self) {
        self.close();
    }
}

struct StmtInner {
    db: Rc<RefCell<DbInner>>,
    stmt: *mut Sqlite3Stmt,
    source_sql: String,
    read_bigints: bool,
    allow_bare_named: bool,
    allow_unknown_named: bool,
    return_arrays: bool,
}

impl Drop for StmtInner {
    fn drop(&mut self) {
        if !self.stmt.is_null() {
            unsafe { sqlite3_finalize(self.stmt) };
            self.stmt = ptr::null_mut();
        }
    }
}

fn bind_value(
    vm: &JsVm,
    stmt: *mut Sqlite3Stmt,
    idx: c_int,
    val: JsValue,
) -> Result<c_int, JsValue> {
    if val.is_null() || val.is_undefined() {
        return Ok(unsafe { sqlite3_bind_null(stmt, idx) });
    }
    if val.kind() == ValueKind::Int32 {
        let i = i64::from(val.as_i32().unwrap_or(0));
        return Ok(unsafe { sqlite3_bind_int64(stmt, idx, i) });
    }
    if val.is_number() {
        let f = val.as_f64().unwrap_or(0.0);
        if f.fract() == 0.0 && f >= (i64::MIN as f64) && f <= (i64::MAX as f64) {
            return Ok(unsafe { sqlite3_bind_int64(stmt, idx, f as i64) });
        }
        return Ok(unsafe { sqlite3_bind_double(stmt, idx, f) });
    }
    if val.kind() == ValueKind::BigInt {
        let s = vm.to_utf8(val)?;
        if let Ok(i) = s.trim_end_matches('n').parse::<i64>() {
            return Ok(unsafe { sqlite3_bind_int64(stmt, idx, i) });
        }
        return vm.throw_range_error("BigInt value exceeds 64-bit signed integer range");
    }
    if val.kind() == ValueKind::Boolean {
        let i = i64::from(i32::from(val.to_bool()));
        return Ok(unsafe { sqlite3_bind_int64(stmt, idx, i) });
    }
    if let Some(bytes) = vm.extract_bytes(val) {
        let ptr = if bytes.is_empty() {
            ptr::null()
        } else {
            bytes.as_ptr().cast()
        };
        return Ok(unsafe {
            sqlite3_bind_blob(stmt, idx, ptr, bytes.len() as c_int, SQLITE_TRANSIENT)
        });
    }
    if val.kind() == ValueKind::String {
        let s = val.as_string().unwrap_or_default();
        return Ok(unsafe {
            sqlite3_bind_text(
                stmt,
                idx,
                s.as_ptr().cast(),
                s.len() as c_int,
                SQLITE_TRANSIENT,
            )
        });
    }
    vm.throw_type_error("Provided value cannot be bound to SQLite parameter")
}

fn bind_params(vm: &JsVm, st: &StmtInner, args: &[JsValue]) -> Result<(), JsValue> {
    let stmt = st.stmt;
    unsafe {
        sqlite3_reset(stmt);
        sqlite3_clear_bindings(stmt);
    }

    let param_count = unsafe { sqlite3_bind_parameter_count(stmt) };
    if param_count == 0 {
        return Ok(());
    }

    let mut pos_idx = 0usize;
    let named_obj = args
        .first()
        .copied()
        .filter(|v| v.is_object_like() && vm.extract_bytes(*v).is_none() && v.kind() != ValueKind::Array);

    if let Some(obj) = named_obj {
        let mut used_named = false;
        let obj_keys = vm.keys(obj)?;
        for idx in 1..=param_count {
            let name_ptr = unsafe { sqlite3_bind_parameter_name(stmt, idx) };
            if !name_ptr.is_null() {
                used_named = true;
                let full_name = unsafe { CStr::from_ptr(name_ptr) }.to_string_lossy();
                let mut bound_val = None;
                if vm.has_own(obj, &full_name).unwrap_or(false) {
                    bound_val = vm.get(obj, &full_name).ok();
                } else if st.allow_bare_named {
                    let bare = full_name.trim_start_matches([':', '$', '@']);
                    if vm.has_own(obj, bare).unwrap_or(false) {
                        bound_val = vm.get(obj, bare).ok();
                    }
                }
                let val = match bound_val {
                    Some(v) => v,
                    None if st.allow_unknown_named => JsValue::null(),
                    None => {
                        return vm.throw_code_error(
                            "ERR_INVALID_STATE",
                            &format!("Missing SQLite named parameter '{full_name}'"),
                        );
                    }
                };
                let rc = bind_value(vm, stmt, idx, val)?;
                if rc != SQLITE_OK {
                    return vm.throw_error(&st.db.borrow().last_error());
                }
            }
        }
        if used_named {
            // Also bind remaining positional params after named object if any.
            let mut next_arg = 1usize;
            for idx in 1..=param_count {
                let name_ptr = unsafe { sqlite3_bind_parameter_name(stmt, idx) };
                if name_ptr.is_null() && next_arg < args.len() {
                    let rc = bind_value(vm, stmt, idx, args[next_arg])?;
                    next_arg += 1;
                    if rc != SQLITE_OK {
                        return vm.throw_error(&st.db.borrow().last_error());
                    }
                }
            }
            let _ = obj_keys;
            return Ok(());
        }
    }

    for idx in 1..=param_count {
        let val = args.get(pos_idx).copied().unwrap_or_else(JsValue::undefined);
        pos_idx += 1;
        let rc = bind_value(vm, stmt, idx, val)?;
        if rc != SQLITE_OK {
            return vm.throw_error(&st.db.borrow().last_error());
        }
    }
    Ok(())
}

fn read_column_value(vm: &JsVm, stmt: *mut Sqlite3Stmt, col: c_int, read_bigints: bool) -> Result<JsValue, JsValue> {
    let col_type = unsafe { sqlite3_column_type(stmt, col) };
    match col_type {
        SQLITE_INTEGER => {
            let v = unsafe { sqlite3_column_int64(stmt, col) };
            if read_bigints {
                vm.eval_script(&format!("{v}n"), "<sqlite_bigint>")
            } else {
                Ok(vm.number(v as f64))
            }
        }
        SQLITE_FLOAT => {
            let f = unsafe { sqlite3_column_double(stmt, col) };
            Ok(vm.number(f))
        }
        SQLITE_TEXT => {
            let ptr = unsafe { sqlite3_column_text(stmt, col) };
            let len = unsafe { sqlite3_column_bytes(stmt, col) }.max(0) as usize;
            if ptr.is_null() || len == 0 {
                Ok(vm.string(""))
            } else {
                let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
                Ok(vm.string(&String::from_utf8_lossy(slice)))
            }
        }
        SQLITE_BLOB => {
            let ptr = unsafe { sqlite3_column_blob(stmt, col) };
            let len = unsafe { sqlite3_column_bytes(stmt, col) }.max(0) as usize;
            let bytes = if ptr.is_null() || len == 0 {
                &[][..]
            } else {
                unsafe { std::slice::from_raw_parts(ptr, len) }
            };
            vm.create_uint8_array(bytes)
        }
        SQLITE_NULL | _ => Ok(vm.null()),
    }
}

fn read_current_row(vm: &JsVm, st: &StmtInner) -> Result<JsValue, JsValue> {
    let stmt = st.stmt;
    let cols = unsafe { sqlite3_column_count(stmt) };
    if st.return_arrays {
        let mut items = Vec::with_capacity(cols as usize);
        for c in 0..cols {
            items.push(read_column_value(vm, stmt, c, st.read_bigints)?);
        }
        Ok(vm.create_array(&items))
    } else {
        let row = vm.create_object();
        for c in 0..cols {
            let name_ptr = unsafe { sqlite3_column_name(stmt, c) };
            let name = if name_ptr.is_null() {
                format!("column_{c}")
            } else {
                unsafe { CStr::from_ptr(name_ptr) }
                    .to_string_lossy()
                    .into_owned()
            };
            let val = read_column_value(vm, stmt, c, st.read_bigints)?;
            vm.set(row, &name, val)?;
        }
        Ok(row)
    }
}

fn build_statement_object(vm: &JsVm, st: StmtInner) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    let st_rc = Rc::new(RefCell::new(st));

    let s_src = st_rc.borrow().source_sql.clone();
    vm.set_str(obj, "sourceSQL", &s_src)?;

    let st_exp = st_rc.clone();
    let get_expanded = vm.create_function("getExpandedSQL", 0, move |vm, _, _| {
        let borrow = st_exp.borrow();
        if borrow.db.borrow().ptr.is_null() {
            return vm.throw_error("Database is closed");
        }
        let p = unsafe { sqlite3_expanded_sql(borrow.stmt) };
        if p.is_null() {
            return Ok(vm.string(&borrow.source_sql));
        }
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        unsafe { sqlite3_free(p.cast()) };
        Ok(vm.string(&s))
    })?;
    define_getter(vm, obj, "expandedSQL", get_expanded)?;

    let st_run = st_rc.clone();
    vm.set_method(obj, "run", 0, move |vm, _, args| {
        let st = st_run.borrow();
        if st.db.borrow().ptr.is_null() {
            return vm.throw_code_error("ERR_INVALID_STATE", "Database is not open");
        }
        bind_params(vm, &st, args)?;
        loop {
            let rc = unsafe { sqlite3_step(st.stmt) };
            match rc {
                SQLITE_ROW => continue,
                SQLITE_DONE => break,
                _ => {
                    let msg = st.db.borrow().last_error();
                    let _ = unsafe { sqlite3_reset(st.stmt) };
                    return vm.throw_code_error("ERR_SQLITE_ERROR", &msg);
                }
            }
        }
        let db_ptr = st.db.borrow().ptr;
        let changes = unsafe { sqlite3_changes(db_ptr) };
        let rowid = unsafe { sqlite3_last_insert_rowid(db_ptr) };
        let _ = unsafe { sqlite3_reset(st.stmt) };

        let res = vm.create_object();
        if st.read_bigints {
            vm.set(res, "changes", vm.eval_script(&format!("{changes}n"), "<changes>")?)?;
            vm.set(
                res,
                "lastInsertRowid",
                vm.eval_script(&format!("{rowid}n"), "<rowid>")?,
            )?;
        } else {
            vm.set(res, "changes", vm.number(f64::from(changes)))?;
            vm.set(res, "lastInsertRowid", vm.number(rowid as f64))?;
        }
        Ok(res)
    })?;

    let st_get = st_rc.clone();
    vm.set_method(obj, "get", 0, move |vm, _, args| {
        let st = st_get.borrow();
        if st.db.borrow().ptr.is_null() {
            return vm.throw_code_error("ERR_INVALID_STATE", "Database is not open");
        }
        bind_params(vm, &st, args)?;
        let rc = unsafe { sqlite3_step(st.stmt) };
        let out = match rc {
            SQLITE_ROW => Ok(read_current_row(vm, &st)?),
            SQLITE_DONE => Ok(vm.undefined()),
            _ => Err(vm.create_error(ErrorKind::Error, &st.db.borrow().last_error(), Some("ERR_SQLITE_ERROR"))),
        };
        let _ = unsafe { sqlite3_reset(st.stmt) };
        out
    })?;

    let st_all = st_rc.clone();
    vm.set_method(obj, "all", 0, move |vm, _, args| {
        let st = st_all.borrow();
        if st.db.borrow().ptr.is_null() {
            return vm.throw_code_error("ERR_INVALID_STATE", "Database is not open");
        }
        bind_params(vm, &st, args)?;
        let mut rows = Vec::new();
        loop {
            let rc = unsafe { sqlite3_step(st.stmt) };
            match rc {
                SQLITE_ROW => rows.push(read_current_row(vm, &st)?),
                SQLITE_DONE => break,
                _ => {
                    let msg = st.db.borrow().last_error();
                    let _ = unsafe { sqlite3_reset(st.stmt) };
                    return vm.throw_code_error("ERR_SQLITE_ERROR", &msg);
                }
            }
        }
        let _ = unsafe { sqlite3_reset(st.stmt) };
        Ok(vm.create_array(&rows))
    })?;

    let st_iter = st_rc.clone();
    vm.set_method(obj, "iterate", 0, move |vm, _, args| {
        let st = st_iter.borrow();
        if st.db.borrow().ptr.is_null() {
            return vm.throw_code_error("ERR_INVALID_STATE", "Database is not open");
        }
        bind_params(vm, &st, args)?;
        let mut rows = Vec::new();
        loop {
            let rc = unsafe { sqlite3_step(st.stmt) };
            match rc {
                SQLITE_ROW => rows.push(read_current_row(vm, &st)?.root()),
                SQLITE_DONE => break,
                _ => {
                    let msg = st.db.borrow().last_error();
                    let _ = unsafe { sqlite3_reset(st.stmt) };
                    return vm.throw_code_error("ERR_SQLITE_ERROR", &msg);
                }
            }
        }
        let _ = unsafe { sqlite3_reset(st.stmt) };

        let rows_rc: Rc<RefCell<(Vec<JsRoot>, usize)>> = Rc::new(RefCell::new((rows, 0)));
        let iter = vm.create_object();
        let r_next = rows_rc.clone();
        vm.set_method(iter, "next", 0, move |vm, _, _| {
            let mut st = r_next.borrow_mut();
            let res = vm.create_object();
            if st.1 < st.0.len() {
                let v = st.0[st.1].value();
                st.1 += 1;
                vm.set(res, "value", v)?;
                vm.set(res, "done", vm.bool(false))?;
            } else {
                vm.set(res, "value", vm.undefined())?;
                vm.set(res, "done", vm.bool(true))?;
            }
            Ok(res)
        })?;
        let self_fn = vm.create_function("selfIter", 0, |_, this, _| Ok(this))?;
        vm.eval_script("(function(it, fn){ it[Symbol.iterator] = fn; })", "<sqlite_iter>")
            .and_then(|setup| vm.call(setup, vm.undefined(), &[iter, self_fn]))?;
        Ok(iter)
    })?;

    let st_cols = st_rc.clone();
    vm.set_method(obj, "columns", 0, move |vm, _, _| {
        let st = st_cols.borrow();
        let count = unsafe { sqlite3_column_count(st.stmt) };
        let mut out = Vec::with_capacity(count as usize);
        for c in 0..count {
            let name_ptr = unsafe { sqlite3_column_name(st.stmt, c) };
            let name = if name_ptr.is_null() {
                format!("column_{c}")
            } else {
                unsafe { CStr::from_ptr(name_ptr) }.to_string_lossy().into_owned()
            };
            let col_obj = vm.create_object();
            vm.set_str(col_obj, "name", &name)?;
            vm.set(col_obj, "column", vm.null())?;
            vm.set(col_obj, "database", vm.null())?;
            vm.set(col_obj, "table", vm.null())?;
            vm.set(col_obj, "type", vm.null())?;
            out.push(col_obj);
        }
        Ok(vm.create_array(&out))
    })?;

    let st_bi = st_rc.clone();
    vm.set_method(obj, "setReadBigInts", 1, move |_, _, args| {
        st_bi.borrow_mut().read_bigints = args.first().is_some_and(|v| v.to_bool());
        Ok(JsValue::undefined())
    })?;
    let st_bare = st_rc.clone();
    vm.set_method(obj, "setAllowBareNamedParameters", 1, move |_, _, args| {
        st_bare.borrow_mut().allow_bare_named = args.first().is_some_and(|v| v.to_bool());
        Ok(JsValue::undefined())
    })?;
    let st_unk = st_rc.clone();
    vm.set_method(obj, "setAllowUnknownNamedParameters", 1, move |_, _, args| {
        st_unk.borrow_mut().allow_unknown_named = args.first().is_some_and(|v| v.to_bool());
        Ok(JsValue::undefined())
    })?;
    let st_arr = st_rc;
    vm.set_method(obj, "setReturnArrays", 1, move |_, _, args| {
        st_arr.borrow_mut().return_arrays = args.first().is_some_and(|v| v.to_bool());
        Ok(JsValue::undefined())
    })?;

    Ok(obj)
}

fn define_getter(vm: &JsVm, obj: JsValue, name: &str, getter: JsValue) -> Result<(), JsValue> {
    let f = vm.eval_script(
        "(function(o, k, g){ Object.defineProperty(o, k, { get: g, enumerable: true, configurable: true }); })",
        "<sqlite_getter>",
    )?;
    vm.call(f, vm.undefined(), &[obj, vm.string(name), getter])?;
    Ok(())
}

fn init_database(vm: &JsVm, this: JsValue, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let Some(loc_val) = args.first().copied() else {
        return vm.throw_type_error("DatabaseSync requires a location string or URL");
    };
    let location = vm.to_utf8(loc_val)?;
    let location = location.strip_prefix("file://").unwrap_or(&location).to_string();

    let mut open_now = true;
    let mut read_only = false;
    let mut enable_fks = true;
    let mut read_bigints = false;

    if let Some(&o) = args.get(1) {
        if o.is_object_like() {
            if let Ok(v) = vm.get(o, "open") {
                if !v.is_undefined() {
                    open_now = v.to_bool();
                }
            }
            if let Ok(v) = vm.get(o, "readOnly") {
                if !v.is_undefined() {
                    read_only = v.to_bool();
                }
            }
            if let Ok(v) = vm.get(o, "enableForeignKeys") {
                if !v.is_undefined() {
                    enable_fks = v.to_bool();
                }
            }
            if let Ok(v) = vm.get(o, "readBigInts") {
                if !v.is_undefined() {
                    read_bigints = v.to_bool();
                }
            }
        }
    }

    let db_rc = Rc::new(RefCell::new(DbInner {
        ptr: ptr::null_mut(),
        location,
        read_only,
        enable_fks,
        read_bigints,
    }));

    if open_now {
        if let Err(msg) = db_rc.borrow_mut().open() {
            return vm.throw_code_error("ERR_SQLITE_ERROR", &msg);
        }
    }

    let db_is_open = db_rc.clone();
    let get_open = vm.create_function("getIsOpen", 0, move |vm, _, _| {
        Ok(vm.bool(!db_is_open.borrow().ptr.is_null()))
    })?;
    define_getter(vm, this, "isOpen", get_open)?;

    let db_in_tx = db_rc.clone();
    let get_tx = vm.create_function("getIsTransaction", 0, move |vm, _, _| {
        let ptr = db_in_tx.borrow().ptr;
        let in_tx = !ptr.is_null() && unsafe { sqlite3_get_autocommit(ptr) } == 0;
        Ok(vm.bool(in_tx))
    })?;
    define_getter(vm, this, "isTransaction", get_tx)?;

    let db_loc = db_rc.clone();
    vm.set_method(this, "location", 0, move |vm, _, _| {
        Ok(vm.string(&db_loc.borrow().location))
    })?;

    let db_open = db_rc.clone();
    vm.set_method(this, "open", 0, move |vm, _, _| {
        db_open
            .borrow_mut()
            .open()
            .map_err(|m| vm.create_error(ErrorKind::Error, &m, Some("ERR_SQLITE_ERROR")))?;
        Ok(vm.undefined())
    })?;

    let db_close = db_rc.clone();
    vm.set_method(this, "close", 0, move |vm, _, _| {
        db_close.borrow_mut().close();
        Ok(vm.undefined())
    })?;

    let db_exec = db_rc.clone();
    vm.set_method(this, "exec", 1, move |vm, _, args| {
        let borrow = db_exec.borrow();
        if borrow.ptr.is_null() {
            return vm.throw_code_error("ERR_INVALID_STATE", "Database is not open");
        }
        let sql = vm.to_utf8(args[0])?;
        let c_sql = CString::new(sql)
            .map_err(|_| vm.create_error(ErrorKind::TypeError, "SQL contains NUL byte", None))?;
        let mut errmsg: *mut c_char = ptr::null_mut();
        let rc = unsafe {
            sqlite3_exec(borrow.ptr, c_sql.as_ptr(), ptr::null(), ptr::null_mut(), &mut errmsg)
        };
        if rc != SQLITE_OK {
            let msg = if !errmsg.is_null() {
                let s = unsafe { CStr::from_ptr(errmsg) }.to_string_lossy().into_owned();
                unsafe { sqlite3_free(errmsg.cast()) };
                s
            } else {
                borrow.last_error()
            };
            return vm.throw_code_error("ERR_SQLITE_ERROR", &msg);
        }
        Ok(vm.undefined())
    })?;

    let db_prep = db_rc;
    vm.set_method(this, "prepare", 1, move |vm, _, args| {
        let borrow = db_prep.borrow();
        if borrow.ptr.is_null() {
            return vm.throw_code_error("ERR_INVALID_STATE", "Database is not open");
        }
        let sql = vm.to_utf8(args[0])?;
        let mut stmt_ptr: *mut Sqlite3Stmt = ptr::null_mut();
        let rc = unsafe {
            sqlite3_prepare_v2(
                borrow.ptr,
                sql.as_ptr().cast(),
                sql.len() as c_int,
                &mut stmt_ptr,
                ptr::null_mut(),
            )
        };
        if rc != SQLITE_OK || stmt_ptr.is_null() {
            let msg = borrow.last_error();
            return vm.throw_code_error("ERR_SQLITE_ERROR", &msg);
        }
        let src_ptr = unsafe { sqlite3_sql(stmt_ptr) };
        let source_sql = if src_ptr.is_null() {
            sql
        } else {
            unsafe { CStr::from_ptr(src_ptr) }.to_string_lossy().into_owned()
        };
        drop(borrow);
        build_statement_object(
            vm,
            StmtInner {
                db: db_prep.clone(),
                stmt: stmt_ptr,
                source_sql,
                read_bigints: db_prep.borrow().read_bigints,
                allow_bare_named: true,
                allow_unknown_named: false,
                return_arrays: false,
            },
        )
    })?;

    Ok(this)
}

pub fn register_sqlite(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    let db_ctor = vm.create_constructor("DatabaseSync", 1, |vm, this, args| {
        init_database(vm, this, args)
    })?;
    vm.set(obj, "DatabaseSync", db_ctor)?;

    let stmt_ctor = vm.create_constructor("StatementSync", 0, |vm, _, _| {
        vm.throw_type_error("Illegal constructor: use DatabaseSync.prototype.prepare()")
    })?;
    vm.set(obj, "StatementSync", stmt_ctor)?;

    let constants = vm.create_object();
    vm.set(constants, "SQLITE_CHANGESET_OMIT", vm.int32(0))?;
    vm.set(constants, "SQLITE_CHANGESET_REPLACE", vm.int32(1))?;
    vm.set(constants, "SQLITE_CHANGESET_ABORT", vm.int32(2))?;
    vm.set(constants, "SQLITE_CHANGESET_DATA", vm.int32(1))?;
    vm.set(constants, "SQLITE_CHANGESET_NOTFOUND", vm.int32(2))?;
    vm.set(constants, "SQLITE_CHANGESET_CONFLICT", vm.int32(3))?;
    vm.set(constants, "SQLITE_CHANGESET_CONSTRAINT", vm.int32(4))?;
    vm.set(constants, "SQLITE_CHANGESET_FOREIGN_KEY", vm.int32(5))?;
    vm.set(obj, "constants", constants)?;

    let ver = unsafe { CStr::from_ptr(sqlite3_libversion()) }.to_string_lossy();
    vm.set_str(obj, "sqliteVersion", &ver)?;

    Ok(obj)
}

#[derive(Clone, Copy)]
pub(crate) enum SqlParam<'a> {
    Null,
    Int(i64),
    Text(&'a str),
    Blob(&'a [u8]),
}

#[derive(Clone, Debug)]
pub(crate) enum SqlVal {
    Null,
    Int(i64),
    Float(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl SqlVal {
    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Self::Int(v) => Some(v),
            Self::Float(v) => Some(v as i64),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn into_blob(self) -> Option<Vec<u8>> {
        match self {
            Self::Blob(b) => Some(b),
            Self::Text(s) => Some(s.into_bytes()),
            _ => None,
        }
    }
}

struct ScopedStmt(*mut Sqlite3Stmt);

impl Drop for ScopedStmt {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { sqlite3_finalize(self.0) };
        }
    }
}

pub(crate) struct RawSqlite {
    ptr: *mut Sqlite3Db,
}

impl Drop for RawSqlite {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { sqlite3_close_v2(self.ptr) };
            self.ptr = ptr::null_mut();
        }
    }
}

impl RawSqlite {
    /// Opens (creating parent directories if file-backed) and configures SQLite WAL & busy timeout.
    pub fn open(location: &str) -> Result<Self, String> {
        if location != ":memory:" && !location.is_empty() {
            if let Some(parent) = std::path::Path::new(location).parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
            }
        }
        let c_path = CString::new(location)
            .map_err(|_| "Invalid NUL byte in sqlite database path".to_string())?;
        let mut db_ptr: *mut Sqlite3Db = ptr::null_mut();
        let flags = SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE;
        let rc = unsafe { sqlite3_open_v2(c_path.as_ptr(), &mut db_ptr, flags, ptr::null()) };
        if rc != SQLITE_OK {
            let msg = if !db_ptr.is_null() {
                let s = unsafe { CStr::from_ptr(sqlite3_errmsg(db_ptr)) }
                    .to_string_lossy()
                    .into_owned();
                unsafe { sqlite3_close_v2(db_ptr) };
                s
            } else {
                format!("sqlite3_open_v2 failed with code {rc}")
            };
            return Err(msg);
        }
        unsafe { sqlite3_busy_timeout(db_ptr, 5000) };
        let conn = Self { ptr: db_ptr };
        if location != ":memory:" && !location.is_empty() {
            let _ = conn.exec("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;");
        }
        conn.exec("PRAGMA foreign_keys = ON;")?;
        Ok(conn)
    }

    fn err_msg(&self) -> String {
        unsafe { CStr::from_ptr(sqlite3_errmsg(self.ptr)) }
            .to_string_lossy()
            .into_owned()
    }

    pub fn exec(&self, sql: &str) -> Result<(), String> {
        let c_sql = CString::new(sql).map_err(|_| "Invalid NUL byte in SQL".to_string())?;
        let mut errmsg: *mut c_char = ptr::null_mut();
        let rc = unsafe {
            sqlite3_exec(self.ptr, c_sql.as_ptr(), ptr::null(), ptr::null_mut(), &mut errmsg)
        };
        if rc != SQLITE_OK {
            let msg = if !errmsg.is_null() {
                let s = unsafe { CStr::from_ptr(errmsg) }.to_string_lossy().into_owned();
                unsafe { sqlite3_free(errmsg.cast()) };
                s
            } else {
                self.err_msg()
            };
            return Err(msg);
        }
        Ok(())
    }

    fn prepare_and_bind(&self, sql: &str, params: &[SqlParam<'_>]) -> Result<ScopedStmt, String> {
        let mut raw_stmt: *mut Sqlite3Stmt = ptr::null_mut();
        let rc = unsafe {
            sqlite3_prepare_v2(
                self.ptr,
                sql.as_ptr().cast(),
                sql.len() as c_int,
                &mut raw_stmt,
                ptr::null_mut(),
            )
        };
        if rc != SQLITE_OK || raw_stmt.is_null() {
            return Err(self.err_msg());
        }
        let guard = ScopedStmt(raw_stmt);
        for (i, p) in params.iter().enumerate() {
            let idx = (i + 1) as c_int;
            let bind_rc = match p {
                SqlParam::Null => unsafe { sqlite3_bind_null(guard.0, idx) },
                SqlParam::Int(v) => unsafe { sqlite3_bind_int64(guard.0, idx, *v) },
                SqlParam::Text(s) => unsafe {
                    sqlite3_bind_text(
                        guard.0,
                        idx,
                        s.as_ptr().cast(),
                        s.len() as c_int,
                        SQLITE_TRANSIENT,
                    )
                },
                SqlParam::Blob(b) => {
                    let b_ptr = if b.is_empty() { ptr::null() } else { b.as_ptr().cast() };
                    unsafe {
                        sqlite3_bind_blob(
                            guard.0,
                            idx,
                            b_ptr,
                            b.len() as c_int,
                            SQLITE_TRANSIENT,
                        )
                    }
                }
            };
            if bind_rc != SQLITE_OK {
                return Err(self.err_msg());
            }
        }
        Ok(guard)
    }

    pub fn execute(&self, sql: &str, params: &[SqlParam<'_>]) -> Result<usize, String> {
        let stmt = self.prepare_and_bind(sql, params)?;
        loop {
            let rc = unsafe { sqlite3_step(stmt.0) };
            if rc == SQLITE_DONE {
                return Ok(unsafe { sqlite3_changes(self.ptr) }.max(0) as usize);
            }
            if rc != SQLITE_ROW {
                return Err(self.err_msg());
            }
        }
    }

    pub fn query(&self, sql: &str, params: &[SqlParam<'_>]) -> Result<Vec<Vec<SqlVal>>, String> {
        let stmt = self.prepare_and_bind(sql, params)?;
        let cols = unsafe { sqlite3_column_count(stmt.0) }.max(0) as usize;
        let mut rows = Vec::new();
        loop {
            let rc = unsafe { sqlite3_step(stmt.0) };
            if rc == SQLITE_DONE {
                break;
            }
            if rc != SQLITE_ROW {
                return Err(self.err_msg());
            }
            let mut row = Vec::with_capacity(cols);
            for col in 0..cols {
                let c = col as c_int;
                let val = match unsafe { sqlite3_column_type(stmt.0, c) } {
                    SQLITE_INTEGER => SqlVal::Int(unsafe { sqlite3_column_int64(stmt.0, c) }),
                    SQLITE_FLOAT => SqlVal::Float(unsafe { sqlite3_column_double(stmt.0, c) }),
                    SQLITE_TEXT => {
                        let p = unsafe { sqlite3_column_text(stmt.0, c) };
                        let len = unsafe { sqlite3_column_bytes(stmt.0, c) }.max(0) as usize;
                        let s = if p.is_null() || len == 0 {
                            String::new()
                        } else {
                            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, len) })
                                .into_owned()
                        };
                        SqlVal::Text(s)
                    }
                    SQLITE_BLOB => {
                        let p = unsafe { sqlite3_column_blob(stmt.0, c) };
                        let len = unsafe { sqlite3_column_bytes(stmt.0, c) }.max(0) as usize;
                        let b = if p.is_null() || len == 0 {
                            Vec::new()
                        } else {
                            unsafe { std::slice::from_raw_parts(p, len) }.to_vec()
                        };
                        SqlVal::Blob(b)
                    }
                    _ => SqlVal::Null,
                };
                row.push(val);
            }
            rows.push(row);
        }
        Ok(rows)
    }

    pub fn query_one(&self, sql: &str, params: &[SqlParam<'_>]) -> Result<Option<Vec<SqlVal>>, String> {
        Ok(self.query(sql, params)?.into_iter().next())
    }

    pub fn with_tx<T, F: FnOnce(&Self) -> Result<T, String>>(
        &self,
        immediate: bool,
        f: F,
    ) -> Result<T, String> {
        self.exec(if immediate { "BEGIN IMMEDIATE;" } else { "BEGIN;" })?;
        match f(self) {
            Ok(val) => {
                if let Err(e) = self.exec("COMMIT;") {
                    let _ = self.exec("ROLLBACK;");
                    return Err(e);
                }
                Ok(val)
            }
            Err(e) => {
                let _ = self.exec("ROLLBACK;");
                Err(e)
            }
        }
    }
}
