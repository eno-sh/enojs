use std::env;
use std::path::PathBuf;
use std::process::Command;

fn detect_git_sha() -> String {
    if let Ok(sha) = env::var("ENO_GIT_SHA") {
        let t = sha.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    if let Ok(out) = Command::new("git").args(["rev-parse", "--short=9", "HEAD"]).output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
    }
    "unknown".to_string()
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ENO_EDITION");
    println!("cargo:rerun-if-env-changed=ENO_EXPERIMENTAL");
    println!("cargo:rerun-if-env-changed=ENO_GIT_SHA");

    let has_js = env::var_os("CARGO_FEATURE_JS").is_some();
    let has_wasm = env::var_os("CARGO_FEATURE_WASM").is_some();
    let has_ai = env::var_os("CARGO_FEATURE_AI").is_some();
    let has_container = env::var_os("CARGO_FEATURE_CONTAINER").is_some();
    let has_vm = env::var_os("CARGO_FEATURE_VM").is_some();
    let has_node_std = env::var_os("CARGO_FEATURE_NODE_STD").is_some();
    let has_eno_std = env::var_os("CARGO_FEATURE_ENO_STD").is_some();

    let mut feats: Vec<&str> = Vec::new();
    if has_js {
        feats.push("js");
    }
    if has_wasm {
        feats.push("wasm");
    }
    if has_node_std {
        feats.push("node-std");
    }
    if has_eno_std {
        feats.push("eno-std");
    }
    if has_ai {
        feats.push("ai");
    }
    if has_container {
        feats.push("container");
    }
    if has_vm {
        feats.push("vm");
    }

    let computed_edition = if !has_js && has_wasm {
        "wasm"
    } else if has_js && has_ai && has_container {
        "epic"
    } else if has_js && has_ai {
        "core-ai"
    } else if has_js && has_container {
        "core-container"
    } else {
        "core"
    };

    let edition = env::var("ENO_EDITION")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| computed_edition.to_string());
    let experimental = env::var("ENO_EXPERIMENTAL")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let target = env::var("TARGET").unwrap_or_else(|_| "unknown".to_string());
    let profile = env::var("PROFILE").unwrap_or_else(|_| "unknown".to_string());
    let git_sha = detect_git_sha();

    println!("cargo:rustc-env=ENO_EDITION={edition}");
    println!("cargo:rustc-env=ENO_ENABLED_FEATURES={}", feats.join(","));
    println!("cargo:rustc-env=ENO_TARGET={target}");
    println!("cargo:rustc-env=ENO_PROFILE={profile}");
    println!("cargo:rustc-env=ENO_GIT_SHA={git_sha}");
    println!("cargo:rustc-env=ENO_EXPERIMENTAL={experimental}");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "linux" {
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN");
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/lib");
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/deps");
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/../lib/eno");
        if has_js {
            println!("cargo:rustc-link-arg=-Wl,--export-dynamic-symbol=napi_*");
            println!("cargo:rustc-link-arg=-Wl,--export-dynamic-symbol=node_api_*");
            if let Ok(manifest) = env::var("CARGO_MANIFEST_DIR") {
                let libjs_lib = PathBuf::from(manifest)
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .join("target/libjs-build/lib");
                println!("cargo:rustc-link-arg=-Wl,-rpath,{}", libjs_lib.display());
            }
        }
    } else if target_os == "macos" {
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path");
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/lib");
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/deps");
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../lib/eno");
        if has_js {
            println!("cargo:rustc-link-arg=-Wl,-export_dynamic");
        }
    }
}
