use oxos::docker::{TaskState, TaskSummary, parse_json_lines};

#[test]
fn rows_decode_from_lines_an_array_or_one_object() {
    for output in ["{\"ID\":\"a\"}\n{\"ID\":\"b\"}\n", "[{\"ID\":\"a\"},{\"ID\":\"b\"}]"] {
        let rows: Vec<TaskSummary> = parse_json_lines(output).unwrap();
        assert_eq!(rows.len(), 2, "{output}");
    }
    let rows: Vec<TaskSummary> = parse_json_lines("{\n  \"ID\": \"a\"\n}").unwrap();
    assert_eq!(rows.len(), 1);
    assert!(parse_json_lines::<TaskSummary>(" \n").unwrap().is_empty());
}

#[test]
fn an_unreadable_row_fails_the_listing_and_is_quoted() {
    for output in ["{\"ID\":\"a\"}\nnot a row", "not a row"] {
        let error = parse_json_lines::<TaskSummary>(output).unwrap_err().to_string();
        assert!(error.contains("not a row"), "{error}");
    }
}

#[test]
fn cli_notices_merged_into_the_output_are_not_rows() {
    let output = "time=\"2026-01-01\" level=warning msg=\"version is obsolete\"\nWARNING: no swap\n{\"ID\":\"a\"}";
    assert_eq!(parse_json_lines::<TaskSummary>(output).unwrap().len(), 1);
    assert!(
        parse_json_lines::<TaskSummary>("Nothing found in stack: web\n")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn task_state_is_the_first_word_of_the_current_state() {
    assert_eq!(TaskState::parse("Running 5 minutes ago"), TaskState::Running);
    assert_eq!(TaskState::parse("Rejected 1 second ago"), TaskState::Rejected);
    assert_eq!(TaskState::parse("complete"), TaskState::Complete);
    assert_eq!(TaskState::parse(""), TaskState::Unknown);
}
