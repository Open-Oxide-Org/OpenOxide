use super::Pending;

fn taken(text: &str, next: u64) -> Option<(String, u64)> {
    Some((text.to_string(), next))
}

#[test]
fn lines_are_offered_as_they_arrive() {
    let mut pending = Pending::new(4);

    assert_eq!(pending.take(4, 4, b"one\n"), taken("one\n", 8));
    assert_eq!(pending.take(8, 8, b"50%"), taken("50%", 11));
}

#[test]
fn a_character_cut_in_half_waits_for_the_rest() {
    let mut pending = Pending::new(0);

    assert_eq!(pending.take(0, 0, b"caf\xc3"), taken("caf", 3));
    assert_eq!(pending.take(3, 4, b"\xa9\n"), taken("\u{e9}\n", 6));
}

#[test]
fn bytes_that_are_no_character_do_not_hold_the_log_back() {
    assert_eq!(Pending::new(0).take(0, 0, b"a\xffb"), taken("a\u{fffd}b", 3));
}

#[test]
fn what_another_copier_took_is_not_offered_again() {
    let mut pending = Pending::new(0);

    assert_eq!(pending.take(2, 0, b"one\n"), taken("e\n", 4));
    assert_eq!(pending.take(10, 4, b"two\n"), taken("", 8));
    assert_eq!(pending.take(10, 8, b"three\n"), taken("ree\n", 14));
}

#[test]
fn a_copy_that_lost_is_offered_again() {
    let mut pending = Pending::new(0);

    assert_eq!(pending.take(0, 0, b"one\n"), taken("one\n", 4));
    assert_eq!(pending.take(0, 4, b"two\n"), taken("one\ntwo\n", 8));
}

#[test]
fn a_tail_that_no_longer_continues_the_log_is_refused() {
    assert_eq!(Pending::new(0).take(0, 5, b"gap"), None);
    assert_eq!(Pending::new(5).take(0, 5, b"rewound"), None);
}
