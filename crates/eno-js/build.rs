use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_tool(name: &str) -> String {
    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            let cand = dir.join(name);
            if cand.is_file() {
                return cand.to_string_lossy().into_owned();
            }
            #[cfg(windows)]
            {
                let exe = dir.join(format!("{name}.exe"));
                if exe.is_file() {
                    return exe.to_string_lossy().into_owned();
                }
            }
        }
    }
    if let Ok(home) = env::var("HOME") {
        let local = PathBuf::from(home).join(".local/bin").join(name);
        if local.is_file() {
            return local.to_string_lossy().into_owned();
        }
    }
    name.to_string()
}

fn copy_shared_libs(lib_dir: &Path, dst_dir: &Path) {
    let Ok(entries) = fs::read_dir(lib_dir) else {
        return;
    };
    let _ = fs::create_dir_all(dst_dir);
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !(name_str.ends_with(".so")
            || name_str.contains(".so.")
            || name_str.ends_with(".dylib")
            || name_str.ends_with(".dll")
            || name_str.ends_with(".dll.a")
            || name_str.ends_with(".lib"))
        {
            continue;
        }
        let target = dst_dir.join(&name);
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.file_type().is_symlink() {
                if let Ok(link_target) = fs::read_link(&path) {
                    let resolved = if link_target.is_absolute() {
                        link_target
                    } else {
                        lib_dir.join(link_target)
                    };
                    if resolved.exists() {
                        let _ = fs::copy(&resolved, &target);
                        continue;
                    }
                }
            }
            let _ = fs::copy(&path, &target);
        }
    }
}

fn bridge_built(build_dir: &Path, target_os: &str) -> bool {
    match target_os {
        "macos" => build_dir.join("lib/libeno_js_bridge.dylib").exists(),
        "windows" => {
            build_dir.join("bin/eno_js_bridge.dll").exists()
                || build_dir.join("bin/libeno_js_bridge.dll").exists()
                || build_dir.join("lib/eno_js_bridge.lib").exists()
                || build_dir.join("lib/libeno_js_bridge.dll.a").exists()
        }
        _ => build_dir.join("lib/libeno_js_bridge.so").exists(),
    }
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let workspace_root = manifest_dir.parent().unwrap().parent().unwrap().to_path_buf();
    let cmake_source = workspace_root.join("cmake");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    let build_dir = env::var_os("ENO_LIBJS_BUILD_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace_root.join("target/libjs-build"));

    println!("cargo:rerun-if-changed={}", manifest_dir.join("cpp/eno_js_bridge.h").display());
    println!("cargo:rerun-if-changed={}", manifest_dir.join("cpp/eno_js_bridge.cpp").display());
    println!("cargo:rerun-if-changed={}", workspace_root.join("crates/eno-js-shim/src/lib.rs").display());
    println!("cargo:rerun-if-changed={}", workspace_root.join("crates/eno-js-shim/Cargo.toml").display());
    println!("cargo:rerun-if-changed={}", cmake_source.join("CMakeLists.txt").display());
    println!("cargo:rerun-if-changed={}", build_dir.join("lib/libeno_js_bridge.so").display());
    println!("cargo:rerun-if-changed={}", build_dir.join("lib/libeno_js_bridge.dylib").display());
    println!("cargo:rerun-if-changed={}", build_dir.join("lib/liblagom-gc.so").display());
    println!("cargo:rerun-if-env-changed=ENO_LIBJS_BUILD_DIR");
    println!("cargo:rerun-if-env-changed=ENO_LIBJS_CMAKE_ARGS");
    println!("cargo:rerun-if-env-changed=ENO_SKIP_LIBJS_CMAKE");

    let skip_cmake =
        env::var("ENO_SKIP_LIBJS_CMAKE").ok().as_deref() == Some("1") && bridge_built(&build_dir, &target_os);

    if !skip_cmake {
        let cmake = find_tool("cmake");
        let ninja = find_tool("ninja");

        if !build_dir.join("CMakeCache.txt").exists() {
            let mut cmd = Command::new(&cmake);
            cmd.args([
                "-S",
                &cmake_source.to_string_lossy(),
                "-B",
                &build_dir.to_string_lossy(),
                "-G",
                "Ninja",
                &format!("-DCMAKE_MAKE_PROGRAM={ninja}"),
                "-DCMAKE_BUILD_TYPE=Release",
            ]);
            if let Ok(extra) = env::var("ENO_LIBJS_CMAKE_ARGS") {
                for arg in extra.split_whitespace() {
                    if !arg.is_empty() {
                        cmd.arg(arg);
                    }
                }
            }
            let status = cmd
                .status()
                .expect("failed to invoke cmake to configure LibJS");
            assert!(status.success(), "cmake configure failed with status {status}");
        }

        let status = Command::new(&cmake)
            .args([
                "--build",
                &build_dir.to_string_lossy(),
                "--target",
                "eno_js_bridge",
                "-j",
                "2",
            ])
            .status()
            .expect("failed to invoke cmake --build for eno_js_bridge");
        assert!(status.success(), "cmake build eno_js_bridge failed with status {status}");
    }

    let lib_dir = build_dir.join("lib");
    let bin_dir = build_dir.join("bin");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    // OUT_DIR looks like target/<profile>/build/<pkg-hash>/out
    if let Some(target_profile_dir) = out_dir.ancestors().nth(3) {
        copy_shared_libs(&lib_dir, target_profile_dir);
        copy_shared_libs(&lib_dir, &target_profile_dir.join("deps"));
        copy_shared_libs(&bin_dir, target_profile_dir);
        copy_shared_libs(&bin_dir, &target_profile_dir.join("deps"));
    }

    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    if bin_dir.exists() {
        println!("cargo:rustc-link-search=native={}", bin_dir.display());
    }
    println!("cargo:rustc-link-lib=dylib=eno_js_bridge");
    if target_os == "linux" {
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN");
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/deps");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lib_dir.display());
    } else if target_os == "macos" {
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path");
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/deps");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lib_dir.display());
    }
}
