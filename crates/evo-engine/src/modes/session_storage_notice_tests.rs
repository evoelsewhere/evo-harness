use super::session_storage_notice;

/// Print mode cannot recover a refused write by exporting: it is about to
/// exit and offers no interactive `/export`. The message must say what was
/// lost instead of naming a recovery the user cannot run from here.
#[test]
fn the_headless_notice_does_not_promise_an_unavailable_recourse() {
    let notice = session_storage_notice("disk full");
    assert!(notice.contains("disk full"), "{notice}");
    assert!(
        !notice.contains("/export"),
        "print mode has no interactive /export: {notice}"
    );
    assert!(
        notice.contains("print mode exits"),
        "the notice must say the turn is not coming back: {notice}"
    );
}
