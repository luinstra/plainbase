fn main() {
    println!("cargo:rerun-if-env-changed=PLAINBASE_RELEASE_VERSION");
}
