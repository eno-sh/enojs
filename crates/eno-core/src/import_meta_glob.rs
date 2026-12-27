use regex::Regex;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// Preprocesses ES module source code to statically expand `import.meta.glob(...)` calls
/// according to Bun/Vite semantics, returning transformed JavaScript source.
pub fn transform_import_meta_glob(
    source: &str,
    module_path: Option<&Path>,
    cwd: &Path,
) -> String {
    let source = source.strip_prefix('\u{FEFF}').unwrap_or(source);
    if !source.contains("import") || !source.contains("glob") {
        return source.to_string();
    }

    let tokens = tokenize_js(source);
    if has_import_meta_glob_assignment(&tokens, source) {
        return source.to_string();
    }

    let mut replacements: Vec<Replacement> = Vec::new();
    let mut hoisted_imports: Vec<String> = Vec::new();
    let mut glob_counter: usize = 0;

    let mut i = 0;
    while i + 5 < tokens.len() {
        let matched_call = tokens[i].kind == TokKind::Ident
            && tokens[i].slice(source) == "import"
            && (i == 0 || tokens[i - 1].slice(source) != ".")
            && tokens[i + 1].slice(source) == "."
            && tokens[i + 2].kind == TokKind::Ident
            && tokens[i + 2].slice(source) == "meta"
            && tokens[i + 3].slice(source) == "."
            && tokens[i + 4].kind == TokKind::Ident
            && tokens[i + 4].slice(source) == "glob"
            && tokens[i + 5].slice(source) == "(";

        if !matched_call {
            i += 1;
            continue;
        }

        let Some(close_idx) = find_matching_delim(&tokens, i + 5, "(", ")", source) else {
            break;
        };

        let keys_only = is_wrapped_in_object_keys(&tokens, i, close_idx, source);
        let arg_slices = split_top_level_commas(&tokens[i + 6..close_idx], source);

        if let Some(parsed) = parse_glob_call_args(&arg_slices, source) {
            let matches = resolve_glob_matches(&parsed, module_path, cwd);
            let call_start = tokens[i].start;
            let call_end = tokens[close_idx].end;

            let mut entries = String::from("({");
            for (idx, m) in matches.iter().enumerate() {
                if idx > 0 {
                    entries.push_str(", ");
                }
                let key_json = serde_json::to_string(&m.key).unwrap_or_else(|_| "\"\"".into());
                let mut import_spec = m.import_spec.clone();
                if let Some(ref q) = parsed.query {
                    import_spec.push_str(q);
                }
                let spec_json =
                    serde_json::to_string(&import_spec).unwrap_or_else(|_| "\"\"".into());

                if keys_only {
                    entries.push_str(&format!("{key_json}: undefined"));
                } else if parsed.eager {
                    let var_name = format!("__eno_glob_{glob_counter}_{idx}");
                    let stmt = match parsed.import_name.as_deref() {
                        Some("default") => format!("import {var_name} from {spec_json};"),
                        Some(name) if is_valid_esm_ident(name) => {
                            format!("import {{ {name} as {var_name} }} from {spec_json};")
                        }
                        Some(_) | None => format!("import * as {var_name} from {spec_json};"),
                    };
                    hoisted_imports.push(stmt);
                    match parsed.import_name.as_deref() {
                        Some("default") => entries.push_str(&format!("{key_json}: {var_name}")),
                        Some(name) if !is_valid_esm_ident(name) => {
                            let name_json =
                                serde_json::to_string(name).unwrap_or_else(|_| "\"\"".into());
                            entries.push_str(&format!("{key_json}: {var_name}[{name_json}]"));
                        }
                        _ => entries.push_str(&format!("{key_json}: {var_name}")),
                    }
                } else if let Some(ref name) = parsed.import_name {
                    let name_json =
                        serde_json::to_string(name.as_str()).unwrap_or_else(|_| "\"\"".into());
                    entries.push_str(&format!(
                        "{key_json}: () => import({spec_json}).then((m) => m[{name_json}])"
                    ));
                } else {
                    entries.push_str(&format!("{key_json}: () => import({spec_json})"));
                }
            }
            entries.push_str("})");
            glob_counter += 1;

            replacements.push(Replacement {
                start: call_start,
                end: call_end,
                text: entries,
            });
            i = close_idx + 1;
        } else {
            // Unreplaceable (e.g., variable pattern): leave untouched so runtime throws TypeError.
            i += 5;
        }
    }

    if replacements.is_empty() {
        return source.to_string();
    }

    let mut out = source.to_string();
    for rep in replacements.into_iter().rev() {
        out.replace_range(rep.start..rep.end, &rep.text);
    }

    if !hoisted_imports.is_empty() {
        let prefix = format!("{} ", hoisted_imports.join(" "));
        out.insert_str(0, &prefix);
    }

    out
}

struct Replacement {
    start: usize,
    end: usize,
    text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TokKind {
    Ident,
    Str(String),
    Number,
    Punct,
}

#[derive(Clone, Debug)]
struct Tok {
    kind: TokKind,
    start: usize,
    end: usize,
}

impl Tok {
    fn slice<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }
}

fn tokenize_js(src: &str) -> Vec<Tok> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut out = Vec::new();
    let mut tpl_brace_depths: Vec<usize> = Vec::new();
    let mut cur_brace_depth: usize = 0;
    let mut prev_allows_regex = true;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // String literal
        if b == b'\'' || b == b'"' {
            let quote = b;
            let start = i;
            i += 1;
            let mut decoded = String::new();
            while i < len {
                let c = bytes[i];
                if c == b'\\' && i + 1 < len {
                    i += 1;
                    decoded.push_str(&unescape_js_char(src, &mut i));
                    continue;
                }
                if c == quote {
                    i += 1;
                    break;
                }
                let ch = src[i..].chars().next().unwrap();
                decoded.push(ch);
                i += ch.len_utf8();
            }
            out.push(Tok {
                kind: TokKind::Str(decoded),
                start,
                end: i,
            });
            prev_allows_regex = false;
            continue;
        }
        // Template literal start
        if b == b'`' {
            let start = i;
            i += 1;
            let mut decoded = String::new();
            let mut has_sub = false;
            while i < len {
                let c = bytes[i];
                if c == b'\\' && i + 1 < len {
                    i += 1;
                    decoded.push_str(&unescape_js_char(src, &mut i));
                    continue;
                }
                if c == b'`' {
                    i += 1;
                    break;
                }
                if c == b'$' && i + 1 < len && bytes[i + 1] == b'{' {
                    has_sub = true;
                    i += 2;
                    cur_brace_depth += 1;
                    tpl_brace_depths.push(cur_brace_depth);
                    out.push(Tok {
                        kind: TokKind::Punct,
                        start,
                        end: i,
                    });
                    prev_allows_regex = true;
                    break;
                }
                let ch = src[i..].chars().next().unwrap();
                decoded.push(ch);
                i += ch.len_utf8();
            }
            if !has_sub {
                out.push(Tok {
                    kind: TokKind::Str(decoded),
                    start,
                    end: i,
                });
                prev_allows_regex = false;
            }
            continue;
        }
        // Template literal continuation after closing '}' of `${...}`
        if b == b'}' && tpl_brace_depths.last().copied() == Some(cur_brace_depth) {
            cur_brace_depth -= 1;
            tpl_brace_depths.pop();
            let start = i;
            i += 1;
            let mut hit_next_sub = false;
            while i < len {
                let c = bytes[i];
                if c == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if c == b'`' {
                    i += 1;
                    break;
                }
                if c == b'$' && i + 1 < len && bytes[i + 1] == b'{' {
                    hit_next_sub = true;
                    i += 2;
                    cur_brace_depth += 1;
                    tpl_brace_depths.push(cur_brace_depth);
                    break;
                }
                i += src[i..].chars().next().map_or(1, char::len_utf8);
            }
            out.push(Tok {
                kind: TokKind::Punct,
                start,
                end: i,
            });
            prev_allows_regex = hit_next_sub;
            continue;
        }
        // Regex literal
        if b == b'/' && prev_allows_regex {
            let start = i;
            i += 1;
            let mut in_class = false;
            while i < len {
                let c = bytes[i];
                if c == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if c == b'[' {
                    in_class = true;
                } else if c == b']' {
                    in_class = false;
                } else if c == b'/' && !in_class {
                    i += 1;
                    while i < len && bytes[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    break;
                } else if c == b'\n' || c == b'\r' {
                    break;
                }
                i += 1;
            }
            out.push(Tok {
                kind: TokKind::Punct,
                start,
                end: i,
            });
            prev_allows_regex = false;
            continue;
        }
        // Identifier / keyword
        let ch = src[i..].chars().next().unwrap();
        if is_js_ident_start(ch) {
            let start = i;
            i += ch.len_utf8();
            while i < len {
                let next = src[i..].chars().next().unwrap();
                if is_js_ident_part(next) {
                    i += next.len_utf8();
                } else {
                    break;
                }
            }
            let word = &src[start..i];
            out.push(Tok {
                kind: TokKind::Ident,
                start,
                end: i,
            });
            prev_allows_regex = matches!(
                word,
                "return"
                    | "throw"
                    | "case"
                    | "default"
                    | "else"
                    | "do"
                    | "await"
                    | "yield"
                    | "typeof"
                    | "void"
                    | "delete"
                    | "in"
                    | "instanceof"
                    | "new"
                    | "of"
            );
            continue;
        }
        // Number literal
        if b.is_ascii_digit() || (b == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                if (bytes[i] == b'e' || bytes[i] == b'E')
                    && i + 1 < len
                    && (bytes[i + 1] == b'+' || bytes[i + 1] == b'-')
                {
                    i += 2;
                    continue;
                }
                i += 1;
            }
            out.push(Tok {
                kind: TokKind::Number,
                start,
                end: i,
            });
            prev_allows_regex = false;
            continue;
        }
        // Multi-char operators
        let start = i;
        let tok_len = match_multi_punct(&src[i..]);
        i += tok_len;
        let sym = &src[start..i];
        if sym == "{" {
            cur_brace_depth += 1;
        } else if sym == "}" {
            cur_brace_depth = cur_brace_depth.saturating_sub(1);
        }
        out.push(Tok {
            kind: TokKind::Punct,
            start,
            end: i,
        });
        prev_allows_regex = !matches!(sym, ")" | "]" | "++" | "--");
    }

    out
}

fn unescape_js_char(src: &str, i: &mut usize) -> String {
    let bytes = src.as_bytes();
    if *i >= bytes.len() {
        return String::new();
    }
    let esc = bytes[*i];
    *i += 1;
    match esc {
        b'n' => "\n".into(),
        b'r' => "\r".into(),
        b't' => "\t".into(),
        b'b' => "\u{0008}".into(),
        b'f' => "\u{000C}".into(),
        b'v' => "\u{000B}".into(),
        b'0' => "\0".into(),
        b'\\' => "\\".into(),
        b'\'' => "'".into(),
        b'"' => "\"".into(),
        b'`' => "`".into(),
        b'\n' => String::new(),
        b'\r' => {
            if *i < bytes.len() && bytes[*i] == b'\n' {
                *i += 1;
            }
            String::new()
        }
        b'x' if *i + 2 <= bytes.len() => {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[*i..*i + 2]) {
                if let Ok(v) = u8::from_str_radix(hex_str, 16) {
                    *i += 2;
                    return char::from(v).to_string();
                }
            }
            "x".into()
        }
        b'u' => {
            if *i < bytes.len() && bytes[*i] == b'{' {
                if let Some(end) = bytes[*i + 1..].iter().position(|&b| b == b'}') {
                    if let Ok(hex) = std::str::from_utf8(&bytes[*i + 1..*i + 1 + end]) {
                        if let Some(ch) = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
                            *i += end + 2;
                            return ch.to_string();
                        }
                    }
                }
            } else if *i + 4 <= bytes.len() {
                if let Ok(hex) = std::str::from_utf8(&bytes[*i..*i + 4]) {
                    if let Some(ch) = u32::from_str_radix(hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                    {
                        *i += 4;
                        return ch.to_string();
                    }
                }
            }
            "u".into()
        }
        other => {
            if src.is_char_boundary(*i - 1) {
                let s = &src[*i - 1..];
                let ch = s.chars().next().unwrap_or(char::from(other));
                *i += ch.len_utf8() - 1;
                ch.to_string()
            } else {
                char::from(other).to_string()
            }
        }
    }
}

fn match_multi_punct(s: &str) -> usize {
    for op in [
        ">>>=", "===", "!==", ">>>", "<<=", ">>=", "**=", "&&=", "||=", "??=", "...", "=>", "++",
        "--", "&&", "||", "??", "==", "!=", "<=", ">=", "<<", ">>", "**", "+=", "-=", "*=", "/=",
        "%=", "&=", "|=", "^=", "?.",
    ] {
        if s.starts_with(op) {
            return op.len();
        }
    }
    s.chars().next().map_or(1, char::len_utf8)
}

fn is_js_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '$' || (!c.is_ascii() && c.is_alphabetic())
}

fn is_js_ident_part(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$' || (!c.is_ascii() && c.is_alphanumeric())
}

fn is_valid_esm_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    is_js_ident_start(first) && chars.all(is_js_ident_part)
}

fn has_import_meta_glob_assignment(tokens: &[Tok], src: &str) -> bool {
    let is_assign_op = |s: &str| {
        matches!(
            s,
            "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "**=" | "<<=" | ">>=" | ">>>=" | "&=" | "|="
                | "^=" | "??=" | "||=" | "&&="
        )
    };
    let n = tokens.len();
    for i in 0..n {
        if i + 5 < n
            && tokens[i].slice(src) == "import"
            && (i == 0 || tokens[i - 1].slice(src) != ".")
            && tokens[i + 1].slice(src) == "."
            && tokens[i + 2].slice(src) == "meta"
        {
            // import.meta.glob = ...
            if tokens[i + 3].slice(src) == "."
                && tokens[i + 4].slice(src) == "glob"
                && is_assign_op(tokens[i + 5].slice(src))
            {
                return true;
            }
            // import.meta["glob"] = ...
            if i + 6 < n
                && tokens[i + 3].slice(src) == "["
                && matches!(&tokens[i + 4].kind, TokKind::Str(s) if s == "glob")
                && tokens[i + 5].slice(src) == "]"
                && is_assign_op(tokens[i + 6].slice(src))
            {
                return true;
            }
        }
        // Object.defineProperty(import.meta, "glob", ...)
        if i + 9 < n
            && tokens[i].slice(src) == "Object"
            && tokens[i + 1].slice(src) == "."
            && tokens[i + 2].slice(src) == "defineProperty"
            && tokens[i + 3].slice(src) == "("
            && tokens[i + 4].slice(src) == "import"
            && tokens[i + 5].slice(src) == "."
            && tokens[i + 6].slice(src) == "meta"
            && tokens[i + 7].slice(src) == ","
            && matches!(&tokens[i + 8].kind, TokKind::Str(s) if s == "glob")
        {
            return true;
        }
        // Object.assign(import.meta, { glob: ... })
        if i + 8 < n
            && tokens[i].slice(src) == "Object"
            && tokens[i + 1].slice(src) == "."
            && tokens[i + 2].slice(src) == "assign"
            && tokens[i + 3].slice(src) == "("
            && tokens[i + 4].slice(src) == "import"
            && tokens[i + 5].slice(src) == "."
            && tokens[i + 6].slice(src) == "meta"
            && tokens[i + 7].slice(src) == ","
        {
            if let Some(close) = find_matching_delim(tokens, i + 3, "(", ")", src) {
                for t in &tokens[i + 8..close] {
                    if t.slice(src) == "glob" || matches!(&t.kind, TokKind::Str(s) if s == "glob")
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn find_matching_delim(
    tokens: &[Tok],
    open_idx: usize,
    open: &str,
    close: &str,
    src: &str,
) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate().skip(open_idx) {
        let s = tok.slice(src);
        if s == open {
            depth += 1;
        } else if s == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(idx);
            }
        }
    }
    None
}

fn is_wrapped_in_object_keys(tokens: &[Tok], import_idx: usize, close_idx: usize, src: &str) -> bool {
    import_idx >= 4
        && tokens[import_idx - 4].kind == TokKind::Ident
        && tokens[import_idx - 4].slice(src) == "Object"
        && (import_idx == 4 || tokens[import_idx - 5].slice(src) != ".")
        && tokens[import_idx - 3].slice(src) == "."
        && tokens[import_idx - 2].kind == TokKind::Ident
        && tokens[import_idx - 2].slice(src) == "keys"
        && tokens[import_idx - 1].slice(src) == "("
        && tokens.get(close_idx + 1).is_some_and(|t| t.slice(src) == ")")
}

fn split_top_level_commas<'a>(tokens: &'a [Tok], src: &str) -> Vec<&'a [Tok]> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut p_depth = 0usize;
    let mut b_depth = 0usize;
    let mut c_depth = 0usize;

    for (idx, t) in tokens.iter().enumerate() {
        match t.slice(src) {
            "(" => p_depth += 1,
            ")" => p_depth = p_depth.saturating_sub(1),
            "[" => b_depth += 1,
            "]" => b_depth = b_depth.saturating_sub(1),
            "{" => c_depth += 1,
            "}" => c_depth = c_depth.saturating_sub(1),
            "," if p_depth == 0 && b_depth == 0 && c_depth == 0 => {
                parts.push(&tokens[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start < tokens.len() {
        parts.push(&tokens[start..]);
    }
    parts
}

#[derive(Default)]
struct GlobOptions {
    patterns: Vec<String>,
    eager: bool,
    import_name: Option<String>,
    query: Option<String>,
    base: Option<String>,
    exhaustive: bool,
}

fn parse_glob_call_args(args: &[&[Tok]], src: &str) -> Option<GlobOptions> {
    if args.is_empty() || args.len() > 2 {
        return None;
    }
    let mut opts = GlobOptions::default();

    // Arg 0: string literal OR [string literal, ...]
    let pat_toks = args[0];
    if pat_toks.len() == 1 {
        let TokKind::Str(ref s) = pat_toks[0].kind else {
            return None;
        };
        opts.patterns.push(s.clone());
    } else if pat_toks.len() >= 2
        && pat_toks.first()?.slice(src) == "["
        && pat_toks.last()?.slice(src) == "]"
    {
        let inner = &pat_toks[1..pat_toks.len() - 1];
        for elem in split_top_level_commas(inner, src) {
            if elem.is_empty() {
                continue;
            }
            if elem.len() != 1 {
                return None;
            }
            let TokKind::Str(ref s) = elem[0].kind else {
                return None;
            };
            opts.patterns.push(s.clone());
        }
        if opts.patterns.is_empty() {
            return None;
        }
    } else {
        return None;
    }

    // Optional Arg 1: { eager, import, query, base, exhaustive }
    if args.len() == 2 {
        let opt_toks = args[1];
        if opt_toks.len() < 2 || opt_toks.first()?.slice(src) != "{" || opt_toks.last()?.slice(src) != "}" {
            return None;
        }
        let inner = &opt_toks[1..opt_toks.len() - 1];
        for prop in split_top_level_commas(inner, src) {
            if prop.is_empty() {
                continue;
            }
            if prop.len() < 3 || prop[1].slice(src) != ":" {
                return None;
            }
            let key_name = match &prop[0].kind {
                TokKind::Ident => prop[0].slice(src).to_string(),
                TokKind::Str(s) => s.clone(),
                _ => return None,
            };
            let val = &prop[2..];
            match key_name.as_str() {
                "eager" => {
                    opts.eager = parse_bool_lit(val, src)?;
                }
                "exhaustive" => {
                    opts.exhaustive = parse_bool_lit(val, src)?;
                }
                "import" => {
                    if val.len() == 1 && val[0].kind == TokKind::Ident && val[0].slice(src) == "undefined" {
                        opts.import_name = None;
                    } else {
                        opts.import_name = Some(parse_str_lit(val)?);
                    }
                }
                "base" => {
                    if val.len() == 1 && val[0].kind == TokKind::Ident && val[0].slice(src) == "undefined" {
                        opts.base = None;
                    } else {
                        opts.base = Some(parse_str_lit(val)?);
                    }
                }
                "query" => {
                    if val.len() == 1 {
                        if val[0].kind == TokKind::Ident && val[0].slice(src) == "undefined" {
                            opts.query = None;
                        } else {
                            let raw = parse_str_lit(val)?;
                            if !raw.is_empty() {
                                opts.query = Some(if raw.starts_with('?') { raw } else { format!("?{raw}") });
                            }
                        }
                    } else if val.len() >= 2 && val.first()?.slice(src) == "{" && val.last()?.slice(src) == "}" {
                        opts.query = parse_query_object(&val[1..val.len() - 1], src)?;
                    } else {
                        return None;
                    }
                }
                _ => {
                    // Reject dynamic unknown property values (functions, vars) so runtime validates
                    if !is_simple_literal(val, src) {
                        return None;
                    }
                }
            }
        }
    }

    Some(opts)
}

fn parse_bool_lit(toks: &[Tok], src: &str) -> Option<bool> {
    if toks.len() == 1 && toks[0].kind == TokKind::Ident {
        match toks[0].slice(src) {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    } else {
        None
    }
}

fn parse_str_lit(toks: &[Tok]) -> Option<String> {
    if toks.len() == 1 {
        if let TokKind::Str(ref s) = toks[0].kind {
            return Some(s.clone());
        }
    }
    None
}

fn is_simple_literal(toks: &[Tok], src: &str) -> bool {
    if toks.len() != 1 {
        return false;
    }
    matches!(toks[0].kind, TokKind::Str(_) | TokKind::Number)
        || (toks[0].kind == TokKind::Ident
            && matches!(toks[0].slice(src), "true" | "false" | "null" | "undefined"))
}

fn parse_query_object(inner: &[Tok], src: &str) -> Option<Option<String>> {
    let mut parts = Vec::new();
    for entry in split_top_level_commas(inner, src) {
        if entry.is_empty() {
            continue;
        }
        if entry.len() != 3 || entry[1].slice(src) != ":" {
            return None;
        }
        let k = match &entry[0].kind {
            TokKind::Ident => entry[0].slice(src).to_string(),
            TokKind::Str(s) => s.clone(),
            _ => return None,
        };
        let v = match &entry[2].kind {
            TokKind::Str(s) => s.clone(),
            TokKind::Number => entry[2].slice(src).to_string(),
            TokKind::Ident if matches!(entry[2].slice(src), "true" | "false") => {
                entry[2].slice(src).to_string()
            }
            _ => return None,
        };
        if v.is_empty() {
            parts.push(k);
        } else {
            parts.push(format!("{k}={v}"));
        }
    }
    if parts.is_empty() {
        Ok_some_none()
    } else {
        Some(Some(format!("?{}", parts.join("&"))))
    }
}

#[allow(non_snake_case)]
fn Ok_some_none() -> Option<Option<String>> {
    Some(None)
}

struct GlobMatch {
    key: String,
    import_spec: String,
}

struct NegPattern {
    caller_rel_re: Option<Regex>,
    cwd_abs_re: Option<Regex>,
    sub_re: Option<Regex>,
}

fn resolve_glob_matches(opts: &GlobOptions, module_path: Option<&Path>, cwd: &Path) -> Vec<GlobMatch> {
    let caller_dir = module_path
        .and_then(|p| p.parent())
        .map(normalize_lexical)
        .unwrap_or_else(|| normalize_lexical(cwd));
    let caller_canon = module_path.and_then(|p| std::fs::canonicalize(p).ok());
    let cwd_norm = normalize_lexical(cwd);

    let explicit_base = opts.base.as_deref().map(|b| resolve_base_dir(b, &caller_dir, &cwd_norm));

    let mut pos_patterns = Vec::new();
    let mut neg_patterns = Vec::new();
    for pat in &opts.patterns {
        if let Some(neg) = pat.strip_prefix('!') {
            neg_patterns.push(compile_neg_pattern(neg));
        } else {
            pos_patterns.push(pat.as_str());
        }
    }

    let mut out_map: BTreeMap<String, String> = BTreeMap::new();

    for pat in pos_patterns {
        let Some(plan) = plan_positive_pattern(pat, explicit_base.as_deref(), &caller_dir, &cwd_norm) else {
            continue;
        };

        let mut found_files = Vec::new();
        walk_glob_dir(
            &plan.walk_start,
            &plan.root_dir,
            opts.exhaustive,
            caller_canon.as_deref(),
            &mut found_files,
        );

        for abs_file in found_files {
            let Some(rel_from_root) = rel_posix(&plan.root_dir, &abs_file, false) else {
                continue;
            };
            if !plan.regex.is_match(&rel_from_root) {
                continue;
            }

            // Check negative patterns against caller-relative, base-relative, and cwd-relative forms
            let caller_rel = rel_posix(&caller_dir, &abs_file, true)
                .unwrap_or_else(|| abs_file.to_string_lossy().replace('\\', "/"));
            let cwd_rel = rel_posix(&cwd_norm, &abs_file, false);
            if is_excluded_by_negatives(&neg_patterns, &caller_rel, &rel_from_root, cwd_rel.as_deref()) {
                continue;
            }

            let key = match &plan.key_mode {
                KeyMode::AliasPrefix { prefix } => {
                    let tail = rel_from_root.trim_start_matches("./");
                    if tail.is_empty() {
                        prefix.clone()
                    } else if prefix.ends_with('/') {
                        format!("{prefix}{tail}")
                    } else {
                        format!("{prefix}/{tail}")
                    }
                }
                KeyMode::SlashPrefix => {
                    let clean = rel_from_root.trim_start_matches("./");
                    format!("/{clean}")
                }
                KeyMode::RelFromDir(anchor) => {
                    rel_posix(anchor, &abs_file, true).unwrap_or_else(|| {
                        let abs_s = abs_file.to_string_lossy().replace('\\', "/");
                        abs_s
                    })
                }
            };

            out_map.entry(key).or_insert(caller_rel);
        }
    }

    out_map
        .into_iter()
        .map(|(key, import_spec)| GlobMatch { key, import_spec })
        .collect()
}

fn resolve_base_dir(base: &str, caller_dir: &Path, cwd: &Path) -> PathBuf {
    if base.starts_with("./") || base.starts_with("../") {
        normalize_lexical(&caller_dir.join(base))
    } else if base.starts_with('/') {
        let p = Path::new(base);
        if p.is_dir() {
            normalize_lexical(p)
        } else {
            normalize_lexical(&cwd.join(base.trim_start_matches('/')))
        }
    } else {
        normalize_lexical(&caller_dir.join(base))
    }
}

enum KeyMode {
    RelFromDir(PathBuf),
    SlashPrefix,
    AliasPrefix { prefix: String },
}

struct PositivePlan {
    root_dir: PathBuf,
    walk_start: PathBuf,
    regex: Regex,
    key_mode: KeyMode,
}

fn plan_positive_pattern(
    pat: &str,
    explicit_base: Option<&Path>,
    caller_dir: &Path,
    cwd: &Path,
) -> Option<PositivePlan> {
    if let Some(base_dir) = explicit_base {
        let clean = pat.strip_prefix("./").unwrap_or(pat);
        let (root_dir, rel_pat) = fold_leading_dotdots(base_dir, clean);
        let regex = glob_to_regex(&rel_pat).ok()?;
        let walk_start = compute_walk_start(&root_dir, &rel_pat);
        return Some(PositivePlan {
            root_dir,
            walk_start,
            regex,
            key_mode: KeyMode::RelFromDir(base_dir.to_path_buf()),
        });
    }

    if pat.starts_with("./") {
        let clean = &pat[2..];
        let regex = glob_to_regex(clean).ok()?;
        let walk_start = compute_walk_start(caller_dir, clean);
        return Some(PositivePlan {
            root_dir: caller_dir.to_path_buf(),
            walk_start,
            regex,
            key_mode: KeyMode::RelFromDir(caller_dir.to_path_buf()),
        });
    }

    if pat.starts_with("../") {
        let (root_dir, rel_pat) = fold_leading_dotdots(caller_dir, pat);
        let regex = glob_to_regex(&rel_pat).ok()?;
        let walk_start = compute_walk_start(&root_dir, &rel_pat);
        return Some(PositivePlan {
            root_dir,
            walk_start,
            regex,
            key_mode: KeyMode::RelFromDir(caller_dir.to_path_buf()),
        });
    }

    if pat.starts_with('/') {
        let clean = pat.trim_start_matches('/');
        let regex = glob_to_regex(clean).ok()?;
        let walk_start = compute_walk_start(cwd, clean);
        return Some(PositivePlan {
            root_dir: cwd.to_path_buf(),
            walk_start,
            regex,
            key_mode: KeyMode::SlashPrefix,
        });
    }

    if pat.starts_with("**") {
        let regex = glob_to_regex(pat).ok()?;
        let walk_start = compute_walk_start(cwd, pat);
        return Some(PositivePlan {
            root_dir: cwd.to_path_buf(),
            walk_start,
            regex,
            key_mode: KeyMode::RelFromDir(cwd.to_path_buf()),
        });
    }

    // Try tsconfig.json `paths` or package.json `imports` aliases
    if let Some((alias_root, sub_pat, key_prefix)) = resolve_alias_glob_pattern(caller_dir, pat) {
        let regex = glob_to_regex(&sub_pat).ok()?;
        let walk_start = compute_walk_start(&alias_root, &sub_pat);
        return Some(PositivePlan {
            root_dir: alias_root,
            walk_start,
            regex,
            key_mode: KeyMode::AliasPrefix { prefix: key_prefix },
        });
    }

    // Relative bare pattern fallback relative to caller_dir
    let regex = glob_to_regex(pat).ok()?;
    let walk_start = compute_walk_start(caller_dir, pat);
    Some(PositivePlan {
        root_dir: caller_dir.to_path_buf(),
        walk_start,
        regex,
        key_mode: KeyMode::RelFromDir(caller_dir.to_path_buf()),
    })
}

fn fold_leading_dotdots(anchor: &Path, pat: &str) -> (PathBuf, String) {
    let mut dir = anchor.to_path_buf();
    let mut rest = pat;
    while let Some(after) = rest.strip_prefix("../") {
        dir = dir.parent().unwrap_or(&dir).to_path_buf();
        rest = after;
    }
    while let Some(after) = rest.strip_prefix("./") {
        rest = after;
    }
    (normalize_lexical(&dir), rest.to_string())
}

fn compute_walk_start(root_dir: &Path, rel_pat: &str) -> PathBuf {
    let mut start = root_dir.to_path_buf();
    for seg in rel_pat.split('/') {
        if seg.is_empty()
            || seg.contains('*')
            || seg.contains('?')
            || seg.contains('[')
            || seg.contains('{')
        {
            break;
        }
        start.push(seg);
    }
    if start.is_dir() {
        start
    } else if start.parent().is_some_and(|p| p.is_dir()) {
        start.parent().unwrap().to_path_buf()
    } else {
        root_dir.to_path_buf()
    }
}

fn compile_neg_pattern(neg: &str) -> NegPattern {
    if neg.starts_with("./") || neg.starts_with("../") {
        let cleaned = neg.strip_prefix("./").unwrap_or(neg);
        NegPattern {
            caller_rel_re: glob_to_regex(cleaned).ok(),
            cwd_abs_re: None,
            sub_re: None,
        }
    } else if neg.starts_with('/') {
        let trimmed = neg.trim_start_matches('/');
        NegPattern {
            caller_rel_re: None,
            cwd_abs_re: glob_to_regex(trimmed).ok(),
            sub_re: None,
        }
    } else {
        NegPattern {
            caller_rel_re: None,
            cwd_abs_re: None,
            sub_re: glob_to_regex(neg).ok(),
        }
    }
}

fn is_excluded_by_negatives(
    negs: &[NegPattern],
    caller_rel: &str,
    rel_from_root: &str,
    cwd_rel: Option<&str>,
) -> bool {
    let caller_stripped = caller_rel.strip_prefix("./").unwrap_or(caller_rel);
    for n in negs {
        if let Some(ref re) = n.caller_rel_re {
            if re.is_match(caller_stripped) || re.is_match(caller_rel) {
                return true;
            }
        }
        if let Some(ref re) = n.cwd_abs_re {
            if let Some(cr) = cwd_rel {
                if re.is_match(cr) {
                    return true;
                }
            }
        }
        if let Some(ref re) = n.sub_re {
            if re.is_match(rel_from_root) || re.is_match(caller_stripped) {
                return true;
            }
        }
    }
    false
}

fn walk_glob_dir(
    dir: &Path,
    root_dir: &Path,
    exhaustive: bool,
    self_canon: Option<&Path>,
    out: &mut Vec<PathBuf>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut sorted: Vec<_> = entries.flatten().collect();
    sorted.sort_by_key(|e| e.file_name());

    for entry in sorted {
        let path = entry.path();
        let name = entry.file_name();
        let name_s = name.to_string_lossy();
        if !exhaustive {
            if name_s.starts_with('.') || name_s == "node_modules" {
                continue;
            }
        }
        if let Ok(meta) = entry.metadata() {
            if meta.is_dir() {
                walk_glob_dir(&path, root_dir, exhaustive, self_canon, out);
            } else if meta.is_file() {
                if let Some(sc) = self_canon {
                    if let Ok(cand_c) = std::fs::canonicalize(&path) {
                        if cand_c == sc {
                            continue;
                        }
                    }
                }
                let _ = root_dir;
                out.push(normalize_lexical(&path));
            }
        }
    }
}

fn rel_posix(base_dir: &Path, target: &Path, with_dot_slash: bool) -> Option<String> {
    let base_comps: Vec<Component<'_>> = base_dir.components().collect();
    let target_comps: Vec<Component<'_>> = target.components().collect();
    let mut common = 0;
    while common < base_comps.len()
        && common < target_comps.len()
        && base_comps[common] == target_comps[common]
    {
        common += 1;
    }
    let up_count = base_comps[common..]
        .iter()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count();

    let mut parts = Vec::new();
    for _ in 0..up_count {
        parts.push("..".to_string());
    }
    for c in &target_comps[common..] {
        if let Component::Normal(s) = c {
            parts.push(s.to_string_lossy().into_owned());
        }
    }
    let joined = parts.join("/");
    if up_count == 0 && with_dot_slash {
        Some(format!("./{joined}"))
    } else {
        Some(joined)
    }
}

pub fn normalize_lexical(path: &Path) -> PathBuf {
    let mut stack: Vec<std::ffi::OsString> = Vec::new();
    let has_root = path.has_root();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => stack.push(p.as_os_str().to_os_string()),
            Component::RootDir => {}
            Component::CurDir => {}
            Component::ParentDir => {
                if !stack.is_empty() && stack.last().map(|s| s != "..").unwrap_or(false) {
                    stack.pop();
                } else if !has_root {
                    stack.push(std::ffi::OsString::from(".."));
                }
            }
            Component::Normal(s) => stack.push(s.to_os_string()),
        }
    }
    let mut out = if has_root {
        PathBuf::from("/")
    } else {
        PathBuf::new()
    };
    for item in stack {
        out.push(item);
    }
    out
}

/// Converts a Vite/Bun glob pattern into an anchored `Regex` matching forward-slash paths.
/// Parentheses are treated literally; braces `{a,b}` expand alternatives (nested braces supported).
pub fn glob_to_regex(pattern: &str) -> Result<Regex, regex::Error> {
    let mut body = String::from("^");
    compile_glob_segment(pattern, false, &mut body);
    body.push('$');
    Regex::new(&body)
}

fn compile_glob_segment(pat: &str, inside_brace: bool, out: &mut String) {
    let bytes = pat.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        match b {
            b'\\' if i + 1 < len => {
                let ch = pat[i + 1..].chars().next().unwrap();
                push_escaped_regex_char(ch, out);
                i += 1 + ch.len_utf8();
            }
            b'*' => {
                if i + 1 < len && bytes[i + 1] == b'*' {
                    // Check `/**/` or leading `**/`
                    let preceded_by_slash_or_start = i == 0 || bytes[i - 1] == b'/';
                    let followed_by_slash = i + 2 < len && bytes[i + 2] == b'/';
                    if preceded_by_slash_or_start && followed_by_slash {
                        out.push_str("(?:.*/)?");
                        i += 3;
                    } else if i + 2 < len && bytes[i + 2] == b'*' {
                        out.push_str(".*");
                        i += 3;
                    } else {
                        out.push_str(".*");
                        i += 2;
                    }
                } else {
                    out.push_str("[^/]*");
                    i += 1;
                }
            }
            b'?' => {
                out.push_str("[^/]");
                i += 1;
            }
            b'[' => {
                if let Some(close_rel) = find_char_class_end(&pat[i + 1..]) {
                    let cls = &pat[i + 1..i + 1 + close_rel];
                    if let Some(neg) = cls.strip_prefix('!').or_else(|| cls.strip_prefix('^')) {
                        out.push_str("[^/");
                        out.push_str(neg);
                        out.push(']');
                    } else {
                        out.push('[');
                        out.push_str(cls);
                        out.push(']');
                    }
                    i = i + 1 + close_rel + 1;
                } else {
                    out.push_str("\\[");
                    i += 1;
                }
            }
            b'{' => {
                if let Some((branches, end_idx)) = split_brace_group(&pat[i..]) {
                    out.push_str("(?:");
                    for (bi, br) in branches.iter().enumerate() {
                        if bi > 0 {
                            out.push('|');
                        }
                        compile_glob_segment(br, true, out);
                    }
                    out.push(')');
                    i += end_idx;
                } else {
                    out.push_str("\\{");
                    i += 1;
                }
            }
            b'}' | b',' if !inside_brace => {
                push_escaped_regex_char(char::from(b), out);
                i += 1;
            }
            _ => {
                let ch = pat[i..].chars().next().unwrap();
                push_escaped_regex_char(ch, out);
                i += ch.len_utf8();
            }
        }
    }
}

fn push_escaped_regex_char(ch: char, out: &mut String) {
    match ch {
        '.' | '+' | '^' | '$' | '|' | '(' | ')' | '{' | '}' | '[' | ']' | '\\' | '*' | '?' => {
            out.push('\\');
            out.push(ch);
        }
        other => out.push(other),
    }
}

fn find_char_class_end(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'!' || bytes[i] == b'^') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b']' {
        i += 1;
    }
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b']' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn split_brace_group(s: &str) -> Option<(Vec<String>, usize)> {
    let bytes = s.as_bytes();
    if bytes.first().copied() != Some(b'{') {
        return None;
    }
    let mut depth = 0usize;
    let mut start = 1;
    let mut branches = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        match b {
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    branches.push(s[start..i].to_string());
                    return Some((branches, i + 1));
                }
                i += 1;
            }
            b',' if depth == 1 => {
                branches.push(s[start..i].to_string());
                start = i + 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// Resolves a `tsconfig.json` `paths` alias or `package.json` `imports` `#alias` pattern
/// for `import.meta.glob`, returning `(alias_root_dir, relative_sub_pattern, original_prefix)`.
fn resolve_alias_glob_pattern(caller_dir: &Path, pat: &str) -> Option<(PathBuf, String, String)> {
    if pat.starts_with('#') {
        if let Some((pkg_dir, pkg_json)) = find_nearest_json(caller_dir, "package.json") {
            if let Some(imports) = pkg_json.get("imports").and_then(|v| v.as_object()) {
                for (lhs, rhs) in imports {
                    if let Some((matched_prefix, rem)) = match_alias_lhs(lhs, pat) {
                        if let Some(target_pat) = pick_condition_str(rhs) {
                            return build_alias_plan(&pkg_dir, target_pat, matched_prefix, rem);
                        }
                    }
                }
            }
        }
    }

    if let Some((ts_dir, ts_json)) = find_nearest_json(caller_dir, "tsconfig.json") {
        let comp = ts_json.get("compilerOptions")?;
        let base_url = comp
            .get("baseUrl")
            .and_then(|v| v.as_str())
            .map(|b| normalize_lexical(&ts_dir.join(b)))
            .unwrap_or_else(|| ts_dir.clone());
        if let Some(paths) = comp.get("paths").and_then(|v| v.as_object()) {
            for (lhs, rhs_arr) in paths {
                if let Some((matched_prefix, rem)) = match_alias_lhs(lhs, pat) {
                    if let Some(target) = rhs_arr.as_array().and_then(|a| a.first()).and_then(|v| v.as_str()) {
                        return build_alias_plan(&base_url, target, matched_prefix, rem);
                    }
                }
            }
        }
    }

    None
}

fn build_alias_plan(
    anchor: &Path,
    target_pat: &str,
    matched_prefix: String,
    rem: &str,
) -> Option<(PathBuf, String, String)> {
    if let Some((t_pre, t_suf)) = target_pat.split_once('*') {
        let root_dir = normalize_lexical(&anchor.join(t_pre));
        let sub_pat = format!("{rem}{t_suf}");
        Some((root_dir, sub_pat, matched_prefix))
    } else {
        let target_path = normalize_lexical(&anchor.join(target_pat));
        let parent = target_path.parent()?.to_path_buf();
        let fname = target_path.file_name()?.to_string_lossy().into_owned();
        Some((parent, fname, matched_prefix))
    }
}

pub fn match_alias_lhs<'a>(lhs: &str, spec: &'a str) -> Option<(String, &'a str)> {
    if let Some(star) = lhs.find('*') {
        let prefix = &lhs[..star];
        let suffix = &lhs[star + 1..];
        let after_prefix = spec.strip_prefix(prefix)?;
        if suffix.is_empty() {
            return Some((prefix.to_string(), after_prefix));
        }
        let stem = after_prefix.strip_suffix(suffix)?;
        Some((prefix.to_string(), stem))
    } else if lhs == spec {
        Some((lhs.to_string(), ""))
    } else {
        None
    }
}

pub fn substitute_alias_rhs(target: &str, matched_stem: &str) -> String {
    if let Some(idx) = target.find('*') {
        format!("{}{}{}", &target[..idx], matched_stem, &target[idx + 1..])
    } else {
        target.to_string()
    }
}

pub fn find_nearest_json(start_dir: &Path, filename: &str) -> Option<(PathBuf, serde_json::Value)> {
    let mut cur = Some(start_dir);
    while let Some(dir) = cur {
        let candidate = dir.join(filename);
        if candidate.is_file() {
            if let Ok(raw) = std::fs::read_to_string(&candidate) {
                let cleaned = strip_json_comments(&raw);
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&cleaned) {
                    return Some((dir.to_path_buf(), val));
                }
            }
            return None;
        }
        cur = dir.parent();
    }
    None
}

pub fn pick_condition_str(val: &serde_json::Value) -> Option<&str> {
    pick_condition_str_for(val, false)
}

/// Resolves conditional `exports`/`imports` targets using `require` vs `import` precedence,
/// skipping non-runtime entries like `types`, `typings`, and `.d.ts` declarations.
pub fn pick_condition_str_for(val: &serde_json::Value, is_require: bool) -> Option<&str> {
    if let Some(s) = val.as_str() {
        return if s.ends_with(".d.ts") || s.ends_with(".d.mts") || s.ends_with(".d.cts") {
            None
        } else {
            Some(s)
        };
    }
    if let Some(arr) = val.as_array() {
        for item in arr {
            if let Some(found) = pick_condition_str_for(item, is_require) {
                return Some(found);
            }
        }
        return None;
    }
    if let Some(map) = val.as_object() {
        if let Some(v) = map.get("eno") {
            if let Some(found) = pick_condition_str_for(v, is_require) {
                return Some(found);
            }
        }
        // Nested runtime condition map (e.g. `"node": { "require": ..., "import": ... }`) takes priority
        // before top-level generic `"require"`/`"import"` fallbacks.
        if let Some(node_val) = map.get("node").filter(|v| v.is_object()) {
            if let Some(found) = pick_condition_str_for(node_val, is_require) {
                return Some(found);
            }
        }
        let priority: &[&str] = if is_require {
            &["require", "node", "bun", "module-sync", "default", "module"]
        } else {
            &["import", "node", "bun", "module-sync", "module", "default"]
        };
        for &cond in priority {
            if let Some(v) = map.get(cond) {
                if let Some(found) = pick_condition_str_for(v, is_require) {
                    return Some(found);
                }
            }
        }
        for (k, v) in map {
            if matches!(
                k.as_str(),
                "types" | "typings" | "browser" | "deno" | "workerd" | "edge-light" | "react-native" | "electron"
            ) {
                continue;
            }
            if let Some(found) = pick_condition_str_for(v, is_require) {
                return Some(found);
            }
        }
    }
    None
}

fn strip_json_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    let mut in_str = false;
    while i < len {
        let b = bytes[i];
        if in_str {
            let ch = src[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            if b == b'\\' && i < len {
                let esc = src[i..].chars().next().unwrap();
                out.push(esc);
                i += esc.len_utf8();
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
        } else if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
        } else {
            let ch = src[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_regex_treats_parens_literally_and_supports_braces() {
        let re = glob_to_regex("pages/(group)/*.{js,mjs}").unwrap();
        assert!(re.is_match("pages/(group)/index.mjs"));
        assert!(re.is_match("pages/(group)/a.js"));
        assert!(!re.is_match("pages/group/a.js"));

        let neg = glob_to_regex("**/*.test.mjs").unwrap();
        assert!(neg.is_match("foo.test.mjs"));
        assert!(neg.is_match("pages/sub/bar.test.mjs"));
        assert!(!neg.is_match("pages/sub/bar.mjs"));
    }

    #[test]
    fn rewrites_object_keys_without_eager_imports_and_skips_reassigned() {
        let src = r#"const ks = Object.keys(import.meta.glob("./no_such_dir/*.mjs", { eager: true }));"#;
        let out = transform_import_meta_glob(src, None, Path::new("."));
        assert!(out.starts_with("const ks = Object.keys(("));
        assert!(!out.contains("import * as"));

        let custom = r#"import.meta.glob = () => ({}); const x = import.meta.glob("./a/*.js");"#;
        let out_custom = transform_import_meta_glob(custom, None, Path::new("."));
        assert_eq!(out_custom, custom);
    }

    #[test]
    fn unescape_handles_multibyte_utf8_and_invalid_escapes() {
        let s = r"hello \u{1F600} \u{zzzz} \😀";
        let bytes = s.as_bytes();
        let mut i = 0;
        let mut out = String::new();
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                out.push_str(&unescape_js_char(s, &mut i));
            } else {
                let ch = s[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        assert!(out.contains('😀'));
    }
}

