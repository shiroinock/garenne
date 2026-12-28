//! libghostty-vt につなぐ。ヘッダーとライブラリの場所は、Nix(flake の devShell とビルド)が cc に渡す

fn main() {
    println!("cargo:rerun-if-changed=src/shim.c");
    // Nix の cc は、cc crate が渡す --target に毎回注意を出すので、注意は流さない(shim.c の警告は失敗にする)
    cc::Build::new().file("src/shim.c").warnings_into_errors(true).cargo_warnings(false).compile("garenne_vt_shim");
    // Nix の部品は、静的なものと動的なものを別の出力に持ち、探す順で変わる。C++ の部品を足さずに済む、動的なほうを先に探す
    println!("cargo:rerun-if-env-changed=LIBGHOSTTY_VT_LIB");
    if let Ok(dir) = std::env::var("LIBGHOSTTY_VT_LIB") {
        println!("cargo:rustc-link-search=native={dir}");
    }
    println!("cargo:rustc-link-lib=dylib=ghostty-vt");
}
