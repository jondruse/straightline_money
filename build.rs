use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    // sqlx embeds the migrations at compile time, so a new file must trigger a rebuild.
    println!("cargo:rerun-if-changed=migrations");
    // The same goes for the documentation, which `src/docs.rs` reads.
    println!("cargo:rerun-if-changed=docs");
    embed_docs();
}

/// Writes a list of every page in `docs`, with its path and its text.
fn embed_docs() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("docs");
    let mut files = Vec::new();
    find(&root, &mut files);
    files.sort();
    let mut code = String::from("&[\n");
    for file in files {
        let name = file.strip_prefix(&root).unwrap().with_extension("");
        let name = name.to_str().unwrap().replace('\\', "/");
        code += &format!("({name:?}, include_str!({:?})),\n", file.to_str().unwrap());
    }
    code += "]";
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("docs.rs");
    fs::write(out, code).unwrap();
}

fn find(folder: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            find(&path, files);
        } else if path.extension().is_some_and(|e| e == "md") {
            files.push(path);
        }
    }
}
