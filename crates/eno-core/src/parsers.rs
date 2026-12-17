use eno_ext::is_valid_js_export_ident;
use eno_js::{JsValue, JsVm};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde_json::{Map, Number, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigFormat {
    Json,
    Jsonc,
    Json5,
    Toml,
    Yaml,
    Xml,
    Conf,
}

pub fn parse_config(format: ConfigFormat, source: &str) -> Result<Value, String> {
    match format {
        ConfigFormat::Json => {
            serde_json::from_str(source).map_err(|e| format!("JSON parse error: {e}"))
        }
        ConfigFormat::Jsonc => jsonc_parser::parse_to_serde_value(source, &Default::default())
            .map_err(|e| format!("JSONC parse error: {e}"))?
            .ok_or_else(|| "JSONC document is empty".to_string()),
        ConfigFormat::Json5 => {
            json5::from_str(source).map_err(|e| format!("JSON5 parse error: {e}"))
        }
        ConfigFormat::Toml => {
            let val: toml::Value =
                toml::from_str(source).map_err(|e| format!("TOML parse error: {e}"))?;
            Ok(toml_to_json(val))
        }
        ConfigFormat::Yaml => {
            serde_yaml_ng::from_str(source).map_err(|e| format!("YAML parse error: {e}"))
        }
        ConfigFormat::Xml => parse_xml(source),
        ConfigFormat::Conf => Ok(parse_conf(source)),
    }
}

pub fn parse_markdown_to_html(source: &str) -> String {
    let parser = pulldown_cmark::Parser::new(source);
    let mut html_output = String::with_capacity(source.len() * 2);
    pulldown_cmark::html::push_html(&mut html_output, parser);
    html_output
}

/// Extracts top-level valid JS identifier named exports from a parsed config object.
/// For XML with a single outer wrapper root (e.g. `<city><car>...</car></city>`),
/// also lifts direct child elements of that root as named exports.
pub fn extract_named_exports(val: &Value, is_xml: bool) -> Vec<(String, Value)> {
    let mut exports = Vec::new();
    let Some(obj) = val.as_object() else {
        return exports;
    };

    for (k, v) in obj {
        if is_valid_js_export_ident(k) {
            exports.push((k.clone(), v.clone()));
        }
    }

    if is_xml && obj.len() == 1 {
        if let Some((_, root_val)) = obj.iter().next() {
            if let Some(inner) = root_val.as_object() {
                for (k, v) in inner {
                    if !k.starts_with('@')
                        && k != "#text"
                        && is_valid_js_export_ident(k)
                        && !exports.iter().any(|(existing, _)| existing == k)
                    {
                        exports.push((k.clone(), v.clone()));
                    }
                }
            }
        }
    }

    exports
}

pub fn json_value_to_js(vm: &JsVm, val: &Value) -> Result<JsValue, JsValue> {
    match val {
        Value::Null => Ok(vm.null()),
        Value::Bool(b) => Ok(vm.bool(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if i >= i32::MIN as i64 && i <= i32::MAX as i64 {
                    return Ok(vm.int32(i as i32));
                }
            }
            Ok(vm.number(n.as_f64().unwrap_or(0.0)))
        }
        Value::String(s) => Ok(vm.string(s)),
        Value::Array(arr) => {
            let mut items = Vec::with_capacity(arr.len());
            for item in arr {
                items.push(json_value_to_js(vm, item)?);
            }
            Ok(vm.create_array(&items))
        }
        Value::Object(map) => {
            let js_obj = vm.create_object();
            for (k, v) in map {
                let js_v = json_value_to_js(vm, v)?;
                vm.set(js_obj, k, js_v)?;
            }
            Ok(js_obj)
        }
    }
}

fn toml_to_json(val: toml::Value) -> Value {
    match val {
        toml::Value::String(s) => Value::String(s),
        toml::Value::Integer(i) => Value::Number(Number::from(i)),
        toml::Value::Float(f) => Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        toml::Value::Boolean(b) => Value::Bool(b),
        toml::Value::Datetime(dt) => Value::String(dt.to_string()),
        toml::Value::Array(arr) => Value::Array(arr.into_iter().map(toml_to_json).collect()),
        toml::Value::Table(tbl) => {
            let mut map = Map::new();
            for (k, v) in tbl {
                map.insert(k, toml_to_json(v));
            }
            Value::Object(map)
        }
    }
}

struct XmlNode {
    name: String,
    attrs: Map<String, Value>,
    children: Map<String, Value>,
    text: String,
}

impl XmlNode {
    fn new(name: String) -> Self {
        Self {
            name,
            attrs: Map::new(),
            children: Map::new(),
            text: String::new(),
        }
    }

    fn into_value(self) -> Value {
        let trimmed = self.text.trim();
        if self.attrs.is_empty() && self.children.is_empty() {
            return Value::String(trimmed.to_string());
        }
        let mut map = self.attrs;
        for (k, v) in self.children {
            map.insert(k, v);
        }
        if !trimmed.is_empty() {
            map.insert("#text".to_string(), Value::String(trimmed.to_string()));
        }
        Value::Object(map)
    }

    fn push_child(&mut self, name: String, val: Value) {
        insert_or_promote_array(&mut self.children, name, val);
    }
}

fn insert_or_promote_array(map: &mut Map<String, Value>, key: String, val: Value) {
    match map.get_mut(&key) {
        None => {
            map.insert(key, val);
        }
        Some(existing) => {
            if let Value::Array(arr) = existing {
                arr.push(val);
            } else {
                let prev = std::mem::replace(existing, Value::Null);
                *existing = Value::Array(vec![prev, val]);
            }
        }
    }
}

pub fn parse_xml(source: &str) -> Result<Value, String> {
    let mut reader = Reader::from_str(source);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root_map = Map::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let mut node = XmlNode::new(name);
                for attr in e.attributes().flatten() {
                    let k = format!("@{}", String::from_utf8_lossy(attr.key.as_ref()));
                    let v = attr
                        .normalized_value(Default::default())
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| String::from_utf8_lossy(&attr.value).into_owned());
                    node.attrs.insert(k, Value::String(v));
                }
                stack.push(node);
            }
            Ok(Event::Empty(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let mut node = XmlNode::new(name.clone());
                for attr in e.attributes().flatten() {
                    let k = format!("@{}", String::from_utf8_lossy(attr.key.as_ref()));
                    let v = attr
                        .normalized_value(Default::default())
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| String::from_utf8_lossy(&attr.value).into_owned());
                    node.attrs.insert(k, Value::String(v));
                }
                let val = node.into_value();
                if let Some(parent) = stack.last_mut() {
                    parent.push_child(name, val);
                } else {
                    insert_or_promote_array(&mut root_map, name, val);
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(top) = stack.last_mut() {
                    let t = e
                        .decode()
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| String::from_utf8_lossy(e.as_ref()).into_owned());
                    top.text.push_str(&t);
                }
            }
            Ok(Event::CData(e)) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&String::from_utf8_lossy(e.as_ref()));
                }
            }
            Ok(Event::End(_)) => {
                if let Some(node) = stack.pop() {
                    let name = node.name.clone();
                    let val = node.into_value();
                    if let Some(parent) = stack.last_mut() {
                        parent.push_child(name, val);
                    } else {
                        insert_or_promote_array(&mut root_map, name, val);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("XML parse error at {}: {e}", reader.error_position())),
            _ => {}
        }
    }

    Ok(Value::Object(root_map))
}

pub fn parse_conf(source: &str) -> Value {
    let mut root = Map::new();
    let mut current_section: Option<String> = None;

    for raw_line in source.lines() {
        let line = strip_conf_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }

        // [section]
        if line.starts_with('[') && line.ends_with(']') && line.len() >= 2 {
            let sec = line[1..line.len() - 1].trim().to_string();
            if !sec.is_empty() {
                current_section = Some(sec.clone());
                root.entry(sec).or_insert_with(|| Value::Object(Map::new()));
            }
            continue;
        }

        let effective = line.strip_prefix("export ").map(str::trim_start).unwrap_or(line);
        let Some((key, raw_val)) = split_conf_kv(effective) else {
            continue;
        };

        let val = parse_conf_scalar(raw_val);
        if let Some(sec) = &current_section {
            if let Some(Value::Object(sec_map)) = root.get_mut(sec) {
                insert_or_promote_array(sec_map, key, val);
            }
        } else {
            insert_or_promote_array(&mut root, key, val);
        }
    }

    Value::Object(root)
}

fn strip_conf_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' | ';' if !in_single && !in_double => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn split_conf_kv(line: &str) -> Option<(String, &str)> {
    // Check `=` or `:` first (outside quotes? keys are unquoted before separator)
    let mut eq_or_colon = None;
    for (idx, ch) in line.char_indices() {
        if ch == '=' || ch == ':' {
            eq_or_colon = Some(idx);
            break;
        }
        if ch.is_whitespace() {
            break;
        }
    }

    if let Some(sep_idx) = eq_or_colon {
        let key = line[..sep_idx].trim();
        let val = line[sep_idx + 1..].trim();
        if key.is_empty() {
            return None;
        }
        return Some((key.to_string(), val));
    }

    // Check `key = val` with spaces before `=`
    if let Some(eq_idx) = line.find('=') {
        let lhs = line[..eq_idx].trim();
        if !lhs.is_empty() && !lhs.contains(char::is_whitespace) {
            return Some((lhs.to_string(), line[eq_idx + 1..].trim()));
        }
    }

    // Whitespace-separated directive (e.g. `Port 22`, `PermitRootLogin no`)
    let mut parts = line.splitn(2, char::is_whitespace);
    let key = parts.next()?.trim();
    if key.is_empty() {
        return None;
    }
    let val = parts.next().unwrap_or("").trim();
    Some((key.to_string(), val))
}

fn parse_conf_scalar(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        return Value::String(trimmed[1..trimmed.len() - 1].to_string());
    }

    match trimmed {
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        _ => {}
    }

    if let Ok(i) = trimmed.parse::<i64>() {
        return Value::Number(Number::from(i));
    }
    if trimmed.contains('.') {
        if let Ok(f) = trimmed.parse::<f64>() {
            if let Some(n) = Number::from_f64(f) {
                return Value::Number(n);
            }
        }
    }

    Value::String(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_single_root_lifting_and_attrs() {
        let xml = r#"
            <city name="Neo">
                <car id="1">Sedan</car>
                <car id="2">Truck</car>
                <road>Main St</road>
            </city>
        "#;
        let val = parse_config(ConfigFormat::Xml, xml).unwrap();
        let named = extract_named_exports(&val, true);
        let keys: Vec<&str> = named.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.contains(&"city"));
        assert!(keys.contains(&"car"));
        assert!(keys.contains(&"road"));

        let car_val = named.iter().find(|(k, _)| k == "car").unwrap().1.clone();
        assert!(car_val.is_array());
        assert_eq!(car_val[0]["@id"], "1");
        assert_eq!(car_val[0]["#text"], "Sedan");
    }

    #[test]
    fn linux_conf_comments_sections_and_repeated_keys() {
        let conf = r#"
            # SSHD-like config
            Port 22 ; inline comment
            PermitRootLogin no
            ListenAddress 0.0.0.0
            ListenAddress ::
            Banner "/etc/issue#net" # trailing comment

            [database]
            host = 127.0.0.1
            port = 5432
            ssl = true
        "#;
        let val = parse_config(ConfigFormat::Conf, conf).unwrap();
        assert_eq!(val["Port"], 22);
        assert_eq!(val["PermitRootLogin"], "no");
        assert_eq!(val["ListenAddress"][0], "0.0.0.0");
        assert_eq!(val["ListenAddress"][1], "::");
        assert_eq!(val["Banner"], "/etc/issue#net");
        assert_eq!(val["database"]["host"], "127.0.0.1");
        assert_eq!(val["database"]["port"], 5432);
        assert_eq!(val["database"]["ssl"], true);
    }

    #[test]
    fn jsonc_json5_toml_yaml_and_markdown() {
        let jsonc = "{ /* c */ \"a\": 1, }";
        assert_eq!(parse_config(ConfigFormat::Jsonc, jsonc).unwrap()["a"], 1);

        let j5 = "{ unquoted: 'hi', trailing: true, }";
        assert_eq!(parse_config(ConfigFormat::Json5, j5).unwrap()["unquoted"], "hi");

        let toml_s = "title = 'eno'\n[server]\nport = 8080\n";
        assert_eq!(parse_config(ConfigFormat::Toml, toml_s).unwrap()["server"]["port"], 8080);

        let yaml_s = "name: eno\nports:\n  - 80\n  - 443\n";
        assert_eq!(parse_config(ConfigFormat::Yaml, yaml_s).unwrap()["ports"][1], 443);

        let html = parse_markdown_to_html("# Title\n");
        assert!(html.contains("<h1>Title</h1>"));
    }
}
