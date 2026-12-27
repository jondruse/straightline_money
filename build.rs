fn main() {
    // sqlx embeds the migrations at compile time, so a new file must trigger a rebuild.
    println!("cargo:rerun-if-changed=migrations");
}
