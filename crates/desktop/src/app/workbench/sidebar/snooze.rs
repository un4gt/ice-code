use time::{Duration, OffsetDateTime, PrimitiveDateTime, UtcOffset, format_description};

const FORMAT: &str = "[year]-[month]-[day] [hour]:[minute]";
pub(super) const PLACEHOLDER: &str = "YYYY-MM-DD HH:MM";

pub(super) fn presets(now: OffsetDateTime) -> impl Iterator<Item = (&'static str, OffsetDateTime)> {
    let offset = UtcOffset::local_offset_at(now).unwrap_or(UtcOffset::UTC);
    let today = now.to_offset(offset).date();
    let to_next_monday = 7 - i64::from(today.weekday().number_days_from_monday());
    [
        ("In 1 hour", Some(now + Duration::hours(1))),
        ("In 3 hours", Some(now + Duration::hours(3))),
        (
            "Today at 18:00",
            today
                .with_hms(18, 0, 0)
                .ok()
                .and_then(|at| local_time(at, offset)),
        ),
        (
            "Tomorrow at 09:00",
            (today + Duration::days(1))
                .with_hms(9, 0, 0)
                .ok()
                .and_then(|at| local_time(at, offset)),
        ),
        (
            "Next Monday at 09:00",
            (today + Duration::days(to_next_monday))
                .with_hms(9, 0, 0)
                .ok()
                .and_then(|at| local_time(at, offset)),
        ),
    ]
    .into_iter()
    .filter_map(move |(label, at)| Some((label, at.filter(|at| *at > now)?)))
}

pub(in crate::app) fn custom(value: &str, now: OffsetDateTime) -> Option<OffsetDateTime> {
    let format = format_description::parse_borrowed::<2>(FORMAT).ok()?;
    let date = PrimitiveDateTime::parse(value.trim(), &format).ok()?;
    let offset = UtcOffset::local_offset_at(now).unwrap_or(UtcOffset::UTC);
    local_time(date, offset).filter(|at| *at > now)
}

fn local_time(date: PrimitiveDateTime, offset: UtcOffset) -> Option<OffsetDateTime> {
    // Resolve the offset on the target date, which may use a different DST offset.
    let offset = UtcOffset::local_offset_at(date.assume_offset(offset)).unwrap_or(offset);
    let at = date.assume_offset(offset);
    let actual = UtcOffset::local_offset_at(at).unwrap_or(offset);
    (actual == offset).then_some(at)
}
