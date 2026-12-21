//! Build the optional Linux Assist capture backend.

fn main() {
    println!("cargo:rustc-check-cfg=cfg(assist_gpu)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
        && std::env::var_os("CARGO_FEATURE_ASSIST").is_some()
    {
        let mut build = cc::Build::new();
        let dir = "../../src/assist/portal/pixels";
        for source in ["gpu.c", "timeline.c"] {
            println!("cargo:rerun-if-changed={dir}/{source}");
            build.file(format!("{dir}/{source}"));
        }
        let libs = ["egl", "glesv2", "gbm", "libdrm", "libpipewire-0.3"];
        if libs.iter().all(|name| {
            let mut probe = pkg_config::Config::new();
            if *name == "libpipewire-0.3" {
                probe.atleast_version("1.6");
            }
            probe.cargo_metadata(false).probe(name).is_ok()
        }) {
            for name in libs {
                build.includes(pkg_config::probe_library(name).unwrap().include_paths);
            }
            build.compile("assist_gpu");
            println!("cargo:rustc-cfg=assist_gpu");
        } else {
            println!("cargo:warning=GPU capture needs PipeWire 1.6, EGL, GLES2, GBM and libdrm.");
        }
    }
}
