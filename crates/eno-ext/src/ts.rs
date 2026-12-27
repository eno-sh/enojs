//! TypeScript and TSX/JSX transpiler (powered by `deno_ast` + SWC) and
//! Node-compatible strip-only type eraser.

use deno_ast::{
    DecoratorsTranspileOption, EmitOptions, ImportsNotUsedAsValues, JsxAutomaticOptions,
    JsxClassicOptions, JsxPrecompileOptions, JsxRuntime, MediaType, ModuleKind, ModuleSpecifier,
    ParseParams, SourceMapOption, TranspileModuleOptions, TranspileOptions as DenoTranspileOptions,
    parse_program,
};
use std::collections::HashMap;
use std::path::Path;

/// Controls whether transformation constructs (enums, namespaces, parameter
/// properties, JSX) are lowered or rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripMode {
    /// Erase TypeScript-only syntax, preserving newlines and rejecting
    /// transforms (`enum`, `namespace`, parameter properties, JSX) unless lowered.
    Strip,
    /// Full TypeScript + optional TSX/JSX lowering to standard JavaScript via `deno_ast` + SWC.
    Transform,
}

/// Options controlling TypeScript / TSX transpilation.
#[derive(Clone, Debug)]
pub struct TranspileOptions {
    pub tsx: bool,
    pub mode: StripMode,
}

impl Default for TranspileOptions {
    fn default() -> Self {
        Self {
            tsx: false,
            mode: StripMode::Transform,
        }
    }
}

/// Returns `true` if `path` has a TypeScript source extension (`.ts`, `.mts`, `.cts`, `.tsx`).
pub fn is_typescript_path(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("ts" | "mts" | "cts" | "tsx")
    )
}

/// Returns `true` if `path` has a JSX/TSX extension (`.tsx` or `.jsx`).
pub fn is_jsx_path(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("tsx" | "jsx")
    )
}

/// Transpiles source code according to the path extension (`.ts`, `.mts`, `.cts`, `.tsx`, `.jsx`).
/// Returns `source` untouched for `.js`/`.mjs`/`.cjs`/`.json`.
pub fn transpile_file_source(path: &Path, source: &str) -> Result<String, String> {
    let ts = is_typescript_path(path);
    let jsx = is_jsx_path(path);
    if !ts && !jsx {
        return Ok(source.to_string());
    }
    let media_type = media_type_for_path(path);
    let specifier = specifier_for_path(path, media_type);
    let config = load_nearest_ts_compiler_config(path);
    transpile_with_deno_ast(source, media_type, specifier, Some(&config), false)
}

/// Implements Node-compatible `module.stripTypeScriptTypes`.
pub fn strip_typescript_types(source: &str, mode: StripMode) -> Result<String, String> {
    transpile_typescript(source, &TranspileOptions { tsx: false, mode })
}

/// Transpiles TypeScript (and optionally TSX/JSX) `source` to JavaScript.
pub fn transpile_typescript(source: &str, opts: &TranspileOptions) -> Result<String, String> {
    if opts.mode == StripMode::Transform {
        let media_type = if opts.tsx {
            MediaType::Tsx
        } else {
            MediaType::TypeScript
        };
        let ext = if opts.tsx { "tsx" } else { "ts" };
        let specifier = ModuleSpecifier::parse(&format!("file:///inline.{ext}"))
            .map_err(|e| format!("Invalid inline specifier: {e}"))?;
        return transpile_with_deno_ast(source, media_type, specifier, None, false);
    }
    let mut ctx = Transpiler::new(source, opts.clone());
    ctx.run()?;
    Ok(ctx.finish())
}

/// Transpiles TypeScript/TSX `source` via `deno_ast` with optional inline source map.
pub fn transpile_typescript_with_sourcemap(
    path: Option<&Path>,
    source: &str,
    tsx: bool,
    inline_source_map: bool,
) -> Result<String, String> {
    let media_type = match path {
        Some(p) => media_type_for_path(p),
        None => {
            if tsx {
                MediaType::Tsx
            } else {
                MediaType::TypeScript
            }
        }
    };
    let specifier = match path {
        Some(p) => specifier_for_path(p, media_type),
        None => ModuleSpecifier::parse(if tsx {
            "file:///inline.tsx"
        } else {
            "file:///inline.ts"
        })
        .map_err(|e| format!("Invalid specifier: {e}"))?,
    };
    let config = path.map(load_nearest_ts_compiler_config);
    transpile_with_deno_ast(source, media_type, specifier, config.as_ref(), inline_source_map)
}

#[derive(Default, Clone, Debug)]
struct TsCompilerConfig {
    experimental_decorators: bool,
    emit_decorator_metadata: bool,
    verbatim_module_syntax: bool,
    jsx_mode: Option<String>,
    jsx_import_source: Option<String>,
    jsx_factory: Option<String>,
    jsx_fragment_factory: Option<String>,
}

fn media_type_for_path(path: &Path) -> MediaType {
    match path.extension().and_then(|e| e.to_str()) {
        Some("mts") => MediaType::Mts,
        Some("cts") => MediaType::Cts,
        Some("tsx") => MediaType::Tsx,
        Some("jsx") => MediaType::Jsx,
        Some("mjs") => MediaType::Mjs,
        Some("cjs") => MediaType::Cjs,
        Some("js") => MediaType::JavaScript,
        _ => MediaType::TypeScript,
    }
}

fn specifier_for_path(path: &Path, media_type: MediaType) -> ModuleSpecifier {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("."))
            .join(path)
    };
    if let Ok(url) = ModuleSpecifier::from_file_path(&abs) {
        return url;
    }
    let ext = match media_type {
        MediaType::Mts => "mts",
        MediaType::Cts => "cts",
        MediaType::Tsx => "tsx",
        MediaType::Jsx => "jsx",
        _ => "ts",
    };
    ModuleSpecifier::parse(&format!("file:///module.{ext}")).expect("valid fallback file URL")
}

fn strip_jsonc_comments(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    let mut in_str = false;
    let mut escape = false;
    while i < chars.len() {
        let ch = chars[i];
        if in_str {
            out.push(ch);
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if ch == '"' {
            in_str = true;
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn load_nearest_ts_compiler_config(path: &Path) -> TsCompilerConfig {
    let mut cfg = TsCompilerConfig::default();
    let mut dir = path.parent();
    while let Some(d) = dir {
        for name in ["eno.json", "eno.jsonc", "eno.toml", "deno.json", "deno.jsonc", "tsconfig.json"] {
            let candidate = d.join(name);
            if !candidate.is_file() {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&candidate) else {
                continue;
            };
            let val: serde_json::Value = if name.ends_with(".toml") {
                let Ok(tv) = toml::from_str::<toml::Value>(&raw) else {
                    continue;
                };
                let Ok(jv) = serde_json::to_value(tv) else {
                    continue;
                };
                jv
            } else {
                let clean = strip_jsonc_comments(&raw);
                let Ok(jv) = serde_json::from_str::<serde_json::Value>(&clean) else {
                    continue;
                };
                jv
            };
            let comp_opt = val
                .get("compilerOptions")
                .or_else(|| val.get("compiler_options"))
                .and_then(|v| v.as_object());
            if let Some(comp) = comp_opt {
                if let Some(b) = comp.get("experimentalDecorators").and_then(|v| v.as_bool()) {
                    cfg.experimental_decorators = b;
                }
                if let Some(b) = comp.get("emitDecoratorMetadata").and_then(|v| v.as_bool()) {
                    cfg.emit_decorator_metadata = b;
                }
                if let Some(b) = comp.get("verbatimModuleSyntax").and_then(|v| v.as_bool()) {
                    cfg.verbatim_module_syntax = b;
                }
                if let Some(s) = comp.get("jsx").and_then(|v| v.as_str()) {
                    cfg.jsx_mode = Some(s.to_string());
                }
                if let Some(s) = comp.get("jsxImportSource").and_then(|v| v.as_str()) {
                    cfg.jsx_import_source = Some(s.to_string());
                }
                if let Some(s) = comp.get("jsxFactory").and_then(|v| v.as_str()) {
                    cfg.jsx_factory = Some(s.to_string());
                }
                if let Some(s) = comp.get("jsxFragmentFactory").and_then(|v| v.as_str()) {
                    cfg.jsx_fragment_factory = Some(s.to_string());
                }
                return cfg;
            }
        }
        dir = d.parent();
    }
    cfg
}

fn extract_pragma(source: &str, pragma: &str) -> Option<String> {
    let head: String = source.chars().take(4096).collect();
    let idx = head.find(pragma)?;
    let rest = head[idx + pragma.len()..].trim_start();
    let token = rest
        .split(|c: char| c.is_whitespace() || c == '*' || c == '\r' || c == '\n')
        .next()
        .unwrap_or("")
        .trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

fn has_react_binding(source: &str) -> bool {
    source.contains("React")
        && (source.contains("import React")
            || source.contains("import * as React")
            || source.contains("require(\"react\")")
            || source.contains("require('react')")
            || source.contains("globalThis.React"))
}

const ENO_JSX_RUNTIME_HELPER: &str = "\nfunction __eno_frag(props){return props&&\"children\"in props?props.children:null;}\
\nfunction __eno_h(type,props,...children){\
\n  if(typeof React!==\"undefined\"&&React&&typeof React.createElement===\"function\"){\
\n    var t=type===__eno_frag&&React.Fragment?React.Fragment:type;\
\n    return React.createElement(t,props,...children);\
\n  }\
\n  if(type===__eno_frag)return children.length<=1?(children[0]??null):children;\
\n  var p=props?{...props}:{};\
\n  if(children.length===1)p.children=children[0];else if(children.length>1)p.children=children;\
\n  if(typeof type===\"function\")return type(p);\
\n  return {$$typeof:Symbol.for(\"react.element\"),type,key:props&&props.key!=null?String(props.key):null,ref:props?props.ref??null:null,props:p};\
\n}\n";

fn detect_cjs_module_kind(parsed: &deno_ast::ParsedSource, media_type: MediaType) -> Option<ModuleKind> {
    if matches!(media_type, MediaType::Cts | MediaType::Cjs) {
        return Some(ModuleKind::Cjs);
    }
    if matches!(media_type, MediaType::Mts | MediaType::Mjs) {
        return Some(ModuleKind::Esm);
    }
    if let deno_ast::ProgramRef::Module(m) = parsed.program_ref() {
        use deno_ast::swc::ast::ModuleDecl;
        let mut has_esm = false;
        let mut has_ts_cjs = false;
        for item in &m.body {
            if let deno_ast::swc::ast::ModuleItem::ModuleDecl(decl) = item {
                match decl {
                    ModuleDecl::TsExportAssignment(_) | ModuleDecl::TsImportEquals(_) => {
                        has_ts_cjs = true;
                    }
                    ModuleDecl::TsNamespaceExport(_) => {}
                    _ => {
                        has_esm = true;
                    }
                }
            }
        }
        if has_ts_cjs && !has_esm {
            return Some(ModuleKind::Cjs);
        }
    }
    None
}

fn transpile_with_deno_ast(
    source: &str,
    media_type: MediaType,
    specifier: ModuleSpecifier,
    cfg: Option<&TsCompilerConfig>,
    inline_source_map: bool,
) -> Result<String, String> {
    let clean_source = source.strip_prefix('\u{FEFF}').unwrap_or(source);
    let parsed = parse_program(ParseParams {
        specifier,
        text: clean_source.into(),
        media_type,
        capture_tokens: false,
        scope_analysis: false,
        maybe_syntax: None,
    })
    .map_err(|e| e.to_string())?;

    let is_jsx = matches!(media_type, MediaType::Tsx | MediaType::Jsx);
    let cfg = cfg.cloned().unwrap_or_default();

    let decorators = if cfg.experimental_decorators {
        DecoratorsTranspileOption::LegacyTypeScript {
            emit_metadata: cfg.emit_decorator_metadata,
        }
    } else {
        DecoratorsTranspileOption::Ecma
    };

    let mut used_eno_fallback = false;
    let jsx = if !is_jsx {
        None
    } else if let Some(import_source) = extract_pragma(clean_source, "@jsxImportSource")
        .or_else(|| cfg.jsx_import_source.clone())
    {
        let dev = cfg
            .jsx_mode
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case("react-jsxdev"));
        Some(JsxRuntime::Automatic(JsxAutomaticOptions {
            development: dev,
            import_source: Some(import_source),
        }))
    } else if let Some(mode) = cfg.jsx_mode.as_deref() {
        match mode {
            "react-jsx" | "react-jsxdev" => Some(JsxRuntime::Automatic(JsxAutomaticOptions {
                development: mode == "react-jsxdev",
                import_source: cfg.jsx_import_source.clone(),
            })),
            "precompile" => Some(JsxRuntime::Precompile(JsxPrecompileOptions {
                automatic: JsxAutomaticOptions {
                    development: false,
                    import_source: cfg.jsx_import_source.clone(),
                },
                skip_elements: None,
                dynamic_props: None,
            })),
            "preserve" => None,
            _ => {
                let factory = cfg
                    .jsx_factory
                    .clone()
                    .unwrap_or_else(|| "React.createElement".to_string());
                let fragment_factory = cfg
                    .jsx_fragment_factory
                    .clone()
                    .unwrap_or_else(|| "React.Fragment".to_string());
                Some(JsxRuntime::Classic(JsxClassicOptions {
                    factory,
                    fragment_factory,
                }))
            }
        }
    } else if extract_pragma(clean_source, "@jsx").is_some()
        || cfg.jsx_factory.is_some()
        || has_react_binding(clean_source)
    {
        let factory = extract_pragma(clean_source, "@jsx")
            .or_else(|| cfg.jsx_factory.clone())
            .unwrap_or_else(|| "React.createElement".to_string());
        let fragment_factory = extract_pragma(clean_source, "@jsxFrag")
            .or_else(|| cfg.jsx_fragment_factory.clone())
            .unwrap_or_else(|| "React.Fragment".to_string());
        Some(JsxRuntime::Classic(JsxClassicOptions {
            factory,
            fragment_factory,
        }))
    } else {
        used_eno_fallback = true;
        Some(JsxRuntime::Classic(JsxClassicOptions {
            factory: "__eno_h".to_string(),
            fragment_factory: "__eno_frag".to_string(),
        }))
    };

    let module_kind = detect_cjs_module_kind(&parsed, media_type);
    let transpile_opts = DenoTranspileOptions {
        decorators,
        verbatim_module_syntax: cfg.verbatim_module_syntax,
        imports_not_used_as_values: ImportsNotUsedAsValues::Remove,
        jsx,
        var_decl_imports: false,
    };
    let emit_opts = EmitOptions {
        source_map: if inline_source_map {
            SourceMapOption::Inline
        } else {
            SourceMapOption::None
        },
        inline_sources: inline_source_map,
        source_map_base: None,
        source_map_file: None,
        remove_comments: false,
    };

    let emitted = parsed
        .transpile(
            &transpile_opts,
            &TranspileModuleOptions { module_kind },
            &emit_opts,
        )
        .map_err(|e| e.to_string())?
        .into_source();

    let mut text = emitted.text;
    if used_eno_fallback && text.contains("__eno_h(") && !text.contains("function __eno_h(") {
        text.push_str(ENO_JSX_RUNTIME_HELPER);
    }
    Ok(text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokKind {
    Eof,
    Ident,
    Number,
    String,
    TemplateHead, // `...` (no ${) or `...${ (check ended_with_expr)
    Regex,
    Punct,
}

#[derive(Clone, Copy, Debug)]
struct Tok {
    kind: TokKind,
    start: usize,
    end: usize,
    line_before: bool,
    // True if Token was a complete `...` template (no `${}`), false if `...${`
    template_closed: bool,
}

impl Tok {
    fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }
}

/// Zero-allocation read-only lookahead cursor over JS/TS source bytes.
#[derive(Clone, Copy)]
struct Cursor<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    allows_regex: bool,
}

impl<'a> Cursor<'a> {
    fn new(src: &'a str, pos: usize, allows_regex: bool) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos,
            allows_regex,
        }
    }

    fn is_ident_start(b: u8) -> bool {
        b.is_ascii_alphabetic() || b == b'_' || b == b'$' || b == b'#' || b >= 0x80
    }

    fn is_ident_continue(b: u8) -> bool {
        b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
    }

    fn skip_trivia(&mut self) -> bool {
        let mut saw_newline = false;
        let len = self.bytes.len();
        while self.pos < len {
            let b = self.bytes[self.pos];
            if b == b'\n' {
                saw_newline = true;
                self.pos += 1;
            } else if b == b'\r' || b == b' ' || b == b'\t' {
                self.pos += 1;
            } else if b == b'/' && self.pos + 1 < len {
                let next = self.bytes[self.pos + 1];
                if next == b'/' {
                    self.pos += 2;
                    while self.pos < len && self.bytes[self.pos] != b'\n' {
                        self.pos += 1;
                    }
                } else if next == b'*' {
                    self.pos += 2;
                    while self.pos + 1 < len
                        && !(self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/')
                    {
                        if self.bytes[self.pos] == b'\n' {
                            saw_newline = true;
                        }
                        self.pos += 1;
                    }
                    self.pos = (self.pos + 2).min(len);
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        saw_newline
    }

    fn next_token(&mut self) -> Tok {
        self.next_token_with_regex(true)
    }

    fn next_token_no_regex(&mut self) -> Tok {
        self.next_token_with_regex(false)
    }

    fn next_token_with_regex(&mut self, allow_regex_scan: bool) -> Tok {
        let line_before = self.skip_trivia();
        let len = self.bytes.len();
        if self.pos >= len {
            return Tok {
                kind: TokKind::Eof,
                start: len,
                end: len,
                line_before,
                template_closed: true,
            };
        }
        let start = self.pos;
        let b = self.bytes[self.pos];

        // String literal
        if b == b'\'' || b == b'"' {
            self.scan_quoted(b);
            self.allows_regex = false;
            return Tok {
                kind: TokKind::String,
                start,
                end: self.pos,
                line_before,
                template_closed: true,
            };
        }

        // Template literal head or complete template
        if b == b'`' {
            let closed = self.scan_template_chunk(true);
            self.allows_regex = !closed;
            return Tok {
                kind: TokKind::TemplateHead,
                start,
                end: self.pos,
                line_before,
                template_closed: closed,
            };
        }

        // Numeric literal
        if b.is_ascii_digit()
            || (b == b'.' && self.pos + 1 < len && self.bytes[self.pos + 1].is_ascii_digit())
        {
            self.scan_number();
            self.allows_regex = false;
            return Tok {
                kind: TokKind::Number,
                start,
                end: self.pos,
                line_before,
                template_closed: true,
            };
        }

        // Regex literal
        if allow_regex_scan
            && self.allows_regex
            && b == b'/'
            && self.pos + 1 < len
            && self.bytes[self.pos + 1] != b'/'
            && self.bytes[self.pos + 1] != b'*'
        {
            if self.try_scan_regex() {
                self.allows_regex = false;
                return Tok {
                    kind: TokKind::Regex,
                    start,
                    end: self.pos,
                    line_before,
                    template_closed: true,
                };
            }
            self.pos = start;
        }

        // Identifier / keyword / #private
        if Self::is_ident_start(b) {
            if b == b'#' {
                self.pos += 1;
            }
            while self.pos < len && Self::is_ident_continue(self.bytes[self.pos]) {
                self.pos += 1;
            }
            let text = &self.src[start..self.pos];
            self.allows_regex = matches!(
                text,
                "return"
                    | "throw"
                    | "case"
                    | "default"
                    | "typeof"
                    | "void"
                    | "delete"
                    | "await"
                    | "yield"
                    | "in"
                    | "instanceof"
                    | "of"
                    | "else"
                    | "do"
                    | "new"
                    | "extends"
            );
            return Tok {
                kind: TokKind::Ident,
                start,
                end: self.pos,
                line_before,
                template_closed: true,
            };
        }

        // Punctuators
        let rest = &self.src[self.pos..];
        const MULTI: &[&str] = &[
            ">>>=", "===", "!==", ">>>", "<<=", ">>=", "**=", "&&=", "||=", "??=", "...",
            "=>", "==", "!=", "<=", ">=", "<<", ">>", "**", "++", "--", "&&", "||", "??",
            "?.", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
        ];
        let p_len = MULTI
            .iter()
            .find(|p| rest.starts_with(*p))
            .map_or(1, |p| p.len());
        self.pos += p_len;
        let punct = &self.src[start..self.pos];
        self.allows_regex = matches!(
            punct,
            "(" | "["
                | "{"
                | ","
                | ";"
                | ":"
                | "?"
                | "!"
                | "~"
                | "="
                | "+="
                | "-="
                | "*="
                | "/="
                | "%="
                | "<<="
                | ">>="
                | ">>>="
                | "&="
                | "|="
                | "^="
                | "**="
                | "&&="
                | "||="
                | "??="
                | "+"
                | "-"
                | "*"
                | "/"
                | "%"
                | "**"
                | "&"
                | "|"
                | "^"
                | "<"
                | ">"
                | "<="
                | ">="
                | "=="
                | "!="
                | "==="
                | "!=="
                | "&&"
                | "||"
                | "??"
                | "=>"
                | "..."
        );
        Tok {
            kind: TokKind::Punct,
            start,
            end: self.pos,
            line_before,
            template_closed: true,
        }
    }

    fn peek(&self) -> Tok {
        let mut copy = *self;
        copy.next_token()
    }

    fn scan_quoted(&mut self, quote: u8) {
        self.pos += 1;
        let len = self.bytes.len();
        while self.pos < len {
            let b = self.bytes[self.pos];
            if b == b'\\' && self.pos + 1 < len {
                self.pos += 2;
            } else if b == quote {
                self.pos += 1;
                break;
            } else if b == b'\n' {
                break;
            } else {
                self.pos += 1;
            }
        }
    }

    /// Scans template literal characters starting at `self.pos` until closing `` ` `` or `${`.
    /// When `skip_open` is `true`, advances past the initial opening `` ` `` first.
    /// Returns `true` if closed by `` ` ``, `false` if interrupted by `${`.
    fn scan_template_chunk(&mut self, skip_open: bool) -> bool {
        if skip_open {
            self.pos += 1;
        }
        let len = self.bytes.len();
        while self.pos < len {
            let b = self.bytes[self.pos];
            if b == b'\\' && self.pos + 1 < len {
                self.pos += 2;
            } else if b == b'`' {
                self.pos += 1;
                return true;
            } else if b == b'$' && self.pos + 1 < len && self.bytes[self.pos + 1] == b'{' {
                self.pos += 2;
                return false;
            } else {
                self.pos += 1;
            }
        }
        true
    }

    fn scan_number(&mut self) {
        let len = self.bytes.len();
        if self.pos + 1 < len
            && self.bytes[self.pos] == b'0'
            && matches!(self.bytes[self.pos + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
        {
            self.pos += 2;
            while self.pos < len
                && (self.bytes[self.pos].is_ascii_hexdigit() || self.bytes[self.pos] == b'_')
            {
                self.pos += 1;
            }
            if self.pos < len && self.bytes[self.pos] == b'n' {
                self.pos += 1;
            }
            return;
        }
        while self.pos < len
            && (self.bytes[self.pos].is_ascii_digit() || self.bytes[self.pos] == b'_')
        {
            self.pos += 1;
        }
        if self.pos < len
            && self.bytes[self.pos] == b'.'
            && !(self.pos + 1 < len && self.bytes[self.pos + 1] == b'.')
        {
            self.pos += 1;
            while self.pos < len
                && (self.bytes[self.pos].is_ascii_digit() || self.bytes[self.pos] == b'_')
            {
                self.pos += 1;
            }
        }
        if self.pos < len && matches!(self.bytes[self.pos], b'e' | b'E') {
            self.pos += 1;
            if self.pos < len && matches!(self.bytes[self.pos], b'+' | b'-') {
                self.pos += 1;
            }
            while self.pos < len
                && (self.bytes[self.pos].is_ascii_digit() || self.bytes[self.pos] == b'_')
            {
                self.pos += 1;
            }
        }
        if self.pos < len && self.bytes[self.pos] == b'n' {
            self.pos += 1;
        }
    }

    fn try_scan_regex(&mut self) -> bool {
        self.pos += 1;
        let len = self.bytes.len();
        let mut in_class = false;
        while self.pos < len {
            let b = self.bytes[self.pos];
            if b == b'\\' && self.pos + 1 < len && self.bytes[self.pos + 1] != b'\n' {
                self.pos += 2;
            } else if b == b'[' {
                in_class = true;
                self.pos += 1;
            } else if b == b']' && in_class {
                in_class = false;
                self.pos += 1;
            } else if b == b'/' && !in_class {
                self.pos += 1;
                while self.pos < len && self.bytes[self.pos].is_ascii_alphabetic() {
                    self.pos += 1;
                }
                return true;
            } else if b == b'\n' || b == b'\r' {
                return false;
            } else {
                self.pos += 1;
            }
        }
        false
    }
}

/// Checks whether balanced `<...>` at `cur` looks like TS generic type arguments/parameters.
/// If `for_arrow_tsx` is true, disambiguates TSX generics (`<T,>` or `<T extends U>`).
fn scan_balanced_angle_brackets(cur: Cursor<'_>, for_arrow_tsx: bool) -> Option<usize> {
    let mut c = cur;
    let open = c.next_token_no_regex();
    if open.text(c.src) != "<" {
        return None;
    }
    let mut depth_angle = 1i32;
    let mut depth_paren = 0i32;
    let mut depth_brace = 0i32;
    let mut depth_brack = 0i32;
    let mut saw_tsx_hint = false;

    loop {
        let tok = c.next_token_no_regex();
        if tok.kind == TokKind::Eof {
            return None;
        }
        let text = tok.text(c.src);
        let at_top = depth_angle == 1 && depth_paren == 0 && depth_brace == 0 && depth_brack == 0;
        match text {
            "(" => depth_paren += 1,
            ")" => {
                if depth_paren == 0 {
                    return None;
                }
                depth_paren -= 1;
            }
            "{" => depth_brace += 1,
            "}" => {
                if depth_brace == 0 {
                    return None;
                }
                depth_brace -= 1;
            }
            "[" => depth_brack += 1,
            "]" => {
                if depth_brack == 0 {
                    return None;
                }
                depth_brack -= 1;
            }
            "<" | "<<" if depth_paren == 0 && depth_brace == 0 && depth_brack == 0 => {
                depth_angle += if text == "<<" { 2 } else { 1 };
            }
            ">" | ">>" | ">>>"
                if depth_paren == 0 && depth_brace == 0 && depth_brack == 0 =>
            {
                let count = text.len() as i32;
                if count >= depth_angle {
                    // Only consume the exact number of `>` closing this `<...>`
                    let end = tok.start + depth_angle as usize;
                    if for_arrow_tsx && !saw_tsx_hint {
                        return None;
                    }
                    return Some(end);
                }
                depth_angle -= count;
            }
            ";" if depth_brace == 0 && depth_paren == 0 => return None,
            "&&" | "||" | "==" | "===" | "!=" | "!==" | "+=" | "-=" | "*=" | "/="
                if depth_brace == 0 && depth_paren == 0 && depth_brack == 0 =>
            {
                return None;
            }
            "," | "=" | "extends" | "const" if at_top => {
                saw_tsx_hint = true;
            }
            _ => {}
        }
        if tok.kind == TokKind::TemplateHead && !tok.template_closed {
            // Skip nested `${ ... }` conservatively by failing generic lookahead
            return None;
        }
    }
}

fn is_keyword_type_or_stmt_starter(word: &str) -> bool {
    matches!(
        word,
        "import"
            | "export"
            | "const"
            | "let"
            | "var"
            | "function"
            | "class"
            | "interface"
            | "type"
            | "enum"
            | "namespace"
            | "declare"
            | "abstract"
            | "return"
            | "if"
            | "else"
            | "for"
            | "while"
            | "do"
            | "switch"
            | "case"
            | "default"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "break"
            | "continue"
            | "debugger"
            | "with"
            | "async"
    )
}

/// Scans past a TypeScript type annotation expression starting after `:`, `as`, or `satisfies`.
/// Returns `Some(end_byte_pos)` of the last token belonging to the type expression.
fn scan_type_end(src: &str, start_pos: usize, stop_at_arrow: bool, stop_at_in_of: bool) -> usize {
    let mut cur = Cursor::new(src, start_pos, false);
    let mut depth_paren = 0i32;
    let mut depth_brace = 0i32;
    let mut depth_brack = 0i32;
    let mut depth_angle = 0i32;
    let mut last_end = start_pos;
    let mut expect_continuation = true;

    loop {
        let tok = cur.peek();
        if tok.kind == TokKind::Eof {
            break;
        }
        let text = tok.text(src);
        let at_top = depth_paren == 0 && depth_brace == 0 && depth_brack == 0 && depth_angle == 0;

        if at_top {
            if tok.line_before && !expect_continuation && !matches!(text, "|" | "&" | "extends" | "?" | "." | "[" | "<") {
                break;
            }
            match text {
                ";" | "," | ")" | "]" | "}" | "=" => break,
                "{" if !expect_continuation => break,
                "in" | "of" if stop_at_in_of && !expect_continuation => break,
                "as" | "satisfies" if !expect_continuation => break,
                "==" | "===" | "!=" | "!==" | "+=" | "-=" | "&&" | "||" | "??"
                | "+" | "-" | "*" | "/" => break,
                _ => {}
            }
        }

        cur.next_token_no_regex();

        if tok.kind == TokKind::TemplateHead && !tok.template_closed {
            // Skip template interpolation
            let mut inner_brace = 1i32;
            while inner_brace > 0 {
                let it = cur.next_token();
                if it.kind == TokKind::Eof {
                    break;
                }
                match it.text(src) {
                    "{" => inner_brace += 1,
                    "}" => {
                        inner_brace -= 1;
                        if inner_brace == 0 {
                            cur.scan_template_chunk(false);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            last_end = cur.pos;
            expect_continuation = false;
            continue;
        }

        match text {
            "(" => {
                depth_paren += 1;
                expect_continuation = true;
            }
            ")" => {
                depth_paren = (depth_paren - 1).max(0);
                expect_continuation = false;
            }
            "{" => {
                depth_brace += 1;
                expect_continuation = true;
            }
            "}" => {
                depth_brace = (depth_brace - 1).max(0);
                expect_continuation = false;
            }
            "[" => {
                depth_brack += 1;
                expect_continuation = true;
            }
            "]" => {
                depth_brack = (depth_brack - 1).max(0);
                expect_continuation = false;
            }
            "<" => {
                depth_angle += 1;
                expect_continuation = true;
            }
            "<<" => {
                depth_angle += 2;
                expect_continuation = true;
            }
            ">" | ">>" | ">>>" => {
                if depth_paren == 0 && depth_brace == 0 && depth_brack == 0 {
                    let count = text.len() as i32;
                    if depth_angle > 0 {
                        let used = count.min(depth_angle);
                        depth_angle -= used;
                        last_end = tok.start + used as usize;
                        cur.pos = last_end;
                        expect_continuation = false;
                        continue;
                    }
                }
                expect_continuation = false;
            }
            "=>" => {
                if at_top && stop_at_arrow {
                    // If `expect_continuation` or inside function type `() => T`, Wait:
                    // Outside arrow parameter return type (e.g. `(a): (b) => c => ...`),
                    // `(b) => c` IS part of the return type unless stop_at_arrow sees `{`!
                    // Actually in `(a): RetType => body`, if `RetType` is a function type `(x) => y`,
                    // the final `=>` is the body arrow; however checking whether there's another `=>`
                    // cleanly handles `() => {}`: we only break on `=>` if NOT preceded by `)` of a fn type,
                    // OR simply let caller resolve `=>` ambiguity with `{` / parens!
                    // For `(a): RetType => body`, `( ... ) => y => body`: break at `=>` when `!in_fn_type`!
                    break;
                }
                expect_continuation = true;
            }
            "|" | "&" | "." | "?." | ":" | "?" | "extends" | "infer" | "keyof" | "typeof"
            | "readonly" | "unique" | "is" | "asserts" | "new" | "import" | "..." => {
                expect_continuation = true;
            }
            _ => {
                expect_continuation = false;
            }
        }
        last_end = tok.end;
    }

    last_end
}

/// Checks if a return type annotation `: Type` at `colon_pos` leads cleanly to `=>`
/// (or `{` when `allow_brace` is true).
fn scan_return_type(src: &str, colon_pos: usize, allow_brace: bool) -> Option<usize> {
    let try_cur = Cursor::new(src, colon_pos + 1, false);
    if try_cur.peek().kind == TokKind::Eof {
        return None;
    }
    let end = scan_type_end(src, colon_pos + 1, true, false);
    let mut after = Cursor::new(src, end, false);
    let next = after.next_token_no_regex();
    let ns = next.text(src);
    if ns == "=>" || (allow_brace && ns == "{") {
        Some(end)
    } else {
        None
    }
}

/// Returns `true` if `(` at `cur` contains typed TS parameter markers (`x: T`, `x?: T`)
/// before `{` (used for shorthand object/class methods without an explicit return type).
fn looks_like_typed_param_list(src: &str, mut cur: Cursor<'_>) -> bool {
    if cur.next_token().text(src) != "(" {
        return false;
    }
    let mut depth = 1i32;
    let mut expect_param_colon = false;
    while depth > 0 {
        let t = cur.next_token();
        if t.kind == TokKind::Eof {
            return false;
        }
        let s = t.text(src);
        match s {
            "(" | "[" | "{" => {
                if depth == 1 && matches!(s, "[" | "{") {
                    expect_param_colon = false;
                }
                depth += 1;
            }
            ")" | "]" | "}" => {
                depth -= 1;
                if depth == 1 && matches!(s, "]" | "}") {
                    expect_param_colon = true;
                }
            }
            "," if depth == 1 => expect_param_colon = false,
            "?" if depth == 1 && expect_param_colon => {
                let p = cur.peek().text(src);
                if matches!(p, ":" | "," | "=" | ")") {
                    return true;
                }
                expect_param_colon = false;
            }
            ":" if depth == 1 && expect_param_colon => return true,
            _ if depth == 1 && t.kind == TokKind::Ident && !expect_param_colon => {
                expect_param_colon = true;
            }
            _ => {}
        }
    }
    false
}

/// Evaluates simple constant integer expressions inside `enum` declarations.
fn eval_const_enum_int(src: &str, members: &HashMap<String, i64>) -> Option<i64> {
    let trimmed = src.trim();
    if let Ok(v) = trimmed.parse::<i64>() {
        return Some(v);
    }
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        return i64::from_str_radix(&hex.replace('_', ""), 16).ok();
    }
    if let Some(bin) = trimmed.strip_prefix("0b").or_else(|| trimmed.strip_prefix("0B")) {
        return i64::from_str_radix(&bin.replace('_', ""), 2).ok();
    }
    if let Some(neg) = trimmed.strip_prefix('-') {
        return eval_const_enum_int(neg, members).map(|v| -v);
    }
    if let Some((lhs, rhs)) = trimmed.split_once("<<") {
        let l = eval_const_enum_int(lhs, members)?;
        let r = eval_const_enum_int(rhs, members)?;
        return l.checked_shl(r as u32);
    }
    if let Some((lhs, rhs)) = trimmed.split_once(">>") {
        let l = eval_const_enum_int(lhs, members)?;
        let r = eval_const_enum_int(rhs, members)?;
        return l.checked_shr(r as u32);
    }
    if let Some((lhs, rhs)) = trimmed.split_once('|') {
        return Some(eval_const_enum_int(lhs, members)? | eval_const_enum_int(rhs, members)?);
    }
    if let Some((lhs, rhs)) = trimmed.split_once('+') {
        return eval_const_enum_int(lhs, members)?.checked_add(eval_const_enum_int(rhs, members)?);
    }
    members.get(trimmed).copied()
}

struct Transpiler<'a> {
    src: &'a str,
    bytes: &'a [u8],
    opts: TranspileOptions,
    flushed: usize,
    out: String,
    used_jsx: bool,
}

impl<'a> Transpiler<'a> {
    fn new(src: &'a str, opts: TranspileOptions) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            opts,
            flushed: 0,
            out: String::with_capacity(src.len()),
            used_jsx: false,
        }
    }

    fn require_transform(&self, what: &str) -> Result<(), String> {
        if self.opts.mode == StripMode::Strip {
            Err(format!("TypeScript {what} is not supported in strip-only mode"))
        } else {
            Ok(())
        }
    }

    /// Emits `flushed..target` verbatim, updating `flushed`.
    fn keep_to(&mut self, target: usize) {
        let target = target.min(self.bytes.len());
        if target > self.flushed {
            self.out.push_str(&self.src[self.flushed..target]);
            self.flushed = target;
        }
    }

    /// Emits spaces/newlines across `flushed..target` (preserving newlines for line numbers).
    fn blank_to(&mut self, target: usize) {
        let target = target.min(self.bytes.len());
        if target > self.flushed {
            for &b in &self.bytes[self.flushed..target] {
                if b == b'\n' {
                    self.out.push('\n');
                } else {
                    self.out.push(' ');
                }
            }
            self.flushed = target;
        }
    }

    /// Skips trivia up to the next token while preserving trivia verbatim.
    fn skip_and_keep_trivia(&mut self, cur: &mut Cursor<'a>) {
        let _ = cur.skip_trivia();
        self.keep_to(cur.pos);
    }

    fn run(&mut self) -> Result<(), String> {
        let mut cur = Cursor::new(self.src, 0, true);
        self.transform_block(&mut cur, None, None)?;
        self.keep_to(self.bytes.len());
        Ok(())
    }

    fn finish(mut self) -> String {
        if self.used_jsx {
            self.out.push_str(
                "\nfunction __eno_frag(props){return props&&\"children\"in props?props.children:null;}\
                 \nfunction __eno_h(type,props,...children){\
                 \n  if(typeof React!==\"undefined\"&&React&&typeof React.createElement===\"function\"){\
                 \n    var t=type===__eno_frag&&React.Fragment?React.Fragment:type;\
                 \n    return React.createElement(t,props,...children);\
                 \n  }\
                 \n  if(type===__eno_frag)return children.length<=1?(children[0]??null):children;\
                 \n  var p=props?{...props}:{};\
                 \n  if(children.length===1)p.children=children[0];else if(children.length>1)p.children=children;\
                 \n  if(typeof type===\"function\")return type(p);\
                 \n  return {$$typeof:Symbol.for(\"react.element\"),type,key:props&&props.key!=null?String(props.key):null,ref:props?props.ref??null:null,props:p};\
                 \n}\n",
            );
        }
        self.out
    }

    /// Transforms statements/expressions until `stop_delim` (`Some("}")` or `None` for EOF),
    /// optionally rewriting exported namespace bindings if `ns_name` is `Some(...)`.
    fn transform_block(
        &mut self,
        cur: &mut Cursor<'a>,
        stop_delim: Option<&str>,
        ns_name: Option<&str>,
    ) -> Result<(), String> {
        let mut at_stmt_start = true;
        loop {
            self.skip_and_keep_trivia(cur);
            if let Some(delim) = stop_delim {
                let p = cur.peek();
                if p.kind == TokKind::Eof || p.text(self.src) == delim {
                    return Ok(());
                }
            } else if cur.peek().kind == TokKind::Eof {
                return Ok(());
            }

            let tok = cur.peek();
            let text = tok.text(self.src);

            // Statement-level TS constructs
            if at_stmt_start {
                if text == "import" && self.try_handle_import(cur)? {
                    at_stmt_start = true;
                    continue;
                }
                if text == "export" && self.try_handle_export(cur, ns_name)? {
                    at_stmt_start = true;
                    continue;
                }
                if text == "declare" && self.try_handle_declare(cur)? {
                    at_stmt_start = true;
                    continue;
                }
                if text == "interface" && self.try_handle_interface(cur)? {
                    at_stmt_start = true;
                    continue;
                }
                if text == "type" && self.try_handle_type_alias(cur)? {
                    at_stmt_start = true;
                    continue;
                }
                if text == "abstract" && self.try_handle_abstract_class(cur, None)? {
                    at_stmt_start = true;
                    continue;
                }
                if text == "const" && self.peek_after(cur, 1).is_some_and(|t| t.text(self.src) == "enum") {
                    cur.next_token();
                    self.handle_enum(cur, tok.start, None)?;
                    at_stmt_start = true;
                    continue;
                }
                if text == "enum" && self.peek_after(cur, 1).is_some_and(|t| t.kind == TokKind::Ident) {
                    self.handle_enum(cur, tok.start, None)?;
                    at_stmt_start = true;
                    continue;
                }
                if matches!(text, "namespace" | "module") && self.try_handle_namespace(cur, tok.start, false, ns_name)? {
                    at_stmt_start = true;
                    continue;
                }
            }

            // Declaration / expression / token handling
            self.transform_step(cur, &mut at_stmt_start)?;
        }
    }

    fn peek_after(&self, cur: &Cursor<'a>, n: usize) -> Option<Tok> {
        let mut copy = *cur;
        let mut tok = copy.next_token();
        for _ in 0..n {
            tok = copy.next_token();
        }
        if tok.kind == TokKind::Eof {
            None
        } else {
            Some(tok)
        }
    }

    fn skip_balanced_braces_cursor(&self, cur: &mut Cursor<'a>) {
        let mut depth = 0i32;
        loop {
            let t = cur.next_token();
            if t.kind == TokKind::Eof {
                break;
            }
            if t.kind == TokKind::TemplateHead && !t.template_closed {
                self.skip_template_cursor(cur);
                continue;
            }
            match t.text(self.src) {
                "{" => depth += 1,
                "}" => {
                    depth -= 1;
                    if depth <= 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
    }

    fn skip_template_cursor(&self, cur: &mut Cursor<'a>) {
        loop {
            let mut brace = 1i32;
            while brace > 0 {
                let t = cur.next_token();
                if t.kind == TokKind::Eof {
                    return;
                }
                if t.kind == TokKind::TemplateHead && !t.template_closed {
                    self.skip_template_cursor(cur);
                    continue;
                }
                match t.text(self.src) {
                    "{" => brace += 1,
                    "}" => {
                        brace -= 1;
                        if brace == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if cur.scan_template_chunk(false) {
                return;
            }
        }
    }

    fn blank_optional_semicolon(&mut self, cur: &mut Cursor<'a>) {
        let p = cur.peek();
        if p.text(self.src) == ";" {
            cur.next_token();
            self.blank_to(cur.pos);
        }
    }

    fn try_handle_import(&mut self, cur: &mut Cursor<'a>) -> Result<bool, String> {
        let mut look = *cur;
        let kw = look.next_token(); // import
        let t1 = look.next_token();
        let t1_str = t1.text(self.src);

        // `import.meta` or `import(...)` -> dynamic import expression, not statement
        if matches!(t1_str, "." | "(") {
            return Ok(false);
        }

        // `import type ...` (unless `import type from "..."` or `import type, ...` or `import type = ...`)
        if t1_str == "type" {
            let t2 = look.next_token();
            let t2_str = t2.text(self.src);
            if matches!(t2_str, "{" | "*")
                || (t2.kind == TokKind::Ident && t2_str != "from" && matches!(look.peek().text(self.src), "from" | "="))
            {
                self.skip_to_import_end(&mut look);
                *cur = look;
                self.blank_to(cur.pos);
                return Ok(true);
            }
        }

        // `import Foo = require("...")` or `import Foo = A.B`
        if t1.kind == TokKind::Ident && look.peek().text(self.src) == "=" {
            self.require_transform("import = syntax")?;
            cur.next_token(); // import
            self.blank_to(cur.pos);
            self.out.push_str("const ");
            let id = cur.next_token();
            self.keep_to(id.end);
            let _eq = cur.next_token();
            self.keep_to(cur.pos);
            // Transform RHS until `;` or newline
            let mut dummy_start = false;
            loop {
                self.skip_and_keep_trivia(cur);
                let nxt = cur.peek();
                if nxt.kind == TokKind::Eof || nxt.text(self.src) == ";" || nxt.line_before {
                    break;
                }
                self.transform_step(cur, &mut dummy_start)?;
            }
            return Ok(true);
        }

        // `import Default?, { a, type b } from "mod"`
        let mut has_brace = false;
        let mut brace_scan = *cur;
        brace_scan.next_token(); // import
        loop {
            let nt = brace_scan.next_token();
            if nt.kind == TokKind::Eof || matches!(nt.text(self.src), ";" | "from") || nt.kind == TokKind::String {
                break;
            }
            if nt.text(self.src) == "{" {
                has_brace = true;
                break;
            }
        }
        if !has_brace {
            return Ok(false);
        }

        // Check if named import specifiers contain `type`
        let mut check_cur = *cur;
        check_cur.next_token(); // import
        let mut has_default_or_ns = false;
        while check_cur.peek().text(self.src) != "{" && check_cur.peek().kind != TokKind::Eof {
            let t = check_cur.next_token();
            if t.kind == TokKind::Ident && t.text(self.src) != "type" {
                has_default_or_ns = true;
            }
        }
        let brace_open = check_cur.next_token(); // {
        let (kept_items, had_type_spec) = self.scan_named_specifier_list(&mut check_cur);
        if !had_type_spec {
            return Ok(false);
        }

        if kept_items.is_empty() && !has_default_or_ns {
            self.skip_to_import_end(&mut check_cur);
            *cur = check_cur;
            self.blank_to(cur.pos);
            return Ok(true);
        }

        // Rewrite `{ ... }` (and strip preceding comma if default + empty `{ type A }`)
        if kept_items.is_empty() && has_default_or_ns {
            // Strip `, { type A }`
            let mut comma_pos = brace_open.start;
            while comma_pos > kw.end && self.bytes[comma_pos - 1].is_ascii_whitespace() {
                comma_pos -= 1;
            }
            if comma_pos > kw.end && self.bytes[comma_pos - 1] == b',' {
                comma_pos -= 1;
            }
            self.keep_to(comma_pos);
            *cur = check_cur;
            self.blank_to(cur.pos);
        } else {
            self.keep_to(brace_open.end);
            self.out.push(' ');
            self.out.push_str(&kept_items.join(", "));
            self.out.push_str(" }");
            *cur = check_cur;
            self.blank_to(cur.pos);
        }
        Ok(true)
    }

    /// Scans named `{ a, type b, c as d }` specifiers after `{`, returning non-type items
    /// and whether any `type` specifier was removed.
    fn scan_named_specifier_list(&self, scan: &mut Cursor<'a>) -> (Vec<&'a str>, bool) {
        let mut kept_items = Vec::new();
        let mut had_type = false;
        loop {
            let t = scan.peek();
            if t.kind == TokKind::Eof || t.text(self.src) == "}" {
                if t.text(self.src) == "}" {
                    scan.next_token();
                }
                break;
            }
            let item_start = t.start;
            let first = scan.next_token();
            let is_type = first.text(self.src) == "type"
                && scan.peek().kind == TokKind::Ident
                && scan.peek().text(self.src) != "as";
            if is_type {
                had_type = true;
            }
            let mut item_end = first.end;
            while scan.peek().kind != TokKind::Eof && !matches!(scan.peek().text(self.src), "," | "}") {
                item_end = scan.next_token().end;
            }
            if !is_type && item_end > item_start {
                kept_items.push(&self.src[item_start..item_end]);
            }
            if scan.peek().text(self.src) == "," {
                scan.next_token();
            }
        }
        (kept_items, had_type)
    }

    fn skip_to_import_end(&self, cur: &mut Cursor<'a>) {
        loop {
            let t = cur.next_token();
            if t.kind == TokKind::Eof {
                break;
            }
            if t.text(self.src) == ";" {
                break;
            }
            if t.kind == TokKind::String && cur.peek().text(self.src) != ";" {
                break;
            }
            if t.kind == TokKind::String && cur.peek().text(self.src) == ";" {
                cur.next_token();
                break;
            }
        }
    }

    fn try_handle_export(
        &mut self,
        cur: &mut Cursor<'a>,
        ns_name: Option<&str>,
    ) -> Result<bool, String> {
        let mut look = *cur;
        let exp_tok = look.next_token(); // export
        let next = look.peek();
        let next_str = next.text(self.src);

        // Inside `namespace Ns { export ... }`: unwrap `export` and attach to `Ns`
        if let Some(ns) = ns_name {
            return self.handle_namespace_export(cur, exp_tok, &look, ns);
        }

        // `export = expr;`
        if next_str == "=" {
            self.require_transform("export = syntax")?;
            look.next_token(); // =
            *cur = look;
            self.blank_to(cur.pos);
            self.out.push_str("module.exports = ");
            return Ok(true);
        }

        // `export as namespace Foo;`
        if next_str == "as" && self.peek_after(&look, 1).is_some_and(|t| t.text(self.src) == "namespace") {
            while look.peek().kind != TokKind::Eof && look.peek().text(self.src) != ";" && !look.peek().line_before {
                look.next_token();
            }
            if look.peek().text(self.src) == ";" {
                look.next_token();
            }
            *cur = look;
            self.blank_to(cur.pos);
            return Ok(true);
        }

        // `export declare ...` / `export interface ...`
        if next_str == "declare" {
            self.try_handle_declare(&mut look)?;
            *cur = look;
            self.blank_to(cur.pos);
            return Ok(true);
        }
        if next_str == "interface" {
            let mut try_l = look;
            if self.is_interface_decl(&mut try_l) {
                try_l.next_token(); // interface
                try_l.next_token(); // Name
                while try_l.peek().kind != TokKind::Eof && try_l.peek().text(self.src) != "{" {
                    try_l.next_token();
                }
                self.skip_balanced_braces_cursor(&mut try_l);
                *cur = try_l;
                self.blank_to(cur.pos);
                return Ok(true);
            }
        }
        if next_str == "default" {
            let after_def = self.peek_after(&look, 1);
            if after_def.is_some_and(|t| t.text(self.src) == "interface") {
                look.next_token(); // default
                let mut try_l = look;
                if self.is_interface_decl(&mut try_l) {
                    try_l.next_token();
                    try_l.next_token();
                    while try_l.peek().kind != TokKind::Eof && try_l.peek().text(self.src) != "{" {
                        try_l.next_token();
                    }
                    self.skip_balanced_braces_cursor(&mut try_l);
                    *cur = try_l;
                    self.blank_to(cur.pos);
                    return Ok(true);
                }
            }
            if after_def.is_some_and(|t| t.text(self.src) == "abstract") {
                look.next_token(); // default
                let abs = look.peek();
                self.keep_to(abs.start);
                *cur = look;
                self.try_handle_abstract_class(cur, None)?;
                return Ok(true);
            }
            return Ok(false);
        }

        if next_str == "abstract" {
            let mut try_l = look;
            let abs = try_l.next_token();
            if try_l.peek().text(self.src) == "class" {
                self.keep_to(abs.start);
                self.blank_to(abs.end);
                *cur = try_l;
                return Ok(false);
            }
        }

        if next_str == "type" {
            let t2 = self.peek_after(&look, 1);
            if t2.is_some_and(|t| matches!(t.text(self.src), "{" | "*")) {
                look.next_token(); // type
                if look.peek().text(self.src) == "{" {
                    self.skip_balanced_braces_cursor(&mut look);
                } else {
                    // `export type * [as ns]`
                    look.next_token();
                    if look.peek().text(self.src) == "as" {
                        look.next_token();
                        look.next_token();
                    }
                }
                if look.peek().text(self.src) == "from" {
                    look.next_token();
                    look.next_token();
                }
                if look.peek().text(self.src) == ";" {
                    look.next_token();
                }
                *cur = look;
                self.blank_to(cur.pos);
                return Ok(true);
            }
            if t2.is_some_and(|t| t.kind == TokKind::Ident) {
                let mut try_l = look;
                if self.try_handle_type_alias(&mut try_l)? {
                    *cur = try_l;
                    self.blank_to(cur.pos);
                    return Ok(true);
                }
            }
        }

        if next_str == "enum"
            || (next_str == "const" && self.peek_after(&look, 1).is_some_and(|t| t.text(self.src) == "enum"))
        {
            if next_str == "const" {
                look.next_token();
            }
            self.handle_enum(&mut look, exp_tok.start, Some("export "))?;
            *cur = look;
            return Ok(true);
        }

        if matches!(next_str, "namespace" | "module")
            && self.try_handle_namespace(&mut look, exp_tok.start, true, None)?
        {
            *cur = look;
            return Ok(true);
        }

        // `export { a, type b, c as d } [from "..."];`
        if next_str == "{" {
            let brace_open = look.next_token();
            let (kept_items, had_type) = self.scan_named_specifier_list(&mut look);
            if !had_type {
                return Ok(false);
            }
            if kept_items.is_empty() {
                if look.peek().text(self.src) == "from" {
                    look.next_token();
                    look.next_token();
                }
                if look.peek().text(self.src) == ";" {
                    look.next_token();
                }
                *cur = look;
                self.blank_to(cur.pos);
                return Ok(true);
            }
            self.keep_to(brace_open.end);
            self.out.push(' ');
            self.out.push_str(&kept_items.join(", "));
            self.out.push_str(" }");
            *cur = look;
            self.blank_to(cur.pos);
            return Ok(true);
        }

        // Check `export function overload(...): T;` -> strip entire export overload
        if next_str == "function"
            || (next_str == "async" && self.peek_after(&look, 1).is_some_and(|t| t.text(self.src) == "function"))
        {
            if let Some(after) = self.is_function_overload(&look) {
                let mut end = after;
                if Cursor::new(self.src, end, false).peek().text(self.src) == ";" {
                    end = Cursor::new(self.src, end, false).next_token().end;
                }
                *cur = Cursor::new(self.src, end, true);
                self.blank_to(cur.pos);
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn handle_namespace_export(
        &mut self,
        cur: &mut Cursor<'a>,
        exp_tok: Tok,
        look: &Cursor<'a>,
        ns: &str,
    ) -> Result<bool, String> {
        let mut l = *look;
        let kw = l.peek();
        let kw_s = kw.text(self.src);
        if kw_s == "declare" {
            self.try_handle_declare(&mut l)?;
            *cur = l;
            self.blank_to(cur.pos);
            return Ok(true);
        }
        if kw_s == "interface" && self.is_interface_decl(&mut { l }) {
            self.blank_to(exp_tok.end);
            *cur = l;
            self.try_handle_interface(cur)?;
            return Ok(true);
        }
        if kw_s == "type" && self.try_handle_type_alias(&mut { l })? {
            self.blank_to(exp_tok.end);
            *cur = l;
            self.try_handle_type_alias(cur)?;
            return Ok(true);
        }
        if matches!(kw_s, "const" | "let" | "var") {
            let after_kw = self.peek_after(&l, 1).unwrap_or(kw);
            if kw_s == "const" && after_kw.text(self.src) == "enum" {
                l.next_token();
                self.handle_enum(&mut l, exp_tok.start, None)?;
                // Attach enum to namespace
                let mut ename_cur = Cursor::new(self.src, after_kw.end, false);
                let ename = ename_cur.next_token().text(self.src);
                self.out.push_str(&format!("{ns}.{ename} = {ename};"));
                *cur = l;
                return Ok(true);
            }
            // Strip `export`, then transform variable declaration cleanly so type annotations are erased
            self.blank_to(exp_tok.end);
            *cur = l;
            if after_kw.kind == TokKind::Ident {
                let name = after_kw.text(self.src).to_string();
                let mut at_start = true;
                self.transform_until_stmt_end(cur, &mut at_start)?;
                self.out.push_str(&format!(" {ns}.{name} = {name};"));
                return Ok(true);
            }
            return Ok(false);
        }
        if kw_s == "enum" {
            let ename = self.peek_after(&l, 1).map(|t| t.text(self.src).to_string()).unwrap_or_default();
            self.handle_enum(&mut l, exp_tok.start, None)?;
            if !ename.is_empty() {
                self.out.push_str(&format!(" {ns}.{ename} = {ename};"));
            }
            *cur = l;
            return Ok(true);
        }
        if matches!(kw_s, "namespace" | "module")
            && self.try_handle_namespace(&mut l, exp_tok.start, false, Some(ns))?
        {
            *cur = l;
            return Ok(true);
        }
        if matches!(kw_s, "function" | "class" | "abstract" | "async") {
            let mut scan = l;
            if kw_s == "abstract" || kw_s == "async" {
                scan.next_token();
            }
            let decl_kw = scan.next_token();
            if matches!(decl_kw.text(self.src), "function" | "class") {
                if scan.peek().text(self.src) == "*" {
                    scan.next_token();
                }
                let name = scan.peek().text(self.src).to_string();
                if kw_s == "function" || (kw_s == "async" && decl_kw.text(self.src) == "function") {
                    if let Some(end) = self.is_function_overload(&l) {
                        let mut c2 = Cursor::new(self.src, end, true);
                        if c2.peek().text(self.src) == ";" {
                            c2.next_token();
                        }
                        *cur = c2;
                        self.blank_to(cur.pos);
                        return Ok(true);
                    }
                }
                self.blank_to(exp_tok.end);
                *cur = l;
                let mut dummy = true;
                self.transform_step(cur, &mut dummy)?;
                if !name.is_empty() {
                    self.out.push_str(&format!(" {ns}.{name} = {name};"));
                }
                return Ok(true);
            }
        }
        self.blank_to(exp_tok.end);
        *cur = l;
        Ok(false)
    }

    fn transform_until_stmt_end(
        &mut self,
        cur: &mut Cursor<'a>,
        at_stmt_start: &mut bool,
    ) -> Result<(), String> {
        let mut first = true;
        loop {
            self.skip_and_keep_trivia(cur);
            let p = cur.peek();
            if p.kind == TokKind::Eof || p.text(self.src) == "}" {
                break;
            }
            if p.text(self.src) == ";" {
                cur.next_token();
                self.keep_to(cur.pos);
                break;
            }
            if !first && p.line_before && *at_stmt_start {
                break;
            }
            first = false;
            self.transform_step(cur, at_stmt_start)?;
        }
        Ok(())
    }

    fn try_handle_declare(&mut self, cur: &mut Cursor<'a>) -> Result<bool, String> {
        let mut look = *cur;
        let _decl = look.next_token();
        let next = look.peek();
        let n_str = next.text(self.src);
        if !matches!(
            n_str,
            "var"
                | "let"
                | "const"
                | "function"
                | "async"
                | "class"
                | "abstract"
                | "enum"
                | "namespace"
                | "module"
                | "global"
                | "type"
                | "interface"
        ) {
            return Ok(false);
        }
        // Check if block declaration (`namespace`, `module "..." {`, `global {`, `class`, `enum`, `interface`)
        if matches!(n_str, "namespace" | "module" | "global") {
            look.next_token(); // kw
            while look.peek().kind != TokKind::Eof && !matches!(look.peek().text(self.src), "{" | ";") {
                if look.peek().line_before && matches!(n_str, "module") {
                    // `declare module "foo";` ambient module declaration
                    *cur = look;
                    self.blank_to(cur.pos);
                    return Ok(true);
                }
                look.next_token();
            }
            if look.peek().text(self.src) == ";" {
                look.next_token();
            } else if look.peek().text(self.src) == "{" {
                self.skip_balanced_braces_cursor(&mut look);
            }
            *cur = look;
            self.blank_to(cur.pos);
            return Ok(true);
        }
        if matches!(n_str, "class" | "abstract" | "enum" | "interface") {
            while look.peek().kind != TokKind::Eof && look.peek().text(self.src) != "{" {
                look.next_token();
            }
            self.skip_balanced_braces_cursor(&mut look);
            *cur = look;
            self.blank_to(cur.pos);
            return Ok(true);
        }
        if n_str == "type" {
            self.try_handle_type_alias(&mut look)?;
            *cur = look;
            self.blank_to(cur.pos);
            return Ok(true);
        }
        // `declare var/let/const/function ...` -> skip up to `;` or ASI newline at depth 0
        look.next_token();
        let mut depth = 0i32;
        loop {
            let t = look.peek();
            if t.kind == TokKind::Eof {
                break;
            }
            if depth == 0 && (t.text(self.src) == ";" || t.line_before) {
                if t.text(self.src) == ";" {
                    look.next_token();
                }
                break;
            }
            look.next_token();
            match t.text(self.src) {
                "(" | "{" | "[" | "<" => depth += 1,
                ")" | "}" | "]" | ">" => depth = (depth - 1).max(0),
                _ => {}
            }
        }
        *cur = look;
        self.blank_to(cur.pos);
        Ok(true)
    }

    fn is_interface_decl(&self, cur: &mut Cursor<'a>) -> bool {
        let mut look = *cur;
        if look.next_token().text(self.src) != "interface" {
            return false;
        }
        let name = look.next_token();
        if name.kind != TokKind::Ident {
            return false;
        }
        matches!(look.peek().text(self.src), "<" | "extends" | "{")
    }

    fn try_handle_interface(&mut self, cur: &mut Cursor<'a>) -> Result<bool, String> {
        if !self.is_interface_decl(cur) {
            return Ok(false);
        }
        cur.next_token(); // interface
        cur.next_token(); // name
        while cur.peek().kind != TokKind::Eof && cur.peek().text(self.src) != "{" {
            cur.next_token();
        }
        self.skip_balanced_braces_cursor(cur);
        self.blank_to(cur.pos);
        Ok(true)
    }

    fn try_handle_type_alias(&mut self, cur: &mut Cursor<'a>) -> Result<bool, String> {
        let mut look = *cur;
        if look.next_token().text(self.src) != "type" {
            return Ok(false);
        }
        let name = look.next_token();
        if name.kind != TokKind::Ident || name.line_before {
            return Ok(false);
        }
        if look.peek().text(self.src) == "<" {
            if let Some(after_gen) = scan_balanced_angle_brackets(look, false) {
                look = Cursor::new(self.src, after_gen, false);
            } else {
                return Ok(false);
            }
        }
        if look.peek().text(self.src) != "=" {
            return Ok(false);
        }
        look.next_token(); // =
        let type_end = scan_type_end(self.src, look.pos, false, false);
        *cur = Cursor::new(self.src, type_end, true);
        self.blank_optional_semicolon(cur);
        self.blank_to(cur.pos);
        Ok(true)
    }

    fn try_handle_abstract_class(
        &mut self,
        cur: &mut Cursor<'a>,
        _outer: Option<&str>,
    ) -> Result<bool, String> {
        let mut look = *cur;
        let abs = look.next_token();
        if look.peek().text(self.src) != "class" {
            return Ok(false);
        }
        self.keep_to(abs.start);
        self.blank_to(abs.end);
        *cur = look;
        Ok(false)
    }

    fn handle_enum(
        &mut self,
        cur: &mut Cursor<'a>,
        stmt_start: usize,
        export_prefix: Option<&str>,
    ) -> Result<(), String> {
        self.require_transform("enum declaration")?;
        cur.next_token(); // enum
        let name_tok = cur.next_token();
        let name = name_tok.text(self.src);
        while cur.peek().kind != TokKind::Eof && cur.peek().text(self.src) != "{" {
            cur.next_token();
        }
        if cur.peek().text(self.src) != "{" {
            return Err("Malformed enum declaration".to_string());
        }
        cur.next_token(); // {

        let mut stmts = String::new();
        let mut known_nums: HashMap<String, i64> = HashMap::new();
        let mut next_auto: Option<i64> = Some(0);

        loop {
            let t = cur.peek();
            if t.kind == TokKind::Eof || t.text(self.src) == "}" {
                if t.text(self.src) == "}" {
                    cur.next_token();
                }
                break;
            }
            let key_tok = cur.next_token();
            let key_raw = key_tok.text(self.src);
            let key_name = if key_tok.kind == TokKind::String && key_raw.len() >= 2 {
                &key_raw[1..key_raw.len() - 1]
            } else {
                key_raw
            };
            let key_lit = serde_json::to_string(key_name).unwrap_or_else(|_| format!("\"{key_name}\""));

            let mut init_expr: Option<String> = None;
            if cur.peek().text(self.src) == "=" {
                cur.next_token(); // =
                let expr_start = cur.pos;
                let mut depth = 0i32;
                let mut expr_end = expr_start;
                loop {
                    let nt = cur.peek();
                    if nt.kind == TokKind::Eof {
                        break;
                    }
                    if depth == 0 && matches!(nt.text(self.src), "," | "}") {
                        break;
                    }
                    cur.next_token();
                    expr_end = cur.pos;
                    match nt.text(self.src) {
                        "(" | "[" | "{" => depth += 1,
                        ")" | "]" | "}" => depth = (depth - 1).max(0),
                        _ => {}
                    }
                }
                // Transpile enum member expression cleanly in case it has `as` or `<T>` casts
                let raw_expr = self.src[expr_start..expr_end].trim();
                let transpiled_expr = transpile_typescript(
                    raw_expr,
                    &TranspileOptions {
                        tsx: self.opts.tsx,
                        mode: StripMode::Transform,
                    },
                )?;
                init_expr = Some(transpiled_expr);
            }

            if cur.peek().text(self.src) == "," {
                cur.next_token();
            }

            match init_expr {
                None => {
                    let val = next_auto.unwrap_or(0);
                    known_nums.insert(key_name.to_string(), val);
                    next_auto = Some(val + 1);
                    stmts.push_str(&format!("{name}[{name}[{key_lit}] = {val}] = {key_lit}; "));
                }
                Some(expr) => {
                    let trimmed = expr.trim();
                    let is_str_lit = (trimmed.starts_with('"') && trimmed.ends_with('"'))
                        || (trimmed.starts_with('\'') && trimmed.ends_with('\''))
                        || (trimmed.starts_with('`') && trimmed.ends_with('`'));
                    if is_str_lit {
                        next_auto = None;
                        stmts.push_str(&format!("{name}[{key_lit}] = {trimmed}; "));
                    } else if let Some(val) = eval_const_enum_int(trimmed, &known_nums) {
                        known_nums.insert(key_name.to_string(), val);
                        next_auto = Some(val + 1);
                        stmts.push_str(&format!("{name}[{name}[{key_lit}] = {trimmed}] = {key_lit}; "));
                    } else {
                        next_auto = None;
                        stmts.push_str(&format!("{name}[{name}[{key_lit}] = {trimmed}] = {key_lit}; "));
                    }
                }
            }
        }

        let end_pos = cur.pos;
        self.keep_to(stmt_start);
        self.blank_to(end_pos);
        if let Some(exp) = export_prefix {
            self.out.push_str(exp);
        }
        self.out.push_str(&format!(
            "var {name}; (function ({name}) {{ {stmts}}})({name} || ({name} = {{}}));"
        ));
        Ok(())
    }

    fn try_handle_namespace(
        &mut self,
        cur: &mut Cursor<'a>,
        stmt_start: usize,
        exported: bool,
        outer_ns: Option<&str>,
    ) -> Result<bool, String> {
        let mut look = *cur;
        let _kw = look.next_token(); // namespace | module
        let mut names = Vec::new();
        let first = look.next_token();
        if first.kind != TokKind::Ident {
            return Ok(false);
        }
        names.push(first.text(self.src).to_string());
        while look.peek().text(self.src) == "." {
            look.next_token();
            let seg = look.next_token();
            if seg.kind != TokKind::Ident {
                return Ok(false);
            }
            names.push(seg.text(self.src).to_string());
        }
        if look.peek().text(self.src) != "{" {
            return Ok(false);
        }
        self.require_transform("namespace declaration")?;
        look.next_token(); // {

        let body_start = look.pos;
        let mut inner_cur = Cursor::new(self.src, body_start, true);
        let mut body_transpiler = Transpiler::new(&self.src[body_start..], self.opts.clone());
        let mut rel_cur = Cursor::new(&self.src[body_start..], 0, true);
        let innermost = names.last().unwrap().clone();
        body_transpiler.transform_block(&mut rel_cur, Some("}"), Some(&innermost))?;
        let close = rel_cur.next_token();
        if close.text(&self.src[body_start..]) != "}" {
            return Err("Unclosed namespace block".to_string());
        }
        inner_cur.pos = body_start + rel_cur.pos;
        inner_cur.allows_regex = true;
        let body_js = body_transpiler.out;

        self.keep_to(stmt_start);
        self.blank_to(inner_cur.pos);
        *cur = inner_cur;

        let root_name = &names[0];
        if let Some(outer) = outer_ns {
            let _ = exported;
            self.out.push_str(&format!("let {root_name}; "));
            self.emit_nested_namespace_iifes(&names, &body_js);
            self.out.push_str(&format!("{outer}.{root_name} = {root_name};"));
        } else {
            if exported {
                self.out.push_str("export ");
            }
            self.out.push_str(&format!("var {root_name}; "));
            self.emit_nested_namespace_iifes(&names, &body_js);
        }
        Ok(true)
    }

    fn emit_nested_namespace_iifes(&mut self, names: &[String], body_js: &str) {
        for (i, n) in names.iter().enumerate() {
            if i == 0 {
                self.out.push_str(&format!("(function ({n}) {{ "));
            } else {
                let prev = &names[i - 1];
                self.out.push_str(&format!("(function ({n}) {{ "));
                let _ = prev;
            }
        }
        self.out.push_str(body_js);
        for i in (0..names.len()).rev() {
            let n = &names[i];
            if i == 0 {
                self.out.push_str(&format!(" }})({n} || ({n} = {{}}));"));
            } else {
                let prev = &names[i - 1];
                self.out.push_str(&format!(" }})({n} = {prev}.{n} || ({prev}.{n} = {{}}));"));
            }
        }
    }

    fn transform_step(
        &mut self,
        cur: &mut Cursor<'a>,
        at_stmt_start: &mut bool,
    ) -> Result<(), String> {
        let tok = cur.peek();
        if tok.kind == TokKind::Eof {
            return Ok(());
        }
        let text = tok.text(self.src);

        // Template literal handling with recursive ${...} transformation
        if tok.kind == TokKind::TemplateHead {
            cur.next_token();
            self.keep_to(cur.pos);
            if !tok.template_closed {
                self.transform_template_tail(cur)?;
            }
            *at_stmt_start = false;
            return Ok(());
        }

        // TSX / JSX element handling
        if self.opts.tsx && text == "<" && cur.allows_regex {
            // Check generic arrow `<T,>(x: T) => ...` BEFORE treating `<` as JSX
            if let Some(gen_end) = scan_balanced_angle_brackets(*cur, true) {
                let after = Cursor::new(self.src, gen_end, false);
                if after.peek().text(self.src) == "(" {
                    self.blank_to(gen_end);
                    *cur = after;
                    self.handle_parenthesized_or_arrow(cur)?;
                    *at_stmt_start = false;
                    return Ok(());
                }
            }
            if self.try_handle_jsx(cur)? {
                *at_stmt_start = false;
                return Ok(());
            }
        }

        // Non-JSX generic arrow `<T>(x: T) => ...` OR angle-bracket assertion `<Type>expr`
        if !self.opts.tsx && text == "<" && cur.allows_regex {
            if let Some(gen_end) = scan_balanced_angle_brackets(*cur, false) {
                let after = Cursor::new(self.src, gen_end, false);
                let nx = after.peek();
                if nx.text(self.src) == "(" {
                    if self.is_arrow_params(after) {
                        self.blank_to(gen_end);
                        *cur = after;
                        self.handle_parenthesized_or_arrow(cur)?;
                        *at_stmt_start = false;
                        return Ok(());
                    }
                }
                // Type assertion `<Type>expr`
                if matches!(nx.kind, TokKind::Ident | TokKind::Number | TokKind::String | TokKind::TemplateHead | TokKind::Regex)
                    || matches!(nx.text(self.src), "(" | "[" | "{" | "!" | "~" | "+" | "-" | "<")
                {
                    self.blank_to(gen_end);
                    *cur = Cursor::new(self.src, gen_end, true);
                    *at_stmt_start = false;
                    return Ok(());
                }
            }
        }

        // Generic call / instantiation `expr<T>(...)` / `expr<T>\`...\``
        if text == "<" && !cur.allows_regex {
            if let Some(gen_end) = scan_balanced_angle_brackets(*cur, false) {
                let after = Cursor::new(self.src, gen_end, false);
                let nx = after.peek();
                if matches!(nx.text(self.src), "(") || nx.kind == TokKind::TemplateHead {
                    self.blank_to(gen_end);
                    *cur = Cursor::new(self.src, gen_end, false);
                    *at_stmt_start = false;
                    return Ok(());
                }
            }
        }

        // Function declaration or expression (with optional overload / generic / typed params / return type)
        if text == "function" {
            let was_stmt = *at_stmt_start;
            self.handle_function(cur, was_stmt)?;
            *at_stmt_start = was_stmt;
            if was_stmt {
                cur.allows_regex = true;
            }
            return Ok(());
        }

        // Class declaration or expression
        if text == "class" {
            let was_stmt = *at_stmt_start;
            self.handle_class(cur)?;
            *at_stmt_start = was_stmt;
            if was_stmt {
                cur.allows_regex = true;
            }
            return Ok(());
        }

        // `let` / `const` / `var` variable type annotations `const x: number = 1` or `let x!: string;`
        if matches!(text, "const" | "let" | "var")
            && (*at_stmt_start || cur.allows_regex)
        {
            let ended = self.handle_var_decl(cur)?;
            *at_stmt_start = ended;
            if ended {
                cur.allows_regex = true;
            }
            return Ok(());
        }

        // Parenthesized expression vs Arrow function parameter list
        if text == "(" {
            self.handle_parenthesized_or_arrow(cur)?;
            *at_stmt_start = false;
            return Ok(());
        }

        // Single-ident arrow return type? `x => ...` cannot have `: RetType`, only `(x): RetType => ...`.

        // Postfix `as Type` / `satisfies Type` (not after `.`, not property key `:`, not followed by `=` / `(` / `,` / `;` / `)`)
        if matches!(text, "as" | "satisfies") && !cur.allows_regex && !tok.line_before {
            let mut look = *cur;
            look.next_token_no_regex();
            let nt = look.peek();
            let nt_s = nt.text(self.src);
            if nt.kind != TokKind::Eof
                && !matches!(nt_s, ":" | "=" | "(" | "," | ";" | ")" | "]" | "}" | "." | "?.")
                && !nt.line_before
            {
                let type_end = scan_type_end(self.src, look.pos, false, true);
                if type_end > tok.end {
                    self.blank_to(type_end);
                    *cur = Cursor::new(self.src, type_end, false);
                    *at_stmt_start = false;
                    return Ok(());
                }
            }
        }

        // Postfix non-null assertion `expr!`
        if text == "!" && !cur.allows_regex && !tok.line_before {
            cur.next_token_no_regex();
            self.blank_to(cur.pos);
            *at_stmt_start = false;
            return Ok(());
        }

        // Block `{ ... }` recursion so we track stmt start inside blocks cleanly
        if text == "{" && *at_stmt_start {
            cur.next_token();
            self.keep_to(cur.pos);
            self.transform_block(cur, Some("}"), None)?;
            if cur.peek().text(self.src) == "}" {
                cur.next_token();
                self.keep_to(cur.pos);
            }
            *at_stmt_start = true;
            return Ok(());
        }

        // Default: advance 1 token verbatim
        let consumed = cur.next_token();
        self.keep_to(consumed.end);
        let cs = consumed.text(self.src);
        if cs == ";" || cs == "}" {
            *at_stmt_start = true;
        } else if cs == "=>" && cur.peek().text(self.src) == "{" {
            *at_stmt_start = true;
        } else if matches!(cs, "else" | "do" | "try" | "finally")
            || (*at_stmt_start && matches!(cs, "export" | "default" | "async"))
        {
            *at_stmt_start = true;
        } else {
            *at_stmt_start = false;
        }
        Ok(())
    }

    fn transform_template_tail(&mut self, cur: &mut Cursor<'a>) -> Result<(), String> {
        loop {
            let mut depth = 1i32;
            let mut at_start = false;
            loop {
                self.skip_and_keep_trivia(cur);
                let p = cur.peek();
                if p.kind == TokKind::Eof {
                    return Ok(());
                }
                if p.text(self.src) == "}" {
                    depth -= 1;
                    cur.next_token();
                    self.keep_to(cur.pos);
                    if depth == 0 {
                        let closed = cur.scan_template_chunk(false);
                        self.keep_to(cur.pos);
                        if closed {
                            cur.allows_regex = false;
                            return Ok(());
                        }
                        break;
                    }
                    continue;
                }
                if p.text(self.src) == "{" {
                    depth += 1;
                }
                self.transform_step(cur, &mut at_start)?;
            }
        }
    }

    fn is_arrow_params(&self, cur_in: Cursor<'a>) -> bool {
        let mut cur = cur_in;
        if cur.next_token().text(self.src) != "(" {
            return false;
        }
        let mut depth = 1i32;
        while depth > 0 {
            let t = cur.next_token();
            if t.kind == TokKind::Eof {
                return false;
            }
            if t.kind == TokKind::TemplateHead && !t.template_closed {
                self.skip_template_cursor(&mut cur);
                continue;
            }
            match t.text(self.src) {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => {}
            }
        }
        let nx = cur.peek();
        if nx.text(self.src) == "=>" {
            return true;
        }
        if nx.text(self.src) == "{" {
            return looks_like_typed_param_list(self.src, cur_in);
        }
        if nx.text(self.src) == ":" {
            return scan_return_type(self.src, nx.start, true).is_some();
        }
        false
    }

    fn handle_parenthesized_or_arrow(&mut self, cur: &mut Cursor<'a>) -> Result<(), String> {
        let is_arrow = self.is_arrow_params(*cur);
        if is_arrow {
            self.transform_param_list(cur, &mut Vec::new())?;
            self.skip_and_keep_trivia(cur);
            if cur.peek().text(self.src) == ":" {
                let colon = cur.next_token();
                if let Some(end) = scan_return_type(self.src, colon.start, true) {
                    self.blank_to(end);
                    *cur = Cursor::new(self.src, end, false);
                }
            }
            self.skip_and_keep_trivia(cur);
            if cur.peek().text(self.src) == "{" {
                cur.next_token();
                self.keep_to(cur.pos);
                self.transform_block(cur, Some("}"), None)?;
                if cur.peek().text(self.src) == "}" {
                    cur.next_token();
                    self.keep_to(cur.pos);
                }
            }
            return Ok(());
        }
        // Regular parenthesized expression `( ... )`
        let open = cur.next_token();
        self.keep_to(open.end);
        let mut dummy = false;
        loop {
            self.skip_and_keep_trivia(cur);
            let p = cur.peek();
            if p.kind == TokKind::Eof {
                break;
            }
            if p.text(self.src) == ")" {
                cur.next_token_no_regex();
                self.keep_to(cur.pos);
                cur.allows_regex = false;
                break;
            }
            self.transform_step(cur, &mut dummy)?;
        }
        Ok(())
    }

    /// Detects if `function` overload has no `{` body (ends right after `)` or `: Ret` with `;` or ASI newline).
    fn is_function_overload(&self, cur: &Cursor<'a>) -> Option<usize> {
        let mut l = *cur;
        if l.peek().text(self.src) == "async" {
            l.next_token();
        }
        if l.next_token().text(self.src) != "function" {
            return None;
        }
        if l.peek().text(self.src) == "*" {
            l.next_token();
        }
        if l.peek().kind == TokKind::Ident {
            l.next_token();
        }
        if l.peek().text(self.src) == "<" {
            let end = scan_balanced_angle_brackets(l, false)?;
            l = Cursor::new(self.src, end, false);
        }
        if l.peek().text(self.src) != "(" {
            return None;
        }
        l.next_token();
        let mut depth = 1i32;
        while depth > 0 {
            let t = l.next_token();
            if t.kind == TokKind::Eof {
                return None;
            }
            match t.text(self.src) {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => {}
            }
        }
        let mut end = l.pos;
        if l.peek().text(self.src) == ":" {
            l.next_token();
            end = scan_type_end(self.src, l.pos, false, false);
            l = Cursor::new(self.src, end, false);
        }
        let after = l.peek();
        if after.kind == TokKind::Eof || after.text(self.src) == ";" || after.line_before {
            Some(end)
        } else {
            None
        }
    }

    fn handle_function(&mut self, cur: &mut Cursor<'a>, at_stmt_start: bool) -> Result<(), String> {
        if at_stmt_start {
            if let Some(end) = self.is_function_overload(cur) {
                let mut after = Cursor::new(self.src, end, true);
                if after.peek().text(self.src) == ";" {
                    after.next_token();
                }
                *cur = after;
                self.blank_to(cur.pos);
                return Ok(());
            }
        }

        let kw = cur.next_token(); // function
        self.keep_to(kw.end);
        self.skip_and_keep_trivia(cur);
        if cur.peek().text(self.src) == "*" {
            cur.next_token();
            self.keep_to(cur.pos);
            self.skip_and_keep_trivia(cur);
        }
        if cur.peek().kind == TokKind::Ident {
            cur.next_token();
            self.keep_to(cur.pos);
            self.skip_and_keep_trivia(cur);
        }
        if cur.peek().text(self.src) == "<" {
            if let Some(gen_end) = scan_balanced_angle_brackets(*cur, false) {
                self.blank_to(gen_end);
                *cur = Cursor::new(self.src, gen_end, false);
                self.skip_and_keep_trivia(cur);
            }
        }
        if cur.peek().text(self.src) == "(" {
            self.transform_param_list(cur, &mut Vec::new())?;
            self.skip_and_keep_trivia(cur);
        }
        if cur.peek().text(self.src) == ":" {
            cur.next_token();
            let ret_end = scan_type_end(self.src, cur.pos, false, false);
            self.blank_to(ret_end);
            *cur = Cursor::new(self.src, ret_end, false);
            self.skip_and_keep_trivia(cur);
        }
        if cur.peek().text(self.src) == "{" {
            cur.next_token();
            self.keep_to(cur.pos);
            self.transform_block(cur, Some("}"), None)?;
            if cur.peek().text(self.src) == "}" {
                cur.next_token();
                self.keep_to(cur.pos);
            }
        }
        Ok(())
    }

    /// Transforms `(this: T, public readonly x: number = 1, y?: string, ...rest: any[])`.
    /// Records constructor parameter property names if `param_props` is used inside constructor.
    fn transform_param_list(
        &mut self,
        cur: &mut Cursor<'a>,
        param_props: &mut Vec<String>,
    ) -> Result<(), String> {
        let open = cur.next_token(); // (
        self.keep_to(open.end);
        let mut first_param = true;

        loop {
            self.skip_and_keep_trivia(cur);
            let p = cur.peek();
            if p.kind == TokKind::Eof {
                break;
            }
            if p.text(self.src) == ")" {
                cur.next_token_no_regex();
                self.keep_to(cur.pos);
                cur.allows_regex = false;
                break;
            }
            if p.text(self.src) == "," {
                cur.next_token();
                self.keep_to(cur.pos);
                first_param = false;
                continue;
            }

            // Check `this: Type` first parameter
            if first_param && p.text(self.src) == "this" && self.peek_after(cur, 1).is_some_and(|t| matches!(t.text(self.src), ":" | "," | ")")) {
                cur.next_token(); // this
                if cur.peek().text(self.src) == ":" {
                    cur.next_token();
                    let tend = scan_type_end(self.src, cur.pos, false, false);
                    *cur = Cursor::new(self.src, tend, false);
                }
                if cur.peek().text(self.src) == "," {
                    cur.next_token();
                }
                self.blank_to(cur.pos);
                first_param = false;
                continue;
            }
            first_param = false;

            // Optional parameter modifiers (`public`, `private`, `protected`, `readonly`, `override`)
            let mut is_param_prop = false;
            loop {
                self.skip_and_keep_trivia(cur);
                let mt = cur.peek();
                let ms = mt.text(self.src);
                if matches!(ms, "public" | "private" | "protected" | "readonly" | "override")
                    && self.peek_after(cur, 1).is_some_and(|n| {
                        n.kind == TokKind::Ident || matches!(n.text(self.src), "readonly" | "public" | "private" | "protected" | "override")
                    })
                {
                    if matches!(ms, "public" | "private" | "protected" | "readonly") {
                        self.require_transform("constructor parameter property")?;
                        is_param_prop = true;
                    }
                    cur.next_token();
                    self.blank_to(cur.pos);
                } else {
                    break;
                }
            }

            // Rest `...`
            if cur.peek().text(self.src) == "..." {
                cur.next_token();
                self.keep_to(cur.pos);
                self.skip_and_keep_trivia(cur);
            }

            // Binding name or destructuring pattern
            let pat_tok = cur.peek();
            match pat_tok.text(self.src) {
                "{" | "[" => self.keep_balanced_pattern(cur),
                _ => {
                    let id = cur.next_token();
                    if is_param_prop && id.kind == TokKind::Ident {
                        param_props.push(id.text(self.src).to_string());
                    }
                    self.keep_to(id.end);
                }
            }

            self.skip_and_keep_trivia(cur);
            if cur.peek().text(self.src) == "?" {
                cur.next_token();
                self.blank_to(cur.pos);
                self.skip_and_keep_trivia(cur);
            }
            if cur.peek().text(self.src) == ":" {
                cur.next_token();
                let tend = scan_type_end(self.src, cur.pos, false, false);
                self.blank_to(tend);
                *cur = Cursor::new(self.src, tend, false);
                self.skip_and_keep_trivia(cur);
            }
            if cur.peek().text(self.src) == "=" {
                cur.next_token();
                self.keep_to(cur.pos);
                self.transform_expr_until(cur, &[",", ")"])?;
            }
        }
        Ok(())
    }

    fn keep_balanced_pattern(&mut self, cur: &mut Cursor<'a>) {
        let mut depth = 0i32;
        loop {
            let t = cur.next_token();
            if t.kind == TokKind::Eof {
                break;
            }
            match t.text(self.src) {
                "{" | "[" | "(" => depth += 1,
                "}" | "]" | ")" => {
                    depth -= 1;
                    if depth <= 0 {
                        self.keep_to(cur.pos);
                        return;
                    }
                }
                _ => {}
            }
        }
        self.keep_to(cur.pos);
    }

    fn transform_expr_until(&mut self, cur: &mut Cursor<'a>, stops: &[&str]) -> Result<(), String> {
        let mut depth_p = 0i32;
        let mut depth_b = 0i32;
        let mut depth_s = 0i32;
        let mut dummy = false;
        loop {
            self.skip_and_keep_trivia(cur);
            let p = cur.peek();
            if p.kind == TokKind::Eof {
                break;
            }
            let ps = p.text(self.src);
            if depth_p == 0 && depth_b == 0 && depth_s == 0 && stops.contains(&ps) {
                break;
            }
            match ps {
                "(" => depth_p += 1,
                ")" => depth_p = (depth_p - 1).max(0),
                "{" => depth_b += 1,
                "}" => depth_b = (depth_b - 1).max(0),
                "[" => depth_s += 1,
                "]" => depth_s = (depth_s - 1).max(0),
                _ => {}
            }
            self.transform_step(cur, &mut dummy)?;
        }
        Ok(())
    }

    fn handle_var_decl(&mut self, cur: &mut Cursor<'a>) -> Result<bool, String> {
        let kw = cur.next_token(); // const | let | var
        self.keep_to(kw.end);
        let mut depth_p = 0i32;
        let mut depth_b = 0i32;
        let mut depth_s = 0i32;
        let mut after_binding = false;
        loop {
            self.skip_and_keep_trivia(cur);
            let p = cur.peek();
            if p.kind == TokKind::Eof {
                return Ok(true);
            }
            let ps = p.text(self.src);
            let at_top = depth_p == 0 && depth_b == 0 && depth_s == 0;
            if at_top && (ps == ";" || ps == "}" || (p.line_before && is_keyword_type_or_stmt_starter(ps))) {
                return Ok(true);
            }
            if at_top && matches!(ps, "in" | "of") {
                return Ok(false);
            }

            if at_top && ps == "," {
                cur.next_token();
                self.keep_to(cur.pos);
                after_binding = false;
                continue;
            }

            if at_top && !after_binding {
                if matches!(ps, "{" | "[") {
                    self.keep_balanced_pattern(cur);
                } else {
                    cur.next_token();
                    self.keep_to(cur.pos);
                }
                after_binding = true;
                self.skip_and_keep_trivia(cur);
                if cur.peek().text(self.src) == "!" && !cur.peek().line_before {
                    cur.next_token_no_regex();
                    self.blank_to(cur.pos);
                    self.skip_and_keep_trivia(cur);
                }
                if cur.peek().text(self.src) == ":" {
                    cur.next_token();
                    let tend = scan_type_end(self.src, cur.pos, false, true);
                    self.blank_to(tend);
                    *cur = Cursor::new(self.src, tend, false);
                }
                continue;
            }

            if at_top && ps == "=" {
                cur.next_token();
                self.keep_to(cur.pos);
                // Transform initializer expression until top-level `,` or `;` or ASI newline
                let mut dummy = false;
                loop {
                    self.skip_and_keep_trivia(cur);
                    let np = cur.peek();
                    if np.kind == TokKind::Eof {
                        break;
                    }
                    let nps = np.text(self.src);
                    if depth_p == 0 && depth_b == 0 && depth_s == 0 {
                        if matches!(nps, "," | ";" | "}") || (np.line_before && !np.text(self.src).starts_with('.')) && is_stmt_boundary(self.src, cur) {
                            break;
                        }
                    }
                    match nps {
                        "(" => depth_p += 1,
                        ")" => {
                            if depth_p == 0 {
                                return Ok(false);
                            }
                            depth_p -= 1;
                        }
                        "{" => depth_b += 1,
                        "}" => {
                            if depth_b == 0 {
                                return Ok(true);
                            }
                            depth_b -= 1;
                        }
                        "[" => depth_s += 1,
                        "]" => depth_s = (depth_s - 1).max(0),
                        _ => {}
                    }
                    self.transform_step(cur, &mut dummy)?;
                }
                after_binding = false;
                continue;
            }

            break;
        }
        Ok(false)
    }

    fn handle_class(&mut self, cur: &mut Cursor<'a>) -> Result<(), String> {
        let kw = cur.next_token(); // class
        self.keep_to(kw.end);
        self.skip_and_keep_trivia(cur);
        if cur.peek().kind == TokKind::Ident && !matches!(cur.peek().text(self.src), "extends" | "implements") {
            cur.next_token();
            self.keep_to(cur.pos);
            self.skip_and_keep_trivia(cur);
        }
        if cur.peek().text(self.src) == "<" {
            if let Some(gen_end) = scan_balanced_angle_brackets(*cur, false) {
                self.blank_to(gen_end);
                *cur = Cursor::new(self.src, gen_end, false);
                self.skip_and_keep_trivia(cur);
            }
        }
        if cur.peek().text(self.src) == "extends" {
            cur.next_token();
            self.keep_to(cur.pos);
            let mut dummy = false;
            loop {
                self.skip_and_keep_trivia(cur);
                let p = cur.peek();
                if p.kind == TokKind::Eof || matches!(p.text(self.src), "implements" | "{") {
                    break;
                }
                if p.text(self.src) == "<" {
                    if let Some(gen_end) = scan_balanced_angle_brackets(*cur, false) {
                        self.blank_to(gen_end);
                        *cur = Cursor::new(self.src, gen_end, false);
                        continue;
                    }
                }
                self.transform_step(cur, &mut dummy)?;
            }
        }
        if cur.peek().text(self.src) == "implements" {
            while cur.peek().kind != TokKind::Eof && cur.peek().text(self.src) != "{" {
                cur.next_token();
            }
            self.blank_to(cur.pos);
        }
        self.skip_and_keep_trivia(cur);
        if cur.peek().text(self.src) != "{" {
            return Ok(());
        }
        cur.next_token(); // {
        self.keep_to(cur.pos);

        // Parse class members
        loop {
            self.skip_and_keep_trivia(cur);
            let p = cur.peek();
            if p.kind == TokKind::Eof || p.text(self.src) == "}" {
                if p.text(self.src) == "}" {
                    cur.next_token();
                    self.keep_to(cur.pos);
                }
                break;
            }
            if p.text(self.src) == ";" {
                cur.next_token();
                self.keep_to(cur.pos);
                continue;
            }
            self.handle_class_member(cur)?;
        }
        Ok(())
    }

    fn handle_class_member(&mut self, cur: &mut Cursor<'a>) -> Result<(), String> {
        let out_start = self.out.len();
        let flushed_start = self.flushed;
        // Static block `static { ... }`
        if cur.peek().text(self.src) == "static"
            && self.peek_after(cur, 1).is_some_and(|t| t.text(self.src) == "{")
        {
            cur.next_token(); // static
            cur.next_token(); // {
            self.keep_to(cur.pos);
            self.transform_block(cur, Some("}"), None)?;
            if cur.peek().text(self.src) == "}" {
                cur.next_token();
                self.keep_to(cur.pos);
            }
            return Ok(());
        }

        // Index signature `[key: string]: any;`
        if cur.peek().text(self.src) == "[" {
            let mut look = *cur;
            look.next_token();
            let mut has_colon = false;
            let mut depth = 1i32;
            while depth > 0 && look.peek().kind != TokKind::Eof {
                let t = look.next_token();
                match t.text(self.src) {
                    "[" => depth += 1,
                    "]" => depth -= 1,
                    ":" if depth == 1 => has_colon = true,
                    _ => {}
                }
            }
            if has_colon && look.peek().text(self.src) == ":" {
                look.next_token();
                let tend = scan_type_end(self.src, look.pos, false, false);
                *cur = Cursor::new(self.src, tend, true);
                self.blank_optional_semicolon(cur);
                self.blank_to(cur.pos);
                return Ok(());
            }
        }

        let mut is_declare_or_abstract = false;
        let mut is_ctor = false;
        loop {
            let t = cur.peek();
            let ts = t.text(self.src);
            if matches!(ts, "public" | "private" | "protected" | "readonly" | "override" | "abstract" | "declare") {
                if self.peek_after(cur, 1).is_some_and(|n| !matches!(n.text(self.src), "(" | ":" | "=" | ";" | "?" | "!")) {
                    if matches!(ts, "abstract" | "declare") {
                        is_declare_or_abstract = true;
                    }
                    cur.next_token();
                    self.blank_to(cur.pos);
                    self.skip_and_keep_trivia(cur);
                    continue;
                }
            }
            if matches!(ts, "static" | "async")
                && self.peek_after(cur, 1).is_some_and(|n| !matches!(n.text(self.src), "(" | ":" | "=" | ";" | "?" | "!"))
            {
                cur.next_token();
                self.keep_to(cur.pos);
                self.skip_and_keep_trivia(cur);
                continue;
            }
            if matches!(ts, "get" | "set")
                && self.peek_after(cur, 1).is_some_and(|n| !matches!(n.text(self.src), "(" | "<" | ":" | "=" | ";" | "?" | "!"))
            {
                cur.next_token();
                self.keep_to(cur.pos);
                self.skip_and_keep_trivia(cur);
                continue;
            }
            break;
        }

        // Generator / star method
        if cur.peek().text(self.src) == "*" {
            cur.next_token();
            self.keep_to(cur.pos);
            self.skip_and_keep_trivia(cur);
        }

        // Member name (`ident`, `#priv`, `'str'`, `[expr]`)
        let name_tok = cur.peek();
        if name_tok.text(self.src) == "constructor" {
            is_ctor = true;
        }
        if name_tok.text(self.src) == "[" {
            self.transform_expr_until(cur, &["]"])?;
            if cur.peek().text(self.src) == "]" {
                cur.next_token();
                self.keep_to(cur.pos);
            }
        } else {
            cur.next_token();
            self.keep_to(cur.pos);
        }

        self.skip_and_keep_trivia(cur);
        if matches!(cur.peek().text(self.src), "?" | "!") {
            cur.next_token();
            self.blank_to(cur.pos);
            self.skip_and_keep_trivia(cur);
        }

        // Method or Constructor?
        if matches!(cur.peek().text(self.src), "<" | "(") {
            if cur.peek().text(self.src) == "<" {
                if let Some(gen_end) = scan_balanced_angle_brackets(*cur, false) {
                    self.blank_to(gen_end);
                    *cur = Cursor::new(self.src, gen_end, false);
                    self.skip_and_keep_trivia(cur);
                }
            }
            let mut param_props = Vec::new();
            let body_or_semi_check_pos = cur.pos;
            // Detect overload signature (`method(): void;`) before emitting params
            let is_overload = {
                let mut l = *cur;
                if l.peek().text(self.src) == "(" {
                    l.next_token();
                    let mut d = 1i32;
                    while d > 0 && l.peek().kind != TokKind::Eof {
                        match l.next_token().text(self.src) {
                            "(" => d += 1,
                            ")" => d -= 1,
                            _ => {}
                        }
                    }
                }
                if l.peek().text(self.src) == ":" {
                    l.next_token();
                    let tend = scan_type_end(self.src, l.pos, false, false);
                    l = Cursor::new(self.src, tend, false);
                }
                l.peek().text(self.src) != "{"
            };

            if is_declare_or_abstract || is_overload {
                let mut l = Cursor::new(self.src, body_or_semi_check_pos, false);
                if l.peek().text(self.src) == "(" {
                    l.next_token();
                    let mut d = 1i32;
                    while d > 0 && l.peek().kind != TokKind::Eof {
                        match l.next_token().text(self.src) {
                            "(" => d += 1,
                            ")" => d -= 1,
                            _ => {}
                        }
                    }
                }
                if l.peek().text(self.src) == ":" {
                    l.next_token();
                    let tend = scan_type_end(self.src, l.pos, false, false);
                    l = Cursor::new(self.src, tend, true);
                }
                if l.peek().text(self.src) == ";" {
                    l.next_token();
                }
                // Roll back any kept modifiers (e.g. `static`/`async`) and blank the whole overload/abstract member.
                self.out.truncate(out_start);
                self.flushed = flushed_start;
                *cur = l;
                self.blank_to(cur.pos);
                return Ok(());
            }

            if cur.peek().text(self.src) == "(" {
                self.transform_param_list(cur, &mut param_props)?;
                self.skip_and_keep_trivia(cur);
            }
            if cur.peek().text(self.src) == ":" {
                cur.next_token();
                let tend = scan_type_end(self.src, cur.pos, false, false);
                self.blank_to(tend);
                *cur = Cursor::new(self.src, tend, false);
                self.skip_and_keep_trivia(cur);
            }
            if cur.peek().text(self.src) == "{" {
                cur.next_token();
                self.keep_to(cur.pos);
                if is_ctor && !param_props.is_empty() {
                    self.transform_constructor_body(cur, &param_props)?;
                } else {
                    self.transform_block(cur, Some("}"), None)?;
                    if cur.peek().text(self.src) == "}" {
                        cur.next_token();
                        self.keep_to(cur.pos);
                    }
                }
            }
            return Ok(());
        }

        // Field declaration: `x: number = 1;` or `declare x: number;`
        if cur.peek().text(self.src) == ":" {
            cur.next_token();
            let tend = scan_type_end(self.src, cur.pos, false, false);
            self.blank_to(tend);
            *cur = Cursor::new(self.src, tend, false);
            self.skip_and_keep_trivia(cur);
        }
        if cur.peek().text(self.src) == "=" {
            cur.next_token();
            self.keep_to(cur.pos);
            let mut dummy = false;
            loop {
                self.skip_and_keep_trivia(cur);
                let np = cur.peek();
                if np.kind == TokKind::Eof
                    || matches!(np.text(self.src), ";" | "}")
                    || (np.line_before && is_stmt_boundary(self.src, cur))
                {
                    break;
                }
                self.transform_step(cur, &mut dummy)?;
            }
        }
        if cur.peek().text(self.src) == ";" {
            cur.next_token();
            if is_declare_or_abstract {
                self.out.truncate(out_start);
                self.flushed = flushed_start;
                self.blank_to(cur.pos);
            } else {
                self.keep_to(cur.pos);
            }
        } else if is_declare_or_abstract {
            self.out.truncate(out_start);
            self.flushed = flushed_start;
            self.blank_to(cur.pos);
        }
        Ok(())
    }

    fn transform_constructor_body(
        &mut self,
        cur: &mut Cursor<'a>,
        props: &[String],
    ) -> Result<(), String> {
        let mut injected = false;
        // Check if `super(...)` appears cleanly at the start
        let look = *cur;
        let has_super = look.peek().text(self.src) == "super" && self.peek_after(&look, 1).is_some_and(|t| t.text(self.src) == "(");
        if !has_super {
            self.emit_param_prop_assigns(props);
            injected = true;
        }
        let mut at_stmt_start = true;
        loop {
            self.skip_and_keep_trivia(cur);
            let p = cur.peek();
            if p.kind == TokKind::Eof || p.text(self.src) == "}" {
                if p.text(self.src) == "}" {
                    cur.next_token();
                    self.keep_to(cur.pos);
                }
                break;
            }
            if !injected && p.text(self.src) == "super" && self.peek_after(cur, 1).is_some_and(|t| t.text(self.src) == "(") {
                cur.next_token(); // super
                self.keep_to(cur.pos);
                self.transform_step(cur, &mut false)?; // (...)
                if cur.peek().text(self.src) == ";" {
                    cur.next_token();
                    self.keep_to(cur.pos);
                } else {
                    self.out.push(';');
                }
                self.emit_param_prop_assigns(props);
                injected = true;
                at_stmt_start = true;
                continue;
            }
            self.transform_step(cur, &mut at_stmt_start)?;
        }
        Ok(())
    }

    fn emit_param_prop_assigns(&mut self, props: &[String]) {
        for p in props {
            self.out.push_str(&format!(" this.{p} = {p};"));
        }
    }

    /// Parses `<Tag ...>...</Tag>` or `<>...</>` and emits `__eno_h(...)`.
    fn try_handle_jsx(&mut self, cur: &mut Cursor<'a>) -> Result<bool, String> {
        let mut look = *cur;
        let lt = look.next_token_no_regex();
        if lt.text(self.src) != "<" {
            return Ok(false);
        }
        // Reject `</` or invalid JSX starter
        let p = look.peek();
        if p.text(self.src) != ">" && !matches!(p.kind, TokKind::Ident) {
            return Ok(false);
        }
        self.require_transform("JSX/TSX")?;
        self.used_jsx = true;
        let start = lt.start;
        let emitted = self.parse_jsx_element_to_string(cur)?;
        self.keep_to(start);
        self.out.push_str(&emitted);
        self.flushed = cur.pos;
        cur.allows_regex = false;
        Ok(true)
    }

    fn parse_jsx_element_to_string(&mut self, cur: &mut Cursor<'a>) -> Result<String, String> {
        let len = self.bytes.len();
        cur.skip_trivia();
        if cur.pos >= len || self.bytes[cur.pos] != b'<' {
            return Err("Expected JSX opening '<'".to_string());
        }
        cur.pos += 1;

        // Fragment `<>...</>`
        if cur.pos < len && self.bytes[cur.pos] == b'>' {
            cur.pos += 1;
            let children = self.parse_jsx_children(cur, "")?;
            let mut call = String::from("__eno_h(__eno_frag, null");
            for c in children {
                call.push_str(", ");
                call.push_str(&c);
            }
            call.push(')');
            return Ok(call);
        }

        // Tag name (`div`, `MyComp`, `Foo.Bar`, `custom-el`)
        let tag_start = cur.pos;
        while cur.pos < len
            && (self.bytes[cur.pos].is_ascii_alphanumeric()
                || matches!(self.bytes[cur.pos], b'_' | b'$' | b'.' | b'-'))
        {
            cur.pos += 1;
        }
        let tag_raw = &self.src[tag_start..cur.pos];
        if tag_raw.is_empty() {
            return Err("Invalid empty JSX tag".to_string());
        }
        let tag_expr = if tag_raw.contains('.')
            || tag_raw
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase() || c == '_' || c == '$')
        {
            tag_raw.to_string()
        } else {
            format!("\"{tag_raw}\"")
        };

        // Optional TS generic type arguments on JSX tag `<Comp<T> ...>`
        cur.skip_trivia();
        if cur.pos < len && self.bytes[cur.pos] == b'<' {
            if let Some(gen_end) = scan_balanced_angle_brackets(*cur, false) {
                cur.pos = gen_end;
            }
        }

        // Attributes
        let mut prop_entries: Vec<(bool, String)> = Vec::new(); // (is_spread, entry_str)
        let mut self_closing = false;
        loop {
            cur.skip_trivia();
            if cur.pos >= len {
                return Err(format!("Unclosed JSX opening tag <{tag_raw}>"));
            }
            if cur.pos + 1 < len && &self.bytes[cur.pos..cur.pos + 2] == b"/>" {
                cur.pos += 2;
                self_closing = true;
                break;
            }
            if self.bytes[cur.pos] == b'>' {
                cur.pos += 1;
                break;
            }
            if self.bytes[cur.pos] == b'{' {
                // `{...spread}`
                cur.pos += 1;
                let expr = self.parse_braced_jsx_expr(cur)?;
                let trimmed = expr.trim();
                prop_entries.push((true, trimmed.to_string()));
                continue;
            }

            let attr_start = cur.pos;
            while cur.pos < len
                && (self.bytes[cur.pos].is_ascii_alphanumeric()
                    || matches!(self.bytes[cur.pos], b'_' | b'$' | b'-' | b':'))
            {
                cur.pos += 1;
            }
            let attr_name = &self.src[attr_start..cur.pos];
            if attr_name.is_empty() {
                return Err(format!("Unexpected token in JSX attributes of <{tag_raw}>"));
            }
            let key_str = if attr_name.contains('-') || attr_name.contains(':') {
                format!("\"{attr_name}\"")
            } else {
                attr_name.to_string()
            };

            cur.skip_trivia();
            if cur.pos < len && self.bytes[cur.pos] == b'=' {
                cur.pos += 1;
                cur.skip_trivia();
                if cur.pos < len && matches!(self.bytes[cur.pos], b'"' | b'\'') {
                    let q = self.bytes[cur.pos];
                    let vstart = cur.pos;
                    cur.scan_quoted(q);
                    prop_entries.push((false, format!("{key_str}: {}", &self.src[vstart..cur.pos])));
                } else if cur.pos < len && self.bytes[cur.pos] == b'{' {
                    cur.pos += 1;
                    let expr = self.parse_braced_jsx_expr(cur)?;
                    prop_entries.push((false, format!("{key_str}: ({})", expr.trim())));
                } else {
                    return Err(format!("Invalid JSX attribute value for {attr_name}"));
                }
            } else {
                prop_entries.push((false, format!("{key_str}: true")));
            }
        }

        let props_arg = if prop_entries.is_empty() {
            "null".to_string()
        } else {
            let parts: Vec<&str> = prop_entries.iter().map(|(_, s)| s.as_str()).collect();
            format!("{{ {} }}", parts.join(", "))
        };

        let children = if self_closing {
            Vec::new()
        } else {
            self.parse_jsx_children(cur, tag_raw)?
        };

        let mut call = format!("__eno_h({tag_expr}, {props_arg}");
        for c in children {
            call.push_str(", ");
            call.push_str(&c);
        }
        call.push(')');
        Ok(call)
    }

    fn parse_braced_jsx_expr(&mut self, cur: &mut Cursor<'a>) -> Result<String, String> {
        let start = cur.pos;
        let mut brace_depth = 1i32;
        let mut scan = *cur;
        while brace_depth > 0 {
            let t = scan.next_token();
            if t.kind == TokKind::Eof {
                return Err("Unclosed JSX '{' expression".to_string());
            }
            if t.kind == TokKind::TemplateHead && !t.template_closed {
                self.skip_template_cursor(&mut scan);
                continue;
            }
            match t.text(self.src) {
                "{" => brace_depth += 1,
                "}" => brace_depth -= 1,
                _ => {}
            }
        }
        let end = scan.pos - 1;
        cur.pos = scan.pos;
        let inner = &self.src[start..end];
        transpile_typescript(
            inner,
            &TranspileOptions {
                tsx: self.opts.tsx,
                mode: StripMode::Transform,
            },
        )
    }

    fn parse_jsx_children(&mut self, cur: &mut Cursor<'a>, tag: &str) -> Result<Vec<String>, String> {
        let len = self.bytes.len();
        let mut children = Vec::new();

        loop {
            if cur.pos >= len {
                return Err(format!("Unclosed JSX element <{tag}>"));
            }
            let b = self.bytes[cur.pos];
            if b == b'<' {
                if cur.pos + 1 < len && self.bytes[cur.pos + 1] == b'/' {
                    cur.pos += 2;
                    while cur.pos < len && self.bytes[cur.pos] != b'>' {
                        cur.pos += 1;
                    }
                    if cur.pos < len {
                        cur.pos += 1;
                    }
                    return Ok(children);
                }
                let child = self.parse_jsx_element_to_string(cur)?;
                children.push(child);
            } else if b == b'{' {
                cur.pos += 1;
                let expr = self.parse_braced_jsx_expr(cur)?;
                let trimmed = strip_js_comments_only(expr.trim());
                if !trimmed.trim().is_empty() {
                    children.push(format!("({})", expr.trim()));
                }
            } else {
                // Raw JSX text until `<` or `{`
                let text_start = cur.pos;
                while cur.pos < len && !matches!(self.bytes[cur.pos], b'<' | b'{') {
                    cur.pos += 1;
                }
                if let Some(norm) = normalize_jsx_text(&self.src[text_start..cur.pos]) {
                    children.push(serde_json::to_string(&norm).unwrap_or_else(|_| "\"\"".to_string()));
                }
            }
        }
    }
}

fn is_stmt_boundary<'a>(src: &str, cur: &Cursor<'a>) -> bool {
    let p = cur.peek();
    if !p.line_before {
        return false;
    }
    let s = p.text(src);
    if is_keyword_type_or_stmt_starter(s) {
        return true;
    }
    !matches!(s, "." | "?." | "[" | "(" | "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "?" | ":" | "&&" | "||" | "??" | "==" | "===" | "!=" | "!==" | "<" | ">" | "<=" | ">=" | "as" | "satisfies" | "instanceof" | "in" | "of")
}

fn normalize_jsx_text(raw: &str) -> Option<String> {
    if !raw.contains('\n') && !raw.contains('\r') {
        return if raw.is_empty() {
            None
        } else {
            Some(raw.to_string())
        };
    }
    let lines: Vec<&str> = raw.split('\n').collect();
    let mut parts = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let mut s = line.trim_end_matches('\r');
        if idx > 0 {
            s = s.trim_start_matches([' ', '\t']);
        }
        if idx + 1 < lines.len() {
            s = s.trim_end_matches([' ', '\t']);
        }
        if !s.is_empty() {
            parts.push(s);
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

fn strip_js_comments_only(s: &str) -> String {
    let mut out = String::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collapse_ws(s: &str) -> String {
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn assert_valid_js(code: &str, as_module: bool) {
        let parsed = parse_program(ParseParams {
            specifier: ModuleSpecifier::parse(if as_module {
                "file:///out.mjs"
            } else {
                "file:///out.cjs"
            })
            .unwrap(),
            text: code.into(),
            media_type: if as_module {
                MediaType::Mjs
            } else {
                MediaType::Cjs
            },
            capture_tokens: false,
            scope_analysis: false,
            maybe_syntax: None,
        });
        assert!(parsed.is_ok(), "Invalid generated JS:\n{code}\nerr: {:?}", parsed.err());
    }

    #[test]
    fn strips_types_and_interfaces() {
        let src = r#"
import type { Foo } from "./foo";
import Def, { type JustType } from "./def";
import { bar, type Baz, qux as q } from "./bar";
interface User { name: string; age?: number; }
type ID = string | number;
const x: number = 42;
const f: (a: number) => void = (a) => {};
function greet(this: unknown, name: string, count: number = 1): string {
  return `${name}:${count}`;
}
const add = <T extends number,>(a: T, b: T): number => (a as number) + (b satisfies number);
const g = id<string>("ok")! + <number>val;
export { Def, bar, q, x, f, greet, add, g };
"#;
        let out = transpile_typescript(src, &TranspileOptions::default()).unwrap();
        assert_valid_js(&out, true);
        let norm = collapse_ws(&out);
        assert!(!norm.contains("interface User"), "got:\n{out}");
        assert!(!norm.contains("type ID"), "got:\n{out}");
        assert!(!norm.contains("import type"), "got:\n{out}");
        assert!(!norm.contains("JustType"), "got:\n{out}");
        assert!(!norm.contains("Baz"), "got:\n{out}");
        assert!(norm.contains("import Def from \"./def\";"), "got:\n{out}");
        assert!(norm.contains("import { bar, qux as q } from \"./bar\";"), "got:\n{out}");
        assert!(norm.contains("const x = 42;"), "got:\n{out}");
        assert!(norm.contains("const f = (a)=>"), "got:\n{out}");
        assert!(norm.contains("function greet(name, count = 1)"), "got:\n{out}");
        assert!(norm.contains("const add = (a, b)=>a + b;"), "got:\n{out}");
        assert!(norm.contains("const g = id(\"ok\") + val;"), "got:\n{out}");
    }

    #[test]
    fn lowers_enum_namespace_and_param_props() {
        let src = r#"
export enum Role { Admin = 1, User }
namespace Util {
  export function dbl(n: number): number { return n * 2; }
}
class Person {
  constructor(public readonly name: string, private age: number) {}
}
export { Util, Person };
"#;
        let out = transpile_typescript(src, &TranspileOptions::default()).unwrap();
        assert_valid_js(&out, true);
        let norm = collapse_ws(&out);
        assert!(norm.contains("export var Role ="), "got:\n{out}");
        assert!(norm.contains("Role[Role[\"Admin\"] = 1] = \"Admin\""), "got:\n{out}");
        assert!(norm.contains("Role[Role[\"User\"] = 2] = \"User\""), "got:\n{out}");
        assert!(norm.contains("var Util;"), "got:\n{out}");
        assert!(norm.contains("Util.dbl = dbl"), "got:\n{out}");
        assert!(norm.contains("this.name = name"), "got:\n{out}");
        assert!(norm.contains("this.age = age"), "got:\n{out}");
    }

    #[test]
    fn lowers_tsx_safely_with_apostrophes_and_expressions() {
        let src = r#"
const View = (props: { name: string }) => (
  <div className="box" disabled>It's {props.name as string}!</div>
);
export { View };
"#;
        let out = transpile_typescript(
            src,
            &TranspileOptions {
                tsx: true,
                mode: StripMode::Transform,
            },
        )
        .unwrap();
        assert_valid_js(&out, true);
        let norm = collapse_ws(&out);
        assert!(norm.contains("__eno_h(\"div\""), "got:\n{out}");
        assert!(norm.contains("className: \"box\""), "got:\n{out}");
        assert!(norm.contains("disabled: true"), "got:\n{out}");
        assert!(norm.contains("\"It's \", props.name, \"!\""), "got:\n{out}");
        assert!(out.contains("function __eno_h("), "got:\n{out}");
    }

    #[test]
    fn lowers_decorators_using_and_cts() {
        let dec_src = r#"
function sealed(target: Function, _ctx: ClassDecoratorContext) {
  Object.seal(target);
}
@sealed
export class Box {
  label: string = "ok";
}
"#;
        let dec_out = transpile_typescript(dec_src, &TranspileOptions::default()).unwrap();
        assert_valid_js(&dec_out, true);
        assert!(!dec_out.contains("@sealed"), "decorator was not lowered:\n{dec_out}");

        let cts_out = transpile_with_deno_ast(
            "type Pair<A, B> = [A, B];\nexport = { pair<A, B>(a: A, b: B): Pair<A, B> { return [a, b]; } };\n",
            MediaType::Cts,
            ModuleSpecifier::parse("file:///helper.cts").unwrap(),
            None,
            false,
        )
        .unwrap();
        assert_valid_js(&cts_out, false);
        assert!(cts_out.contains("module.exports ="), "got:\n{cts_out}");

        let strip_err = strip_typescript_types("enum E { A = 1 }", StripMode::Strip);
        assert!(strip_err.is_err());
        let strip_ok = strip_typescript_types("const x: number = 7;", StripMode::Strip).unwrap();
        assert_eq!(collapse_ws(&strip_ok), "const x = 7;");
    }

    #[test]
    fn preserves_non_ts_regex_and_ternary() {
        let src = r#"
const re = /foo\/bar/g;
const v = cond ? (a) : b;
const cmp = a < b && c > (d);
"#;
        let out = transpile_typescript(src, &TranspileOptions::default()).unwrap();
        assert_valid_js(&out, true);
        let norm = collapse_ws(&out);
        assert!(norm.contains("const re = /foo\\/bar/g;"), "got:\n{out}");
        assert!(norm.contains("const v = cond ? a : b;"), "got:\n{out}");
        assert!(norm.contains("const cmp = a < b && c > d;"), "got:\n{out}");
    }
}
