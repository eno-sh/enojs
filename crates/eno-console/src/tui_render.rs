#[cfg(feature = "js")]
use crate::{InspectOptions, inspect_value};
#[cfg(feature = "js")]
use eno_js::{JsValue, JsVm, ValueKind};
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::{self, Marker};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::calendar::{CalendarEventStore, Monthly};
use ratatui::widgets::canvas::{
    Canvas, Circle as CanvasCircle, FilledLine as CanvasFilledLine, Line as CanvasLine,
    Map as CanvasMap, MapResolution, Points as CanvasPoints, Rectangle as CanvasRectangle,
};
use ratatui::widgets::{
    Axis, Bar, BarChart, BarGroup, Block, BorderType, Borders, Cell as TableCell, Chart, Clear,
    Dataset, Fill, Gauge, GraphType, LegendPosition, LineGauge, List, ListItem, ListState,
    Padding, Paragraph, RatatuiLogo, RatatuiLogoSize, RatatuiMascot, MascotEyeColor, Row,
    Scrollbar, ScrollbarOrientation, ScrollbarState, Sparkline, StatefulWidget, Table, TableState,
    Tabs, Widget, Wrap,
};
#[cfg(feature = "js")]
use std::collections::HashSet;
use std::fmt::Write as _;
use time::{Date, Month, OffsetDateTime};

#[derive(Clone, Debug)]
pub enum UiConstraint {
    Length(u16),
    Min(u16),
    Max(u16),
    Percentage(u16),
    Fill(u16),
}

impl UiConstraint {
    pub fn to_ratatui(&self) -> Constraint {
        match *self {
            Self::Length(n) => Constraint::Length(n),
            Self::Min(n) => Constraint::Min(n),
            Self::Max(n) => Constraint::Max(n),
            Self::Percentage(n) => Constraint::Percentage(n.min(100)),
            Self::Fill(n) => Constraint::Fill(n.max(1)),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TableSpec {
    pub title: Option<String>,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<(String, Style)>>,
    pub selected: Option<usize>,
    pub border: BorderType,
    pub border_color: Color,
    pub header_color: Color,
    pub show_header: bool,
    pub grid: bool,
    pub stripe: bool,
    pub devtools_colors: bool,
}

#[derive(Clone, Debug)]
pub struct BarItemSpec {
    pub label: String,
    pub value: u64,
    pub color: Option<Color>,
}

#[derive(Clone, Debug, Default)]
pub struct ChartAxisSpec {
    pub title: Option<String>,
    pub bounds: Option<[f64; 2]>,
    pub labels: Option<Vec<String>>,
    pub color: Option<Color>,
    pub align: Alignment,
}

#[derive(Clone, Debug)]
pub struct ChartDatasetSpec {
    pub name: Option<String>,
    pub data: Vec<(f64, f64)>,
    pub marker: Marker,
    pub graph_type: GraphType,
    pub color: Color,
}

#[derive(Clone, Debug)]
pub enum CanvasShapeSpec {
    Line {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        color: Color,
        filled: bool,
        fill_to_y: Option<f64>,
    },
    Rectangle {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        color: Color,
    },
    Circle {
        x: f64,
        y: f64,
        radius: f64,
        color: Color,
    },
    Points {
        coords: Vec<(f64, f64)>,
        color: Color,
    },
    Map {
        resolution: MapResolution,
        color: Color,
    },
    Label {
        x: f64,
        y: f64,
        text: String,
        color: Color,
    },
}

#[derive(Clone, Debug)]
pub struct CalendarEventSpec {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub style: Style,
}

#[derive(Clone, Debug)]
pub enum UiNode {
    Block {
        title: Option<String>,
        title_bottom: Option<String>,
        borders: Borders,
        border: BorderType,
        border_color: Color,
        bg: Color,
        padding_x: u16,
        padding_y: u16,
        child: Option<Box<UiNode>>,
    },
    Paragraph {
        title: Option<String>,
        lines: Vec<String>,
        color: Color,
        border: Option<BorderType>,
        border_color: Color,
        align: Alignment,
        padding_x: u16,
        padding_y: u16,
    },
    Table(TableSpec),
    List {
        title: Option<String>,
        items: Vec<String>,
        selected: Option<usize>,
        border: BorderType,
        border_color: Color,
        highlight_color: Color,
    },
    Gauge {
        title: Option<String>,
        ratio: f64,
        label: Option<String>,
        color: Color,
        border: BorderType,
        border_color: Color,
    },
    LineGauge {
        title: Option<String>,
        ratio: f64,
        label: Option<String>,
        color: Color,
        unfilled_color: Color,
        filled_symbol: Option<String>,
        unfilled_symbol: Option<String>,
        thick: bool,
        border: Option<BorderType>,
        border_color: Color,
    },
    Sparkline {
        title: Option<String>,
        data: Vec<u64>,
        max: Option<u64>,
        color: Color,
        border: BorderType,
        border_color: Color,
    },
    BarChart {
        title: Option<String>,
        bars: Vec<BarItemSpec>,
        bar_width: u16,
        bar_gap: u16,
        color: Color,
        border: BorderType,
        border_color: Color,
    },
    Chart {
        title: Option<String>,
        datasets: Vec<ChartDatasetSpec>,
        x_axis: ChartAxisSpec,
        y_axis: ChartAxisSpec,
        legend_position: Option<LegendPosition>,
        border: Option<BorderType>,
        border_color: Color,
    },
    Canvas {
        title: Option<String>,
        x_bounds: [f64; 2],
        y_bounds: [f64; 2],
        marker: Marker,
        background_color: Color,
        shapes: Vec<CanvasShapeSpec>,
        border: Option<BorderType>,
        border_color: Color,
    },
    Calendar {
        title: Option<String>,
        year: i32,
        month: u8,
        events: Vec<CalendarEventSpec>,
        show_month: bool,
        show_weekdays: bool,
        show_surrounding: bool,
        header_color: Color,
        weekday_color: Color,
        default_color: Color,
        border: Option<BorderType>,
        border_color: Color,
    },
    Scrollbar {
        content_length: usize,
        position: usize,
        viewport_length: Option<usize>,
        orientation: ScrollbarOrientation,
        thumb_symbol: Option<String>,
        track_symbol: Option<String>,
        begin_symbol: Option<String>,
        end_symbol: Option<String>,
        thumb_color: Color,
        track_color: Color,
    },
    Fill {
        symbol: String,
        color: Color,
        bg: Color,
    },
    Clear,
    Logo {
        small: bool,
        title: Option<String>,
        border: Option<BorderType>,
        border_color: Color,
    },
    Mascot {
        red_eyes: bool,
        title: Option<String>,
        border: Option<BorderType>,
        border_color: Color,
    },
    Tabs {
        title: Option<String>,
        titles: Vec<String>,
        selected: usize,
        color: Color,
        highlight_color: Color,
        border: Option<BorderType>,
    },
    Split {
        direction: Direction,
        gap: u16,
        constraints: Vec<UiConstraint>,
        children: Vec<UiNode>,
    },
    Layers(Vec<UiNode>),
}

pub fn terminal_dimensions() -> (u16, u16) {
    match ratatui::crossterm::terminal::size() {
        Ok((w, h)) if w >= 20 && h >= 5 => (w, h),
        _ => (100, 30),
    }
}

pub fn parse_color(spec: &str) -> Color {
    let trimmed = spec.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.len() == 6 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&hex[0..2], 16),
                u8::from_str_radix(&hex[2..4], 16),
                u8::from_str_radix(&hex[4..6], 16),
            ) {
                return Color::Rgb(r, g, b);
            }
        } else if hex.len() == 3 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&hex[0..1], 16),
                u8::from_str_radix(&hex[1..2], 16),
                u8::from_str_radix(&hex[2..3], 16),
            ) {
                return Color::Rgb(r * 17, g * 17, b * 17);
            }
        }
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split([',', ' ', '/']).filter(|p| !p.is_empty()).collect();
        if parts.len() >= 3 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                parts[0].trim().parse::<u8>(),
                parts[1].trim().parse::<u8>(),
                parts[2].trim().parse::<u8>(),
            ) {
                return Color::Rgb(r, g, b);
            }
        }
    }
    match lower.as_str() {
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" | "fuchsia" => Color::Magenta,
        "cyan" | "aqua" => Color::Cyan,
        "gray" | "grey" => Color::Gray,
        "darkgray" | "darkgrey" | "brightblack" => Color::DarkGray,
        "lightred" | "brightred" => Color::LightRed,
        "lightgreen" | "brightgreen" => Color::LightGreen,
        "lightyellow" | "brightyellow" => Color::LightYellow,
        "lightblue" | "brightblue" => Color::LightBlue,
        "lightmagenta" | "brightmagenta" => Color::LightMagenta,
        "lightcyan" | "brightcyan" => Color::LightCyan,
        "white" => Color::White,
        "orange" => Color::Rgb(255, 165, 0),
        "orangered" => Color::Rgb(255, 69, 0),
        "gold" => Color::Rgb(255, 215, 0),
        "pink" => Color::Rgb(255, 192, 203),
        "hotpink" => Color::Rgb(255, 105, 180),
        "deeppink" => Color::Rgb(255, 20, 147),
        "purple" => Color::Rgb(128, 0, 128),
        "violet" => Color::Rgb(238, 130, 238),
        "indigo" => Color::Rgb(75, 0, 130),
        "rebeccapurple" => Color::Rgb(102, 51, 153),
        "lime" => Color::Rgb(0, 255, 0),
        "teal" => Color::Rgb(0, 128, 128),
        "navy" => Color::Rgb(0, 0, 128),
        "maroon" => Color::Rgb(128, 0, 0),
        "olive" => Color::Rgb(128, 128, 0),
        "coral" => Color::Rgb(255, 127, 80),
        "tomato" => Color::Rgb(255, 99, 71),
        "crimson" => Color::Rgb(220, 20, 60),
        "brown" => Color::Rgb(165, 42, 42),
        "silver" => Color::Rgb(192, 192, 192),
        "skyblue" => Color::Rgb(135, 206, 235),
        "dodgerblue" => Color::Rgb(30, 144, 255),
        "royalblue" => Color::Rgb(65, 105, 225),
        "turquoise" => Color::Rgb(64, 224, 208),
        _ => Color::Reset,
    }
}

pub fn parse_border_type(spec: &str) -> BorderType {
    match spec.trim().to_ascii_lowercase().as_str() {
        "plain" | "single" => BorderType::Plain,
        "double" => BorderType::Double,
        "thick" => BorderType::Thick,
        _ => BorderType::Rounded,
    }
}

pub fn parse_borders(spec: &str) -> Borders {
    let lower = spec.trim().to_ascii_lowercase();
    if lower == "all" {
        return Borders::ALL;
    }
    if lower == "none" || lower.is_empty() {
        return Borders::NONE;
    }
    let mut out = Borders::NONE;
    for part in lower.split([',', '|', '+']) {
        match part.trim() {
            "all" => out |= Borders::ALL,
            "top" => out |= Borders::TOP,
            "bottom" => out |= Borders::BOTTOM,
            "left" => out |= Borders::LEFT,
            "right" => out |= Borders::RIGHT,
            _ => {}
        }
    }
    if out == Borders::NONE {
        Borders::ALL
    } else {
        out
    }
}

pub fn parse_marker(spec: &str) -> Marker {
    match spec.trim().to_ascii_lowercase().as_str() {
        "dot" => Marker::Dot,
        "block" => Marker::Block,
        "bar" => Marker::Bar,
        "halfblock" | "half_block" | "half-block" => Marker::HalfBlock,
        "quadrant" => Marker::Quadrant,
        "sextant" => Marker::Sextant,
        "octant" => Marker::Octant,
        _ => Marker::Braille,
    }
}

pub fn parse_graph_type(spec: &str) -> GraphType {
    match spec.trim().to_ascii_lowercase().as_str() {
        "scatter" => GraphType::Scatter,
        "bar" => GraphType::Bar,
        "area" => GraphType::Area,
        _ => GraphType::Line,
    }
}

pub fn parse_legend_position(spec: &str) -> Option<LegendPosition> {
    match spec.trim().to_ascii_lowercase().as_str() {
        "none" | "false" | "hidden" => None,
        "top" => Some(LegendPosition::Top),
        "topleft" | "top_left" | "top-left" => Some(LegendPosition::TopLeft),
        "bottom" => Some(LegendPosition::Bottom),
        "bottomleft" | "bottom_left" | "bottom-left" => Some(LegendPosition::BottomLeft),
        "bottomright" | "bottom_right" | "bottom-right" => Some(LegendPosition::BottomRight),
        "left" => Some(LegendPosition::Left),
        "right" => Some(LegendPosition::Right),
        _ => Some(LegendPosition::TopRight),
    }
}

pub fn parse_scrollbar_orientation(spec: &str) -> ScrollbarOrientation {
    match spec.trim().to_ascii_lowercase().as_str() {
        "verticalleft" | "vertical_left" | "vertical-left" | "left" => {
            ScrollbarOrientation::VerticalLeft
        }
        "horizontalbottom" | "horizontal_bottom" | "horizontal-bottom" | "bottom"
        | "horizontal" => ScrollbarOrientation::HorizontalBottom,
        "horizontaltop" | "horizontal_top" | "horizontal-top" | "top" => {
            ScrollbarOrientation::HorizontalTop
        }
        _ => ScrollbarOrientation::VerticalRight,
    }
}

pub fn current_ymd() -> (i32, u8, u8) {
    let today = OffsetDateTime::now_local()
        .unwrap_or_else(|_| OffsetDateTime::now_utc())
        .date();
    (today.year(), u8::from(today.month()), today.day())
}

pub fn make_date(year: i32, month: u8, day: u8) -> Option<Date> {
    let m = Month::try_from(month).ok()?;
    Date::from_calendar_date(year, m, day).ok()
}

pub fn display_width(s: &str) -> u16 {
    s.chars().count().min(u16::MAX as usize) as u16
}

#[cfg(feature = "js")]
fn value_cell_style(val: JsValue, devtools: bool) -> Style {
    if devtools {
        return match val.kind() {
            ValueKind::String => Style::new().fg(Color::Rgb(93, 176, 215)),
            ValueKind::Int32 | ValueKind::Double | ValueKind::BigInt | ValueKind::Boolean => {
                Style::new().fg(Color::Rgb(161, 140, 255))
            }
            ValueKind::Symbol => Style::new().fg(Color::Magenta),
            ValueKind::Undefined => Style::new().fg(Color::DarkGray),
            ValueKind::Null => Style::new().fg(Color::DarkGray).add_modifier(Modifier::BOLD),
            ValueKind::Function | ValueKind::Array | ValueKind::Object | ValueKind::Promise => {
                Style::new().fg(Color::Cyan)
            }
            ValueKind::Error => Style::new().fg(Color::Red),
            ValueKind::ArrayBuffer | ValueKind::TypedArray => Style::new().fg(Color::Blue),
        };
    }
    match val.kind() {
        ValueKind::String => Style::new().fg(Color::Green),
        ValueKind::Int32 | ValueKind::Double => Style::new().fg(Color::Yellow),
        ValueKind::Boolean => Style::new().fg(Color::LightCyan),
        ValueKind::BigInt | ValueKind::Symbol => Style::new().fg(Color::Magenta),
        ValueKind::Undefined => Style::new().fg(Color::DarkGray),
        ValueKind::Null => Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ValueKind::Function | ValueKind::Array | ValueKind::Object | ValueKind::Promise => {
            Style::new().fg(Color::Cyan)
        }
        ValueKind::Error => Style::new().fg(Color::Red),
        ValueKind::ArrayBuffer | ValueKind::TypedArray => Style::new().fg(Color::Blue),
    }
}

#[derive(Clone, Debug)]
pub struct TableExtractOpts {
    pub title: Option<String>,
    pub border: BorderType,
    pub border_color: Color,
    pub header_color: Color,
    pub index_color: Color,
    pub show_index: bool,
    pub selected: Option<usize>,
    pub grid: bool,
    pub stripe: bool,
    pub devtools_colors: bool,
}

impl Default for TableExtractOpts {
    fn default() -> Self {
        Self {
            title: None,
            border: BorderType::Rounded,
            border_color: Color::DarkGray,
            header_color: Color::Cyan,
            index_color: Color::DarkGray,
            show_index: true,
            selected: None,
            grid: false,
            stripe: false,
            devtools_colors: false,
        }
    }
}

impl TableExtractOpts {
    pub fn console_devtools() -> Self {
        Self {
            title: None,
            border: BorderType::Plain,
            border_color: Color::Rgb(108, 112, 120),
            header_color: Color::Rgb(225, 228, 232),
            index_color: Color::Rgb(200, 204, 210),
            show_index: true,
            selected: None,
            grid: true,
            stripe: true,
            devtools_colors: true,
        }
    }
}

#[cfg(feature = "js")]
pub fn extract_js_table_spec(
    vm: &JsVm,
    target: JsValue,
    columns_filter: Option<&[String]>,
    opts: TableExtractOpts,
) -> Option<TableSpec> {
    if !target.is_object_like() {
        return None;
    }

    let plain_inspect = InspectOptions {
        colors: false,
        depth: 1,
        show_hidden: false,
    };

    let mut data_cols: Vec<String> = Vec::new();
    let mut seen_cols: HashSet<String> = HashSet::new();
    let mut row_entries: Vec<(String, JsValue, bool)> = Vec::new();

    if target.kind() == ValueKind::Array {
        let len = vm.array_len(target).unwrap_or(0);
        for i in 0..len {
            let item = vm.get_index(target, i as u32).unwrap_or_else(|_| JsValue::undefined());
            let is_obj_row = item.is_object_like() && item.kind() != ValueKind::Function;
            if item.kind() == ValueKind::Array {
                let sub_len = vm.array_len(item).unwrap_or(0);
                for k in 0..sub_len {
                    let key = k.to_string();
                    if seen_cols.insert(key.clone()) {
                        data_cols.push(key);
                    }
                }
            } else if is_obj_row {
                for k in vm.keys(item).unwrap_or_default() {
                    if seen_cols.insert(k.clone()) {
                        data_cols.push(k);
                    }
                }
            } else if seen_cols.insert("Values".to_string()) {
                data_cols.push("Values".to_string());
            }
            row_entries.push((i.to_string(), item, is_obj_row));
        }
    } else {
        let keys = vm.keys(target).unwrap_or_default();
        for key in keys {
            let item = vm.get(target, &key).unwrap_or_else(|_| JsValue::undefined());
            let is_obj_row = item.is_object_like() && item.kind() != ValueKind::Function;
            if is_obj_row {
                for k in vm.keys(item).unwrap_or_default() {
                    if seen_cols.insert(k.clone()) {
                        data_cols.push(k);
                    }
                }
            } else if seen_cols.insert("Values".to_string()) {
                data_cols.push("Values".to_string());
            }
            row_entries.push((key, item, is_obj_row));
        }
    }

    if let Some(filter) = columns_filter {
        if !filter.is_empty() {
            data_cols = filter
                .iter()
                .filter(|c| seen_cols.contains(c.as_str()))
                .cloned()
                .collect();
        }
    }

    let mut headers = Vec::new();
    if opts.show_index {
        headers.push("(index)".to_string());
    }
    headers.extend(data_cols.iter().cloned());

    let mut rows = Vec::with_capacity(row_entries.len());
    for (idx_label, row_val, is_obj_row) in row_entries {
        let mut cells = Vec::with_capacity(headers.len());
        if opts.show_index {
            cells.push((idx_label, Style::new().fg(opts.index_color)));
        }
        for col in &data_cols {
            let cell_val = if row_val.kind() == ValueKind::Array {
                col.parse::<u32>()
                    .ok()
                    .and_then(|idx| vm.get_index(row_val, idx).ok())
                    .unwrap_or_else(JsValue::undefined)
            } else if is_obj_row {
                if vm.has_own(row_val, col).unwrap_or(false) {
                    vm.get(row_val, col).unwrap_or_else(|_| JsValue::undefined())
                } else {
                    JsValue::undefined()
                }
            } else if col == "Values" {
                row_val
            } else {
                JsValue::undefined()
            };

            let text = if cell_val.kind() == ValueKind::Undefined && is_obj_row && col != "Values"
            {
                String::new()
            } else if cell_val.kind() == ValueKind::String {
                format!("'{}'", cell_val.as_string().unwrap_or_default())
            } else {
                inspect_value(vm, cell_val, plain_inspect)
            };
            let style = value_cell_style(cell_val, opts.devtools_colors);
            cells.push((text, style));
        }
        rows.push(cells);
    }

    Some(TableSpec {
        title: opts.title,
        headers,
        rows,
        selected: opts.selected,
        border: opts.border,
        border_color: opts.border_color,
        header_color: opts.header_color,
        show_header: true,
        grid: opts.grid,
        stripe: opts.stripe,
        devtools_colors: opts.devtools_colors,
    })
}

pub fn natural_size(node: &UiNode, max_width: u16) -> (u16, u16) {
    let max_w = max_width.max(12);
    match node {
        UiNode::Paragraph {
            title,
            lines,
            border,
            padding_x,
            padding_y,
            ..
        } => {
            let border_pad = if border.is_some() { 2 } else { 0 };
            let mut max_line = title.as_ref().map_or(0, |t| display_width(t) + 4);
            for line in lines {
                max_line = max_line.max(display_width(line) + border_pad + padding_x * 2);
            }
            let width = max_line.max(16).min(max_w);
            let inner_w = width.saturating_sub(border_pad + padding_x * 2).max(1);
            let mut total_lines: u16 = 0;
            for line in lines {
                let lw = display_width(line);
                let wrapped = if lw == 0 {
                    1
                } else {
                    lw.div_ceil(inner_w)
                };
                total_lines = total_lines.saturating_add(wrapped);
            }
            let height = total_lines.max(1) + border_pad + padding_y * 2;
            (width, height)
        }
        UiNode::Table(spec) => {
            let col_count = spec.headers.len().max(1);
            let mut widths = vec![1u16; col_count];
            for (i, h) in spec.headers.iter().enumerate() {
                widths[i] = widths[i].max(display_width(h));
            }
            for row in &spec.rows {
                for (i, (text, _)) in row.iter().enumerate().take(col_count) {
                    widths[i] = widths[i].max(display_width(text));
                }
            }
            let col_gap: u16 = if spec.grid { 3 } else { 2 };
            let spacing = (col_count.saturating_sub(1) as u16) * col_gap;
            let highlight_w = if spec.selected.is_some() { 2 } else { 0 };
            let title_w = spec.title.as_ref().map_or(0, |t| display_width(t) + 6);
            let sum_cols: u16 = widths.iter().sum();
            let desired_w = (sum_cols + spacing + 4 + highlight_w).max(title_w).max(16);
            let width = desired_w.min(max_w);
            let header_rows = if spec.show_header { 2 } else { 0 };
            let data_rows = spec.rows.len().min(u16::MAX as usize - 6) as u16;
            let height = (2 + header_rows + data_rows).max(4);
            (width, height)
        }
        UiNode::List { title, items, .. } => {
            let title_w = title.as_ref().map_or(0, |t| display_width(t) + 6);
            let item_w = items.iter().map(|s| display_width(s) + 6).max().unwrap_or(16);
            let width = item_w.max(title_w).max(20).min(max_w);
            let height = (items.len().max(1) as u16 + 2).min(40);
            (width, height)
        }
        UiNode::Gauge { title, label, .. } => {
            let title_w = title.as_ref().map_or(0, |t| display_width(t) + 6);
            let label_w = label.as_ref().map_or(10, |l| display_width(l) + 8);
            let width = 44u16.max(title_w).max(label_w).min(max_w);
            (width, 3)
        }
        UiNode::Sparkline { title, data, .. } => {
            let title_w = title.as_ref().map_or(0, |t| display_width(t) + 6);
            let data_w = (data.len() as u16 + 4).max(24);
            let width = data_w.max(title_w).min(max_w);
            (width, 5)
        }
        UiNode::BarChart {
            title,
            bars,
            bar_width,
            bar_gap,
            ..
        } => {
            let title_w = title.as_ref().map_or(0, |t| display_width(t) + 6);
            let per_bar = (*bar_width).max(1) + *bar_gap;
            let bars_w = (bars.len() as u16 * per_bar).saturating_add(4).max(24);
            let width = bars_w.max(title_w).min(max_w);
            (width, 10)
        }
        UiNode::Tabs {
            title,
            titles,
            border,
            ..
        } => {
            let border_pad = if border.is_some() { 2 } else { 0 };
            let title_w = title.as_ref().map_or(0, |t| display_width(t) + 6);
            let tabs_w: u16 = titles.iter().map(|t| display_width(t) + 3).sum();
            let width = (tabs_w + border_pad + 2).max(title_w).max(20).min(max_w);
            (width, 1 + border_pad)
        }
        UiNode::Block {
            title,
            padding_x,
            padding_y,
            child,
            ..
        } => {
            let title_w = title.as_ref().map_or(0, |t| display_width(t) + 6);
            if let Some(inner) = child {
                let (cw, ch) = natural_size(inner, max_w.saturating_sub(2 + padding_x * 2).max(8));
                (
                    (cw + 2 + padding_x * 2).max(title_w).min(max_w),
                    ch + 2 + padding_y * 2,
                )
            } else {
                (title_w.max(24).min(max_w), (5 + padding_y * 2).max(3))
            }
        }
        UiNode::LineGauge {
            title,
            label,
            border,
            ..
        } => {
            let bp = if border.is_some() { 2 } else { 0 };
            let title_w = title.as_ref().map_or(0, |t| display_width(t) + 6);
            let label_w = label.as_ref().map_or(8, |l| display_width(l) + 12);
            (40u16.max(title_w).max(label_w).min(max_w), 1 + bp)
        }
        UiNode::Chart { title, border, .. } => {
            let title_w = title.as_ref().map_or(0, |t| display_width(t) + 6);
            let h = if border.is_some() { 14 } else { 12 };
            (54u16.max(title_w).min(max_w), h)
        }
        UiNode::Canvas { title, border, .. } => {
            let title_w = title.as_ref().map_or(0, |t| display_width(t) + 6);
            let h = if border.is_some() { 14 } else { 12 };
            (54u16.max(title_w).min(max_w), h)
        }
        UiNode::Calendar {
            title,
            year,
            month,
            show_month,
            show_weekdays,
            border,
            ..
        } => {
            let bp = if border.is_some() { 2 } else { 0 };
            let title_w = title.as_ref().map_or(0, |t| display_width(t) + 6);
            let cal_h = make_date(*year, *month, 1).map_or(6, |d| {
                let mut m = Monthly::new(d, CalendarEventStore::default());
                if *show_month {
                    m = m.show_month_header(Style::new());
                }
                if *show_weekdays {
                    m = m.show_weekdays_header(Style::new());
                }
                m.height()
            });
            ((21 + bp).max(title_w).min(max_w), cal_h + bp)
        }
        UiNode::Scrollbar { orientation, .. } => match orientation {
            ScrollbarOrientation::VerticalLeft | ScrollbarOrientation::VerticalRight => (1, 10),
            ScrollbarOrientation::HorizontalTop | ScrollbarOrientation::HorizontalBottom => {
                (28u16.min(max_w), 1)
            }
        },
        UiNode::Fill { .. } | UiNode::Clear => (24u16.min(max_w), 4),
        UiNode::Logo {
            small,
            title,
            border,
            ..
        } => {
            let bp = if border.is_some() { 2 } else { 0 };
            let logo_w = if *small { 27 } else { 15 };
            let title_w = title.as_ref().map_or(0, |t| display_width(t) + 6);
            ((logo_w + bp).max(title_w).min(max_w), 2 + bp)
        }
        UiNode::Mascot { title, border, .. } => {
            let bp = if border.is_some() { 2 } else { 0 };
            let title_w = title.as_ref().map_or(0, |t| display_width(t) + 6);
            ((32 + bp).max(title_w).min(max_w), 16 + bp)
        }
        UiNode::Layers(children) => {
            let mut w = 16u16;
            let mut h = 3u16;
            for child in children {
                let (cw, ch) = natural_size(child, max_w);
                w = w.max(cw);
                h = h.max(ch);
            }
            (w.min(max_w), h)
        }
        UiNode::Split {
            direction,
            gap,
            children,
            ..
        } => {
            if children.is_empty() {
                return (20, 3);
            }
            let total_gap = *gap * (children.len().saturating_sub(1) as u16);
            match direction {
                Direction::Vertical => {
                    let mut w = 16u16;
                    let mut h = total_gap;
                    for child in children {
                        let (cw, ch) = natural_size(child, max_w);
                        w = w.max(cw);
                        h = h.saturating_add(ch);
                    }
                    (w.min(max_w), h.max(3))
                }
                Direction::Horizontal => {
                    let per_max = max_w / (children.len().max(1) as u16);
                    let mut w = total_gap;
                    let mut h = 3u16;
                    for child in children {
                        let (cw, ch) = natural_size(child, per_max.max(12));
                        w = w.saturating_add(cw);
                        h = h.max(ch);
                    }
                    (w.min(max_w), h)
                }
            }
        }
    }
}

pub fn render_ui_node(node: &UiNode, area: Rect, buf: &mut Buffer) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    match node {
        UiNode::Paragraph {
            title,
            lines,
            color,
            border,
            border_color,
            align,
            padding_x,
            padding_y,
        } => {
            let text_lines: Vec<Line> = lines
                .iter()
                .map(|l| Line::from(Span::styled(l.clone(), Style::new().fg(*color))))
                .collect();
            let mut para = Paragraph::new(Text::from(text_lines))
                .alignment(*align)
                .wrap(Wrap { trim: false });
            if let Some(bt) = border {
                let mut block = Block::bordered()
                    .border_type(*bt)
                    .border_style(Style::new().fg(*border_color))
                    .padding(Padding::new(*padding_x, *padding_x, *padding_y, *padding_y));
                if let Some(t) = title {
                    block = block.title(Line::from(Span::styled(
                        format!(" {t} "),
                        Style::new().fg(*border_color).add_modifier(Modifier::BOLD),
                    )));
                }
                para = para.block(block);
            }
            para.render(area, buf);
        }
        UiNode::Table(spec) => {
            let col_count = spec.headers.len().max(1);
            let mut widths = vec![1u16; col_count];
            for (i, h) in spec.headers.iter().enumerate() {
                widths[i] = widths[i].max(display_width(h));
            }
            for row in &spec.rows {
                for (i, (text, _)) in row.iter().enumerate().take(col_count) {
                    widths[i] = widths[i].max(display_width(text));
                }
            }

            let col_gap: u16 = if spec.grid { 3 } else { 2 };
            let highlight_w = if spec.selected.is_some() { 2 } else { 0 };
            let inner_avail = area
                .width
                .saturating_sub(4 + highlight_w + (col_count.saturating_sub(1) as u16) * col_gap);
            let mut rendered_widths = widths;
            let mut sum: u16 = rendered_widths.iter().sum();
            while sum > inner_avail && rendered_widths.iter().any(|&w| w > 1) {
                if let Some((idx, _)) = rendered_widths
                    .iter()
                    .enumerate()
                    .max_by_key(|&(_, w)| *w)
                {
                    if rendered_widths[idx] > 1 {
                        rendered_widths[idx] -= 1;
                        sum -= 1;
                    }
                }
            }
            let constraints: Vec<Constraint> = rendered_widths
                .iter()
                .copied()
                .map(Constraint::Length)
                .collect();

            let rows: Vec<Row> = spec
                .rows
                .iter()
                .map(|r| {
                    let cells = r
                        .iter()
                        .map(|(txt, st)| TableCell::from(Span::styled(txt.clone(), *st)));
                    Row::new(cells)
                })
                .collect();

            let mut block = Block::bordered()
                .border_type(spec.border)
                .border_style(Style::new().fg(spec.border_color))
                .padding(Padding::horizontal(1));
            if let Some(t) = &spec.title {
                block = block.title(Line::from(Span::styled(
                    format!(" {t} "),
                    Style::new().fg(spec.header_color).add_modifier(Modifier::BOLD),
                )));
            }

            let mut table = Table::new(rows, constraints)
                .block(block)
                .column_spacing(col_gap);

            if spec.show_header {
                let header_style = if spec.devtools_colors {
                    Style::new().fg(spec.header_color)
                } else {
                    Style::new().fg(spec.header_color).add_modifier(Modifier::BOLD)
                };
                let header_cells = spec
                    .headers
                    .iter()
                    .map(|h| TableCell::from(Span::styled(h.clone(), header_style)));
                table = table.header(Row::new(header_cells).bottom_margin(1));
            }

            if let Some(sel) = spec.selected {
                let mut state = TableState::default();
                state.select(Some(sel));
                table = table
                    .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED))
                    .highlight_symbol("▸ ");
                StatefulWidget::render(table, area, buf, &mut state);
            } else {
                Widget::render(table, area, buf);
            }

            if (spec.grid || spec.stripe) && area.width >= 4 && area.height >= 3 {
                let top_y = area.top();
                let bot_y = area.bottom().saturating_sub(1);
                let data_start_y = if spec.show_header {
                    top_y.saturating_add(3)
                } else {
                    top_y.saturating_add(1)
                };

                if spec.stripe {
                    let stripe_bg = Color::Rgb(40, 42, 48);
                    let mut row_idx = 0usize;
                    let mut y = data_start_y;
                    while y < bot_y {
                        if row_idx % 2 == 1 && spec.selected != Some(row_idx) {
                            for x in area.left().saturating_add(1)..area.right().saturating_sub(1) {
                                if buf[(x, y)].bg == Color::Reset {
                                    buf[(x, y)].set_bg(stripe_bg);
                                }
                            }
                        }
                        row_idx += 1;
                        y += 1;
                    }
                }

                if spec.grid {
                    let (horiz, vert, tee_down, tee_up, tee_right, tee_left, cross) =
                        match spec.border {
                            BorderType::Double => ("═", "║", "╦", "╩", "╠", "╣", "╬"),
                            BorderType::Thick => ("━", "┃", "┳", "┻", "┣", "┫", "╋"),
                            _ => ("─", "│", "┬", "┴", "├", "┤", "┼"),
                        };
                    let mut dividers = Vec::new();
                    let mut x_cursor = area.left().saturating_add(2 + highlight_w);
                    for (idx, w) in rendered_widths.iter().enumerate() {
                        x_cursor = x_cursor.saturating_add(*w);
                        if idx + 1 < rendered_widths.len() {
                            let div_x = x_cursor.saturating_add(1);
                            if div_x < area.right().saturating_sub(1) {
                                dividers.push(div_x);
                            }
                            x_cursor = x_cursor.saturating_add(3);
                        }
                    }

                    for &dx in &dividers {
                        if buf[(dx, top_y)].symbol() == horiz {
                            buf[(dx, top_y)].set_symbol(tee_down);
                        }
                        if bot_y > top_y && buf[(dx, bot_y)].symbol() == horiz {
                            buf[(dx, bot_y)].set_symbol(tee_up);
                        }
                    }

                    let sep_y = top_y.saturating_add(2);
                    if spec.show_header && sep_y < bot_y {
                        let grid_style = Style::new().fg(spec.border_color);
                        buf[(area.left(), sep_y)]
                            .set_symbol(tee_right)
                            .set_style(grid_style);
                        buf[(area.right().saturating_sub(1), sep_y)]
                            .set_symbol(tee_left)
                            .set_style(grid_style);
                        for x in area.left().saturating_add(1)..area.right().saturating_sub(1) {
                            buf[(x, sep_y)].set_symbol(horiz).set_style(grid_style);
                        }
                        for &dx in &dividers {
                            buf[(dx, sep_y)].set_symbol(cross).set_style(grid_style);
                        }
                    }

                    let mut y = top_y.saturating_add(1);
                    while y < bot_y {
                        if !(spec.show_header && y == sep_y) {
                            for &dx in &dividers {
                                buf[(dx, y)].set_symbol(vert).set_fg(spec.border_color);
                            }
                        }
                        y += 1;
                    }
                }
            }
        }
        UiNode::List {
            title,
            items,
            selected,
            border,
            border_color,
            highlight_color,
        } => {
            let list_items: Vec<ListItem> = items
                .iter()
                .map(|s| ListItem::new(Line::from(s.clone())))
                .collect();
            let mut block = Block::bordered()
                .border_type(*border)
                .border_style(Style::new().fg(*border_color));
            if let Some(t) = title {
                block = block.title(Line::from(Span::styled(
                    format!(" {t} "),
                    Style::new().fg(*highlight_color).add_modifier(Modifier::BOLD),
                )));
            }
            let list = List::new(list_items)
                .block(block)
                .highlight_style(
                    Style::new()
                        .fg(*highlight_color)
                        .add_modifier(Modifier::BOLD | Modifier::REVERSED),
                )
                .highlight_symbol("▸ ");
            if let Some(sel) = selected {
                let mut st = ListState::default();
                st.select(Some(*sel));
                StatefulWidget::render(list, area, buf, &mut st);
            } else {
                Widget::render(list, area, buf);
            }
        }
        UiNode::Gauge {
            title,
            ratio,
            label,
            color,
            border,
            border_color,
        } => {
            let clamped = ratio.clamp(0.0, 1.0);
            let mut block = Block::bordered()
                .border_type(*border)
                .border_style(Style::new().fg(*border_color));
            if let Some(t) = title {
                block = block.title(Line::from(Span::styled(
                    format!(" {t} "),
                    Style::new().fg(*color).add_modifier(Modifier::BOLD),
                )));
            }
            let lbl = label
                .clone()
                .unwrap_or_else(|| format!("{:.0}%", clamped * 100.0));
            Gauge::default()
                .block(block)
                .gauge_style(Style::new().fg(*color).add_modifier(Modifier::BOLD))
                .ratio(clamped)
                .label(lbl)
                .render(area, buf);
        }
        UiNode::Sparkline {
            title,
            data,
            max,
            color,
            border,
            border_color,
        } => {
            let mut block = Block::bordered()
                .border_type(*border)
                .border_style(Style::new().fg(*border_color));
            if let Some(t) = title {
                block = block.title(Line::from(Span::styled(
                    format!(" {t} "),
                    Style::new().fg(*color).add_modifier(Modifier::BOLD),
                )));
            }
            let mut spark = Sparkline::default()
                .block(block)
                .data(data.iter().copied())
                .style(Style::new().fg(*color));
            if let Some(m) = max {
                spark = spark.max(*m);
            }
            spark.render(area, buf);
        }
        UiNode::BarChart {
            title,
            bars,
            bar_width,
            bar_gap,
            color,
            border,
            border_color,
        } => {
            let mut block = Block::bordered()
                .border_type(*border)
                .border_style(Style::new().fg(*border_color));
            if let Some(t) = title {
                block = block.title(Line::from(Span::styled(
                    format!(" {t} "),
                    Style::new().fg(*color).add_modifier(Modifier::BOLD),
                )));
            }
            let built_bars: Vec<Bar> = bars
                .iter()
                .map(|b| {
                    let bar_col = b.color.unwrap_or(*color);
                    Bar::with_label(b.label.clone(), b.value)
                        .style(Style::new().fg(bar_col))
                        .value_style(Style::new().fg(Color::White).add_modifier(Modifier::BOLD))
                })
                .collect();
            BarChart::default()
                .block(block)
                .bar_width((*bar_width).max(1))
                .bar_gap(*bar_gap)
                .bar_style(Style::new().fg(*color))
                .label_style(Style::new().fg(Color::Gray))
                .data(BarGroup::new(built_bars))
                .render(area, buf);
        }
        UiNode::Tabs {
            title,
            titles,
            selected,
            color,
            highlight_color,
            border,
        } => {
            let tab_lines: Vec<Line> = titles.iter().map(|t| Line::from(t.clone())).collect();
            let mut tabs = Tabs::new(tab_lines)
                .style(Style::new().fg(*color))
                .highlight_style(
                    Style::new()
                        .fg(*highlight_color)
                        .add_modifier(Modifier::BOLD | Modifier::REVERSED),
                )
                .select(*selected);
            if let Some(bt) = border {
                let mut block = Block::bordered()
                    .border_type(*bt)
                    .border_style(Style::new().fg(*color));
                if let Some(t) = title {
                    block = block.title(format!(" {t} "));
                }
                tabs = tabs.block(block);
            }
            tabs.render(area, buf);
        }
        UiNode::Split {
            direction,
            gap,
            constraints,
            children,
        } => {
            if children.is_empty() {
                return;
            }
            let effective: Vec<Constraint> = if constraints.len() == children.len() {
                constraints.iter().map(UiConstraint::to_ratatui).collect()
            } else {
                vec![Constraint::Fill(1); children.len()]
            };
            let chunks = Layout::default()
                .direction(*direction)
                .spacing(*gap)
                .constraints(effective)
                .split(area);
            for (child, rect) in children.iter().zip(chunks.iter()) {
                render_ui_node(child, *rect, buf);
            }
        }
        UiNode::Layers(children) => {
            for child in children {
                render_ui_node(child, area, buf);
            }
        }
        UiNode::Block {
            title,
            title_bottom,
            borders,
            border,
            border_color,
            bg,
            padding_x,
            padding_y,
            child,
        } => {
            let mut block = Block::new()
                .borders(*borders)
                .border_type(*border)
                .border_style(Style::new().fg(*border_color))
                .style(Style::new().bg(*bg))
                .padding(Padding::new(*padding_x, *padding_x, *padding_y, *padding_y));
            if let Some(t) = title {
                block = block.title(Line::from(Span::styled(
                    format!(" {t} "),
                    Style::new().fg(*border_color).add_modifier(Modifier::BOLD),
                )));
            }
            if let Some(tb) = title_bottom {
                block = block.title_bottom(Line::from(Span::styled(
                    format!(" {tb} "),
                    Style::new().fg(*border_color),
                )));
            }
            let inner = block.inner(area);
            block.render(area, buf);
            if let Some(c) = child {
                render_ui_node(c, inner, buf);
            }
        }
        UiNode::LineGauge {
            title,
            ratio,
            label,
            color,
            unfilled_color,
            filled_symbol,
            unfilled_symbol,
            thick,
            border,
            border_color,
        } => {
            let default_filled = if *thick {
                symbols::line::THICK_HORIZONTAL
            } else {
                symbols::line::HORIZONTAL
            };
            let mut lg = LineGauge::default()
                .ratio(ratio.clamp(0.0, 1.0))
                .filled_style(Style::new().fg(*color).add_modifier(Modifier::BOLD))
                .unfilled_style(Style::new().fg(*unfilled_color))
                .filled_symbol(filled_symbol.as_deref().unwrap_or(default_filled))
                .unfilled_symbol(unfilled_symbol.as_deref().unwrap_or(symbols::line::HORIZONTAL));
            if let Some(lbl) = label {
                lg = lg.label(lbl.clone());
            }
            if let Some(bt) = border {
                let mut block = Block::bordered()
                    .border_type(*bt)
                    .border_style(Style::new().fg(*border_color));
                if let Some(t) = title {
                    block = block.title(Line::from(Span::styled(
                        format!(" {t} "),
                        Style::new().fg(*color).add_modifier(Modifier::BOLD),
                    )));
                }
                lg = lg.block(block);
            }
            lg.render(area, buf);
        }
        UiNode::Chart {
            title,
            datasets,
            x_axis,
            y_axis,
            legend_position,
            border,
            border_color,
        } => {
            let mut xmin = f64::INFINITY;
            let mut xmax = f64::NEG_INFINITY;
            let mut ymin = f64::INFINITY;
            let mut ymax = f64::NEG_INFINITY;
            for ds in datasets {
                for &(x, y) in &ds.data {
                    if x.is_finite() {
                        xmin = xmin.min(x);
                        xmax = xmax.max(x);
                    }
                    if y.is_finite() {
                        ymin = ymin.min(y);
                        ymax = ymax.max(y);
                    }
                }
            }
            if !xmin.is_finite() || !xmax.is_finite() {
                xmin = 0.0;
                xmax = 10.0;
            } else if (xmax - xmin).abs() < f64::EPSILON {
                xmax = xmin + 1.0;
            }
            if !ymin.is_finite() || !ymax.is_finite() {
                ymin = 0.0;
                ymax = 10.0;
            } else if (ymax - ymin).abs() < f64::EPSILON {
                ymax = ymin + 1.0;
            }
            let xb = x_axis.bounds.unwrap_or([xmin, xmax]);
            let yb = y_axis.bounds.unwrap_or([ymin, ymax]);

            let ds_built: Vec<Dataset> = datasets
                .iter()
                .map(|d| {
                    let mut ds = Dataset::default()
                        .data(&d.data)
                        .marker(d.marker)
                        .graph_type(d.graph_type)
                        .style(Style::new().fg(d.color));
                    if let Some(n) = &d.name {
                        ds = ds.name(n.clone());
                    }
                    ds
                })
                .collect();

            let build_axis = |spec: &ChartAxisSpec, bounds: [f64; 2]| -> Axis {
                let mut ax = Axis::default()
                    .bounds(bounds)
                    .labels_alignment(spec.align)
                    .style(Style::new().fg(spec.color.unwrap_or(Color::DarkGray)));
                if let Some(t) = &spec.title {
                    ax = ax.title(t.clone());
                }
                let lbls: Vec<String> = match &spec.labels {
                    Some(custom) => custom.clone(),
                    None => vec![
                        format!("{:.1}", bounds[0]).trim_end_matches(".0").to_string(),
                        format!("{:.1}", (bounds[0] + bounds[1]) * 0.5)
                            .trim_end_matches(".0")
                            .to_string(),
                        format!("{:.1}", bounds[1]).trim_end_matches(".0").to_string(),
                    ],
                };
                ax = ax.labels(lbls);
                ax
            };

            let mut chart = Chart::new(ds_built)
                .x_axis(build_axis(x_axis, xb))
                .y_axis(build_axis(y_axis, yb))
                .legend_position(*legend_position)
                .hidden_legend_constraints((Constraint::Min(0), Constraint::Min(0)));

            if let Some(bt) = border {
                let mut block = Block::bordered()
                    .border_type(*bt)
                    .border_style(Style::new().fg(*border_color));
                if let Some(t) = title {
                    block = block.title(Line::from(Span::styled(
                        format!(" {t} "),
                        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                    )));
                }
                chart = chart.block(block);
            }
            chart.render(area, buf);
        }
        UiNode::Canvas {
            title,
            x_bounds,
            y_bounds,
            marker,
            background_color,
            shapes,
            border,
            border_color,
        } => {
            let mut canvas = Canvas::default()
                .x_bounds(*x_bounds)
                .y_bounds(*y_bounds)
                .marker(*marker)
                .background_color(*background_color)
                .paint(|ctx| {
                    for sh in shapes {
                        match sh {
                            CanvasShapeSpec::Line {
                                x1,
                                y1,
                                x2,
                                y2,
                                color,
                                filled,
                                fill_to_y,
                            } => {
                                if *filled {
                                    ctx.draw(&CanvasFilledLine {
                                        x1: *x1,
                                        y1: *y1,
                                        x2: *x2,
                                        y2: *y2,
                                        fill_to_y: fill_to_y.unwrap_or(y_bounds[0]),
                                        color: *color,
                                    });
                                } else {
                                    ctx.draw(&CanvasLine {
                                        x1: *x1,
                                        y1: *y1,
                                        x2: *x2,
                                        y2: *y2,
                                        color: *color,
                                    });
                                }
                            }
                            CanvasShapeSpec::Rectangle {
                                x,
                                y,
                                width,
                                height,
                                color,
                            } => {
                                ctx.draw(&CanvasRectangle {
                                    x: *x,
                                    y: *y,
                                    width: *width,
                                    height: *height,
                                    color: *color,
                                });
                            }
                            CanvasShapeSpec::Circle {
                                x,
                                y,
                                radius,
                                color,
                            } => {
                                ctx.draw(&CanvasCircle {
                                    x: *x,
                                    y: *y,
                                    radius: *radius,
                                    color: *color,
                                });
                            }
                            CanvasShapeSpec::Points { coords, color } => {
                                ctx.draw(&CanvasPoints {
                                    coords,
                                    color: *color,
                                });
                            }
                            CanvasShapeSpec::Map { resolution, color } => {
                                ctx.draw(&CanvasMap {
                                    resolution: *resolution,
                                    color: *color,
                                });
                            }
                            CanvasShapeSpec::Label { x, y, text, color } => {
                                ctx.print(*x, *y, Span::styled(text.clone(), Style::new().fg(*color)));
                            }
                        }
                    }
                });
            if let Some(bt) = border {
                let mut block = Block::bordered()
                    .border_type(*bt)
                    .border_style(Style::new().fg(*border_color));
                if let Some(t) = title {
                    block = block.title(Line::from(Span::styled(
                        format!(" {t} "),
                        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                    )));
                }
                canvas = canvas.block(block);
            }
            canvas.render(area, buf);
        }
        UiNode::Calendar {
            title,
            year,
            month,
            events,
            show_month,
            show_weekdays,
            show_surrounding,
            header_color,
            weekday_color,
            default_color,
            border,
            border_color,
        } => {
            let Some(display_date) = make_date(*year, *month, 1) else {
                return;
            };
            let mut store = CalendarEventStore::default();
            for ev in events {
                if let Some(d) = make_date(ev.year, ev.month, ev.day) {
                    store.add(d, ev.style);
                }
            }
            let mut cal = Monthly::new(display_date, store)
                .default_style(Style::new().fg(*default_color));
            if *show_month {
                cal = cal.show_month_header(Style::new().fg(*header_color).add_modifier(Modifier::BOLD));
            }
            if *show_weekdays {
                cal = cal.show_weekdays_header(Style::new().fg(*weekday_color));
            }
            if *show_surrounding {
                cal = cal.show_surrounding(Style::new().fg(Color::DarkGray));
            }
            if let Some(bt) = border {
                let mut block = Block::bordered()
                    .border_type(*bt)
                    .border_style(Style::new().fg(*border_color));
                if let Some(t) = title {
                    block = block.title(Line::from(Span::styled(
                        format!(" {t} "),
                        Style::new().fg(*header_color).add_modifier(Modifier::BOLD),
                    )));
                }
                cal = cal.block(block);
            }
            cal.render(area, buf);
        }
        UiNode::Scrollbar {
            content_length,
            position,
            viewport_length,
            orientation,
            thumb_symbol,
            track_symbol,
            begin_symbol,
            end_symbol,
            thumb_color,
            track_color,
        } => {
            let mut sb = Scrollbar::new(orientation.clone())
                .thumb_style(Style::new().fg(*thumb_color))
                .track_style(Style::new().fg(*track_color));
            if let Some(sym) = thumb_symbol {
                sb = sb.thumb_symbol(sym.as_str());
            }
            if let Some(sym) = track_symbol {
                sb = sb.track_symbol(if sym.is_empty() { None } else { Some(sym.as_str()) });
            }
            if let Some(sym) = begin_symbol {
                sb = sb.begin_symbol(if sym.is_empty() { None } else { Some(sym.as_str()) });
            }
            if let Some(sym) = end_symbol {
                sb = sb.end_symbol(if sym.is_empty() { None } else { Some(sym.as_str()) });
            }
            let mut state = ScrollbarState::new(*content_length).position(*position);
            if let Some(vp) = viewport_length {
                state = state.viewport_content_length(*vp);
            }
            StatefulWidget::render(sb, area, buf, &mut state);
        }
        UiNode::Fill { symbol, color, bg } => {
            let sym = if symbol.is_empty() { " " } else { symbol.as_str() };
            Fill::new(sym)
                .style(Style::new().fg(*color).bg(*bg))
                .render(area, buf);
        }
        UiNode::Clear => {
            Clear.render(area, buf);
        }
        UiNode::Logo {
            small,
            title,
            border,
            border_color,
        } => {
            let inner = if let Some(bt) = border {
                let mut block = Block::bordered()
                    .border_type(*bt)
                    .border_style(Style::new().fg(*border_color));
                if let Some(t) = title {
                    block = block.title(Line::from(Span::styled(
                        format!(" {t} "),
                        Style::new().fg(*border_color).add_modifier(Modifier::BOLD),
                    )));
                }
                let inner = block.inner(area);
                block.render(area, buf);
                inner
            } else {
                area
            };
            let logo = if *small {
                RatatuiLogo::new(RatatuiLogoSize::Small)
            } else {
                RatatuiLogo::tiny()
            };
            logo.render(inner, buf);
        }
        UiNode::Mascot {
            red_eyes,
            title,
            border,
            border_color,
        } => {
            let inner = if let Some(bt) = border {
                let mut block = Block::bordered()
                    .border_type(*bt)
                    .border_style(Style::new().fg(*border_color));
                if let Some(t) = title {
                    block = block.title(Line::from(Span::styled(
                        format!(" {t} "),
                        Style::new().fg(*border_color).add_modifier(Modifier::BOLD),
                    )));
                }
                let inner = block.inner(area);
                block.render(area, buf);
                inner
            } else {
                area
            };
            let eye = if *red_eyes {
                MascotEyeColor::Red
            } else {
                MascotEyeColor::Default
            };
            RatatuiMascot::new().set_eye(eye).render(inner, buf);
        }
    }
}

pub fn render_node_inline(
    node: &UiNode,
    width: Option<u16>,
    height: Option<u16>,
    colors: bool,
) -> String {
    let (term_w, term_h) = terminal_dimensions();
    let max_w = width.unwrap_or(term_w.saturating_sub(2)).max(12);
    let (nat_w, nat_h) = natural_size(node, max_w);
    let final_w = width.unwrap_or(nat_w).clamp(1, term_w.max(120));
    let final_h = height.unwrap_or(nat_h).clamp(1, term_h.max(500));

    let area = Rect::new(0, 0, final_w, final_h);
    let mut buf = Buffer::empty(area);
    render_ui_node(node, area, &mut buf);
    buffer_to_string(&buf, colors)
}

pub fn buffer_to_string(buf: &Buffer, colors: bool) -> String {
    let mut out = String::with_capacity(usize::from(buf.area.width) * usize::from(buf.area.height));
    for y in buf.area.top()..buf.area.bottom() {
        if y > buf.area.top() {
            out.push('\n');
        }
        let mut last_non_empty = buf.area.left();
        for x in buf.area.left()..buf.area.right() {
            let cell = &buf[(x, y)];
            if cell.symbol() != " "
                || cell.bg != Color::Reset
                || cell.modifier.contains(Modifier::UNDERLINED)
                || cell.modifier.contains(Modifier::REVERSED)
            {
                last_non_empty = x + 1;
            }
        }

        let mut active_style = Style::default();
        let mut x = buf.area.left();
        while x < last_non_empty {
            let cell = &buf[(x, y)];
            let sym = cell.symbol();
            let cell_style = Style::new()
                .fg(cell.fg)
                .bg(cell.bg)
                .add_modifier(cell.modifier);
            if colors && cell_style != active_style {
                write_ansi_style(&mut out, cell_style);
                active_style = cell_style;
            }
            out.push_str(sym);
            let adv = display_width(sym).max(1);
            x = x.saturating_add(adv);
        }
        if colors && active_style != Style::default() {
            out.push_str("\x1b[0m");
        }
    }
    out
}

pub fn write_ansi_style(out: &mut String, style: Style) {
    out.push_str("\x1b[0");
    if style.add_modifier.contains(Modifier::BOLD) {
        out.push_str(";1");
    }
    if style.add_modifier.contains(Modifier::DIM) {
        out.push_str(";2");
    }
    if style.add_modifier.contains(Modifier::ITALIC) {
        out.push_str(";3");
    }
    if style.add_modifier.contains(Modifier::UNDERLINED) {
        out.push_str(";4");
    }
    if style.add_modifier.contains(Modifier::REVERSED) {
        out.push_str(";7");
    }
    if style.add_modifier.contains(Modifier::CROSSED_OUT) {
        out.push_str(";9");
    }
    write_sgr_color(out, style.fg, false);
    write_sgr_color(out, style.bg, true);
    out.push('m');
}

fn write_sgr_color(out: &mut String, color: Option<Color>, bg: bool) {
    let Some(c) = color else {
        return;
    };
    if matches!(c, Color::Reset) {
        return;
    }
    let code = match (c, bg) {
        (Color::Black, false) => 30,
        (Color::Red, false) => 31,
        (Color::Green, false) => 32,
        (Color::Yellow, false) => 33,
        (Color::Blue, false) => 34,
        (Color::Magenta, false) => 35,
        (Color::Cyan, false) => 36,
        (Color::Gray, false) => 37,
        (Color::DarkGray, false) => 90,
        (Color::LightRed, false) => 91,
        (Color::LightGreen, false) => 92,
        (Color::LightYellow, false) => 93,
        (Color::LightBlue, false) => 94,
        (Color::LightMagenta, false) => 95,
        (Color::LightCyan, false) => 96,
        (Color::White, false) => 97,
        (Color::Black, true) => 40,
        (Color::Red, true) => 41,
        (Color::Green, true) => 42,
        (Color::Yellow, true) => 43,
        (Color::Blue, true) => 44,
        (Color::Magenta, true) => 45,
        (Color::Cyan, true) => 46,
        (Color::Gray, true) => 47,
        (Color::DarkGray, true) => 100,
        (Color::LightRed, true) => 101,
        (Color::LightGreen, true) => 102,
        (Color::LightYellow, true) => 103,
        (Color::LightBlue, true) => 104,
        (Color::LightMagenta, true) => 105,
        (Color::LightCyan, true) => 106,
        (Color::White, true) => 107,
        (Color::Indexed(idx), false) => {
            let _ = write!(out, ";38;5;{idx}");
            return;
        }
        (Color::Indexed(idx), true) => {
            let _ = write!(out, ";48;5;{idx}");
            return;
        }
        (Color::Rgb(r, g, b), false) => {
            let _ = write!(out, ";38;2;{r};{g};{b}");
            return;
        }
        (Color::Rgb(r, g, b), true) => {
            let _ = write!(out, ";48;2;{r};{g};{b}");
            return;
        }
        (Color::Reset, _) => return,
    };
    let _ = write!(out, ";{code}");
}
