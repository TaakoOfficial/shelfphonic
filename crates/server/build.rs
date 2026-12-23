fn main() {
    // The migrations are compiled in, and Cargo would not notice a new one.
    println!("cargo:rerun-if-changed=migrations");
}
