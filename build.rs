use std::{env, fs, path::Path};

// Bundle the UI into the executable: a distribution needs neither Node nor a
// sibling source checkout. Cargo-only builds still support CLI and IPC commands.
fn main() {
    let root = Path::new("desktop/dist");
    // Cargo treats a watched missing path as dirty on every invocation.
    // Watching the parent until the UI is built also detects its first build.
    let watch = if root.is_dir() {
        root
    } else {
        Path::new("desktop")
    };
    println!("cargo:rerun-if-changed={}", watch.display());
    let mut assets = Vec::new();
    if root.join("index.html").is_file() {
        collect(root, root, &mut assets);
    }
    assets.sort();
    let mut source = String::from("pub(super) static ASSETS: &[(&str, &[u8], &str)] = &[\n");
    for (url, file) in assets {
        let mime = match Path::new(&url).extension().and_then(|ext| ext.to_str()) {
            Some("html") => "text/html; charset=utf-8",
            Some("js") => "text/javascript; charset=utf-8",
            Some("css") => "text/css; charset=utf-8",
            Some("svg") => "image/svg+xml",
            Some("png") => "image/png",
            Some("woff2") => "font/woff2",
            _ => "application/octet-stream",
        };
        source.push_str(&format!("({url:?}, include_bytes!({file:?}), {mime:?}),\n"));
    }
    source.push_str("];\n");
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("browser_assets.rs"),
        source,
    )
    .expect("write browser asset manifest");
}

fn collect(root: &Path, directory: &Path, assets: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(directory).expect("read UI build directory") {
        let entry = entry.expect("read UI build entry");
        let path = entry.path();
        let kind = entry.file_type().expect("read UI build file type");
        if kind.is_dir() {
            collect(root, &path, assets);
        } else if kind.is_file() {
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let file = path
                .canonicalize()
                .expect("resolve UI asset")
                .to_string_lossy()
                .into_owned();
            assets.push((format!("/{relative}"), file));
        }
    }
}
