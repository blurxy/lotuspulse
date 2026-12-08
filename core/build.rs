use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(ryzen_monitoring)");
    println!("cargo:rerun-if-env-changed=RYZEN_MONITORING_INCLUDE");
    println!("cargo:rerun-if-changed=native/ryzen.cpp");
    let headers = env::var_os("RYZEN_MONITORING_INCLUDE")
        .map(PathBuf::from)
        .or_else(|| {
            let dir = PathBuf::from(env::var_os("ProgramFiles")?)
                .join("AMD/RyzenMasterMonitoringSDK/include");
            dir.join("ICPUEx.h").is_file().then_some(dir)
        });
    let Some(headers) = headers else {
        return;
    };
    for name in [
        "GlobalDef.h",
        "IPlatform.h",
        "IDeviceManager.h",
        "ICPUEx.h",
        "IDevice.h",
        "DeviceType.h",
    ] {
        println!("cargo:rerun-if-changed={}", headers.join(name).display());
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let obj = out.join("ryzen.obj");
    let status = Command::new("cl.exe")
        .args(["/nologo", "/c", "/EHsc", "/std:c++17", "/MD", "/O2"])
        .arg(format!("/I{}", headers.display()))
        .arg(format!("/Fo{}", obj.display()))
        .arg("native/ryzen.cpp")
        .status()
        .expect("Use an x64 MSVC developer shell for the AMD SDK build");
    assert!(status.success(), "AMD SDK bridge compilation failed");
    let status = Command::new("lib.exe")
        .arg("/nologo")
        .arg(format!("/OUT:{}", out.join("lotus_ryzen.lib").display()))
        .arg(obj)
        .status()
        .expect("MSVC librarian");
    assert!(status.success(), "AMD SDK bridge library creation failed");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=lotus_ryzen");
    for lib in ["advapi32", "shell32", "ole32", "uuid", "version"] {
        println!("cargo:rustc-link-lib={lib}");
    }
    println!("cargo:rustc-cfg=ryzen_monitoring");
}
