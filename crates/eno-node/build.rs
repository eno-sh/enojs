fn main() {
    println!("cargo:rustc-link-lib=sqlite3");
    println!("cargo:rustc-link-lib=lagom-ak");
    println!("cargo:rustc-link-lib=lagom-gc");
}
