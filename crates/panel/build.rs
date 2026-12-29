// Make sure the embedded web UI folder exists so `cargo build` works without
// building the front end first (the UI then shows a short notice instead).
fn main() {
    let dist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/dist");
    if !dist.join("index.html").exists() {
        std::fs::create_dir_all(&dist).ok();
        std::fs::write(
            dist.join("index.html"),
            "<!doctype html><meta charset=utf-8><title>Ribbon</title><p style=\"font-family:system-ui;padding:2rem\">The web UI was not built into this binary. Run <code>npm ci &amp;&amp; npm run build</code> in <code>web/</code> and rebuild.</p>",
        )
        .ok();
    }
    println!("cargo:rerun-if-changed=../../web/dist");
    println!("cargo:rerun-if-changed=eggs");
}
