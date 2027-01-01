use std::env;
use std::path::PathBuf;
use std::process::Command;

const WIDGET_RELOAD_SWIFT: &str = r#"import Foundation
import WidgetKit

@_cdecl("marklet_widgetkit_reload_all")
public func markletWidgetKitReloadAll() {
    if #available(macOS 14.0, *) {
        WidgetCenter.shared.reloadAllTimelines()
    }
}
"#;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(has_macos_widgetkit)");
    println!("cargo::rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let swift_arch = match arch.as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        _ => return,
    };

    let Ok(sdk_out) = Command::new("xcrun")
        .args(["--show-sdk-path", "--sdk", "macosx"])
        .output()
    else {
        return;
    };
    if !sdk_out.status.success() {
        return;
    }
    let sdk = String::from_utf8_lossy(&sdk_out.stdout).trim().to_string();
    if sdk.is_empty() {
        return;
    }

    let Ok(swiftc_out) = Command::new("xcrun").args(["--find", "swiftc"]).output() else {
        return;
    };
    if !swiftc_out.status.success() {
        return;
    }
    let swiftc_path = PathBuf::from(String::from_utf8_lossy(&swiftc_out.stdout).trim());
    let Some(toolchain_lib) = swiftc_path
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.join("lib/swift/macosx"))
    else {
        return;
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let swift_src = out_dir.join("widget_reload.swift");
    std::fs::write(&swift_src, WIDGET_RELOAD_SWIFT).expect("failed to write widget_reload.swift");
    let obj_path = out_dir.join("widget_reload.o");
    let lib_path = out_dir.join("libmarklet_widget_reload.a");
    let target_triple = format!("{swift_arch}-apple-macos14.0");

    let compile_status = Command::new("xcrun")
        .args([
            "--sdk",
            "macosx",
            "swiftc",
            "-c",
            "-parse-as-library",
            "-O",
            "-target",
            &target_triple,
            "-sdk",
            &sdk,
        ])
        .arg(&swift_src)
        .arg("-o")
        .arg(&obj_path)
        .status()
        .expect("failed to execute swiftc");
    if !compile_status.success() {
        panic!("swiftc failed compiling widget_reload.swift");
    }

    let _ = std::fs::remove_file(&lib_path);
    let ar_status = Command::new("ar")
        .arg("crus")
        .arg(&lib_path)
        .arg(&obj_path)
        .status()
        .expect("failed to execute ar");
    if !ar_status.success() {
        panic!("ar failed archiving libmarklet_widget_reload.a");
    }

    println!("cargo::rustc-link-search=native={}", out_dir.display());
    println!("cargo::rustc-link-lib=static=marklet_widget_reload");
    println!("cargo::rustc-link-lib=framework=WidgetKit");
    println!("cargo::rustc-link-lib=framework=Foundation");
    if toolchain_lib.is_dir() {
        println!("cargo::rustc-link-search=native={}", toolchain_lib.display());
    }
    println!("cargo::rustc-link-search=native={sdk}/usr/lib/swift");
    println!("cargo::rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!("cargo::rustc-cfg=has_macos_widgetkit");
}
