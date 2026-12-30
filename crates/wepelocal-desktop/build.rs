use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    println!("cargo:rerun-if-changed=../../assets/branding/icon.ico");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo must set OUT_DIR"));
    let rc = out.join("wepelocal.rc");
    let res = out.join("wepelocal.res");
    let version = env!("CARGO_PKG_VERSION");
    let [major, minor, patch] = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    ]
    .map(|part| {
        part.parse::<u16>()
            .expect("Windows version components must fit in 16 bits")
    });

    let source = format!(
        r#"1 ICON "icon.ico"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004L
FILETYPE 0x1L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "Yana Vix\0"
            VALUE "FileDescription", "WepeLocal\0"
            VALUE "FileVersion", "{version}\0"
            VALUE "InternalName", "wepelocal\0"
            VALUE "OriginalFilename", "wepelocal.exe\0"
            VALUE "ProductName", "WepeLocal\0"
            VALUE "ProductVersion", "{version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );
    fs::write(&rc, source).expect("Failed to write wepelocal.rc");
    let status = Command::new("rc.exe")
        .current_dir("../../assets/branding")
        .args(["/nologo", "/fo"])
        .arg(&res)
        .arg(&rc)
        .status()
        .expect("Cannot run Windows SDK rc.exe; use the x64 VS Developer PowerShell");
    assert!(status.success(), "rc.exe failed with {status}");
    println!("cargo:rustc-link-arg-bin=wepelocal={}", res.display());
}
