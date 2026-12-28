//! libghostty-vt につなぐ。ヘッダーとライブラリの場所は、Nix(flake の devShell とビルド)が cc に渡す

fn main() {
    println!("cargo:rerun-if-changed=src/shim.c");
    // Nix の cc は、cc crate が渡す --target に毎回注意を出すので、注意は流さない(shim.c の警告は失敗にする)
    cc::Build::new().file("src/shim.c").warnings_into_errors(true).cargo_warnings(false).compile("garenne_vt_shim");
    println!("cargo:rustc-link-lib=ghostty-vt");
}
