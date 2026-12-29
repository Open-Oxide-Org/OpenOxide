use super::{indented, take_text};

#[test]
fn a_character_cut_between_chunks_waits_for_the_rest() {
    let mut pending = b"caf\xc3".to_vec();
    assert_eq!(take_text(&mut pending), "caf");

    pending.push(0xa9);
    assert_eq!(take_text(&mut pending), "é");
    assert!(pending.is_empty());
}

#[test]
fn lines_are_indented_once_however_they_are_cut() {
    let mut line_start = true;

    let first = indented("one\ntw", "  ", &mut line_start);
    let second = indented("o\n", "  ", &mut line_start);

    assert_eq!(format!("{first}{second}"), "  one\n  two\n");
}
