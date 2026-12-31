//! Puts the app icon and version details inside the Windows executable.
fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon/muxdesk.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icon/muxdesk.ico");
        res.set("ProductName", "muxdesk");
        res.set("FileDescription", "muxdesk");
        res.compile().expect("embed Windows resources");
    }
}
