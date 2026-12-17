pub mod tui_render;

#[cfg(feature = "js")]
use crate::tui_render::{
    TableExtractOpts, UiNode, extract_js_table_spec, parse_border_type, parse_color,
    render_node_inline, write_ansi_style,
};
#[cfg(feature = "js")]
use eno_js::{JsValue, JsVm, PromiseState, ValueKind};
use owo_colors::{OwoColorize, Style};
#[cfg(feature = "js")]
use ratatui::layout::Alignment;
#[cfg(feature = "js")]
use ratatui::style::{Color as RColor, Modifier as RModifier, Style as RStyle};
#[cfg(feature = "js")]
use ratatui::widgets::BorderType;
#[cfg(feature = "js")]
use std::cell::RefCell;
#[cfg(feature = "js")]
use std::collections::HashMap;
#[cfg(feature = "js")]
use std::fmt::Write as _;
use std::io::IsTerminal;
#[cfg(feature = "js")]
use std::io::Write;
#[cfg(feature = "js")]
use std::rc::Rc;
#[cfg(feature = "js")]
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    Auto,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug)]
pub struct ConsoleConfig {
    pub mode: ColorMode,
}

impl Default for ConsoleConfig {
    fn default() -> Self {
        Self { mode: ColorMode::Auto }
    }
}

pub fn env_color_override() -> Option<bool> {
    if let Some(no_color) = std::env::var_os("NO_COLOR") {
        if !no_color.is_empty() {
            return Some(false);
        }
    }
    if let Some(force) = std::env::var_os("FORCE_COLOR") {
        let s = force.to_string_lossy();
        if s == "0" || s.eq_ignore_ascii_case("false") {
            return Some(false);
        }
        return Some(true);
    }
    None
}

pub fn should_color_stdout(mode: ColorMode) -> bool {
    match mode {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => env_color_override().unwrap_or_else(|| std::io::stdout().is_terminal()),
    }
}

pub fn should_color_stderr(mode: ColorMode) -> bool {
    match mode {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => env_color_override().unwrap_or_else(|| std::io::stderr().is_terminal()),
    }
}

pub fn style_with(text: &str, style: Style, use_color: bool) -> String {
    if use_color {
        format!("{}", text.style(style))
    } else {
        text.to_string()
    }
}

pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next_c in chars.by_ref() {
                if ('@'..='~').contains(&next_c) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(feature = "js")]
mod js_console_impl {
use super::*;

#[derive(Clone, Copy, Debug)]
pub struct InspectOptions {
    pub colors: bool,
    pub depth: usize,
    pub show_hidden: bool,
}

impl Default for InspectOptions {
    fn default() -> Self {
        Self {
            colors: false,
            depth: 4,
            show_hidden: false,
        }
    }
}

pub fn inspect_value(vm: &JsVm, val: JsValue, opts: InspectOptions) -> String {
    let mut seen = HashMap::new();
    let mut next_cycle_id = 1usize;
    inspect_inner(vm, val, opts, 0, &mut seen, &mut next_cycle_id)
}

fn inspect_inner(
    vm: &JsVm,
    val: JsValue,
    opts: InspectOptions,
    level: usize,
    seen: &mut HashMap<u64, usize>,
    next_cycle_id: &mut usize,
) -> String {
    let c = opts.colors;
    match val.kind() {
        ValueKind::Undefined => style_with("undefined", Style::new().bright_black(), c),
        ValueKind::Null => style_with("null", Style::new().bold(), c),
        ValueKind::Boolean => {
            let text = if val.to_bool() { "true" } else { "false" };
            style_with(text, Style::new().yellow(), c)
        }
        ValueKind::Int32 => {
            let n = val.as_i32().unwrap_or(0);
            style_with(&n.to_string(), Style::new().yellow(), c)
        }
        ValueKind::Double => {
            let d = val.as_f64().unwrap_or(0.0);
            let s = if d == 0.0 && d.is_sign_negative() {
                "-0".to_string()
            } else if d.is_nan() {
                "NaN".to_string()
            } else if d.is_infinite() {
                if d.is_sign_negative() {
                    "-Infinity".to_string()
                } else {
                    "Infinity".to_string()
                }
            } else {
                d.to_string()
            };
            style_with(&s, Style::new().yellow(), c)
        }
        ValueKind::String => {
            let s = val.as_string().unwrap_or_default();
            let quoted = format!("'{}'", escape_single_quotes(&s));
            style_with(&quoted, Style::new().green(), c)
        }
        ValueKind::Symbol => {
            let desc = val.describe();
            style_with(&desc, Style::new().green(), c)
        }
        ValueKind::BigInt => {
            let desc = format!("{}n", val.describe());
            style_with(&desc, Style::new().yellow(), c)
        }
        ValueKind::Function => {
            let name = vm
                .get(val, "name")
                .ok()
                .and_then(|v| v.as_string())
                .filter(|s| !s.is_empty());
            let label = match name {
                Some(n) => format!("[Function: {n}]"),
                None => "[Function (anonymous)]".to_string(),
            };
            style_with(&label, Style::new().cyan(), c)
        }
        ValueKind::Error => {
            let formatted = vm.format_error(val);
            style_with(&formatted, Style::new().red(), c)
        }
        ValueKind::Promise => match vm.promise_state(val) {
            Some(PromiseState::Pending) => {
                format!("Promise {{ {} }}", style_with("<pending>", Style::new().cyan(), c))
            }
            Some(PromiseState::Fulfilled(inner)) => {
                let rendered = inspect_inner(vm, inner, opts, level + 1, seen, next_cycle_id);
                format!("Promise {{ {rendered} }}")
            }
            Some(PromiseState::Rejected(err)) => {
                let rendered = inspect_inner(vm, err, opts, level + 1, seen, next_cycle_id);
                format!("Promise {{ {} {rendered} }}", style_with("<rejected>", Style::new().red(), c))
            }
            None => "Promise {}".to_string(),
        },
        ValueKind::ArrayBuffer => {
            let bytes = vm.extract_bytes(val).unwrap_or_default();
            format!("ArrayBuffer {{ byteLength: {} }}", style_with(&bytes.len().to_string(), Style::new().yellow(), c))
        }
        ValueKind::TypedArray => {
            let bytes = vm.extract_bytes(val).unwrap_or_default();
            let is_buffer = vm
                .get(vm.global(), "Buffer")
                .ok()
                .and_then(|ctor| vm.instance_of(val, ctor).ok())
                .unwrap_or(false);
            let mut hex_preview = String::new();
            for (idx, byte) in bytes.iter().take(50).enumerate() {
                if idx > 0 {
                    hex_preview.push(' ');
                }
                let _ = write!(hex_preview, "{byte:02x}");
            }
            if bytes.len() > 50 {
                let _ = write!(hex_preview, " ... {} more bytes", bytes.len() - 50);
            }
            if is_buffer {
                format!("<Buffer {}>", style_with(&hex_preview, Style::new().cyan(), c))
            } else {
                let tag = vm
                    .get(val, "constructor")
                    .ok()
                    .and_then(|ctor| vm.get(ctor, "name").ok())
                    .and_then(|v| v.as_string())
                    .unwrap_or_else(|| "Uint8Array".to_string());
                let len = vm.array_len(val).unwrap_or(bytes.len());
                format!("{tag}({len}) [ {} ]", style_with(&hex_preview, Style::new().yellow(), c))
            }
        }
        ValueKind::Array | ValueKind::Object => {
            let raw_id = val.raw_bits();
            if let Some(&cycle_num) = seen.get(&raw_id) {
                return style_with(&format!("[Circular *{cycle_num}]"), Style::new().cyan(), c);
            }
            let cycle_num = *next_cycle_id;
            *next_cycle_id += 1;
            seen.insert(raw_id, cycle_num);

            let result = if val.kind() == ValueKind::Array {
                if level >= opts.depth {
                    style_with("[Array]", Style::new().cyan(), c)
                } else {
                    inspect_array(vm, val, opts, level, seen, next_cycle_id)
                }
            } else if level >= opts.depth {
                style_with("[Object]", Style::new().cyan(), c)
            } else {
                inspect_object(vm, val, opts, level, seen, next_cycle_id)
            };

            seen.remove(&raw_id);
            result
        }
    }
}

fn inspect_array(
    vm: &JsVm,
    val: JsValue,
    opts: InspectOptions,
    level: usize,
    seen: &mut HashMap<u64, usize>,
    next_cycle_id: &mut usize,
) -> String {
    let len = vm.array_len(val).unwrap_or(0);
    if len == 0 {
        return "[]".to_string();
    }
    let max_items = len.min(100);
    let mut parts = Vec::with_capacity(max_items);
    for idx in 0..max_items {
        let elem = vm.get_index(val, idx as u32).unwrap_or_else(|_| JsValue::undefined());
        parts.push(inspect_inner(vm, elem, opts, level + 1, seen, next_cycle_id));
    }
    if len > max_items {
        parts.push(style_with(
            &format!("... {} more items", len - max_items),
            Style::new().bright_black(),
            opts.colors,
        ));
    }

    let joined_len: usize = parts.iter().map(|s| strip_ansi(s).len() + 2).sum();
    if joined_len <= 60 && !parts.iter().any(|s| s.contains('\n')) {
        format!("[ {} ]", parts.join(", "))
    } else {
        let indent = "  ".repeat(level + 1);
        let closing = "  ".repeat(level);
        format!("[\n{indent}{}\n{closing}]", parts.join(&format!(",\n{indent}")))
    }
}

fn inspect_object(
    vm: &JsVm,
    val: JsValue,
    opts: InspectOptions,
    level: usize,
    seen: &mut HashMap<u64, usize>,
    next_cycle_id: &mut usize,
) -> String {
    let keys = vm.keys(val).unwrap_or_default();
    if keys.is_empty() {
        return "{}".to_string();
    }
    let mut entries = Vec::with_capacity(keys.len());
    for key in keys {
        let prop_val = vm.get(val, &key).unwrap_or_else(|_| JsValue::undefined());
        let formatted_key = if is_simple_ident(&key) {
            key.clone()
        } else {
            style_with(&format!("'{}'", escape_single_quotes(&key)), Style::new().green(), opts.colors)
        };
        let rendered_val = inspect_inner(vm, prop_val, opts, level + 1, seen, next_cycle_id);
        entries.push(format!("{formatted_key}: {rendered_val}"));
    }

    let joined_len: usize = entries.iter().map(|s| strip_ansi(s).len() + 2).sum();
    if joined_len <= 60 && !entries.iter().any(|s| s.contains('\n')) {
        format!("{{ {} }}", entries.join(", "))
    } else {
        let indent = "  ".repeat(level + 1);
        let closing = "  ".repeat(level);
        format!("{{\n{indent}{}\n{closing}}}", entries.join(&format!(",\n{indent}")))
    }
}

fn is_simple_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn escape_single_quotes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn parse_css_style(css: &str) -> RStyle {
    let mut style = RStyle::default();
    for decl in css.split(';') {
        let Some((raw_prop, raw_val)) = decl.split_once(':') else {
            continue;
        };
        let prop = raw_prop.trim().to_ascii_lowercase();
        let val = raw_val.trim();
        let val_lower = val.to_ascii_lowercase();
        match prop.as_str() {
            "color" => {
                if matches!(val_lower.as_str(), "initial" | "unset" | "inherit" | "reset") {
                    style.fg = None;
                } else {
                    let c = parse_color(val);
                    style.fg = if matches!(c, RColor::Reset) {
                        None
                    } else {
                        Some(c)
                    };
                }
            }
            "background" | "background-color" => {
                if matches!(val_lower.as_str(), "initial" | "unset" | "inherit" | "reset" | "none" | "transparent") {
                    style.bg = None;
                } else {
                    let c = parse_color(val);
                    style.bg = if matches!(c, RColor::Reset) {
                        None
                    } else {
                        Some(c)
                    };
                }
            }
            "font-weight" => {
                if val_lower == "bold" || val.parse::<u16>().is_ok_and(|w| w >= 600) {
                    style = style.add_modifier(RModifier::BOLD);
                } else if val_lower == "lighter" {
                    style = style.add_modifier(RModifier::DIM);
                }
            }
            "font-style" => {
                if val_lower == "italic" || val_lower == "oblique" {
                    style = style.add_modifier(RModifier::ITALIC);
                }
            }
            "text-decoration" | "text-decoration-line" => {
                for tok in val_lower.split_whitespace() {
                    match tok {
                        "underline" => style = style.add_modifier(RModifier::UNDERLINED),
                        "line-through" => style = style.add_modifier(RModifier::CROSSED_OUT),
                        _ => {}
                    }
                }
            }
            "opacity" => {
                if val.parse::<f64>().is_ok_and(|a| (0.0..0.6).contains(&a)) {
                    style = style.add_modifier(RModifier::DIM);
                }
            }
            _ => {}
        }
    }
    style
}

pub fn format_with_specifiers(
    vm: &JsVm,
    args: &[JsValue],
    colors: bool,
    base_style: Option<Style>,
) -> String {
    if args.is_empty() {
        return String::new();
    }
    let inspect_opts = InspectOptions {
        colors,
        depth: 4,
        show_hidden: false,
    };

    let mut out = String::new();
    let mut arg_idx = 0usize;

    if args[0].kind() == ValueKind::String {
        let fmt = args[0].as_string().unwrap_or_default();
        arg_idx = 1;
        let mut chars = fmt.chars().peekable();
        let mut segment = String::new();
        let mut css_active = false;

        let flush_segment = |out: &mut String, seg: &mut String, active_css: bool| {
            if seg.is_empty() {
                return;
            }
            if active_css {
                out.push_str(seg);
            } else if let Some(style) = base_style {
                out.push_str(&style_with(seg, style, colors));
            } else {
                out.push_str(seg);
            }
            seg.clear();
        };

        while let Some(c) = chars.next() {
            if c == '%' && arg_idx < args.len() {
                match chars.peek().copied() {
                    Some('%') => {
                        chars.next();
                        segment.push('%');
                    }
                    Some('c') => {
                        chars.next();
                        let css = vm.to_utf8(args[arg_idx]).unwrap_or_default();
                        arg_idx += 1;
                        flush_segment(&mut out, &mut segment, css_active);
                        if colors {
                            let parsed = parse_css_style(&css);
                            if parsed == RStyle::default() {
                                if css_active {
                                    out.push_str("\x1b[0m");
                                    css_active = false;
                                }
                            } else {
                                write_ansi_style(&mut out, parsed);
                                css_active = true;
                            }
                        }
                    }
                    Some('s') => {
                        chars.next();
                        let s = vm.to_utf8(args[arg_idx]).unwrap_or_else(|_| args[arg_idx].describe());
                        arg_idx += 1;
                        segment.push_str(&s);
                    }
                    Some('d') | Some('i') => {
                        chars.next();
                        let n = vm.to_number(args[arg_idx]).unwrap_or(f64::NAN);
                        arg_idx += 1;
                        if n.is_finite() {
                            segment.push_str(&(n.trunc() as i64).to_string());
                        } else {
                            segment.push_str("NaN");
                        }
                    }
                    Some('f') => {
                        chars.next();
                        let n = vm.to_number(args[arg_idx]).unwrap_or(f64::NAN);
                        arg_idx += 1;
                        segment.push_str(&n.to_string());
                    }
                    Some('o') | Some('O') => {
                        chars.next();
                        let s = inspect_value(vm, args[arg_idx], inspect_opts);
                        arg_idx += 1;
                        segment.push_str(&s);
                    }
                    Some('j') => {
                        chars.next();
                        let s = vm
                            .json_stringify(args[arg_idx], JsValue::undefined(), JsValue::undefined())
                            .ok()
                            .and_then(|v| v.as_string())
                            .unwrap_or_else(|| "[Circular]".to_string());
                        arg_idx += 1;
                        segment.push_str(&s);
                    }
                    _ => segment.push('%'),
                }
            } else if c == '%' && chars.peek() == Some(&'%') {
                chars.next();
                segment.push('%');
            } else {
                segment.push(c);
            }
        }
        flush_segment(&mut out, &mut segment, css_active);
        if colors && css_active {
            out.push_str("\x1b[0m");
        }
    }

    for arg in &args[arg_idx..] {
        if !out.is_empty() {
            out.push(' ');
        }
        if arg.kind() == ValueKind::String {
            let s = arg.as_string().unwrap_or_default();
            if let Some(style) = base_style {
                out.push_str(&style_with(&s, style, colors));
            } else {
                out.push_str(&s);
            }
        } else {
            out.push_str(&inspect_value(vm, *arg, inspect_opts));
        }
    }

    out
}

#[derive(Default)]
struct ConsoleState {
    timers: HashMap<String, Instant>,
    counts: HashMap<String, u64>,
    indent: usize,
}

#[derive(Clone, Copy, Debug)]
enum LogTarget {
    Log,
    Info,
    Warn,
    Error,
    Debug,
}

pub fn build_console_object(vm: &JsVm, cfg: ConsoleConfig) -> Result<JsValue, JsValue> {
    let console = vm.create_object();
    let state = Rc::new(RefCell::new(ConsoleState::default()));

    let write_line = move |target: LogTarget, indent: usize, line: String| {
        let use_colors = match target {
            LogTarget::Log | LogTarget::Info | LogTarget::Debug => should_color_stdout(cfg.mode),
            LogTarget::Warn | LogTarget::Error => should_color_stderr(cfg.mode),
        };
        let prefix_pad = if indent == 0 {
            String::new()
        } else {
            let bar = style_with("│ ", Style::new().bright_black().dimmed(), use_colors);
            bar.repeat(indent)
        };
        let write_lines = |w: &mut dyn Write| {
            if line.is_empty() {
                let _ = writeln!(w, "{prefix_pad}");
            } else {
                for sub in line.split('\n') {
                    let _ = writeln!(w, "{prefix_pad}{sub}");
                }
            }
            let _ = w.flush();
        };
        match target {
            LogTarget::Log | LogTarget::Info | LogTarget::Debug => {
                let mut out = std::io::stdout().lock();
                write_lines(&mut out);
            }
            LogTarget::Warn | LogTarget::Error => {
                let mut err = std::io::stderr().lock();
                write_lines(&mut err);
            }
        }
    };

    let register_logger = |name: &str, target: LogTarget| -> Result<(), JsValue> {
        let state_ref = state.clone();
        vm.set_method(console, name, 0, move |vm, _this, args| {
            let (colors, base_style, badge): (bool, Option<Style>, Option<(&str, Style)>) = match target {
                LogTarget::Log => (should_color_stdout(cfg.mode), None, None),
                LogTarget::Info => (should_color_stdout(cfg.mode), Some(Style::new().cyan()), None),
                LogTarget::Debug => (
                    should_color_stdout(cfg.mode),
                    Some(Style::new().bright_black().dimmed()),
                    None,
                ),
                LogTarget::Warn => (should_color_stderr(cfg.mode), Some(Style::new().yellow()), None),
                LogTarget::Error => (should_color_stderr(cfg.mode), Some(Style::new().red()), None),
            };
            let formatted = format_with_specifiers(vm, args, colors, base_style);
            let output = match badge {
                Some((sym, sym_style)) => {
                    let b = style_with(sym, sym_style, colors);
                    if formatted.is_empty() {
                        b
                    } else {
                        format!("{b} {formatted}")
                    }
                }
                None => formatted,
            };
            let indent = state_ref.borrow().indent;
            write_line(target, indent, output);
            Ok(vm.undefined())
        })?;
        Ok(())
    };

    register_logger("log", LogTarget::Log)?;
    register_logger("info", LogTarget::Info)?;
    register_logger("warn", LogTarget::Warn)?;
    register_logger("error", LogTarget::Error)?;
    register_logger("debug", LogTarget::Debug)?;

    // console.dir(obj, opts?)
    let state_dir = state.clone();
    vm.set_method(console, "dir", 1, move |vm, _this, args| {
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let depth = args
            .get(1)
            .and_then(|o| vm.get(*o, "depth").ok())
            .and_then(|d| if d.is_null() { Some(usize::MAX) } else { d.as_i32().map(|v| v.max(0) as usize) })
            .unwrap_or(4);
        let colors = should_color_stdout(cfg.mode);
        let rendered = inspect_value(
            vm,
            val,
            InspectOptions {
                colors,
                depth,
                show_hidden: true,
            },
        );
        write_line(LogTarget::Log, state_dir.borrow().indent, rendered);
        Ok(vm.undefined())
    })?;

    // console.assert(cond, ...args)
    let state_assert = state.clone();
    vm.set_method(console, "assert", 1, move |vm, _this, args| {
        let passed = args.first().is_some_and(|v| v.to_bool());
        if !passed {
            let colors = should_color_stderr(cfg.mode);
            let style = Style::new().red();
            let rest = if args.len() > 1 {
                format_with_specifiers(vm, &args[1..], colors, Some(style))
            } else {
                String::new()
            };
            let prefix = style_with("Assertion failed", style.bold(), colors);
            let msg = if rest.is_empty() {
                prefix
            } else {
                format!("{prefix}: {rest}")
            };
            write_line(LogTarget::Error, state_assert.borrow().indent, msg);
        }
        Ok(vm.undefined())
    })?;

    // console.time / timeLog / timeEnd
    let state_time = state.clone();
    vm.set_method(console, "time", 0, move |vm, _this, args| {
        let label = args
            .first()
            .filter(|v| !v.is_undefined())
            .and_then(|v| vm.to_utf8(*v).ok())
            .unwrap_or_else(|| "default".to_string());
        state_time.borrow_mut().timers.insert(label, Instant::now());
        Ok(vm.undefined())
    })?;

    let state_timelog = state.clone();
    vm.set_method(console, "timeLog", 0, move |vm, _this, args| {
        let label = args
            .first()
            .filter(|v| !v.is_undefined())
            .and_then(|v| vm.to_utf8(*v).ok())
            .unwrap_or_else(|| "default".to_string());
        let st = state_timelog.borrow();
        if let Some(start) = st.timers.get(&label) {
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            let colors = should_color_stdout(cfg.mode);
            let extra = if args.len() > 1 {
                format!(" {}", format_with_specifiers(vm, &args[1..], colors, None))
            } else {
                String::new()
            };
            let line = format!("{label}: {ms:.3}ms{extra}");
            write_line(LogTarget::Log, st.indent, line);
        }
        Ok(vm.undefined())
    })?;

    let state_timeend = state.clone();
    vm.set_method(console, "timeEnd", 0, move |vm, _this, args| {
        let label = args
            .first()
            .filter(|v| !v.is_undefined())
            .and_then(|v| vm.to_utf8(*v).ok())
            .unwrap_or_else(|| "default".to_string());
        let (elapsed, indent) = {
            let mut st = state_timeend.borrow_mut();
            (st.timers.remove(&label), st.indent)
        };
        if let Some(start) = elapsed {
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            write_line(LogTarget::Log, indent, format!("{label}: {ms:.3}ms"));
        }
        Ok(vm.undefined())
    })?;

    // console.count / countReset
    let state_count = state.clone();
    vm.set_method(console, "count", 0, move |vm, _this, args| {
        let label = args
            .first()
            .filter(|v| !v.is_undefined())
            .and_then(|v| vm.to_utf8(*v).ok())
            .unwrap_or_else(|| "default".to_string());
        let (count, indent) = {
            let mut st = state_count.borrow_mut();
            let entry = st.counts.entry(label.clone()).or_insert(0);
            *entry += 1;
            (*entry, st.indent)
        };
        write_line(LogTarget::Log, indent, format!("{label}: {count}"));
        Ok(vm.undefined())
    })?;

    let state_count_reset = state.clone();
    vm.set_method(console, "countReset", 0, move |vm, _this, args| {
        let label = args
            .first()
            .filter(|v| !v.is_undefined())
            .and_then(|v| vm.to_utf8(*v).ok())
            .unwrap_or_else(|| "default".to_string());
        state_count_reset.borrow_mut().counts.remove(&label);
        Ok(vm.undefined())
    })?;

    // console.group / groupCollapsed / groupEnd
    let state_group = state.clone();
    vm.set_method(console, "group", 0, move |vm, _this, args| {
        let indent = {
            let mut st = state_group.borrow_mut();
            let cur = st.indent;
            st.indent += 1;
            cur
        };
        if !args.is_empty() {
            let colors = should_color_stdout(cfg.mode);
            let formatted = format_with_specifiers(vm, args, colors, Some(Style::new().bold()));
            let marker = style_with("┌", Style::new().cyan().bold(), colors);
            write_line(LogTarget::Log, indent, format!("{marker} {formatted}"));
        }
        Ok(vm.undefined())
    })?;

    let state_group_col = state.clone();
    vm.set_method(console, "groupCollapsed", 0, move |vm, _this, args| {
        let indent = {
            let mut st = state_group_col.borrow_mut();
            let cur = st.indent;
            st.indent += 1;
            cur
        };
        if !args.is_empty() {
            let colors = should_color_stdout(cfg.mode);
            let formatted = format_with_specifiers(vm, args, colors, Some(Style::new().bold()));
            let marker = style_with("┌", Style::new().cyan().bold(), colors);
            write_line(LogTarget::Log, indent, format!("{marker} {formatted}"));
        }
        Ok(vm.undefined())
    })?;

    let state_group_end = state.clone();
    vm.set_method(console, "groupEnd", 0, move |vm, _this, _args| {
        let mut st = state_group_end.borrow_mut();
        st.indent = st.indent.saturating_sub(1);
        Ok(vm.undefined())
    })?;

    // console.trace
    let state_trace = state.clone();
    vm.set_method(console, "trace", 0, move |vm, _this, args| {
        let colors = should_color_stderr(cfg.mode);
        let msg = if args.is_empty() {
            String::new()
        } else {
            format!(": {}", format_with_specifiers(vm, args, colors, None))
        };
        let err = vm.create_error(eno_js::ErrorKind::Error, "Trace", None);
        let formatted = vm.format_error(err);
        let lines: Vec<&str> = formatted.lines().skip(1).collect();
        let header = style_with(&format!("Trace{msg}"), Style::new().cyan(), colors);
        let out = if lines.is_empty() {
            header
        } else {
            format!("{header}\n{}", lines.join("\n"))
        };
        write_line(LogTarget::Error, state_trace.borrow().indent, out);
        Ok(vm.undefined())
    })?;

    // console.table(data, columns?) — powered by Ratatui Table widget
    let state_table = state.clone();
    vm.set_method(console, "table", 1, move |vm, _this, args| {
        let Some(&target) = args.first() else {
            return Ok(vm.undefined());
        };
        let colors = should_color_stdout(cfg.mode);
        let indent = state_table.borrow().indent;
        let columns_filter: Option<Vec<String>> = args.get(1).and_then(|v| {
            if v.kind() == ValueKind::Array {
                let len = vm.array_len(*v).unwrap_or(0);
                let mut cols = Vec::with_capacity(len);
                for i in 0..len {
                    if let Ok(elem) = vm.get_index(*v, i as u32) {
                        if let Ok(s) = vm.to_utf8(elem) {
                            cols.push(s);
                        }
                    }
                }
                Some(cols)
            } else {
                None
            }
        });

        if let Some(spec) = extract_js_table_spec(
            vm,
            target,
            columns_filter.as_deref(),
            TableExtractOpts::console_devtools(),
        ) {
            let rendered = render_node_inline(&UiNode::Table(spec), None, None, colors);
            write_line(LogTarget::Log, indent, rendered);
        } else {
            let rendered = inspect_value(
                vm,
                target,
                InspectOptions {
                    colors,
                    depth: 3,
                    show_hidden: false,
                },
            );
            write_line(LogTarget::Log, indent, rendered);
        }
        Ok(vm.undefined())
    })?;

    // console.box(content, titleOrOpts?) & console.panel(titleOrContent, contentOrOpts?, opts?)
    let render_box_panel = |vm: &JsVm,
                            content_val: JsValue,
                            title: Option<String>,
                            opts_val: Option<JsValue>,
                            colors: bool|
     -> String {
        let body = if content_val.kind() == ValueKind::String {
            content_val.as_string().unwrap_or_default()
        } else if content_val.is_undefined() {
            String::new()
        } else {
            inspect_value(
                vm,
                content_val,
                InspectOptions {
                    colors: false,
                    depth: 3,
                    show_hidden: false,
                },
            )
        };
        let lines: Vec<String> = if body.is_empty() {
            vec![String::new()]
        } else {
            body.lines().map(ToString::to_string).collect()
        };

        let mut opt_title = title;
        let mut color = RColor::Reset;
        let mut border = BorderType::Rounded;
        let mut border_color = RColor::Cyan;
        let mut align = Alignment::Left;
        let mut padding_x: u16 = 1;
        let mut padding_y: u16 = 0;
        let mut width: Option<u16> = None;

        if let Some(opts) = opts_val {
            if opts.is_object_like() {
                if opt_title.is_none() {
                    if let Ok(v) = vm.get(opts, "title") {
                        if !v.is_undefined() && !v.is_null() {
                            opt_title = vm.to_utf8(v).ok();
                        }
                    }
                }
                if let Ok(v) = vm.get(opts, "color") {
                    if let Some(s) = v.as_string() {
                        color = parse_color(&s);
                    }
                }
                if let Ok(v) = vm.get(opts, "borderColor") {
                    if let Some(s) = v.as_string() {
                        border_color = parse_color(&s);
                    }
                }
                if let Ok(v) = vm.get(opts, "border") {
                    if let Some(s) = v.as_string() {
                        border = parse_border_type(&s);
                    }
                }
                if let Ok(v) = vm.get(opts, "align") {
                    if let Some(s) = v.as_string() {
                        align = match s.trim().to_ascii_lowercase().as_str() {
                            "center" | "centre" => Alignment::Center,
                            "right" => Alignment::Right,
                            _ => Alignment::Left,
                        };
                    }
                }
                if let Ok(v) = vm.get(opts, "width") {
                    if let Ok(w) = vm.to_number(v) {
                        if w.is_finite() && w >= 4.0 {
                            width = Some(w as u16);
                        }
                    }
                }
                if let Ok(v) = vm.get(opts, "padding") {
                    if let Ok(p) = vm.to_number(v) {
                        if p.is_finite() && p >= 0.0 {
                            padding_x = (p as u16).min(12);
                            padding_y = (p as u16).min(6);
                        }
                    }
                }
            }
        }

        let node = UiNode::Paragraph {
            title: opt_title,
            lines,
            color,
            border: Some(border),
            border_color,
            align,
            padding_x,
            padding_y,
        };
        render_node_inline(&node, width, None, colors)
    };

    let state_box = state.clone();
    vm.set_method(console, "box", 1, move |vm, _this, args| {
        let content = args.first().copied().unwrap_or_else(JsValue::undefined);
        let (title, opts) = match args.get(1).copied() {
            Some(v) if v.kind() == ValueKind::String => (v.as_string(), None),
            Some(v) if v.is_object_like() => (None, Some(v)),
            _ => (None, None),
        };
        let colors = should_color_stdout(cfg.mode);
        let rendered = render_box_panel(vm, content, title, opts, colors);
        write_line(LogTarget::Log, state_box.borrow().indent, rendered);
        Ok(vm.undefined())
    })?;

    let state_panel = state.clone();
    vm.set_method(console, "panel", 1, move |vm, _this, args| {
        let (title, content, opts) = if args.len() >= 2
            && args[0].kind() == ValueKind::String
            && (args[1].kind() == ValueKind::String || !args[1].is_object_like())
        {
            (args[0].as_string(), args[1], args.get(2).copied())
        } else {
            let content = args.first().copied().unwrap_or_else(JsValue::undefined);
            let opts = args.get(1).copied();
            (None, content, opts)
        };
        let colors = should_color_stdout(cfg.mode);
        let rendered = render_box_panel(vm, content, title, opts, colors);
        write_line(LogTarget::Log, state_panel.borrow().indent, rendered);
        Ok(vm.undefined())
    })?;

    vm.set_method(console, "clear", 0, |vm, _this, _args| {
        if std::io::stdout().is_terminal() {
            print!("\x1b[2J\x1b[H");
            let _ = std::io::stdout().flush();
        }
        Ok(vm.undefined())
    })?;

    Ok(console)
}

pub fn install_console_global(vm: &JsVm, cfg: ConsoleConfig) -> Result<JsValue, JsValue> {
    let console = build_console_object(vm, cfg)?;
    vm.set(vm.global(), "console", console)?;
    Ok(console)
}
}

#[cfg(feature = "js")]
pub use js_console_impl::{
    InspectOptions, build_console_object, format_with_specifiers, inspect_value,
    install_console_global,
};
