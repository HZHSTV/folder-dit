fn main() {
    println!("cargo:rerun-if-changed=assets/app-icon.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("assets/app-icon.ico")
        .compile()
        .expect("compile the Folder DIT executable icon");
}
