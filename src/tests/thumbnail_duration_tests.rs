use super::format_thumbnail_duration;

#[test]
fn duration_badges_handle_seconds_minutes_and_hours() {
    for (seconds, expected) in [
        (0.0, "00:00"),
        (9.9, "00:09"),
        (59.99, "00:59"),
        (60.0, "01:00"),
        (3599.99, "59:59"),
        (3600.0, "1:00:00"),
        (3661.9, "1:01:01"),
        (360000.0, "100:00:00"),
    ] {
        assert_eq!(
            format_thumbnail_duration(Some(seconds)).as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn unavailable_and_invalid_durations_do_not_show_a_false_length() {
    for seconds in [
        None,
        Some(-1.0),
        Some(f64::NAN),
        Some(f64::INFINITY),
        Some(f64::NEG_INFINITY),
        Some(f64::MAX),
    ] {
        assert_eq!(format_thumbnail_duration(seconds), None);
    }
}
