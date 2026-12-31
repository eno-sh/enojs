#[cfg(feature = "js")]
mod npm;
mod upgrade;
mod create;

use anyhow::Result;
use clap::{CommandFactory, Parser, Subcommand};
use eno_console::{ColorMode, should_color_stderr, should_color_stdout, style_with};
#[cfg(feature = "js")]
use eno_core::{EnoRuntime, RuntimeConfig, compiled_features};
#[cfg(feature = "js")]
use owo_colors::OwoColorize;
use owo_colors::Style;
#[cfg(feature = "js")]
use rustyline::DefaultEditor;
#[cfg(feature = "js")]
use rustyline::error::ReadlineError;
#[cfg(feature = "js")]
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[cfg(not(feature = "js"))]
fn compiled_features() -> Vec<&'static str> {
    let mut f = Vec::new();
    if cfg!(feature = "wasm") {
        f.push("wasm");
    }
    if cfg!(feature = "ai") {
        f.push("ai");
    }
    f
}

/// Minimal AK panic/demangle hooks required when `libwasm_engine` is linked without C++ `AK`/`LibJS`
/// (e.g., `wasm` edition on MSVC, where `link.exe` keeps exported/cold panic references).
#[cfg(all(feature = "wasm", not(feature = "js")))]
mod wasm_ak_shims {
    use core::ffi::c_void;

    #[unsafe(no_mangle)]
    pub extern "C" fn ladybird_set_rust_symbol_demangler(_demangler: *const c_void) {}

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn ladybird_rust_panic(
        _message: *const u8,
        _message_length: usize,
        _filename: *const u8,
        _filename_length: usize,
        _line: u32,
        _column: u32,
        _is_panicking: extern "C" fn() -> bool,
    ) {
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn ladybird_rust_panic_hook_returned() {}

    #[unsafe(no_mangle)]
    pub extern "C" fn ladybird_rust_panic_may_abort() {}

    #[unsafe(no_mangle)]
    pub extern "C" fn ladybird_rust_panic_will_abort() {}
}

#[derive(Parser)]
#[command(
    name = "eno",
    about = "Eno (enojs) — Fast JavaScript, TypeScript & WebAssembly runtime",
    long_about = "Eno (enojs) — Fast JavaScript, TypeScript, and WebAssembly runtime powered by Rust + Ladybird LibJS & LibWasm.\n\nWebsite:    https://eno.js.org\nRepository: https://github.com/eno-sh/enojs",
    after_help = "EXAMPLES:\n  eno app.ts                    Run a TypeScript/JavaScript/Wasm file\n  eno run dev                   Run a task from eno.json/eno.toml or package.json\n  eno -e \"console.log(1 + 1)\"   Evaluate inline JS/TS code\n  eno config init               Create eno.json (or --jsonc / --toml) in project dir\n  eno compile app.ts -o myapp   Compile into a standalone native executable\n\nLOADERS & PROJECT CONFIG:\n  Code:   .js, .mjs, .cjs, .ts, .mts, .cts, .jsx, .tsx, .wasm\n  Data:   .json, .jsonc, .toml, .yaml, .yml, .xml, .ini, .env, .conf\n  Assets: images/video/audio/fonts/text/etc. -> lazy EnoFile (with { type: ... } overrides)\n  Config: auto-discovers eno.json, eno.jsonc, or eno.toml in ancestor directories\n\nDocs & Guides: https://eno.js.org  |  Run `eno <command> --help` for subcommand options.",
    trailing_var_arg = true,
    disable_help_flag = true,
    disable_version_flag = true
)]
struct Cli {
    /// Print help
    #[arg(short = 'h', long = "help")]
    help: bool,

    /// Print version information
    #[arg(short = 'V', long = "version")]
    version: bool,

    /// Emit JSON output (used with --version)
    #[arg(long = "json")]
    json: bool,

    /// Evaluate inline JavaScript code
    #[arg(short = 'e', long = "eval", value_name = "CODE")]
    eval: Option<String>,

    /// Evaluate inline code and print its result
    #[arg(short = 'p', long = "print", value_name = "CODE")]
    print: Option<String>,

    /// Treat evaluated code or file explicitly as an ES module
    #[arg(short = 'm', long = "module")]
    module: bool,

    /// Treat file explicitly as CommonJS
    #[arg(long = "cjs")]
    cjs: bool,

    /// Syntax-check file without executing
    #[arg(short = 'c', long = "check")]
    check: bool,

    /// Disable ANSI color output
    #[arg(long = "no-color")]
    no_color: bool,

    /// Force ANSI color output
    #[arg(long = "color")]
    force_color: bool,

    /// Print compiled feature flags & subsystem overview
    #[arg(long = "features")]
    features: bool,

    /// Node/Deno/Bun compatibility flags (TypeScript & permissions are enabled natively)
    #[allow(dead_code)]
    #[arg(long = "experimental-strip-types", hide = true)]
    compat_strip_types: bool,
    #[allow(dead_code)]
    #[arg(long = "no-warnings", hide = true)]
    compat_no_warnings: bool,
    #[allow(dead_code)]
    #[arg(long = "allow-all", short = 'A', hide = true)]
    compat_allow_all: bool,
    #[allow(dead_code)]
    #[arg(long = "allow-read", hide = true)]
    compat_allow_read: bool,
    #[allow(dead_code)]
    #[arg(long = "allow-write", hide = true)]
    compat_allow_write: bool,
    #[allow(dead_code)]
    #[arg(long = "allow-net", hide = true)]
    compat_allow_net: bool,
    #[allow(dead_code)]
    #[arg(long = "allow-env", hide = true)]
    compat_allow_env: bool,
    #[allow(dead_code)]
    #[arg(long = "allow-run", hide = true)]
    compat_allow_run: bool,
    #[allow(dead_code)]
    #[arg(long = "bun", hide = true)]
    compat_bun: bool,

    #[command(subcommand)]
    command: Option<Commands>,

    /// Script path or npm bin/script name followed by arguments
    #[arg(value_name = "SCRIPT_OR_ARGS")]
    rest: Vec<String>,
}

#[derive(Subcommand)]
enum Commands {
    /// Run a JavaScript/TypeScript file, package.json script, or node_modules/.bin command
    #[command(trailing_var_arg = true, disable_help_flag = true)]
    Run {
        #[arg(short = 'h', long = "help")]
        help: bool,
        #[arg(value_name = "FILE_OR_SCRIPT_AND_ARGS")]
        args: Vec<String>,
    },
    /// Run tests in a file or package.json "test" script
    #[command(trailing_var_arg = true, disable_help_flag = true)]
    Test {
        #[arg(short = 'h', long = "help")]
        help: bool,
        #[arg(value_name = "FILE_AND_ARGS")]
        args: Vec<String>,
    },
    /// Evaluate inline JavaScript expression
    Eval {
        code: String,
    },
    /// Start interactive JavaScript REPL
    Repl,
    /// Create a new project from a template
    #[command(trailing_var_arg = true)]
    Create {
        /// Scaffolder name or npm package specifier
        template: Option<String>,
        /// Project name/directory
        name: Option<String>,
        /// Additional arguments passed to the npm scaffolder
        #[arg(value_name = "SCAFFOLDER_ARGS")]
        args: Vec<String>,
    },
    /// Initialize a new package.json in the current directory
    Init {
        #[arg(short = 'y', long = "yes")]
        yes: bool,
    },
    /// Install dependencies from package.json / package-lock.json or add new packages
    #[command(alias = "i")]
    Install {
        #[arg(short = 'D', long = "save-dev", visible_alias = "dev")]
        dev: bool,
        #[arg(short = 'O', long = "save-optional", visible_alias = "optional")]
        optional: bool,
        #[arg(short = 'E', long = "save-exact", visible_alias = "exact")]
        exact: bool,
        #[arg(long = "frozen-lockfile")]
        frozen_lockfile: bool,
        specs: Vec<String>,
    },
    /// Clean install exact versions from package-lock.json
    Ci,
    /// Add one or more packages to package.json and install them
    Add {
        #[arg(short = 'D', long = "dev", visible_alias = "save-dev")]
        dev: bool,
        #[arg(short = 'O', long = "save-optional", visible_alias = "optional")]
        optional: bool,
        #[arg(short = 'E', long = "exact", visible_alias = "save-exact")]
        exact: bool,
        #[arg(required = true)]
        specs: Vec<String>,
    },
    /// Remove packages from package.json and prune node_modules
    #[command(alias = "rm")]
    Remove {
        #[arg(required = true)]
        pkgs: Vec<String>,
    },
    /// Update dependencies matching package.json ranges
    #[command(alias = "up")]
    Update {
        pkgs: Vec<String>,
    },
    /// Upgrade the eno runtime binary from GitHub Releases
    #[command(disable_help_flag = true)]
    Upgrade {
        #[arg(short = 'h', long = "help")]
        help: bool,
        /// Target release version or tag (defaults to latest)
        #[arg(long = "version", value_name = "VERSION")]
        version: Option<String>,
        /// Target edition (go, wasm, core-ai, core-container, epic)
        #[arg(long = "edition", value_name = "EDITION")]
        edition: Option<String>,
        /// Check for updates without installing
        #[arg(long = "check")]
        check: bool,
        /// Reinstall even if already at the target version and edition
        #[arg(long = "force")]
        force: bool,
        /// Override GitHub repository (owner/repo)
        #[arg(long = "repo", value_name = "OWNER/REPO")]
        repo: Option<String>,
    },
    /// Execute a local or registry package binary
    #[command(aliases = ["x", "dlx"], trailing_var_arg = true, disable_help_flag = true)]
    Exec {
        #[arg(short = 'h', long = "help")]
        help: bool,
        #[arg(value_name = "PACKAGE_AND_ARGS")]
        args: Vec<String>,
    },
    /// Compile an entry script and its dependencies into a standalone native executable
    Compile {
        /// Entry JavaScript/TypeScript file (defaults to `entry` in eno.json/eno.toml)
        entry: Option<PathBuf>,
        /// Output executable path
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
        /// Target platform (linux-x64, linux-arm64, windows-x64, macos-arm64, macos-x64)
        #[arg(long = "target")]
        target: Option<String>,
        /// Extra files or directories to embed into the virtual filesystem
        #[arg(long = "embed")]
        embed: Vec<PathBuf>,
        /// Minify transpiled JavaScript
        #[arg(long = "minify")]
        minify: bool,
        /// Optional runtime features to include (e.g. ai)
        #[arg(long = "features")]
        features: Vec<String>,
        /// Custom slim eno runtime stub binary path
        #[arg(long = "stub")]
        stub: Option<PathBuf>,
        /// Show detailed bundle table
        #[arg(short = 'v', long = "verbose")]
        verbose: bool,
    },
    /// Inspect or initialize project configuration (eno.json / eno.jsonc / eno.toml)
    Config {
        #[command(subcommand)]
        action: Option<ConfigAction>,
    },
}

#[derive(Subcommand)]
enum ConfigAction {
    /// Initialize a project config file (default: eno.json)
    Init {
        /// Create eno.toml instead of eno.json
        #[arg(long = "toml")]
        toml: bool,
        /// Create eno.jsonc instead of eno.json
        #[arg(long = "jsonc")]
        jsonc: bool,
        /// Overwrite an existing config file
        #[arg(short = 'f', long = "force")]
        force: bool,
    },
    /// Print the active resolved project configuration
    Show {
        /// Emit raw JSON output
        #[arg(long = "json")]
        json: bool,
    },
    /// Print the path to the nearest discovered project config file
    Path,
}

fn resolve_color_mode(cli: &Cli) -> ColorMode {
    if cli.no_color {
        ColorMode::Never
    } else if cli.force_color {
        ColorMode::Always
    } else {
        ColorMode::Auto
    }
}

fn edition_display() -> String {
    let edition = option_env!("ENO_EDITION").unwrap_or("go");
    let exp = option_env!("ENO_EXPERIMENTAL") == Some("true");
    let base = if edition == "epic" {
        let mut addons: Vec<&str> = Vec::new();
        if cfg!(feature = "ai") {
            addons.push("ai");
        }
        if cfg!(feature = "container") {
            addons.push("container");
        }
        if cfg!(feature = "vm") {
            addons.push("vm");
        }
        if addons.is_empty() {
            "epic".to_string()
        } else {
            format!("epic: {}", addons.join(", "))
        }
    } else {
        edition.to_string()
    };
    if exp {
        format!("{base} (experimental)")
    } else {
        base
    }
}

fn print_version_banner(color_mode: ColorMode, json_output: bool) {
    let eno_ver = env!("CARGO_PKG_VERSION");
    let edition = option_env!("ENO_EDITION").unwrap_or("go");
    let target = option_env!("ENO_TARGET").unwrap_or("unknown");
    let profile = option_env!("ENO_PROFILE").unwrap_or(if cfg!(debug_assertions) { "debug" } else { "release" });
    let git_sha = option_env!("ENO_GIT_SHA").unwrap_or("unknown");
    let experimental = option_env!("ENO_EXPERIMENTAL") == Some("true");
    let features_raw = option_env!("ENO_ENABLED_FEATURES").unwrap_or("");
    let features: Vec<&str> = features_raw.split(',').filter(|s| !s.is_empty()).collect();

    if json_output {
        let payload = serde_json::json!({
            "name": "eno",
            "version": eno_ver,
            "edition": edition,
            "experimental": experimental,
            "features": features,
            "target": target,
            "profile": profile,
            "git_sha": git_sha,
            "homepage": "https://eno.js.org",
            "repository": "https://github.com/eno-sh/enojs",
            "engines": {
                "libjs": if cfg!(feature = "js") { serde_json::json!("Ladybird 3b15a9f2d") } else { serde_json::Value::Null },
                "libwasm": if cfg!(feature = "wasm") { serde_json::json!("Ladybird 3b15a9f2d") } else { serde_json::Value::Null },
                "typescript": if cfg!(feature = "js") { serde_json::json!("TypeScript") } else { serde_json::Value::Null },
            }
        });
        println!("{payload}");
        return;
    }

    let colors = should_color_stdout(color_mode);
    let head = format!("eno {eno_ver} ({} | {target})", edition_display());
    println!("{}", style_with(&head, Style::new().bold(), colors));
    if cfg!(feature = "js") {
        println!(
            "{} {}",
            style_with("libjs", Style::new().cyan().bold(), colors),
            "Ladybird 3b15a9f2d"
        );
    }
    if cfg!(feature = "wasm") {
        println!(
            "{} {}",
            style_with("libwasm", Style::new().cyan().bold(), colors),
            "Ladybird 3b15a9f2d"
        );
    }
    if cfg!(feature = "js") {
        println!(
            "{} {}",
            style_with("typescript", Style::new().cyan().bold(), colors),
            "TypeScript"
        );
    }
    println!(
        "{} {} ({profile}, sha {git_sha})",
        style_with("edition", Style::new().cyan().bold(), colors),
        edition
    );
    println!(
        "{} https://eno.js.org",
        style_with("website", Style::new().cyan().bold(), colors),
    );
    let dim = Style::new().bright_black().dimmed();
    println!(
        "{} {} {}",
        style_with("Made with", dim, colors),
        style_with("♥", Style::new().red(), colors),
        style_with("in India by Aman Mohammed", dim, colors),
    );
}

fn print_err(color_mode: ColorMode, err: &anyhow::Error) {
    let use_color = should_color_stderr(color_mode);
    let prefix = style_with("error:", Style::new().red().bold(), use_color);
    let body = style_with(&err.to_string(), Style::new().red(), use_color);
    eprintln!("{prefix} {body}");
}

fn shim_program_kind() -> Option<&'static str> {
    let arg0 = std::env::args_os().next()?;
    let name = Path::new(&arg0).file_stem()?.to_str()?;
    match name {
        "node" => Some("node"),
        "bun" => Some("bun"),
        _ => None,
    }
}

fn preprocess_shim_args() -> Option<Vec<String>> {
    let raw: Vec<String> = std::env::args().collect();
    let kind = shim_program_kind()?;
    let mut out = Vec::with_capacity(raw.len());
    if let Some(first) = raw.first() {
        out.push(first.clone());
    }
    let mut seen_positional = false;
    let mut skip_next = false;
    for arg in raw.iter().skip(1) {
        if skip_next {
            skip_next = false;
            continue;
        }
        if !seen_positional {
            if arg == "--" {
                seen_positional = true;
                out.push(arg.clone());
                continue;
            }
            if arg == "-v" || arg == "--version" {
                println!("{}", if kind == "bun" { "1.2.0" } else { "v22.23.4" });
                std::process::exit(0);
            }
            if arg == "--input-type=module" {
                out.push("--module".to_string());
                continue;
            }
            if arg == "--input-type=commonjs" {
                out.push("--cjs".to_string());
                continue;
            }
            if matches!(
                arg.as_str(),
                "--max-old-space-size" | "--dns-result-order" | "--conditions"
            ) {
                skip_next = true;
                continue;
            }
            if arg == "--bun"
                || arg == "--enable-source-maps"
                || arg == "--no-deprecation"
                || arg == "--trace-warnings"
                || arg == "--preserve-symlinks"
                || arg == "--expose-gc"
                || arg.starts_with("--max-old-space-size=")
                || arg.starts_with("--dns-result-order=")
                || arg.starts_with("--conditions=")
                || arg.starts_with("--experimental-")
            {
                continue;
            }
            if !arg.starts_with('-') {
                seen_positional = true;
            }
        }
        out.push(arg.clone());
    }
    Some(out)
}

fn main() -> ExitCode {
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    if std::env::var_os("LIBJS_JIT").is_none() {
        // Default to 1 JIT compile thread on Linux ARM64 so LibJS JIT Zones + LibGC fit inside 39-bit (512 GiB) user VA.
        unsafe { std::env::set_var("LIBJS_JIT", "compile-threads=1") };
    }

    // Zero-extraction self-boot hook for `eno compile` standalone binaries.
    #[cfg(feature = "js")]
    match eno_core::vfs::EnoVfs::try_from_current_exe() {
        Ok(Some(vfs)) => {
            let _ = eno_core::vfs::init_global_vfs(vfs.clone());
            let mut user_args = vec![vfs.entry_point().to_string()];
            user_args.extend(std::env::args().skip(1));
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to build Tokio runtime");
            let local = tokio::task::LocalSet::new();
            let res = local.block_on(&rt, async move {
                let runtime = EnoRuntime::new(RuntimeConfig {
                    args: user_args,
                    color_mode: ColorMode::Auto,
                })?;
                let run_res = runtime.run_file(Path::new(vfs.entry_point()), None).await;
                runtime.shutdown().await;
                run_res
            });
            return match res {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("{err:#}");
                    ExitCode::FAILURE
                }
            };
        }
        Ok(None) => {}
        Err(err) => {
            print_err(
                ColorMode::Auto,
                &anyhow::anyhow!("Corrupt ENOCMP01 standalone bundle: {err}"),
            );
            return ExitCode::FAILURE;
        }
    }

    let cli = if let Some(filtered) = preprocess_shim_args() {
        Cli::parse_from(filtered)
    } else {
        Cli::parse()
    };
    if cli.help {
        let mut cmd = Cli::command();
        let _ = cmd.print_help();
        println!();
        return ExitCode::SUCCESS;
    }
    let color_mode = resolve_color_mode(&cli);

    if cli.version {
        print_version_banner(color_mode, cli.json);
        return ExitCode::SUCCESS;
    }

    if cli.features {
        let engine_label = match (cfg!(feature = "js"), cfg!(feature = "wasm")) {
            (true, true) => "JavaScript + WebAssembly",
            (true, false) => "JavaScript",
            (false, true) => "WebAssembly",
            (false, false) => "none",
        };
        println!(
            "eno {} (edition: {}, engine: {engine_label})",
            env!("CARGO_PKG_VERSION"),
            option_env!("ENO_EDITION").unwrap_or("go"),
        );
        println!("compiled features: {:?}", compiled_features());
        return ExitCode::SUCCESS;
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("failed to build Tokio runtime");
    let local = tokio::task::LocalSet::new();

    let res = local.block_on(&rt, async_main(cli, color_mode));
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            #[cfg(feature = "js")]
            if let Some(child) = err.downcast_ref::<npm::ChildExitError>() {
                let code = child.0.clamp(1, 255) as u8;
                return ExitCode::from(code);
            }
            print_err(color_mode, &err);
            ExitCode::from(1)
        }
    }
}

async fn run_file_with_shims(
    file: &Path,
    full_args: Vec<String>,
    force_module: Option<bool>,
    check_only: bool,
    color_mode: ColorMode,
) -> Result<()> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    #[cfg(feature = "wasm")]
    if is_wasm_file(file) && !check_only {
        let cwd_canon = std::fs::canonicalize(&cwd).unwrap_or_else(|_| cwd.clone());
        let code = eno_wasm::run_wasm_file(
            file,
            eno_wasm::WasiConfig {
                args: full_args,
                env: std::env::vars().collect(),
                preopens: vec![
                    ("/".to_string(), cwd_canon.clone()),
                    (cwd_canon.to_string_lossy().into_owned(), cwd_canon),
                    ("/tmp".to_string(), std::env::temp_dir()),
                ],
                inherit_stdio: true,
            },
        )?;
        if code != 0 {
            std::process::exit(code);
        }
        return Ok(());
    }

    #[cfg(not(feature = "js"))]
    {
        let _ = (force_module, check_only, color_mode, cwd);
        anyhow::bail!(
            "This `wasm` edition of eno only executes .wasm modules (JavaScript / LibJS is excluded): {}",
            file.display()
        );
    }

    #[cfg(feature = "js")]
    {
        let mut bin_dirs = npm::collect_ancestor_bin_dirs(&cwd);
        if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
            for d in npm::collect_ancestor_bin_dirs(parent) {
                if !bin_dirs.contains(&d) {
                    bin_dirs.push(d);
                }
            }
        }
        let _shim = npm::install_runtime_path_shims(&bin_dirs)?;

        let runtime = EnoRuntime::new(RuntimeConfig {
            args: full_args,
            color_mode,
        })?;
        let res = if check_only {
            runtime.check_file(file, force_module)
        } else {
            runtime.run_file(file, force_module).await
        };
        runtime.shutdown().await;
        res
    }
}

fn looks_like_explicit_file(token: &str) -> bool {
    let p = Path::new(token);
    token.contains('/') || token.contains('\\') || p.is_file()
}

fn is_wasm_file(path: &Path) -> bool {
    if path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("wasm"))
    {
        return true;
    }
    if let Ok(mut f) = std::fs::File::open(path) {
        use std::io::Read as _;
        let mut magic = [0u8; 4];
        if f.read_exact(&mut magic).is_ok() {
            return magic == [0x00, 0x61, 0x73, 0x6d];
        }
    }
    false
}

async fn resolve_and_run_target(
    first: &str,
    rest_args: &[String],
    force_module: Option<bool>,
    check_only: bool,
    color_mode: ColorMode,
    prefer_script: bool,
) -> Result<()> {
    if looks_like_explicit_file(first) {
        let mut full_args = vec![first.to_string()];
        full_args.extend(rest_args.iter().cloned());
        return run_file_with_shims(Path::new(first), full_args, force_module, check_only, color_mode)
            .await;
    }

    #[cfg(feature = "js")]
    {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let active_task = std::env::var("ENO_ACTIVE_TASK").ok();
        if let Ok(Some(proj_cfg)) = eno_core::project_config::discover_project_config(Some(&cwd)) {
            eno_core::project_config::apply_project_env_defaults(&proj_cfg);
            if active_task.as_deref() != Some(first) {
                if let Some(cmd_str) = proj_cfg.config.tasks.get(first) {
                    return npm::run_project_task(&proj_cfg.dir, first, cmd_str, rest_args);
                }
            }
        }
        let bin_opt = npm::find_bin_in_ancestors(&cwd, first);
        let pkg_opt = npm::find_upward_package_json(&cwd);

        if let Some((pkg_dir, pkg_json)) = &pkg_opt {
            if let Some(script) = npm::get_package_script(pkg_json, first) {
                if !prefer_script && bin_opt.is_some() && script.trim() == first {
                    let bin_path = bin_opt.expect("checked is_some");
                    return npm::exec_bin_target(&bin_path, rest_args, force_module, check_only, color_mode)
                        .await;
                }
                return npm::run_package_script(pkg_dir, pkg_json, first, rest_args).await;
            }
        }

        if let Some(bin_path) = bin_opt {
            return npm::exec_bin_target(&bin_path, rest_args, force_module, check_only, color_mode).await;
        }
    }
    #[cfg(not(feature = "js"))]
    let _ = prefer_script;

    let mut full_args = vec![first.to_string()];
    full_args.extend(rest_args.iter().cloned());
    run_file_with_shims(Path::new(first), full_args, force_module, check_only, color_mode).await
}

#[cfg(not(feature = "js"))]
async fn async_main(cli: Cli, color_mode: ColorMode) -> Result<()> {
    let _ = (cli.module, cli.cjs, cli.eval, cli.print);
    match cli.command {
        Some(Commands::Run { help, args }) => {
            if help || args.is_empty() {
                print_subcommand_help("run");
                return Ok(());
            }
            resolve_and_run_target(&args[0], &args[1..], None, cli.check, color_mode, true).await
        }
        Some(Commands::Upgrade {
            help,
            version,
            edition,
            check,
            force,
            repo,
        }) => {
            if help {
                print_subcommand_help("upgrade");
                return Ok(());
            }
            upgrade::cmd_upgrade(upgrade::UpgradeOptions {
                version,
                edition,
                check,
                force,
                repo,
            })
            .await
        }
        None => {
            if let Some(first) = cli.rest.first() {
                resolve_and_run_target(first, &cli.rest[1..], None, cli.check, color_mode, false)
                    .await
            } else {
                anyhow::bail!("This `wasm` edition of eno requires a .wasm file path (e.g. `eno app.wasm`).")
            }
        }
        Some(_) => anyhow::bail!("Subcommand requires the `js` feature (not included in the `wasm` edition)."),
    }
}

#[cfg(feature = "js")]
async fn async_main(cli: Cli, color_mode: ColorMode) -> Result<()> {
    let force_module = if cli.module {
        Some(true)
    } else if cli.cjs {
        Some(false)
    } else {
        None
    };

    if let Some(code) = cli.print {
        let runtime = EnoRuntime::new(RuntimeConfig {
            args: cli.rest,
            color_mode,
        })?;
        let res = runtime.run_eval(&code, cli.module).await;
        let out = match res {
            Ok(val) => {
                let colors = should_color_stdout(color_mode);
                println!("{}", runtime.inspect_value(val, colors));
                Ok(())
            }
            Err(e) => Err(e),
        };
        runtime.shutdown().await;
        return out;
    }

    if let Some(code) = cli.eval {
        let runtime = EnoRuntime::new(RuntimeConfig {
            args: cli.rest,
            color_mode,
        })?;
        let res = runtime.run_eval(&code, cli.module).await;
        runtime.shutdown().await;
        res?;
        return Ok(());
    }

    match cli.command {
        Some(Commands::Eval { code }) => {
            let runtime = EnoRuntime::new(RuntimeConfig {
                args: Vec::new(),
                color_mode,
            })?;
            let res = runtime.run_eval(&code, cli.module).await;
            runtime.shutdown().await;
            res?;
            Ok(())
        }
        Some(Commands::Run { help, args }) => {
            if help {
                print_subcommand_help("run");
                return Ok(());
            }
            if args.is_empty() {
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                if let Ok(Some(proj_cfg)) = eno_core::project_config::discover_project_config(Some(&cwd)) {
                    eno_core::project_config::apply_project_env_defaults(&proj_cfg);
                    if let Some(ref entry) = proj_cfg.config.entry {
                        let entry_path = proj_cfg.dir.join(entry);
                        let full_args = vec![entry_path.to_string_lossy().into_owned()];
                        return run_file_with_shims(&entry_path, full_args, force_module, cli.check, color_mode).await;
                    }
                }
                print_subcommand_help("run");
                return Ok(());
            }
            resolve_and_run_target(&args[0], &args[1..], force_module, cli.check, color_mode, true)
                .await
        }
        Some(Commands::Test { help, args }) => {
            if help {
                print_subcommand_help("test");
                return Ok(());
            }
            if let Some(first) = args.first() {
                let p = Path::new(first);
                if looks_like_explicit_file(first) || !npm::find_upward_package_json(&std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))).is_some_and(|(_, pj)| npm::get_package_script(&pj, "test").is_some()) {
                    run_file_with_shims(p, args.clone(), force_module, cli.check, color_mode).await
                } else {
                    resolve_and_run_target("test", &args, force_module, cli.check, color_mode, true)
                        .await
                }
            } else {
                resolve_and_run_target("test", &[], force_module, cli.check, color_mode, true)
                    .await
            }
        }
        Some(Commands::Create { template, name, args }) => {
            create::handle_create(template, name, args, color_mode).await
        }
        Some(Commands::Init { yes }) => npm::cmd_init(npm::InitOptions { yes }),
        Some(Commands::Install {
            dev,
            optional,
            exact,
            frozen_lockfile,
            specs,
        }) => {
            npm::cmd_install(npm::InstallOptions {
                specs,
                dev,
                optional,
                exact,
                frozen_lockfile,
            })
            .await
        }
        Some(Commands::Ci) => npm::cmd_ci().await,
        Some(Commands::Add {
            dev,
            optional,
            exact,
            specs,
        }) => {
            npm::cmd_install(npm::InstallOptions {
                specs,
                dev,
                optional,
                exact,
                frozen_lockfile: false,
            })
            .await
        }
        Some(Commands::Remove { pkgs }) => npm::cmd_remove(&pkgs).await,
        Some(Commands::Update { pkgs }) => npm::cmd_update(&pkgs).await,
        Some(Commands::Upgrade {
            help,
            version,
            edition,
            check,
            force,
            repo,
        }) => {
            if help {
                print_subcommand_help("upgrade");
                return Ok(());
            }
            upgrade::cmd_upgrade(upgrade::UpgradeOptions {
                version,
                edition,
                check,
                force,
                repo,
            })
            .await
        }
        Some(Commands::Exec { help, args }) => {
            if help || args.is_empty() {
                print_subcommand_help("exec");
                return Ok(());
            }
            npm::cmd_exec(&args[0], &args[1..], force_module, color_mode).await
        }
        Some(Commands::Compile {
            entry,
            output,
            target,
            embed,
            minify,
            features,
            stub,
            verbose,
        }) => {
            let proj_cfg = eno_core::project_config::discover_project_config(None)?;
            let comp_defaults = proj_cfg.as_ref().and_then(|c| c.config.compile.as_ref());
            let resolved_entry = match entry {
                Some(p) => p,
                None => {
                    if let Some(ref cfg) = proj_cfg {
                        if let Some(ref e) = cfg.config.entry {
                            cfg.dir.join(e)
                        } else {
                            anyhow::bail!("No entry specified and no `entry` field found in {}", cfg.path.display());
                        }
                    } else {
                        anyhow::bail!("No entry file specified (pass <ENTRY> or configure `entry` in eno.json)");
                    }
                }
            };
            let resolved_output = output
                .or_else(|| {
                    comp_defaults
                        .and_then(|c| c.output.as_ref())
                        .map(|o| proj_cfg.as_ref().map(|c| c.dir.join(o)).unwrap_or_else(|| PathBuf::from(o)))
                })
                .unwrap_or_else(|| PathBuf::from("app"));
            let resolved_target = target.or_else(|| comp_defaults.and_then(|c| c.target.clone()));
            let resolved_minify = minify || comp_defaults.and_then(|c| c.minify).unwrap_or(false);
            let resolved_embed = if embed.is_empty() {
                comp_defaults
                    .map(|c| {
                        c.embed
                            .iter()
                            .map(|p| proj_cfg.as_ref().map(|cfg| cfg.dir.join(p)).unwrap_or_else(|| PathBuf::from(p)))
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                embed
            };
            let resolved_features = if features.is_empty() {
                comp_defaults.map(|c| c.features.clone()).unwrap_or_default()
            } else {
                features
            };
            let compiled_target = match resolved_target {
                Some(ref t) => eno_compile::CompileTarget::parse(t)?,
                None => eno_compile::CompileTarget::current_host(),
            };
            let report = eno_compile::compile_binary(&eno_compile::CompileOptions {
                entry: resolved_entry,
                output: resolved_output,
                target: compiled_target,
                embed: resolved_embed,
                minify: resolved_minify,
                features: resolved_features,
                stub,
                verbose,
            })?;
            if verbose {
                println!(
                    "Entry: {} | Binary: {} ({} bytes, VFS {} bytes)",
                    report.entry_virtual_path,
                    report.output_path.display(),
                    report.total_binary_bytes,
                    report.vfs_bytes
                );
                for e in &report.entries {
                    println!(
                        "  {:<36} {:>8} -> {:>8} bytes  [{}, {}]",
                        e.virtual_path, e.raw_size, e.compressed_size, e.compression, e.mime_type
                    );
                }
            } else {
                println!(
                    "Compiled {} ({} bytes)",
                    report.output_path.display(),
                    report.total_binary_bytes
                );
            }
            Ok(())
        }
        Some(Commands::Config { action }) => {
            handle_config_command(action)
        }
        Some(Commands::Repl) => {
            let runtime = EnoRuntime::new(RuntimeConfig {
                args: Vec::new(),
                color_mode,
            })?;
            let res = run_repl(&runtime, color_mode).await;
            runtime.shutdown().await;
            res
        }
        None => {
            if let Some(first) = cli.rest.first() {
                resolve_and_run_target(
                    first,
                    &cli.rest[1..],
                    force_module,
                    cli.check,
                    color_mode,
                    false,
                )
                .await
            } else if std::io::stdin().is_terminal() {
                let runtime = EnoRuntime::new(RuntimeConfig {
                    args: Vec::new(),
                    color_mode,
                })?;
                let res = run_repl(&runtime, color_mode).await;
                runtime.shutdown().await;
                res
            } else {
                let mut buf = String::new();
                std::io::stdin().read_to_string(&mut buf)?;
                let runtime = EnoRuntime::new(RuntimeConfig {
                    args: Vec::new(),
                    color_mode,
                })?;
                let res = runtime.run_eval(&buf, cli.module).await;
                runtime.shutdown().await;
                res?;
                Ok(())
            }
        }
    }
}

fn print_subcommand_help(name: &str) {
    let mut cmd = Cli::command();
    if let Some(sub) = cmd.find_subcommand_mut(name) {
        let _ = sub.print_help();
        println!();
    } else {
        let _ = cmd.print_help();
        println!();
    }
}

#[cfg(feature = "js")]
fn handle_config_command(action: Option<ConfigAction>) -> Result<()> {
    use eno_core::project_config::{
        CONFIG_FILENAMES, discover_project_config, render_starter_config,
    };

    match action.unwrap_or(ConfigAction::Show { json: false }) {
        ConfigAction::Init { toml, jsonc, force } => {
            let cwd = std::env::current_dir()?;
            let (filename, fmt) = if toml {
                ("eno.toml", "toml")
            } else if jsonc {
                ("eno.jsonc", "jsonc")
            } else {
                ("eno.json", "json")
            };
            let target = cwd.join(filename);
            if !force {
                for existing in CONFIG_FILENAMES {
                    let p = cwd.join(existing);
                    if p.exists() {
                        println!(
                            "Project config already exists at {} (pass --force to overwrite)",
                            p.display()
                        );
                        return Ok(());
                    }
                }
            }
            let proj_name = cwd
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("my-eno-app");
            let content = render_starter_config(fmt, proj_name);
            std::fs::write(&target, content)?;
            println!("Wrote {}", target.display());
            Ok(())
        }
        ConfigAction::Path => {
            let Some(loaded) = discover_project_config(None)? else {
                anyhow::bail!(
                    "No eno.json, eno.jsonc, or eno.toml found in current or parent directories"
                );
            };
            println!("{}", loaded.path.display());
            Ok(())
        }
        ConfigAction::Show { json } => {
            let loaded = discover_project_config(None)?;
            if json {
                let payload = match loaded {
                    Some(cfg) => serde_json::json!({
                        "path": cfg.path,
                        "dir": cfg.dir,
                        "config": cfg.raw,
                    }),
                    None => serde_json::json!({
                        "path": serde_json::Value::Null,
                        "dir": serde_json::Value::Null,
                        "config": serde_json::json!({}),
                    }),
                };
                println!("{}", serde_json::to_string_pretty(&payload)?);
                return Ok(());
            }
            let Some(cfg) = loaded else {
                println!(
                    "No eno.json, eno.jsonc, or eno.toml found. Run `eno config init` to create one."
                );
                return Ok(());
            };
            println!("Config: {}", cfg.path.display());
            println!("Root:   {}", cfg.dir.display());
            println!("{}", serde_json::to_string_pretty(&cfg.raw)?);
            Ok(())
        }
    }
}

#[cfg(feature = "js")]
async fn run_repl(runtime: &EnoRuntime, color_mode: ColorMode) -> Result<()> {
    let use_color = should_color_stdout(color_mode);
    println!(
        "{}",
        style_with(
            &format!("Eno {} — type .help or .exit", env!("CARGO_PKG_VERSION")),
            Style::new().cyan().bold(),
            use_color
        )
    );

    let mut editor = DefaultEditor::new()?;
    let prompt = if use_color {
        format!("{} ", "eno>".cyan().bold())
    } else {
        "eno> ".to_string()
    };

    loop {
        match editor.readline(&prompt) {
            Ok(line) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let _ = editor.add_history_entry(&line);
                match trimmed {
                    ".exit" | ".quit" => break,
                    ".help" => {
                        println!("REPL commands:");
                        println!("  .help      Show REPL help");
                        println!("  .features  List compiled Phase 1 features");
                        println!("  .gc        Trigger LibGC garbage collection");
                        println!("  .exit      Exit REPL");
                        continue;
                    }
                    ".features" => {
                        println!("features: {:?}", compiled_features());
                        continue;
                    }
                    ".gc" => {
                        runtime.vm().collect_garbage();
                        println!("GC complete");
                        continue;
                    }
                    _ => {}
                }

                match runtime.eval_repl(&line).await {
                    Ok(val) => {
                        println!("{}", runtime.inspect_value(val, use_color));
                    }
                    Err(err) => {
                        print_err(color_mode, &err);
                    }
                }
            }
            Err(ReadlineError::Interrupted) | Err(ReadlineError::Eof) => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_npm_and_bun_compat_forms() {
        let astro_cli = Cli::try_parse_from(["eno", "--bun", "astro", "dev", "--port", "4395"]).unwrap();
        assert!(astro_cli.compat_bun);
        assert!(!astro_cli.help);
        assert!(astro_cli.command.is_none());
        assert_eq!(astro_cli.rest, vec!["astro", "dev", "--port", "4395"]);

        let astro_help = Cli::try_parse_from(["eno", "astro", "--help"]).unwrap();
        assert!(!astro_help.help);
        assert_eq!(astro_help.rest, vec!["astro", "--help"]);

        let top_help = Cli::try_parse_from(["eno", "--help"]).unwrap();
        assert!(top_help.help);

        let run_cli = Cli::try_parse_from(["eno", "run", "dev", "--port", "4395"]).unwrap();
        match run_cli.command {
            Some(Commands::Run { help, args }) => {
                assert!(!help);
                assert_eq!(args, vec!["dev", "--port", "4395"]);
            }
            _ => panic!("expected Run subcommand"),
        }

        let add_cli = Cli::try_parse_from(["eno", "add", "-D", "typescript@^5.0.0"]).unwrap();
        match add_cli.command {
            Some(Commands::Add { dev, specs, .. }) => {
                assert!(dev);
                assert_eq!(specs, vec!["typescript@^5.0.0"]);
            }
            _ => panic!("expected Add subcommand"),
        }

        let exec_cli = Cli::try_parse_from(["eno", "x", "cowsay", "--help"]).unwrap();
        match exec_cli.command {
            Some(Commands::Exec { help, args }) => {
                assert!(!help);
                assert_eq!(args, vec!["cowsay", "--help"]);
            }
            _ => panic!("expected Exec subcommand"),
        }

        let exec_help = Cli::try_parse_from(["eno", "x", "--help"]).unwrap();
        match exec_help.command {
            Some(Commands::Exec { help, args }) => {
                assert!(help);
                assert!(args.is_empty());
            }
            _ => panic!("expected Exec help"),
        }

        let cfg_cli = Cli::try_parse_from(["eno", "config", "init", "--toml", "--force"]).unwrap();
        match cfg_cli.command {
            Some(Commands::Config {
                action: Some(ConfigAction::Init { toml, jsonc, force }),
            }) => {
                assert!(toml);
                assert!(!jsonc);
                assert!(force);
            }
            _ => panic!("expected Config Init subcommand"),
        }

        let upg_cli = Cli::try_parse_from(["eno", "upgrade", "--check", "--edition", "core-ai"]).unwrap();
        match upg_cli.command {
            Some(Commands::Upgrade {
                check,
                edition,
                force,
                ..
            }) => {
                assert!(check);
                assert!(!force);
                assert_eq!(edition.as_deref(), Some("core-ai"));
            }
            _ => panic!("expected Upgrade subcommand"),
        }
    }
}
