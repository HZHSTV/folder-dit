use std::path::Path;

fn main() {
    let target = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/Users/gavin/test/drh20261012_1802.MP4".to_string());
    match folder::probe_media(Path::new(&target)) {
        Ok(metadata) => println!("OK: {metadata:?}"),
        Err(error) => println!("ERR: {error}"),
    }
}
