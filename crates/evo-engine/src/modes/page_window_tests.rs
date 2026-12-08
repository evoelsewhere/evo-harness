use super::page_window;

#[test]
fn tail_is_kept_without_before_id() {
    // 12 items, limit 5 -> keep the last 5, more behind.
    assert_eq!(page_window(12, 5, None), (7..12, true));
    // Fewer items than the limit -> everything, nothing behind.
    assert_eq!(page_window(3, 5, None), (0..3, false));
}

#[test]
fn before_id_opens_the_window_immediately_before_it() {
    // Page back from index 10 with limit 4 -> [6,10), more behind.
    assert_eq!(page_window(12, 4, Some(10)), (6..10, true));
    // Same, but reaching the very start -> no more behind.
    assert_eq!(page_window(12, 10, Some(10)), (0..10, false));
}

#[test]
fn limit_larger_than_the_branch_never_underflows() {
    assert_eq!(page_window(5, 100, Some(2)), (0..2, false));
    assert_eq!(page_window(5, 100, None), (0..5, false));
}
