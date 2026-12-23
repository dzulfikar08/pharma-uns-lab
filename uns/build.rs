fn main() {
    println!("cargo:rerun-if-changed=proto/sparkplug_b.proto");
    prost_build::compile_protos(&["proto/sparkplug_b.proto"], &["proto/"])
        .expect("compile sparkplug_b.proto");
}
