//! Lists every `#[host_task]` in `src/tasks/*.rs` and `src/tasks/*/mod.rs`, so that adding one edits no table.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let tasks = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("src/tasks");
    println!("cargo::rerun-if-changed=src/tasks");
    println!("cargo::rerun-if-changed=build.rs");

    let mut files: Vec<(String, PathBuf)> = fs::read_dir(&tasks)
        .unwrap()
        .filter_map(|entry| task_module(entry.unwrap().path()))
        .collect();
    files.sort();

    let mut modules = String::new();
    let mut requests = Vec::new();
    for (module, path) in files {
        modules.push_str(&format!("#[path = {path:?}]\nmod {module};\npub use {module}::*;\n"));
        requests.extend(declared(&fs::read_to_string(&path).unwrap()));
    }
    let table = format!("{modules}host_tasks!({});\n", requests.join(", "));
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("tasks.rs"), table).unwrap();
}

/// The module name and root file of `<name>.rs` or `<name>/mod.rs`. Tasks are declared in that
/// file; the others in a directory are private to it.
fn task_module(path: PathBuf) -> Option<(String, PathBuf)> {
    let file = if path.is_dir() {
        path.join("mod.rs")
    } else {
        path.clone()
    };
    if !file.is_file() || file.extension().is_none_or(|extension| extension != "rs") {
        return None;
    }
    Some((path.file_stem()?.to_str()?.to_string(), file))
}

/// The request name of each function marked `#[host_task]`.
fn declared(source: &str) -> Vec<String> {
    let mut lines = source.lines();
    let mut requests = Vec::new();
    while let Some(line) = lines.next() {
        if line.trim() != "#[host_task]" {
            continue;
        }
        let name = lines
            .by_ref()
            .find_map(|line| line.split_once("async fn "))
            .and_then(|(_, rest)| rest.split('(').next())
            .expect("`#[host_task]` marks an `async fn`");
        requests.push(pascal_case(name.trim()));
    }
    requests
}

fn pascal_case(name: &str) -> String {
    name.split('_')
        .flat_map(|word| {
            let mut letters = word.chars();
            letters
                .next()
                .map(|first| first.to_ascii_uppercase())
                .into_iter()
                .chain(letters)
        })
        .collect()
}
