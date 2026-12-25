use serde_json::json;
use workflow::{Context, render};

#[test]
fn reads_trigger_and_step_values() {
    let mut context = Context::new(json!({ "branch": "main", "commit": { "sha": "abc" }, "files": ["a", "b"] }));
    context.record_step("build", "succeeded", "built ok", Some(0));

    assert_eq!(render("{{trigger.branch}}", &context), "main");
    assert_eq!(render("sha={{ trigger.commit.sha }}", &context), "sha=abc");
    assert_eq!(render("{{trigger.files.1}}", &context), "b");
    assert_eq!(render("{{steps.build.output}}", &context), "built ok");
    assert_eq!(render("exit {{steps.build.exit_code}}", &context), "exit 0");
    assert_eq!(render("{{steps.build.status}}", &context), "succeeded");
}

#[test]
fn unknown_paths_are_empty_and_plain_text_is_kept() {
    let context = Context::new(json!({}));
    assert_eq!(
        render("a{{trigger.nope}}b{{steps.x.output}}c{{other.y}}", &context),
        "abc"
    );
    assert_eq!(render("no templates", &context), "no templates");
    assert_eq!(render("open {{ never closed", &context), "open {{ never closed");
}
