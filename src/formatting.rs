pub(crate) fn format_duration(seconds: f64) -> String {
    let total_seconds = seconds.max(0.0).round() as u64;
    let minutes = total_seconds / 60;
    let seconds = total_seconds % 60;
    format!("{minutes:02}:{seconds:02}")
}
pub(crate) fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
#[cfg(any(feature = "native-gui", test))]
pub(crate) fn buffered_seconds(ranges: &[(f64, f64)], duration: Option<f64>) -> f64 {
    let limit = duration.filter(|duration| duration.is_finite() && *duration >= 0.0);
    ranges
        .iter()
        .filter(|(start, end)| start.is_finite() && end.is_finite())
        .map(|(start, end)| {
            let end = limit.map_or(*end, |duration| end.min(duration));
            (end - start.max(0.0)).max(0.0)
        })
        .fold(0.0, |total, seconds| total + seconds)
}
