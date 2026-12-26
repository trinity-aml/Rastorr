//! Picks the web UI to embed: a fresh `web/build` (made by `yarn build` in `./web`) if there
//! is one, otherwise the prebuilt copy that ships with the Go sources.
//!
//! `cfg(has_fuse)` is set where the feature `fuse` can work.

use std::path::Path;

const WITH_FUSE: [&str; 4] = ["linux", "android", "freebsd", "macos"];
const CANDIDATES: [&str; 2] = ["web/build", "server/web/pages/template/pages"];

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_fuse)");
    let system = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if std::env::var_os("CARGO_FEATURE_FUSE").is_some() && WITH_FUSE.contains(&system.as_str()) {
        println!("cargo:rustc-cfg=has_fuse");
    }
    let root = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    for dir in CANDIDATES {
        println!("cargo:rerun-if-changed={dir}/index.html");
    }
    let Some(dir) = CANDIDATES
        .iter()
        .map(|dir| Path::new(&root).join(dir))
        .find(|dir| dir.join("index.html").is_file())
    else {
        panic!("no web UI found: run `yarn install && yarn build` in ./web, or keep {}", CANDIDATES[1]);
    };
    println!("cargo:rustc-env=TS_WEB_UI_DIR={}", dir.display());
    println!("cargo:rerun-if-env-changed=TS_VERSION");
    let version = std::env::var("TS_VERSION").unwrap_or_else(|_| "MatriX.153".to_owned());
    println!("cargo:rustc-env=TS_VERSION={version}");
}
