//! Icon, version and manifest for the Windows exe.

fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/app.ico").set("FileDescription", "Paneful").set("ProductName", "Paneful");
    // uiAccess lets Paneful move windows of programs that run as administrator.
    // Windows starts such an exe only if it is signed and in Program Files, so
    // only tools/Publish.ps1 asks for it.
    println!("cargo:rerun-if-env-changed=PANEFUL_UIACCESS");
    let ui_access = std::env::var("PANEFUL_UIACCESS").is_ok_and(|v| v == "1");
    res.set_manifest(&format!(
        r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="{ui_access}"/>
  </requestedPrivileges></security></trustInfo>
</assembly>"#
    ));
    res.compile().expect("resource compiler");
}
