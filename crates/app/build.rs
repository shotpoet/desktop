// Windows：把应用图标与版本信息写入可执行文件的资源
fn main() {
    println!("cargo:rerun-if-changed=../../packaging/icons/shotpoet.ico");

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("../../packaging/icons/shotpoet.ico")
            .set("ProductName", "ShotPoet")
            .set("FileDescription", "ShotPoet")
            .set("CompanyName", "ShotPoet")
            .set("InternalName", "shotpoet")
            .set("OriginalFilename", "shotpoet.exe");
        resource.compile().expect("compile the Windows resources");
    }
}
