use eno_console::tui_render::{
    BarItemSpec, CalendarEventSpec, CanvasShapeSpec, ChartAxisSpec, ChartDatasetSpec,
    TableExtractOpts, UiConstraint, UiNode, current_ymd, extract_js_table_spec,
    parse_border_type, parse_borders, parse_color, parse_graph_type, parse_legend_position,
    parse_marker, parse_scrollbar_orientation, render_node_inline, render_ui_node,
    terminal_dimensions,
};
use eno_console::{ColorMode, InspectOptions, inspect_value, should_color_stdout, strip_ansi};
use eno_ext::host::runtime_host;
use eno_js::{JsValue, JsVm, ValueKind};
use ratatui::buffer::Buffer;
use ratatui::crossterm::ExecutableCommand as _;
use ratatui::crossterm::cursor::{Hide, Show};
use ratatui::crossterm::event::{
    self as ct_event, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::{Alignment, Direction, Rect};
use ratatui::prelude::CrosstermBackend;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::canvas::MapResolution;
use ratatui::widgets::{BorderType, Widget};
use ratatui::{Terminal, TerminalOptions, Viewport};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

struct UiNodeWidget<'a>(&'a UiNode);

impl Widget for UiNodeWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        render_ui_node(self.0, area, buf);
    }
}

struct ScreenGuard {
    terminal: Option<Terminal<CrosstermBackend<std::io::Stdout>>>,
    alternate: bool,
    raw_mode: bool,
    cursor_hidden: bool,
}

impl ScreenGuard {
    fn new(
        alternate: bool,
        raw_mode: bool,
        cursor_hidden: bool,
        inline_height: Option<u16>,
    ) -> std::io::Result<Self> {
        let mut guard = Self {
            terminal: None,
            alternate: false,
            raw_mode: false,
            cursor_hidden: false,
        };

        if raw_mode {
            enable_raw_mode()?;
            guard.raw_mode = true;
        }
        if alternate {
            std::io::stdout().execute(EnterAlternateScreen)?;
            guard.alternate = true;
        }
        if cursor_hidden {
            std::io::stdout().execute(Hide)?;
            guard.cursor_hidden = true;
        }

        let backend = CrosstermBackend::new(std::io::stdout());
        let viewport = match inline_height {
            Some(h) if h > 0 => Viewport::Inline(h),
            _ => Viewport::Fullscreen,
        };
        let term = Terminal::with_options(backend, TerminalOptions { viewport })?;
        guard.terminal = Some(term);
        Ok(guard)
    }

    fn restore(&mut self) {
        if let Some(mut term) = self.terminal.take() {
            let _ = term.show_cursor();
        }
        if self.cursor_hidden {
            let _ = std::io::stdout().execute(Show);
            self.cursor_hidden = false;
        }
        if self.alternate {
            let _ = std::io::stdout().execute(LeaveAlternateScreen);
            self.alternate = false;
        }
        if self.raw_mode {
            let _ = disable_raw_mode();
            self.raw_mode = false;
        }
    }
}

impl Drop for ScreenGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

fn resolve_colors(vm: &JsVm, opts: Option<JsValue>) -> bool {
    if let Some(o) = opts {
        if o.is_object_like() {
            if let Ok(v) = vm.get(o, "colors") {
                if !v.is_undefined() && !v.is_null() {
                    return v.to_bool();
                }
            }
            if let Ok(v) = vm.get(o, "color") {
                if v.kind() == ValueKind::Boolean {
                    return v.to_bool();
                }
            }
        }
    }
    let mode = runtime_host(vm)
        .map(|h| match h.color_mode_code() {
            1 => ColorMode::Always,
            2 => ColorMode::Never,
            _ => ColorMode::Auto,
        })
        .unwrap_or(ColorMode::Auto);
    should_color_stdout(mode)
}

fn opt_str(vm: &JsVm, obj: JsValue, key: &str) -> Option<String> {
    if !obj.is_object_like() {
        return None;
    }
    let val = vm.get(obj, key).ok()?;
    if val.is_undefined() || val.is_null() {
        None
    } else {
        vm.to_utf8(val).ok()
    }
}

fn opt_f64(vm: &JsVm, obj: JsValue, key: &str) -> Option<f64> {
    if !obj.is_object_like() {
        return None;
    }
    let val = vm.get(obj, key).ok()?;
    if val.is_undefined() || val.is_null() {
        None
    } else {
        vm.to_number(val).ok().filter(|n| n.is_finite())
    }
}

fn opt_u16(vm: &JsVm, obj: JsValue, key: &str) -> Option<u16> {
    opt_f64(vm, obj, key).map(|n| n.clamp(0.0, u16::MAX as f64) as u16)
}

fn opt_u64(vm: &JsVm, obj: JsValue, key: &str) -> Option<u64> {
    opt_f64(vm, obj, key).map(|n| n.max(0.0) as u64)
}

fn opt_usize(vm: &JsVm, obj: JsValue, key: &str) -> Option<usize> {
    opt_f64(vm, obj, key).and_then(|n| if n >= 0.0 { Some(n as usize) } else { None })
}

fn opt_bool(vm: &JsVm, obj: JsValue, key: &str) -> Option<bool> {
    if !obj.is_object_like() {
        return None;
    }
    let val = vm.get(obj, key).ok()?;
    if val.is_undefined() || val.is_null() {
        None
    } else {
        Some(val.to_bool())
    }
}

fn opt_str_array(vm: &JsVm, obj: JsValue, key: &str) -> Option<Vec<String>> {
    if !obj.is_object_like() {
        return None;
    }
    let arr = vm.get(obj, key).ok()?;
    js_string_array(vm, arr)
}

fn js_string_array(vm: &JsVm, arr: JsValue) -> Option<Vec<String>> {
    if arr.kind() != ValueKind::Array {
        return None;
    }
    let len = vm.array_len(arr).unwrap_or(0);
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let elem = vm.get_index(arr, i as u32).unwrap_or_else(|_| JsValue::undefined());
        out.push(vm.to_utf8(elem).unwrap_or_default());
    }
    Some(out)
}

fn parse_align(spec: &str) -> Alignment {
    match spec.trim().to_ascii_lowercase().as_str() {
        "center" | "centre" => Alignment::Center,
        "right" => Alignment::Right,
        _ => Alignment::Left,
    }
}

fn parse_constraint(vm: &JsVm, val: JsValue) -> UiConstraint {
    if val.is_number() {
        let n = vm.to_number(val).unwrap_or(1.0).clamp(0.0, u16::MAX as f64) as u16;
        return UiConstraint::Length(n);
    }
    if val.kind() == ValueKind::String {
        let s = val.as_string().unwrap_or_default().trim().to_ascii_lowercase();
        if let Some(pct) = s.strip_suffix('%') {
            if let Ok(p) = pct.trim().parse::<u16>() {
                return UiConstraint::Percentage(p.min(100));
            }
        }
        if s == "fill" {
            return UiConstraint::Fill(1);
        }
        if let Some((kind, num)) = s.split_once(':') {
            if let Ok(n) = num.trim().parse::<u16>() {
                return match kind.trim() {
                    "min" => UiConstraint::Min(n),
                    "max" => UiConstraint::Max(n),
                    "length" | "len" | "fixed" => UiConstraint::Length(n),
                    "percent" | "pct" => UiConstraint::Percentage(n.min(100)),
                    "fill" => UiConstraint::Fill(n.max(1)),
                    _ => UiConstraint::Fill(1),
                };
            }
        }
    }
    if val.is_object_like() {
        if let Some(p) = opt_u16(vm, val, "percentage").or_else(|| opt_u16(vm, val, "percent")) {
            return UiConstraint::Percentage(p.min(100));
        }
        if let Some(n) = opt_u16(vm, val, "length") {
            return UiConstraint::Length(n);
        }
        if let Some(n) = opt_u16(vm, val, "min") {
            return UiConstraint::Min(n);
        }
        if let Some(n) = opt_u16(vm, val, "max") {
            return UiConstraint::Max(n);
        }
        if let Some(n) = opt_u16(vm, val, "fill") {
            return UiConstraint::Fill(n.max(1));
        }
    }
    UiConstraint::Fill(1)
}

fn extract_table_node(vm: &JsVm, data: JsValue, opts: Option<JsValue>) -> Result<UiNode, JsValue> {
    let columns_filter = match opts {
        Some(o) if o.kind() == ValueKind::Array => js_string_array(vm, o),
        Some(o) if o.is_object_like() => opt_str_array(vm, o, "columns"),
        _ => None,
    };

    let mut ext = TableExtractOpts::default();
    let mut show_header = true;
    if let Some(o) = opts {
        if o.is_object_like() && o.kind() != ValueKind::Array {
            ext.title = opt_str(vm, o, "title");
            if let Some(b) = opt_str(vm, o, "border") {
                ext.border = parse_border_type(&b);
            }
            if let Some(bc) = opt_str(vm, o, "borderColor") {
                ext.border_color = parse_color(&bc);
            }
            if let Some(hc) = opt_str(vm, o, "headerColor") {
                ext.header_color = parse_color(&hc);
            }
            if let Some(idx) = opt_bool(vm, o, "showIndex").or_else(|| opt_bool(vm, o, "index")) {
                ext.show_index = idx;
            }
            ext.selected = opt_usize(vm, o, "selected");
            if let Some(sh) = opt_bool(vm, o, "showHeader") {
                show_header = sh;
            }
        }
    }

    if let Some(mut spec) = extract_js_table_spec(vm, data, columns_filter.as_deref(), ext) {
        spec.show_header = show_header;
        Ok(UiNode::Table(spec))
    } else {
        vm.throw_type_error("eno:tui table(data) expects an array or object")
    }
}

fn build_paragraph_node(
    vm: &JsVm,
    text_arg: JsValue,
    opts: Option<JsValue>,
    default_border: Option<BorderType>,
) -> UiNode {
    let mut title = opts.and_then(|o| opt_str(vm, o, "title"));
    let color = opts
        .and_then(|o| opt_str(vm, o, "color"))
        .map_or(Color::Reset, |s| parse_color(&s));
    let border_color = opts
        .and_then(|o| opt_str(vm, o, "borderColor"))
        .map_or(Color::Cyan, |s| parse_color(&s));
    let align = opts
        .and_then(|o| opt_str(vm, o, "align"))
        .map_or(Alignment::Left, |s| parse_align(&s));
    let padding = opts
        .and_then(|o| opt_u16(vm, o, "padding"))
        .unwrap_or(1)
        .min(12);
    let padding_x = opts
        .and_then(|o| opt_u16(vm, o, "paddingX"))
        .unwrap_or(padding)
        .min(12);
    let padding_y = opts
        .and_then(|o| opt_u16(vm, o, "paddingY"))
        .unwrap_or(0)
        .min(6);

    let border = if let Some(o) = opts {
        if o.is_object_like() {
            match vm.get(o, "border") {
                Ok(b) if b.kind() == ValueKind::Boolean => {
                    if b.to_bool() {
                        Some(BorderType::Rounded)
                    } else {
                        None
                    }
                }
                Ok(b) if b.kind() == ValueKind::String => {
                    let s = b.as_string().unwrap_or_default();
                    if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("false") {
                        None
                    } else {
                        Some(parse_border_type(&s))
                    }
                }
                _ => default_border,
            }
        } else {
            default_border
        }
    } else {
        default_border
    };

    let raw_lines = if text_arg.kind() == ValueKind::Array {
        js_string_array(vm, text_arg).unwrap_or_default()
    } else if text_arg.kind() == ValueKind::String {
        text_arg
            .as_string()
            .unwrap_or_default()
            .lines()
            .map(ToString::to_string)
            .collect()
    } else if text_arg.is_undefined() {
        Vec::new()
    } else if text_arg.is_object_like() {
        if title.is_none() {
            title = opt_str(vm, text_arg, "title");
        }
        if let Some(arr) = opt_str_array(vm, text_arg, "lines") {
            arr
        } else if let Some(body) = opt_str(vm, text_arg, "content")
            .or_else(|| opt_str(vm, text_arg, "text"))
            .or_else(|| opt_str(vm, text_arg, "body"))
        {
            body.lines().map(ToString::to_string).collect()
        } else {
            inspect_value(
                vm,
                text_arg,
                InspectOptions {
                    colors: false,
                    depth: 3,
                    show_hidden: false,
                },
            )
            .lines()
            .map(ToString::to_string)
            .collect()
        }
    } else {
        vm.to_utf8(text_arg)
            .unwrap_or_default()
            .lines()
            .map(ToString::to_string)
            .collect()
    };

    let lines = if raw_lines.is_empty() {
        vec![String::new()]
    } else {
        raw_lines
    };

    UiNode::Paragraph {
        title,
        lines,
        color,
        border,
        border_color,
        align,
        padding_x,
        padding_y,
    }
}

fn build_list_node(vm: &JsVm, items_val: JsValue, opts: Option<JsValue>) -> Result<UiNode, JsValue> {
    let Some(items) = js_string_array(vm, items_val) else {
        return vm.throw_type_error("eno:tui list(items) expects an array");
    };
    let o = opts.unwrap_or_else(JsValue::undefined);
    Ok(UiNode::List {
        title: opt_str(vm, o, "title"),
        items,
        selected: opt_usize(vm, o, "selected"),
        border: opt_str(vm, o, "border").map_or(BorderType::Rounded, |s| parse_border_type(&s)),
        border_color: opt_str(vm, o, "borderColor")
            .map_or(Color::DarkGray, |s| parse_color(&s)),
        highlight_color: opt_str(vm, o, "highlightColor")
            .or_else(|| opt_str(vm, o, "color"))
            .map_or(Color::Cyan, |s| parse_color(&s)),
    })
}

fn normalize_ratio(raw: f64) -> f64 {
    if !raw.is_finite() {
        return 0.0;
    }
    if raw > 1.0 {
        (raw / 100.0).clamp(0.0, 1.0)
    } else {
        raw.clamp(0.0, 1.0)
    }
}

fn build_gauge_node(vm: &JsVm, first: JsValue, opts: Option<JsValue>) -> Result<UiNode, JsValue> {
    let (ratio, eff_opts) = if first.is_object_like() {
        let ratio = if let Some(p) = opt_f64(vm, first, "percent") {
            (p / 100.0).clamp(0.0, 1.0)
        } else if let Some(r) = opt_f64(vm, first, "ratio") {
            normalize_ratio(r)
        } else if let Some(v) = opt_f64(vm, first, "value") {
            normalize_ratio(v)
        } else {
            return vm.throw_type_error("eno:tui gauge expects a number, percent, or ratio");
        };
        (ratio, opts.unwrap_or(first))
    } else if first.is_number() {
        let n = vm.to_number(first)?;
        (normalize_ratio(n), opts.unwrap_or_else(JsValue::undefined))
    } else {
        return vm.throw_type_error("eno:tui gauge expects a number or options object");
    };

    Ok(UiNode::Gauge {
        title: opt_str(vm, eff_opts, "title"),
        ratio,
        label: opt_str(vm, eff_opts, "label"),
        color: opt_str(vm, eff_opts, "color").map_or(Color::Cyan, |s| parse_color(&s)),
        border: opt_str(vm, eff_opts, "border")
            .map_or(BorderType::Rounded, |s| parse_border_type(&s)),
        border_color: opt_str(vm, eff_opts, "borderColor")
            .map_or(Color::DarkGray, |s| parse_color(&s)),
    })
}

fn build_sparkline_node(
    vm: &JsVm,
    data_val: JsValue,
    opts: Option<JsValue>,
) -> Result<UiNode, JsValue> {
    if data_val.kind() != ValueKind::Array {
        return vm.throw_type_error("eno:tui sparkline(data) expects a numeric array");
    }
    let len = vm.array_len(data_val).unwrap_or(0);
    let mut data = Vec::with_capacity(len);
    for i in 0..len {
        let elem = vm.get_index(data_val, i as u32).unwrap_or_else(|_| JsValue::undefined());
        let n = vm.to_number(elem).unwrap_or(0.0);
        data.push(if n.is_finite() && n > 0.0 { n as u64 } else { 0 });
    }
    let o = opts.unwrap_or_else(JsValue::undefined);
    Ok(UiNode::Sparkline {
        title: opt_str(vm, o, "title"),
        data,
        max: opt_u64(vm, o, "max"),
        color: opt_str(vm, o, "color").map_or(Color::Green, |s| parse_color(&s)),
        border: opt_str(vm, o, "border").map_or(BorderType::Rounded, |s| parse_border_type(&s)),
        border_color: opt_str(vm, o, "borderColor")
            .map_or(Color::DarkGray, |s| parse_color(&s)),
    })
}

fn build_barchart_node(
    vm: &JsVm,
    items_val: JsValue,
    opts: Option<JsValue>,
) -> Result<UiNode, JsValue> {
    let mut bars = Vec::new();
    if items_val.kind() == ValueKind::Array {
        let len = vm.array_len(items_val).unwrap_or(0);
        for i in 0..len {
            let elem = vm.get_index(items_val, i as u32).unwrap_or_else(|_| JsValue::undefined());
            if elem.kind() == ValueKind::Array {
                let label = vm
                    .get_index(elem, 0)
                    .and_then(|v| vm.to_utf8(v))
                    .unwrap_or_else(|_| i.to_string());
                let val = vm
                    .get_index(elem, 1)
                    .and_then(|v| vm.to_number(v))
                    .ok()
                    .filter(|n| n.is_finite() && *n >= 0.0)
                    .map_or(0, |n| n as u64);
                let color = vm
                    .get_index(elem, 2)
                    .ok()
                    .and_then(|v| if v.kind() == ValueKind::String { v.as_string() } else { None })
                    .map(|s| parse_color(&s));
                bars.push(BarItemSpec { label, value: val, color });
            } else if elem.is_object_like() {
                let label = opt_str(vm, elem, "label")
                    .or_else(|| opt_str(vm, elem, "name"))
                    .unwrap_or_else(|| i.to_string());
                let value = opt_u64(vm, elem, "value").unwrap_or(0);
                let color = opt_str(vm, elem, "color").map(|s| parse_color(&s));
                bars.push(BarItemSpec { label, value, color });
            } else if elem.is_number() {
                let n = vm.to_number(elem).unwrap_or(0.0).max(0.0) as u64;
                bars.push(BarItemSpec {
                    label: i.to_string(),
                    value: n,
                    color: None,
                });
            }
        }
    } else if items_val.is_object_like() {
        for key in vm.keys(items_val).unwrap_or_default() {
            let val = opt_u64(vm, items_val, &key).unwrap_or(0);
            bars.push(BarItemSpec {
                label: key,
                value: val,
                color: None,
            });
        }
    } else {
        return vm.throw_type_error("eno:tui barChart(items) expects an array or object");
    }

    let o = opts.unwrap_or_else(JsValue::undefined);
    Ok(UiNode::BarChart {
        title: opt_str(vm, o, "title"),
        bars,
        bar_width: opt_u16(vm, o, "barWidth").unwrap_or(5).max(1),
        bar_gap: opt_u16(vm, o, "barGap").unwrap_or(2),
        color: opt_str(vm, o, "color").map_or(Color::Cyan, |s| parse_color(&s)),
        border: opt_str(vm, o, "border").map_or(BorderType::Rounded, |s| parse_border_type(&s)),
        border_color: opt_str(vm, o, "borderColor")
            .map_or(Color::DarkGray, |s| parse_color(&s)),
    })
}

fn build_tabs_node(
    vm: &JsVm,
    titles_val: JsValue,
    selected_or_opts: Option<JsValue>,
    maybe_opts: Option<JsValue>,
) -> Result<UiNode, JsValue> {
    let Some(titles) = js_string_array(vm, titles_val) else {
        return vm.throw_type_error("eno:tui tabs(titles) expects a string array");
    };
    let (explicit_selected, opts) = match selected_or_opts {
        Some(v) if v.is_number() => (
            vm.to_number(v).ok().filter(|n| n.is_finite() && *n >= 0.0).map(|n| n as usize),
            maybe_opts,
        ),
        Some(v) if v.is_object_like() => (None, Some(v)),
        _ => (None, maybe_opts),
    };
    let o = opts.unwrap_or_else(JsValue::undefined);
    let selected = explicit_selected
        .or_else(|| opt_usize(vm, o, "selected"))
        .unwrap_or(0);
    let border = match vm.get(o, "border") {
        Ok(b) if b.kind() == ValueKind::Boolean => {
            if b.to_bool() {
                Some(BorderType::Rounded)
            } else {
                None
            }
        }
        Ok(b) if b.kind() == ValueKind::String => {
            let s = b.as_string().unwrap_or_default();
            if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("false") {
                None
            } else {
                Some(parse_border_type(&s))
            }
        }
        _ => Some(BorderType::Rounded),
    };

    Ok(UiNode::Tabs {
        title: opt_str(vm, o, "title"),
        titles,
        selected,
        color: opt_str(vm, o, "color").map_or(Color::DarkGray, |s| parse_color(&s)),
        highlight_color: opt_str(vm, o, "highlightColor").map_or(Color::Cyan, |s| parse_color(&s)),
        border,
    })
}

fn parse_opt_border(vm: &JsVm, o: JsValue, default: Option<BorderType>) -> Option<BorderType> {
    if !o.is_object_like() {
        return default;
    }
    match vm.get(o, "border") {
        Ok(b) if b.kind() == ValueKind::Boolean => {
            if b.to_bool() {
                Some(default.unwrap_or(BorderType::Rounded))
            } else {
                None
            }
        }
        Ok(b) if b.kind() == ValueKind::String => {
            let s = b.as_string().unwrap_or_default();
            if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("false") {
                None
            } else {
                Some(parse_border_type(&s))
            }
        }
        _ => default,
    }
}

fn parse_xy_pairs(vm: &JsVm, arr: JsValue) -> Vec<(f64, f64)> {
    if arr.kind() != ValueKind::Array {
        return Vec::new();
    }
    let len = vm.array_len(arr).unwrap_or(0);
    let mut pts = Vec::with_capacity(len);
    for i in 0..len {
        let Ok(elem) = vm.get_index(arr, i as u32) else {
            continue;
        };
        if elem.kind() == ValueKind::Array {
            let x = vm
                .get_index(elem, 0)
                .and_then(|v| vm.to_number(v))
                .ok()
                .filter(|n| n.is_finite());
            let y = vm
                .get_index(elem, 1)
                .and_then(|v| vm.to_number(v))
                .ok()
                .filter(|n| n.is_finite());
            if let (Some(xv), Some(yv)) = (x, y) {
                pts.push((xv, yv));
            }
        } else if elem.is_object_like() {
            if let (Some(xv), Some(yv)) = (opt_f64(vm, elem, "x"), opt_f64(vm, elem, "y")) {
                pts.push((xv, yv));
            }
        } else if elem.is_number() {
            if let Ok(yv) = vm.to_number(elem) {
                if yv.is_finite() {
                    pts.push((i as f64, yv));
                }
            }
        }
    }
    pts
}

fn parse_bounds_pair(vm: &JsVm, obj: JsValue, key: &str) -> Option<[f64; 2]> {
    let arr = vm.get(obj, key).ok()?;
    if arr.kind() != ValueKind::Array {
        return None;
    }
    let min = vm
        .get_index(arr, 0)
        .and_then(|v| vm.to_number(v))
        .ok()
        .filter(|n| n.is_finite())?;
    let max = vm
        .get_index(arr, 1)
        .and_then(|v| vm.to_number(v))
        .ok()
        .filter(|n| n.is_finite())?;
    Some([min, max])
}

fn build_block_node(
    vm: &JsVm,
    opts_val: JsValue,
    child_arg: Option<JsValue>,
) -> Result<UiNode, JsValue> {
    let padding = opt_u16(vm, opts_val, "padding").unwrap_or(0).min(12);
    let child_js = child_arg.or_else(|| {
        vm.get(opts_val, "child")
            .ok()
            .filter(|v| !v.is_undefined() && !v.is_null())
    });
    let child = match child_js {
        Some(c) if !c.is_undefined() && !c.is_null() => Some(Box::new(node_from_js(vm, c)?)),
        _ => None,
    };
    Ok(UiNode::Block {
        title: opt_str(vm, opts_val, "title"),
        title_bottom: opt_str(vm, opts_val, "titleBottom"),
        borders: opt_str(vm, opts_val, "borders")
            .map_or(ratatui::widgets::Borders::ALL, |s| parse_borders(&s)),
        border: opt_str(vm, opts_val, "border")
            .map_or(BorderType::Rounded, |s| parse_border_type(&s)),
        border_color: opt_str(vm, opts_val, "borderColor")
            .or_else(|| opt_str(vm, opts_val, "color"))
            .map_or(Color::Cyan, |s| parse_color(&s)),
        bg: opt_str(vm, opts_val, "bg").map_or(Color::Reset, |s| parse_color(&s)),
        padding_x: opt_u16(vm, opts_val, "paddingX").unwrap_or(padding).min(12),
        padding_y: opt_u16(vm, opts_val, "paddingY").unwrap_or(padding).min(6),
        child,
    })
}

fn build_line_gauge_node(
    vm: &JsVm,
    first: JsValue,
    opts: Option<JsValue>,
) -> Result<UiNode, JsValue> {
    let (ratio, eff_opts) = if first.is_object_like() {
        let ratio = if let Some(p) = opt_f64(vm, first, "percent") {
            (p / 100.0).clamp(0.0, 1.0)
        } else if let Some(r) = opt_f64(vm, first, "ratio") {
            normalize_ratio(r)
        } else if let Some(v) = opt_f64(vm, first, "value") {
            normalize_ratio(v)
        } else {
            return vm.throw_type_error("eno:tui lineGauge expects a number, percent, or ratio");
        };
        (ratio, opts.unwrap_or(first))
    } else if first.is_number() {
        let n = vm.to_number(first)?;
        (normalize_ratio(n), opts.unwrap_or_else(JsValue::undefined))
    } else {
        return vm.throw_type_error("eno:tui lineGauge expects a number or options object");
    };

    let title = opt_str(vm, eff_opts, "title");
    let default_border = title.as_ref().map(|_| BorderType::Rounded);
    let thick = opt_str(vm, eff_opts, "lineStyle")
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("thick"))
        || opt_bool(vm, eff_opts, "thick").unwrap_or(false);

    Ok(UiNode::LineGauge {
        title,
        ratio,
        label: opt_str(vm, eff_opts, "label"),
        color: opt_str(vm, eff_opts, "filledColor")
            .or_else(|| opt_str(vm, eff_opts, "color"))
            .map_or(Color::Cyan, |s| parse_color(&s)),
        unfilled_color: opt_str(vm, eff_opts, "unfilledColor")
            .map_or(Color::DarkGray, |s| parse_color(&s)),
        filled_symbol: opt_str(vm, eff_opts, "filledSymbol"),
        unfilled_symbol: opt_str(vm, eff_opts, "unfilledSymbol"),
        thick,
        border: parse_opt_border(vm, eff_opts, default_border),
        border_color: opt_str(vm, eff_opts, "borderColor")
            .map_or(Color::DarkGray, |s| parse_color(&s)),
    })
}

fn build_chart_axis(vm: &JsVm, obj: JsValue, key: &str) -> ChartAxisSpec {
    let Ok(ax) = vm.get(obj, key) else {
        return ChartAxisSpec::default();
    };
    if !ax.is_object_like() {
        return ChartAxisSpec::default();
    }
    ChartAxisSpec {
        title: opt_str(vm, ax, "title"),
        bounds: parse_bounds_pair(vm, ax, "bounds"),
        labels: opt_str_array(vm, ax, "labels"),
        color: opt_str(vm, ax, "color").map(|s| parse_color(&s)),
        align: opt_str(vm, ax, "align").map_or(Alignment::Left, |s| parse_align(&s)),
    }
}

fn build_chart_node(
    vm: &JsVm,
    first: JsValue,
    opts: Option<JsValue>,
) -> Result<UiNode, JsValue> {
    let (ds_arr, o) = if first.kind() == ValueKind::Array {
        (first, opts.unwrap_or_else(JsValue::undefined))
    } else if first.is_object_like() {
        let ds = vm
            .get(first, "datasets")
            .ok()
            .filter(|v| v.kind() == ValueKind::Array)
            .unwrap_or(first);
        (ds, opts.unwrap_or(first))
    } else {
        return vm.throw_type_error("eno:tui chart expects a datasets array or options object");
    };

    let palette = [Color::Cyan, Color::Yellow, Color::Green, Color::Magenta, Color::LightRed];
    let mut datasets = Vec::new();
    if ds_arr.kind() == ValueKind::Array {
        let len = vm.array_len(ds_arr).unwrap_or(0);
        let first_is_num_or_pair = len > 0
            && vm
                .get_index(ds_arr, 0)
                .is_ok_and(|el| el.is_number() || el.kind() == ValueKind::Array);
        if first_is_num_or_pair {
            datasets.push(ChartDatasetSpec {
                name: opt_str(vm, o, "name"),
                data: parse_xy_pairs(vm, ds_arr),
                marker: opt_str(vm, o, "marker").map_or(ratatui::symbols::Marker::Braille, |s| parse_marker(&s)),
                graph_type: opt_str(vm, o, "graphType")
                    .map_or(ratatui::widgets::GraphType::Line, |s| parse_graph_type(&s)),
                color: opt_str(vm, o, "color").map_or(Color::Cyan, |s| parse_color(&s)),
            });
        } else {
            for i in 0..len {
                let Ok(item) = vm.get_index(ds_arr, i as u32) else {
                    continue;
                };
                if !item.is_object_like() {
                    continue;
                }
                let data_val = vm.get(item, "data").unwrap_or_else(|_| JsValue::undefined());
                let pts = parse_xy_pairs(vm, data_val);
                datasets.push(ChartDatasetSpec {
                    name: opt_str(vm, item, "name"),
                    data: pts,
                    marker: opt_str(vm, item, "marker")
                        .map_or(ratatui::symbols::Marker::Braille, |s| parse_marker(&s)),
                    graph_type: opt_str(vm, item, "graphType")
                        .or_else(|| opt_str(vm, item, "type"))
                        .map_or(ratatui::widgets::GraphType::Line, |s| parse_graph_type(&s)),
                    color: opt_str(vm, item, "color")
                        .map_or(palette[i % palette.len()], |s| parse_color(&s)),
                });
            }
        }
    }

    let legend_position = match vm.get(o, "legendPosition") {
        Ok(v) if v.kind() == ValueKind::Boolean => {
            if v.to_bool() {
                Some(ratatui::widgets::LegendPosition::TopRight)
            } else {
                None
            }
        }
        Ok(v) if v.kind() == ValueKind::String => parse_legend_position(&v.as_string().unwrap_or_default()),
        _ => Some(ratatui::widgets::LegendPosition::TopRight),
    };

    Ok(UiNode::Chart {
        title: opt_str(vm, o, "title"),
        datasets,
        x_axis: build_chart_axis(vm, o, "xAxis"),
        y_axis: build_chart_axis(vm, o, "yAxis"),
        legend_position,
        border: parse_opt_border(vm, o, Some(BorderType::Rounded)),
        border_color: opt_str(vm, o, "borderColor")
            .map_or(Color::DarkGray, |s| parse_color(&s)),
    })
}

fn build_canvas_node(
    vm: &JsVm,
    first: JsValue,
    opts: Option<JsValue>,
) -> Result<UiNode, JsValue> {
    let (shapes_val, o) = if first.kind() == ValueKind::Array {
        (first, opts.unwrap_or_else(JsValue::undefined))
    } else if first.is_object_like() {
        let arr = vm
            .get(first, "shapes")
            .unwrap_or_else(|_| JsValue::undefined());
        (arr, opts.unwrap_or(first))
    } else {
        return vm.throw_type_error("eno:tui canvas expects a shapes array or options object");
    };

    let mut shapes = Vec::new();
    if shapes_val.kind() == ValueKind::Array {
        let len = vm.array_len(shapes_val).unwrap_or(0);
        for i in 0..len {
            let Ok(sh) = vm.get_index(shapes_val, i as u32) else {
                continue;
            };
            if !sh.is_object_like() {
                continue;
            }
            let kind = opt_str(vm, sh, "type")
                .or_else(|| opt_str(vm, sh, "kind"))
                .unwrap_or_default()
                .to_ascii_lowercase();
            let color = opt_str(vm, sh, "color").map_or(Color::Cyan, |s| parse_color(&s));
            match kind.as_str() {
                "line" => {
                    shapes.push(CanvasShapeSpec::Line {
                        x1: opt_f64(vm, sh, "x1").unwrap_or(0.0),
                        y1: opt_f64(vm, sh, "y1").unwrap_or(0.0),
                        x2: opt_f64(vm, sh, "x2").unwrap_or(0.0),
                        y2: opt_f64(vm, sh, "y2").unwrap_or(0.0),
                        color,
                        filled: opt_bool(vm, sh, "filled").unwrap_or(false),
                        fill_to_y: opt_f64(vm, sh, "fillToY"),
                    });
                }
                "rect" | "rectangle" => {
                    shapes.push(CanvasShapeSpec::Rectangle {
                        x: opt_f64(vm, sh, "x").unwrap_or(0.0),
                        y: opt_f64(vm, sh, "y").unwrap_or(0.0),
                        width: opt_f64(vm, sh, "width").unwrap_or(10.0),
                        height: opt_f64(vm, sh, "height").unwrap_or(10.0),
                        color,
                    });
                }
                "circle" => {
                    shapes.push(CanvasShapeSpec::Circle {
                        x: opt_f64(vm, sh, "x").unwrap_or(0.0),
                        y: opt_f64(vm, sh, "y").unwrap_or(0.0),
                        radius: opt_f64(vm, sh, "radius").or_else(|| opt_f64(vm, sh, "r")).unwrap_or(5.0),
                        color,
                    });
                }
                "points" => {
                    let coords = vm
                        .get(sh, "coords")
                        .ok()
                        .or_else(|| vm.get(sh, "points").ok())
                        .map_or_else(Vec::new, |arr| parse_xy_pairs(vm, arr));
                    shapes.push(CanvasShapeSpec::Points { coords, color });
                }
                "map" => {
                    let resolution = if opt_str(vm, sh, "resolution")
                        .is_some_and(|s| s.eq_ignore_ascii_case("high"))
                    {
                        MapResolution::High
                    } else {
                        MapResolution::Low
                    };
                    shapes.push(CanvasShapeSpec::Map { resolution, color });
                }
                "label" | "text" | "print" => {
                    let text = opt_str(vm, sh, "text")
                        .or_else(|| opt_str(vm, sh, "label"))
                        .unwrap_or_default();
                    shapes.push(CanvasShapeSpec::Label {
                        x: opt_f64(vm, sh, "x").unwrap_or(0.0),
                        y: opt_f64(vm, sh, "y").unwrap_or(0.0),
                        text,
                        color,
                    });
                }
                _ => {}
            }
        }
    }

    Ok(UiNode::Canvas {
        title: opt_str(vm, o, "title"),
        x_bounds: parse_bounds_pair(vm, o, "xBounds").unwrap_or([0.0, 100.0]),
        y_bounds: parse_bounds_pair(vm, o, "yBounds").unwrap_or([0.0, 100.0]),
        marker: opt_str(vm, o, "marker")
            .map_or(ratatui::symbols::Marker::Braille, |s| parse_marker(&s)),
        background_color: opt_str(vm, o, "backgroundColor")
            .or_else(|| opt_str(vm, o, "bg"))
            .map_or(Color::Reset, |s| parse_color(&s)),
        shapes,
        border: parse_opt_border(vm, o, Some(BorderType::Rounded)),
        border_color: opt_str(vm, o, "borderColor")
            .map_or(Color::DarkGray, |s| parse_color(&s)),
    })
}

fn parse_event_ymd(s: &str, default_year: i32, default_month: u8) -> Option<(i32, u8, u8)> {
    let parts: Vec<&str> = s.trim().split('-').collect();
    if parts.len() == 3 {
        let y = parts[0].parse::<i32>().ok()?;
        let m = parts[1].parse::<u8>().ok()?;
        let d = parts[2].parse::<u8>().ok()?;
        Some((y, m, d))
    } else if parts.len() == 1 {
        let d = parts[0].parse::<u8>().ok()?;
        Some((default_year, default_month, d))
    } else {
        None
    }
}

fn build_calendar_node(
    vm: &JsVm,
    first: Option<JsValue>,
    second: Option<JsValue>,
    third: Option<JsValue>,
) -> UiNode {
    let (now_y, now_m, now_d) = current_ymd();
    let (year, month, opts) = match (first, second, third) {
        (Some(y_val), Some(m_val), rest) if y_val.is_number() && m_val.is_number() => {
            let y = vm.to_number(y_val).ok().map_or(now_y, |n| n as i32);
            let m = vm
                .to_number(m_val)
                .ok()
                .map_or(now_m, |n| (n as i32).clamp(1, 12) as u8);
            (y, m, rest)
        }
        (Some(o), _, _) if o.is_object_like() => {
            let y = opt_f64(vm, o, "year").map_or(now_y, |n| n as i32);
            let m = opt_f64(vm, o, "month").map_or(now_m, |n| (n as i32).clamp(1, 12) as u8);
            (y, m, Some(o))
        }
        _ => (now_y, now_m, second),
    };

    let o = opts.unwrap_or_else(JsValue::undefined);
    let mut events = Vec::new();
    if opt_bool(vm, o, "highlightToday").unwrap_or(true) && year == now_y && month == now_m {
        events.push(CalendarEventSpec {
            year: now_y,
            month: now_m,
            day: now_d,
            style: Style::new()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        });
    }

    if let Ok(ev_val) = vm.get(o, "events") {
        if ev_val.kind() == ValueKind::Array {
            let len = vm.array_len(ev_val).unwrap_or(0);
            for i in 0..len {
                let Ok(item) = vm.get_index(ev_val, i as u32) else {
                    continue;
                };
                if item.is_number() {
                    if let Ok(d) = vm.to_number(item) {
                        events.push(CalendarEventSpec {
                            year,
                            month,
                            day: d.clamp(1.0, 31.0) as u8,
                            style: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                        });
                    }
                } else if item.is_object_like() {
                    let ymd = opt_f64(vm, item, "day")
                        .map(|d| (year, month, d.clamp(1.0, 31.0) as u8))
                        .or_else(|| {
                            opt_str(vm, item, "date")
                                .and_then(|s| parse_event_ymd(&s, year, month))
                        });
                    if let Some((ey, em, ed)) = ymd {
                        let mut st = Style::new();
                        if let Some(fg) = opt_str(vm, item, "color") {
                            st = st.fg(parse_color(&fg));
                        } else {
                            st = st.fg(Color::Yellow);
                        }
                        if let Some(bg) = opt_str(vm, item, "bg") {
                            st = st.bg(parse_color(&bg));
                        }
                        if opt_bool(vm, item, "bold").unwrap_or(true) {
                            st = st.add_modifier(Modifier::BOLD);
                        }
                        events.push(CalendarEventSpec {
                            year: ey,
                            month: em,
                            day: ed,
                            style: st,
                        });
                    }
                }
            }
        } else if ev_val.is_object_like() {
            for k in vm.keys(ev_val).unwrap_or_default() {
                if let Some((ey, em, ed)) = parse_event_ymd(&k, year, month) {
                    let color = opt_str(vm, ev_val, &k).map_or(Color::Yellow, |s| parse_color(&s));
                    events.push(CalendarEventSpec {
                        year: ey,
                        month: em,
                        day: ed,
                        style: Style::new().fg(color).add_modifier(Modifier::BOLD),
                    });
                }
            }
        }
    }

    UiNode::Calendar {
        title: opt_str(vm, o, "title"),
        year,
        month,
        events,
        show_month: opt_bool(vm, o, "showMonthHeader").unwrap_or(true),
        show_weekdays: opt_bool(vm, o, "showWeekdaysHeader").unwrap_or(true),
        show_surrounding: opt_bool(vm, o, "showSurrounding").unwrap_or(false),
        header_color: opt_str(vm, o, "headerColor").map_or(Color::Cyan, |s| parse_color(&s)),
        weekday_color: opt_str(vm, o, "weekdayColor").map_or(Color::DarkGray, |s| parse_color(&s)),
        default_color: opt_str(vm, o, "defaultColor")
            .or_else(|| opt_str(vm, o, "color"))
            .map_or(Color::Reset, |s| parse_color(&s)),
        border: parse_opt_border(vm, o, Some(BorderType::Rounded)),
        border_color: opt_str(vm, o, "borderColor")
            .map_or(Color::DarkGray, |s| parse_color(&s)),
    }
}

fn build_scrollbar_node(vm: &JsVm, opts: Option<JsValue>) -> UiNode {
    let o = opts.unwrap_or_else(JsValue::undefined);
    UiNode::Scrollbar {
        content_length: opt_usize(vm, o, "contentLength").unwrap_or(20).max(1),
        position: opt_usize(vm, o, "position").unwrap_or(0),
        viewport_length: opt_usize(vm, o, "viewportLength"),
        orientation: opt_str(vm, o, "orientation").map_or(
            ratatui::widgets::ScrollbarOrientation::VerticalRight,
            |s| parse_scrollbar_orientation(&s),
        ),
        thumb_symbol: opt_str(vm, o, "thumbSymbol"),
        track_symbol: opt_str(vm, o, "trackSymbol"),
        begin_symbol: opt_str(vm, o, "beginSymbol"),
        end_symbol: opt_str(vm, o, "endSymbol"),
        thumb_color: opt_str(vm, o, "thumbColor")
            .or_else(|| opt_str(vm, o, "color"))
            .map_or(Color::Cyan, |s| parse_color(&s)),
        track_color: opt_str(vm, o, "trackColor")
            .map_or(Color::DarkGray, |s| parse_color(&s)),
    }
}

fn build_fill_node(vm: &JsVm, first: Option<JsValue>, second: Option<JsValue>) -> UiNode {
    let (symbol, opts) = match first {
        Some(v) if v.kind() == ValueKind::String => (
            v.as_string().unwrap_or_else(|| "█".to_string()),
            second.unwrap_or_else(JsValue::undefined),
        ),
        Some(v) if v.is_object_like() => (
            opt_str(vm, v, "symbol").unwrap_or_else(|| "█".to_string()),
            second.unwrap_or(v),
        ),
        _ => (
            "█".to_string(),
            second.unwrap_or_else(JsValue::undefined),
        ),
    };
    UiNode::Fill {
        symbol,
        color: opt_str(vm, opts, "color").map_or(Color::Cyan, |s| parse_color(&s)),
        bg: opt_str(vm, opts, "bg").map_or(Color::Reset, |s| parse_color(&s)),
    }
}

fn build_logo_node(vm: &JsVm, first: Option<JsValue>, second: Option<JsValue>) -> UiNode {
    let (size_str, opts) = match first {
        Some(v) if v.kind() == ValueKind::String => (
            v.as_string().unwrap_or_default(),
            second.unwrap_or_else(JsValue::undefined),
        ),
        Some(v) if v.is_object_like() => (
            opt_str(vm, v, "size").unwrap_or_default(),
            second.unwrap_or(v),
        ),
        _ => (String::new(), second.unwrap_or_else(JsValue::undefined)),
    };
    UiNode::Logo {
        small: size_str.trim().eq_ignore_ascii_case("small"),
        title: opt_str(vm, opts, "title"),
        border: parse_opt_border(vm, opts, None),
        border_color: opt_str(vm, opts, "borderColor")
            .map_or(Color::DarkGray, |s| parse_color(&s)),
    }
}

fn build_mascot_node(vm: &JsVm, first: Option<JsValue>) -> UiNode {
    let opts = first.unwrap_or_else(JsValue::undefined);
    let red_eyes = if opts.kind() == ValueKind::String {
        opts.as_string()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("red"))
    } else {
        opt_bool(vm, opts, "redEyes").unwrap_or(false)
            || opt_str(vm, opts, "eye")
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("red"))
    };
    UiNode::Mascot {
        red_eyes,
        title: opt_str(vm, opts, "title"),
        border: parse_opt_border(vm, opts, None),
        border_color: opt_str(vm, opts, "borderColor")
            .map_or(Color::DarkGray, |s| parse_color(&s)),
    }
}

fn node_from_js(vm: &JsVm, val: JsValue) -> Result<UiNode, JsValue> {
    if val.kind() == ValueKind::String {
        return Ok(build_paragraph_node(vm, val, None, None));
    }
    if !val.is_object_like() {
        return vm.throw_type_error("eno:tui node must be an object or string");
    }

    let kind = opt_str(vm, val, "type")
        .or_else(|| opt_str(vm, val, "kind"))
        .unwrap_or_else(|| {
            if vm.get(val, "children").is_ok_and(|c| c.kind() == ValueKind::Array) {
                "vstack".to_string()
            } else if vm.get(val, "rows").is_ok_and(|c| c.kind() == ValueKind::Array)
                || vm.get(val, "data").is_ok_and(|d| d.is_object_like())
            {
                "table".to_string()
            } else if vm.get(val, "items").is_ok_and(|c| c.kind() == ValueKind::Array) {
                "list".to_string()
            } else {
                "panel".to_string()
            }
        })
        .to_ascii_lowercase();

    match kind.as_str() {
        "vstack" | "column" | "col" | "hstack" | "row" => {
            let direction = if matches!(kind.as_str(), "hstack" | "row") {
                Direction::Horizontal
            } else {
                Direction::Vertical
            };
            let gap = opt_u16(vm, val, "gap").unwrap_or(0);
            let mut children = Vec::new();
            if let Ok(ch_arr) = vm.get(val, "children") {
                if ch_arr.kind() == ValueKind::Array {
                    let len = vm.array_len(ch_arr).unwrap_or(0);
                    for i in 0..len {
                        let child = vm.get_index(ch_arr, i as u32)?;
                        children.push(node_from_js(vm, child)?);
                    }
                }
            }
            let mut constraints = Vec::new();
            if let Ok(c_arr) = vm.get(val, "constraints") {
                if c_arr.kind() == ValueKind::Array {
                    let len = vm.array_len(c_arr).unwrap_or(0);
                    for i in 0..len {
                        let item = vm.get_index(c_arr, i as u32)?;
                        constraints.push(parse_constraint(vm, item));
                    }
                }
            }
            Ok(UiNode::Split {
                direction,
                gap,
                constraints,
                children,
            })
        }
        "zstack" | "overlay" | "layers" => {
            let mut children = Vec::new();
            if let Ok(ch_arr) = vm.get(val, "children") {
                if ch_arr.kind() == ValueKind::Array {
                    let len = vm.array_len(ch_arr).unwrap_or(0);
                    for i in 0..len {
                        let child = vm.get_index(ch_arr, i as u32)?;
                        children.push(node_from_js(vm, child)?);
                    }
                }
            }
            Ok(UiNode::Layers(children))
        }
        "block" => build_block_node(vm, val, None),
        "table" => {
            let data = vm.get(val, "data").unwrap_or_else(|_| JsValue::undefined());
            extract_table_node(vm, data, Some(val))
        }
        "list" => {
            let items = vm.get(val, "items").unwrap_or_else(|_| JsValue::undefined());
            build_list_node(vm, items, Some(val))
        }
        "gauge" => build_gauge_node(vm, val, Some(val)),
        "linegauge" | "line_gauge" => build_line_gauge_node(vm, val, Some(val)),
        "sparkline" => {
            let data = vm.get(val, "data").unwrap_or_else(|_| JsValue::undefined());
            build_sparkline_node(vm, data, Some(val))
        }
        "barchart" | "bar_chart" | "bar" => {
            let data = vm
                .get(val, "items")
                .ok()
                .filter(|v| !v.is_undefined())
                .or_else(|| vm.get(val, "bars").ok().filter(|v| !v.is_undefined()))
                .or_else(|| vm.get(val, "data").ok())
                .unwrap_or_else(JsValue::undefined);
            build_barchart_node(vm, data, Some(val))
        }
        "chart" => build_chart_node(vm, val, Some(val)),
        "canvas" => build_canvas_node(vm, val, Some(val)),
        "calendar" | "monthly" => Ok(build_calendar_node(vm, Some(val), None, None)),
        "scrollbar" => Ok(build_scrollbar_node(vm, Some(val))),
        "fill" => Ok(build_fill_node(vm, Some(val), Some(val))),
        "clear" => Ok(UiNode::Clear),
        "logo" | "ratatuilogo" | "ratatui_logo" => Ok(build_logo_node(vm, Some(val), Some(val))),
        "mascot" | "ratatuimascot" | "ratatui_mascot" => Ok(build_mascot_node(vm, Some(val))),
        "tabs" => {
            let titles = vm.get(val, "titles").unwrap_or_else(|_| JsValue::undefined());
            build_tabs_node(vm, titles, None, Some(val))
        }
        "text" => {
            let body = vm
                .get(val, "text")
                .ok()
                .filter(|v| !v.is_undefined())
                .or_else(|| vm.get(val, "content").ok().filter(|v| !v.is_undefined()))
                .or_else(|| vm.get(val, "lines").ok())
                .unwrap_or(val);
            Ok(build_paragraph_node(vm, body, Some(val), None))
        }
        _ => {
            let body = vm
                .get(val, "content")
                .ok()
                .filter(|v| !v.is_undefined())
                .or_else(|| vm.get(val, "text").ok().filter(|v| !v.is_undefined()))
                .or_else(|| vm.get(val, "lines").ok().filter(|v| !v.is_undefined()))
                .unwrap_or(val);
            Ok(build_paragraph_node(vm, body, Some(val), Some(BorderType::Rounded)))
        }
    }
}

fn render_inline_with_opts(vm: &JsVm, node: &UiNode, opts: Option<JsValue>) -> String {
    let colors = resolve_colors(vm, opts);
    let width = opts.and_then(|o| opt_u16(vm, o, "width"));
    let height = opts.and_then(|o| opt_u16(vm, o, "height"));
    render_node_inline(node, width, height, colors)
}

fn event_to_js(vm: &JsVm, ev: Event) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    match ev {
        Event::Key(key) => {
            vm.set_str(obj, "type", "key")?;
            let (code_str, ch_opt) = match key.code {
                KeyCode::Backspace => ("Backspace".to_string(), None),
                KeyCode::Enter => ("Enter".to_string(), None),
                KeyCode::Left => ("Left".to_string(), None),
                KeyCode::Right => ("Right".to_string(), None),
                KeyCode::Up => ("Up".to_string(), None),
                KeyCode::Down => ("Down".to_string(), None),
                KeyCode::Home => ("Home".to_string(), None),
                KeyCode::End => ("End".to_string(), None),
                KeyCode::PageUp => ("PageUp".to_string(), None),
                KeyCode::PageDown => ("PageDown".to_string(), None),
                KeyCode::Tab => ("Tab".to_string(), None),
                KeyCode::BackTab => ("BackTab".to_string(), None),
                KeyCode::Delete => ("Delete".to_string(), None),
                KeyCode::Insert => ("Insert".to_string(), None),
                KeyCode::Esc => ("Esc".to_string(), None),
                KeyCode::F(n) => (format!("F{n}"), None),
                KeyCode::Char(c) => {
                    let s = c.to_string();
                    (s.clone(), Some(s))
                }
                _ => ("Unknown".to_string(), None),
            };
            vm.set_str(obj, "code", &code_str)?;
            if let Some(ch) = ch_opt {
                vm.set_str(obj, "char", &ch)?;
            }
            let kind_str = match key.kind {
                KeyEventKind::Press => "press",
                KeyEventKind::Repeat => "repeat",
                KeyEventKind::Release => "release",
            };
            vm.set_str(obj, "kind", kind_str)?;
            vm.set(obj, "ctrl", vm.bool(key.modifiers.contains(KeyModifiers::CONTROL)))?;
            vm.set(obj, "alt", vm.bool(key.modifiers.contains(KeyModifiers::ALT)))?;
            vm.set(obj, "shift", vm.bool(key.modifiers.contains(KeyModifiers::SHIFT)))?;
        }
        Event::Resize(w, h) => {
            vm.set_str(obj, "type", "resize")?;
            vm.set(obj, "width", vm.int32(i32::from(w)))?;
            vm.set(obj, "height", vm.int32(i32::from(h)))?;
        }
        Event::FocusGained => {
            vm.set_str(obj, "type", "focusGained")?;
        }
        Event::FocusLost => {
            vm.set_str(obj, "type", "focusLost")?;
        }
        Event::Mouse(m) => {
            vm.set_str(obj, "type", "mouse")?;
            vm.set(obj, "column", vm.int32(i32::from(m.column)))?;
            vm.set(obj, "row", vm.int32(i32::from(m.row)))?;
        }
        _ => {
            vm.set_str(obj, "type", "other")?;
        }
    }
    Ok(obj)
}

fn build_screen_handle(
    vm: &JsVm,
    opts: Option<JsValue>,
) -> Result<(JsValue, Rc<RefCell<ScreenGuard>>), JsValue> {
    let o = opts.unwrap_or_else(JsValue::undefined);
    let inline_height = opt_u16(vm, o, "inlineHeight");
    let default_alt = inline_height.is_none();
    let alternate = opt_bool(vm, o, "alternateScreen").unwrap_or(default_alt);
    let raw_mode = opt_bool(vm, o, "rawMode").unwrap_or(true);
    let hide_cursor = opt_bool(vm, o, "hideCursor").unwrap_or(true);

    let guard = match ScreenGuard::new(alternate, raw_mode, hide_cursor, inline_height) {
        Ok(g) => Rc::new(RefCell::new(g)),
        Err(err) => return vm.throw_error(&format!("eno:tui createScreen failed: {err}")),
    };

    let screen = vm.create_object();

    let g_size = Rc::clone(&guard);
    vm.set_method(screen, "size", 0, move |vm, _this, _args| {
        let borrow = g_size.borrow();
        let Some(term) = borrow.terminal.as_ref() else {
            return vm.throw_error("eno:tui screen has been closed");
        };
        let sz = match term.size() {
            Ok(s) => s,
            Err(e) => return vm.throw_error(&format!("eno:tui screen.size failed: {e}")),
        };
        let obj = vm.create_object();
        vm.set(obj, "width", vm.int32(i32::from(sz.width)))?;
        vm.set(obj, "height", vm.int32(i32::from(sz.height)))?;
        Ok(obj)
    })?;

    let g_draw = Rc::clone(&guard);
    vm.set_method(screen, "draw", 1, move |vm, _this, args| {
        let node_val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let node = node_from_js(vm, node_val)?;
        let mut borrow = g_draw.borrow_mut();
        let Some(term) = borrow.terminal.as_mut() else {
            return vm.throw_error("eno:tui screen has been closed");
        };
        if let Err(err) = term.draw(|frame| {
            let area = frame.area();
            frame.render_widget(UiNodeWidget(&node), area);
        }) {
            return vm.throw_error(&format!("eno:tui screen.draw failed: {err}"));
        }
        Ok(vm.undefined())
    })?;

    let g_clear = Rc::clone(&guard);
    vm.set_method(screen, "clear", 0, move |vm, _this, _args| {
        let mut borrow = g_clear.borrow_mut();
        let Some(term) = borrow.terminal.as_mut() else {
            return vm.throw_error("eno:tui screen has been closed");
        };
        if let Err(err) = term.clear() {
            return vm.throw_error(&format!("eno:tui screen.clear failed: {err}"));
        }
        Ok(vm.undefined())
    })?;

    let g_poll = Rc::clone(&guard);
    vm.set_method(screen, "pollEvent", 1, move |vm, _this, args| {
        if g_poll.borrow().terminal.is_none() {
            return vm.throw_error("eno:tui screen has been closed");
        }
        let timeout_ms = args
            .first()
            .and_then(|v| vm.to_number(*v).ok())
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map_or(50u64, |n| n as u64);
        match ct_event::poll(Duration::from_millis(timeout_ms)) {
            Ok(true) => match ct_event::read() {
                Ok(ev) => event_to_js(vm, ev),
                Err(e) => vm.throw_error(&format!("eno:tui event.read failed: {e}")),
            },
            Ok(false) => Ok(vm.null()),
            Err(e) => vm.throw_error(&format!("eno:tui event.poll failed: {e}")),
        }
    })?;

    let g_next = Rc::clone(&guard);
    vm.set_method(screen, "nextEvent", 1, move |vm, _this, args| {
        if g_next.borrow().terminal.is_none() {
            return vm.throw_error("eno:tui screen has been closed");
        }
        let timeout_ms = args
            .first()
            .filter(|v| !v.is_undefined() && !v.is_null())
            .and_then(|v| vm.to_number(*v).ok())
            .filter(|n| n.is_finite() && *n >= 0.0);
        if let Some(ms) = timeout_ms {
            match ct_event::poll(Duration::from_millis(ms as u64)) {
                Ok(true) => match ct_event::read() {
                    Ok(ev) => event_to_js(vm, ev),
                    Err(e) => vm.throw_error(&format!("eno:tui event.read failed: {e}")),
                },
                Ok(false) => Ok(vm.null()),
                Err(e) => vm.throw_error(&format!("eno:tui event.poll failed: {e}")),
            }
        } else {
            match ct_event::read() {
                Ok(ev) => event_to_js(vm, ev),
                Err(e) => vm.throw_error(&format!("eno:tui event.read failed: {e}")),
            }
        }
    })?;

    let g_close = Rc::clone(&guard);
    vm.set_method(screen, "close", 0, move |vm, _this, _args| {
        g_close.borrow_mut().restore();
        Ok(vm.undefined())
    })?;

    let g_open = Rc::clone(&guard);
    vm.set_method(screen, "isOpen", 0, move |vm, _this, _args| {
        Ok(vm.bool(g_open.borrow().terminal.is_some()))
    })?;

    Ok((screen, guard))
}

pub fn register_eno_tui(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set_method(obj, "table", 2, |vm, _this, args| {
        let data = args.first().copied().unwrap_or_else(JsValue::undefined);
        let opts = args.get(1).copied();
        let node = extract_table_node(vm, data, opts)?;
        let style_opts = opts.filter(|o| o.is_object_like() && o.kind() != ValueKind::Array);
        Ok(vm.string(&render_inline_with_opts(vm, &node, style_opts)))
    })?;

    let register_box_like = |name: &str| -> Result<(), JsValue> {
        vm.set_method(obj, name, 2, |vm, _this, args| {
            let first = args.first().copied().unwrap_or_else(JsValue::undefined);
            let second = args.get(1).copied();
            let eff_opts = match second {
                Some(o) if o.is_object_like() => Some(o),
                None if first.is_object_like() && first.kind() != ValueKind::Array => Some(first),
                _ => None,
            };
            let node = build_paragraph_node(vm, first, eff_opts, Some(BorderType::Rounded));
            Ok(vm.string(&render_inline_with_opts(vm, &node, eff_opts)))
        })?;
        Ok(())
    };
    register_box_like("panel")?;
    register_box_like("box")?;
    register_box_like("paragraph")?;

    vm.set_method(obj, "text", 2, |vm, _this, args| {
        let first = args.first().copied().unwrap_or_else(JsValue::undefined);
        let second = args.get(1).copied();
        let eff_opts = match second {
            Some(o) if o.is_object_like() => Some(o),
            None if first.is_object_like() && first.kind() != ValueKind::Array => Some(first),
            _ => None,
        };
        let node = build_paragraph_node(vm, first, eff_opts, None);
        Ok(vm.string(&render_inline_with_opts(vm, &node, eff_opts)))
    })?;

    vm.set_method(obj, "block", 2, |vm, _this, args| {
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        let child = args.get(1).copied();
        let node = build_block_node(vm, opts, child)?;
        Ok(vm.string(&render_inline_with_opts(vm, &node, Some(opts))))
    })?;

    vm.set_method(obj, "lineGauge", 2, |vm, _this, args| {
        let first = args.first().copied().unwrap_or_else(JsValue::undefined);
        let second = args.get(1).copied();
        let eff_opts = second.or(if first.is_object_like() { Some(first) } else { None });
        let node = build_line_gauge_node(vm, first, second)?;
        Ok(vm.string(&render_inline_with_opts(vm, &node, eff_opts)))
    })?;

    vm.set_method(obj, "chart", 2, |vm, _this, args| {
        let first = args.first().copied().unwrap_or_else(JsValue::undefined);
        let second = args.get(1).copied();
        let eff_opts = second.or(if first.is_object_like() && first.kind() != ValueKind::Array {
            Some(first)
        } else {
            None
        });
        let node = build_chart_node(vm, first, second)?;
        Ok(vm.string(&render_inline_with_opts(vm, &node, eff_opts)))
    })?;

    vm.set_method(obj, "canvas", 2, |vm, _this, args| {
        let first = args.first().copied().unwrap_or_else(JsValue::undefined);
        let second = args.get(1).copied();
        let eff_opts = second.or(if first.is_object_like() && first.kind() != ValueKind::Array {
            Some(first)
        } else {
            None
        });
        let node = build_canvas_node(vm, first, second)?;
        Ok(vm.string(&render_inline_with_opts(vm, &node, eff_opts)))
    })?;

    let register_calendar = |name: &str| -> Result<(), JsValue> {
        vm.set_method(obj, name, 3, |vm, _this, args| {
            let first = args.first().copied();
            let second = args.get(1).copied();
            let third = args.get(2).copied();
            let eff_opts = third
                .or_else(|| second.filter(|v| v.is_object_like()))
                .or_else(|| first.filter(|v| v.is_object_like()));
            let node = build_calendar_node(vm, first, second, third);
            Ok(vm.string(&render_inline_with_opts(vm, &node, eff_opts)))
        })?;
        Ok(())
    };
    register_calendar("calendar")?;
    register_calendar("monthly")?;

    vm.set_method(obj, "scrollbar", 1, |vm, _this, args| {
        let opts = args.first().copied();
        let node = build_scrollbar_node(vm, opts);
        Ok(vm.string(&render_inline_with_opts(vm, &node, opts)))
    })?;

    vm.set_method(obj, "fill", 2, |vm, _this, args| {
        let first = args.first().copied();
        let second = args.get(1).copied();
        let eff_opts = second.or_else(|| first.filter(|v| v.is_object_like()));
        let node = build_fill_node(vm, first, second);
        Ok(vm.string(&render_inline_with_opts(vm, &node, eff_opts)))
    })?;

    vm.set_method(obj, "clear", 1, |vm, _this, args| {
        let opts = args.first().copied();
        Ok(vm.string(&render_inline_with_opts(vm, &UiNode::Clear, opts)))
    })?;

    let register_logo = |name: &str| -> Result<(), JsValue> {
        vm.set_method(obj, name, 2, |vm, _this, args| {
            let first = args.first().copied();
            let second = args.get(1).copied();
            let eff_opts = second.or_else(|| first.filter(|v| v.is_object_like()));
            let node = build_logo_node(vm, first, second);
            Ok(vm.string(&render_inline_with_opts(vm, &node, eff_opts)))
        })?;
        Ok(())
    };
    register_logo("logo")?;
    register_logo("ratatuiLogo")?;

    let register_mascot = |name: &str| -> Result<(), JsValue> {
        vm.set_method(obj, name, 1, |vm, _this, args| {
            let first = args.first().copied();
            let eff_opts = first.filter(|v| v.is_object_like());
            let node = build_mascot_node(vm, first);
            Ok(vm.string(&render_inline_with_opts(vm, &node, eff_opts)))
        })?;
        Ok(())
    };
    register_mascot("mascot")?;
    register_mascot("ratatuiMascot")?;

    vm.set_method(obj, "list", 2, |vm, _this, args| {
        let items = args.first().copied().unwrap_or_else(JsValue::undefined);
        let opts = args.get(1).copied();
        let node = build_list_node(vm, items, opts)?;
        Ok(vm.string(&render_inline_with_opts(vm, &node, opts)))
    })?;

    vm.set_method(obj, "gauge", 2, |vm, _this, args| {
        let first = args.first().copied().unwrap_or_else(JsValue::undefined);
        let second = args.get(1).copied();
        let eff_opts = second.or(if first.is_object_like() { Some(first) } else { None });
        let node = build_gauge_node(vm, first, second)?;
        Ok(vm.string(&render_inline_with_opts(vm, &node, eff_opts)))
    })?;

    vm.set_method(obj, "sparkline", 2, |vm, _this, args| {
        let data = args.first().copied().unwrap_or_else(JsValue::undefined);
        let opts = args.get(1).copied();
        let node = build_sparkline_node(vm, data, opts)?;
        Ok(vm.string(&render_inline_with_opts(vm, &node, opts)))
    })?;

    vm.set_method(obj, "barChart", 2, |vm, _this, args| {
        let items = args.first().copied().unwrap_or_else(JsValue::undefined);
        let opts = args.get(1).copied();
        let node = build_barchart_node(vm, items, opts)?;
        Ok(vm.string(&render_inline_with_opts(vm, &node, opts)))
    })?;

    vm.set_method(obj, "tabs", 3, |vm, _this, args| {
        let titles = args.first().copied().unwrap_or_else(JsValue::undefined);
        let second = args.get(1).copied();
        let third = args.get(2).copied();
        let eff_opts = third.or_else(|| second.filter(|v| v.is_object_like()));
        let node = build_tabs_node(vm, titles, second, third)?;
        Ok(vm.string(&render_inline_with_opts(vm, &node, eff_opts)))
    })?;

    vm.set_method(obj, "render", 2, |vm, _this, args| {
        let tree = args.first().copied().unwrap_or_else(JsValue::undefined);
        let opts = args.get(1).copied();
        let node = node_from_js(vm, tree)?;
        Ok(vm.string(&render_inline_with_opts(vm, &node, opts)))
    })?;

    vm.set_method(obj, "terminalSize", 0, |vm, _this, _args| {
        let (w, h) = terminal_dimensions();
        let res = vm.create_object();
        vm.set(res, "width", vm.int32(i32::from(w)))?;
        vm.set(res, "height", vm.int32(i32::from(h)))?;
        Ok(res)
    })?;

    vm.set_method(obj, "stripAnsi", 1, |vm, _this, args| {
        let s = args
            .first()
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_default();
        Ok(vm.string(&strip_ansi(&s)))
    })?;

    vm.set_method(obj, "createScreen", 1, |vm, _this, args| {
        let opts = args.first().copied();
        let (screen, _guard) = build_screen_handle(vm, opts)?;
        Ok(screen)
    })?;

    vm.set_method(obj, "run", 2, |vm, _this, args| {
        let (opts, callback) = match (args.first().copied(), args.get(1).copied()) {
            (Some(cb), _) if cb.is_function() => (None, cb),
            (Some(o), Some(cb)) if cb.is_function() => (Some(o), cb),
            _ => {
                return vm.throw_type_error(
                    "eno:tui run([opts], callback) expects a callback function",
                );
            }
        };
        let (screen, guard) = build_screen_handle(vm, opts)?;
        let res = vm.call(callback, vm.undefined(), &[screen]);
        guard.borrow_mut().restore();
        res
    })?;

    let border_types = vm.create_object();
    vm.set_str(border_types, "Rounded", "rounded")?;
    vm.set_str(border_types, "Plain", "plain")?;
    vm.set_str(border_types, "Double", "double")?;
    vm.set_str(border_types, "Thick", "thick")?;
    vm.set(obj, "BorderType", border_types)?;

    let borders = vm.create_object();
    for &(k, v) in &[
        ("All", "all"),
        ("None", "none"),
        ("Top", "top"),
        ("Bottom", "bottom"),
        ("Left", "left"),
        ("Right", "right"),
    ] {
        vm.set_str(borders, k, v)?;
    }
    vm.set(obj, "Borders", borders)?;

    let markers = vm.create_object();
    for &(k, v) in &[
        ("Braille", "braille"),
        ("Dot", "dot"),
        ("Block", "block"),
        ("Bar", "bar"),
        ("HalfBlock", "halfBlock"),
        ("Quadrant", "quadrant"),
        ("Sextant", "sextant"),
        ("Octant", "octant"),
    ] {
        vm.set_str(markers, k, v)?;
    }
    vm.set(obj, "Marker", markers)?;

    let graph_types = vm.create_object();
    for &(k, v) in &[
        ("Line", "line"),
        ("Scatter", "scatter"),
        ("Bar", "bar"),
        ("Area", "area"),
    ] {
        vm.set_str(graph_types, k, v)?;
    }
    vm.set(obj, "GraphType", graph_types)?;

    let legend_positions = vm.create_object();
    for &(k, v) in &[
        ("TopRight", "topRight"),
        ("TopLeft", "topLeft"),
        ("Top", "top"),
        ("BottomRight", "bottomRight"),
        ("BottomLeft", "bottomLeft"),
        ("Bottom", "bottom"),
        ("Left", "left"),
        ("Right", "right"),
        ("None", "none"),
    ] {
        vm.set_str(legend_positions, k, v)?;
    }
    vm.set(obj, "LegendPosition", legend_positions)?;

    let scroll_orient = vm.create_object();
    for &(k, v) in &[
        ("VerticalRight", "verticalRight"),
        ("VerticalLeft", "verticalLeft"),
        ("HorizontalBottom", "horizontalBottom"),
        ("HorizontalTop", "horizontalTop"),
    ] {
        vm.set_str(scroll_orient, k, v)?;
    }
    vm.set(obj, "ScrollbarOrientation", scroll_orient)?;

    let key_codes = vm.create_object();
    for &(k, v) in &[
        ("Enter", "Enter"),
        ("Esc", "Esc"),
        ("Tab", "Tab"),
        ("BackTab", "BackTab"),
        ("Backspace", "Backspace"),
        ("Up", "Up"),
        ("Down", "Down"),
        ("Left", "Left"),
        ("Right", "Right"),
        ("Home", "Home"),
        ("End", "End"),
        ("PageUp", "PageUp"),
        ("PageDown", "PageDown"),
        ("Delete", "Delete"),
        ("Insert", "Insert"),
        ("Space", " "),
    ] {
        vm.set_str(key_codes, k, v)?;
    }
    vm.set(obj, "KeyCode", key_codes)?;

    Ok(obj)
}
