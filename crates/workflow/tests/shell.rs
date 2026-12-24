//! Rendered commands are run by real shells: a value must arrive as text and never as code.

use std::path::Path;
use std::process::Command;

use serde_json::json;
use workflow::{Context, render_shell};

const HOSTILE: &str = "x'; touch pwned; echo \"$(touch pwned)\" `touch pwned` \\\ntouch pwned\nEOF\n$HOME * ~";

/// Runs `script` under each shell in an empty directory and returns what it printed.
fn run(script: &str) -> String {
    let mut printed = None;
    for shell in ["sh", "bash"] {
        let directory =
            std::env::temp_dir().join(format!("workflow-shell-{}-{shell}-{:p}", std::process::id(), script));
        std::fs::create_dir_all(&directory).unwrap();
        let output = Command::new(shell)
            .args(["-c", script])
            .current_dir(&directory)
            .output()
            .unwrap();
        let injected = Path::new(&directory).join("pwned").exists();
        std::fs::remove_dir_all(&directory).unwrap();
        assert!(!injected, "{shell} ran the value as code:\n{script}");
        assert!(
            output.status.success(),
            "{shell} failed: {}\n{script}",
            String::from_utf8_lossy(&output.stderr)
        );
        printed = Some(String::from_utf8(output.stdout).unwrap());
    }
    printed.unwrap()
}

fn context(value: &str) -> Context {
    Context::new(json!({ "value": value }))
}

#[test]
fn a_hostile_value_stays_text_wherever_the_template_sits() {
    for (template, expected) in [
        ("printf %s {{trigger.value}}", HOSTILE.to_string()),
        ("printf %s \"{{trigger.value}}\"", HOSTILE.to_string()),
        ("printf %s '{{trigger.value}}'", HOSTILE.to_string()),
        (
            "printf %s \"<$(printf %s \"{{trigger.value}}\")>\"",
            format!("<{HOSTILE}>"),
        ),
        (
            "printf %s \"<`printf %s '{{trigger.value}}'`>\"",
            format!("<{HOSTILE}>"),
        ),
        ("cat <<EOF\n{{trigger.value}}\nEOF", format!("{HOSTILE}\n")),
        ("cat <<-END\n\t[{{trigger.value}}]\n\tEND", format!("[{HOSTILE}]\n")),
        ("printf ok # {{trigger.value}}", "ok".to_string()),
    ] {
        let script = render_shell(template, &context(HOSTILE));
        assert_eq!(run(&script), expected, "{template}");
    }
}

#[test]
fn a_value_cannot_run_from_a_quoted_heredoc_or_arithmetic() {
    let quoted = render_shell("cat <<'EOF'\n{{trigger.value}}\nEOF", &context(HOSTILE));
    run(&quoted);
    let sum = render_shell("echo $((1 + {{trigger.value}}))", &context("a[$(touch pwned)]"));
    assert_eq!(run(&sum), "1\n");
}

#[test]
fn plain_values_are_inserted_as_typed_even_into_a_quoted_heredoc() {
    let script = render_shell(
        "git checkout {{trigger.value}}\ncat <<'EOF'\n{{trigger.value}}\nEOF",
        &context("release/1.2"),
    );
    assert_eq!(script, "git checkout release/1.2\ncat <<'EOF'\nrelease/1.2\nEOF");
}

#[test]
fn the_authors_own_shell_is_left_alone() {
    let command = "a=1; echo \"$a $(date)\" | grep -v '{{' && docker ps --format '{{.Names}}: {{ json .State }}'";
    assert_eq!(render_shell(command, &context("unused")), command);
}

#[test]
fn a_value_with_spaces_is_one_argument_and_a_missing_one_is_nothing() {
    let script = render_shell(
        "printf '[%s]' {{trigger.value}} {{trigger.missing}}",
        &context("two words"),
    );
    assert_eq!(run(&script), "[two words]");
}

#[test]
fn an_exit_code_stays_usable_as_a_number() {
    let mut context = context("unused");
    context.record_step("build", "failed", "", Some(3));
    let script = render_shell(
        "test {{steps.build.exit_code}} -eq 3 && echo $(({{steps.build.exit_code}} * 2))",
        &context,
    );
    assert_eq!(run(&script), "6\n");
}
