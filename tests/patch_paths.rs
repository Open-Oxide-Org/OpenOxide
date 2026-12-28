//! A patch path must name one file inside the repository, on save and again at deploy.

use app::services::deploy::PatchPath;

#[test]
fn ordinary_repository_paths_are_accepted() {
    for path in [
        "Dockerfile",
        "config/app.yml",
        ".gitignore",
        ".github/workflows/ci.yml",
        "a b/ünïcode.txt",
        "..env",
        "a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p",
        &"a".repeat(255),
    ] {
        assert_eq!(
            PatchPath::parse(path).map(|parsed| parsed.as_str().to_string()),
            Ok(path.to_string())
        );
    }
}

#[test]
fn paths_that_could_leave_or_damage_the_checkout_are_refused() {
    for path in [
        "",
        "../x",
        "a/../b",
        "a/..",
        "./a",
        "a/./b",
        "/etc/passwd",
        ".git/config",
        "a/.GIT/hooks/pre-commit",
        ".Git",
        "a//b",
        "a/",
        "a\\b",
        "a\0b",
        "a\nb",
        "a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p/q",
        &"a".repeat(256),
    ] {
        assert!(PatchPath::parse(path).is_err(), "{path:?} was accepted");
    }
}

#[test]
fn a_file_cannot_also_be_a_folder() -> Result<(), String> {
    let file = PatchPath::parse("config")?;

    assert!(file.nests_with(&PatchPath::parse("config/app.yml")?));
    assert!(PatchPath::parse("config/app.yml")?.nests_with(&file));
    assert!(!file.nests_with(&PatchPath::parse("config.yml")?));
    assert!(!file.nests_with(&PatchPath::parse("configs/app.yml")?));
    Ok(())
}
