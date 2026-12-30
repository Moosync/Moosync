use crate::timezone::local_timezone_offset_minutes;

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_local_timezone_offset_is_within_valid_range() {
    let offset = local_timezone_offset_minutes();

    assert!((-720..=840).contains(&offset));
}
