use super::{CHUNK, flushable};

#[test]
fn whole_and_unfinished_ascii_lines_are_copied_at_once() {
    assert_eq!(flushable("Reading package lists...\n", false), 25);
    assert_eq!(flushable("Reading database ... 5%", false), 23);
    assert_eq!(flushable("", false), 0);
}

#[test]
fn a_line_cut_inside_a_character_waits_for_the_rest() {
    let cut = String::from_utf8_lossy(b"one\ncaf\xc3");

    assert_eq!(flushable(&cut, false), 4);
    assert_eq!(flushable("caf\u{fffd}", false), 0);
    assert_eq!(flushable("10%\rcaf\u{fffd}", false), 4);
    assert_eq!(flushable(&cut, true), cut.len());
}

#[test]
fn a_full_chunk_without_a_line_end_stops_before_the_cut_character() {
    let start = "a".repeat(CHUNK as usize - 1);
    let chunk = format!("{start}\u{fffd}");

    assert_eq!(flushable(&chunk, false), start.len());
    assert_eq!(flushable(&chunk, true), start.len());
}
