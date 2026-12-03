//! Compile `ui/app.slint` into Rust types at build time.

fn main() {
    slint_build::compile("ui/app.slint").expect("compile ui/app.slint");
}
