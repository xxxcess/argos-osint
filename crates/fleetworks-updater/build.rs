use std::fs;
use std::path::PathBuf;
fn main() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo output directory"));
    println!("cargo:rerun-if-changed=trust");
    for channel in ["stable", "dev", "nightly"] {
        let name = format!("{channel}.root.json");
        let source = PathBuf::from("trust").join(&name);
        let root = if source.exists() {
            fs::read(source).expect("Unreadable pinned TUF root")
        } else {
            Vec::new()
        };
        fs::write(out.join(name), root).expect("Cannot embed root");
    }
}
