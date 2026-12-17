use eno_console::tui_render::{
    BarItemSpec, CalendarEventSpec, CanvasShapeSpec, ChartAxisSpec, ChartDatasetSpec,
    TableExtractOpts, UiConstraint, UiNode, extract_js_table_spec, parse_border_type,
    parse_color, render_node_inline,
};
use eno_console::{
    ColorMode, InspectOptions, format_with_specifiers, inspect_value, should_color_stderr,
    should_color_stdout, strip_ansi, style_with,
};
use eno_js::{JsValue, JsVm};
use owo_colors::Style;
use ratatui::layout::{Alignment, Direction};
use ratatui::style::Color;
use ratatui::symbols::Marker;
use ratatui::widgets::{BorderType, GraphType, LegendPosition, ScrollbarOrientation};

#[test]
fn color_modes_and_ansi_stripping() {
    assert!(should_color_stdout(ColorMode::Always));
    assert!(!should_color_stdout(ColorMode::Never));
    assert!(should_color_stderr(ColorMode::Always));
    assert!(!should_color_stderr(ColorMode::Never));

    let plain = style_with("hello", Style::new().red(), false);
    assert_eq!(plain, "hello");

    let colored = style_with("hello", Style::new().red(), true);
    assert!(colored.contains("\x1b["));
    assert_eq!(strip_ansi(&colored), "hello");
}

#[test]
fn inspect_formats_objects_arrays_and_primitives() {
    let vm = JsVm::new().expect("create LibJS VM");
    let obj = vm.create_object();
    vm.set_str(obj, "name", "eno").unwrap();
    vm.set(obj, "phase", vm.int32(1)).unwrap();

    let uncolored = inspect_value(
        &vm,
        obj,
        InspectOptions {
            colors: false,
            depth: 4,
            show_hidden: false,
        },
    );
    assert!(uncolored.contains("name: 'eno'"));
    assert!(uncolored.contains("phase: 1"));

    let colored = inspect_value(
        &vm,
        obj,
        InspectOptions {
            colors: true,
            depth: 4,
            show_hidden: false,
        },
    );
    assert!(colored.contains("\x1b["));
    assert_eq!(strip_ansi(&colored), uncolored);

    let err_val = vm.eval_script("throw new TypeError('bad input')", "inspect_test.js");
    assert!(err_val.is_err());
    let formatted = inspect_value(
        &vm,
        JsValue::undefined(),
        InspectOptions::default(),
    );
    assert_eq!(formatted, "undefined");
}

#[test]
fn ratatui_table_and_widgets_render_plain_and_colored() {
    let vm = JsVm::new().expect("create LibJS VM");
    let rows = vm
        .eval_script(
            r#"([{ name: "Alice", age: 30 }, { name: "Bob", age: 25 }])"#,
            "table_test.js",
        )
        .expect("eval array");
    let spec = extract_js_table_spec(&vm, rows, None, TableExtractOpts::default())
        .expect("extract TableSpec");
    let table_plain = render_node_inline(&UiNode::Table(spec.clone()), Some(48), None, false);
    assert!(table_plain.contains("╭"));
    assert!(table_plain.contains("╯"));
    assert!(table_plain.contains("(index)"));
    assert!(table_plain.contains("'Alice'"));
    assert!(table_plain.contains("30"));
    assert!(!table_plain.contains("\x1b["));

    let table_colored = render_node_inline(&UiNode::Table(spec), Some(48), None, true);
    assert!(table_colored.contains("\x1b["));
    assert_eq!(strip_ansi(&table_colored), table_plain);

    let console_spec = extract_js_table_spec(&vm, rows, None, TableExtractOpts::console_devtools())
        .expect("extract console devtools TableSpec");
    let console_plain =
        render_node_inline(&UiNode::Table(console_spec.clone()), Some(48), None, false);
    assert!(console_plain.contains("┌"));
    assert!(console_plain.contains("┬"));
    assert!(console_plain.contains("├"));
    assert!(console_plain.contains("┼"));
    assert!(console_plain.contains("┘"));
    let console_colored =
        render_node_inline(&UiNode::Table(console_spec), Some(48), None, true);
    assert!(console_colored.contains("\x1b["));
    assert_eq!(strip_ansi(&console_colored), console_plain);

    let panel = render_node_inline(
        &UiNode::Split {
            direction: Direction::Vertical,
            gap: 1,
            constraints: vec![UiConstraint::Length(3), UiConstraint::Length(5)],
            children: vec![
                UiNode::Gauge {
                    title: Some("Load".to_string()),
                    ratio: 0.5,
                    label: Some("50%".to_string()),
                    color: parse_color("cyan"),
                    border: BorderType::Rounded,
                    border_color: Color::DarkGray,
                },
                UiNode::BarChart {
                    title: Some("Bars".to_string()),
                    bars: vec![BarItemSpec {
                        label: "a".to_string(),
                        value: 10,
                        color: None,
                    }],
                    bar_width: 3,
                    bar_gap: 1,
                    color: Color::Green,
                    border: parse_border_type("double"),
                    border_color: Color::DarkGray,
                },
            ],
        },
        Some(44),
        Some(9),
        false,
    );
    assert!(panel.contains("Load"));
    assert!(panel.contains("50%"));
    assert!(panel.contains("Bars"));
    assert!(panel.contains("═"));

    let tabs = render_node_inline(
        &UiNode::Tabs {
            title: None,
            titles: vec!["One".to_string(), "Two".to_string()],
            selected: 0,
            color: Color::Gray,
            highlight_color: Color::Cyan,
            border: Some(Alignment::Left).map(|_| BorderType::Rounded),
        },
        Some(30),
        None,
        false,
    );
    assert!(tabs.contains("One"));
    assert!(tabs.contains("Two"));

    // Remaining Ratatui widgets: LineGauge, Chart, Canvas, Calendar, Scrollbar, Fill, Clear, Logo, Mascot, Block
    let chart = render_node_inline(
        &UiNode::Chart {
            title: Some("Perf".to_string()),
            datasets: vec![ChartDatasetSpec {
                name: Some("s1".to_string()),
                data: vec![(0.0, 1.0), (5.0, 4.0), (10.0, 9.0)],
                marker: Marker::Braille,
                graph_type: GraphType::Line,
                color: Color::Cyan,
            }],
            x_axis: ChartAxisSpec::default(),
            y_axis: ChartAxisSpec::default(),
            legend_position: Some(LegendPosition::TopRight),
            border: Some(BorderType::Rounded),
            border_color: Color::DarkGray,
        },
        Some(42),
        Some(10),
        false,
    );
    assert!(chart.contains("Perf") && chart.contains("s1"));

    let canvas = render_node_inline(
        &UiNode::Canvas {
            title: Some("Draw".to_string()),
            x_bounds: [0.0, 20.0],
            y_bounds: [0.0, 20.0],
            marker: Marker::Braille,
            background_color: Color::Reset,
            shapes: vec![
                CanvasShapeSpec::Circle {
                    x: 10.0,
                    y: 10.0,
                    radius: 5.0,
                    color: Color::Yellow,
                },
                CanvasShapeSpec::Label {
                    x: 2.0,
                    y: 2.0,
                    text: "pt".to_string(),
                    color: Color::Green,
                },
            ],
            border: Some(BorderType::Rounded),
            border_color: Color::DarkGray,
        },
        Some(36),
        Some(10),
        false,
    );
    assert!(canvas.contains("Draw") && canvas.contains("pt"));

    let cal = render_node_inline(
        &UiNode::Calendar {
            title: Some("Cal".to_string()),
            year: 2026,
            month: 12,
            events: vec![CalendarEventSpec {
                year: 2026,
                month: 12,
                day: 3,
                style: ratatui::style::Style::new().fg(Color::Yellow),
            }],
            show_month: true,
            show_weekdays: true,
            show_surrounding: false,
            header_color: Color::Cyan,
            weekday_color: Color::DarkGray,
            default_color: Color::Reset,
            border: Some(BorderType::Rounded),
            border_color: Color::DarkGray,
        },
        None,
        None,
        false,
    );
    assert!(cal.contains("December 2026") && cal.contains("Su Mo Tu We Th Fr Sa"));

    let sb = render_node_inline(
        &UiNode::Scrollbar {
            content_length: 20,
            position: 5,
            viewport_length: Some(5),
            orientation: ScrollbarOrientation::HorizontalBottom,
            thumb_symbol: None,
            track_symbol: None,
            begin_symbol: None,
            end_symbol: None,
            thumb_color: Color::Cyan,
            track_color: Color::DarkGray,
        },
        Some(20),
        Some(1),
        false,
    );
    assert!(!sb.trim().is_empty());

    let logo = render_node_inline(
        &UiNode::Logo {
            small: false,
            title: None,
            border: None,
            border_color: Color::Reset,
        },
        None,
        None,
        false,
    );
    assert!(logo.contains('▛'));

    let mascot = render_node_inline(
        &UiNode::Mascot {
            red_eyes: true,
            title: None,
            border: None,
            border_color: Color::Reset,
        },
        None,
        None,
        true,
    );
    assert!(mascot.contains("\x1b["));

    let fill = render_node_inline(
        &UiNode::Fill {
            symbol: "*".to_string(),
            color: Color::Cyan,
            bg: Color::Reset,
        },
        Some(5),
        Some(2),
        false,
    );
    assert_eq!(fill, "*****\n*****");
}

#[test]
fn console_percent_c_css_styles() {
    let vm = JsVm::new().expect("create LibJS VM");
    let args = [
        vm.string("Multiple styles: %cred %corange"),
        vm.string("color: red"),
        vm.string("color: orange"),
        vm.string("Additional unformatted message"),
    ];
    let colored = format_with_specifiers(&vm, &args, true, None);
    assert!(colored.contains("\x1b[0;31mred "));
    assert!(colored.contains("\x1b[0;38;2;255;165;0morange\x1b[0m Additional unformatted message"));
    assert_eq!(
        strip_ansi(&colored),
        "Multiple styles: red orange Additional unformatted message"
    );

    let plain = format_with_specifiers(&vm, &args, false, None);
    assert_eq!(
        plain,
        "Multiple styles: red orange Additional unformatted message"
    );
    assert!(!plain.contains("\x1b["));
}
