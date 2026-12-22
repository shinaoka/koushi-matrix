//! Dates, times and sizes as text, in the language of the interface, and the
//! format of a picture.

use gpui_kit::ImageFormat;

use crate::i18n::{language_tag, t};

/// The format of a picture, from its bytes. A declared type is only a claim: a
/// server may call a PNG a JPEG, and a preview may be encoded unlike its file.
pub fn image(declared: Option<&str>, bytes: &[u8]) -> ImageFormat {
    match bytes {
        [0xff, 0xd8, ..] => ImageFormat::Jpeg,
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [b'G', b'I', b'F', b'8', ..] => ImageFormat::Gif,
        [b'R', b'I', b'F', b'F', ..] => ImageFormat::Webp,
        [b'B', b'M', ..] => ImageFormat::Bmp,
        _ if declared == Some("image/svg+xml") => ImageFormat::Svg,
        _ => ImageFormat::Png,
    }
}

fn local(ms: u64) -> Option<jiff::ZonedDateTime> {
    let ms = i64::try_from(ms).ok()?;
    let stamp = jiff::Timestamp::from_millisecond(ms).ok()?;
    Some(stamp.to_zoned_datetime(jiff::tz::TimeZone::system()))
}

/// "14:05", or nothing for a timestamp out of range.
pub fn clock(ms: u64) -> String {
    local(ms)
        .map(|then| then.strftime("%H:%M").to_string())
        .unwrap_or_default()
}

/// The day of a separator: "Today", "Tuesday, December 1".
pub fn day(ms: u64) -> String {
    local(ms)
        .map(|then| {
            format_day(
                then.date(),
                jiff::ZonedDateTime::now().date(),
                language_tag(),
            )
        })
        .unwrap_or_default()
}

/// When something in a list happened: the time today, else day and time.
pub fn moment(ms: u64) -> String {
    let Some(then) = local(ms) else {
        return String::new();
    };
    if then.date() == jiff::ZonedDateTime::now().date() {
        clock(ms)
    } else {
        format!("{} {}", day(ms), clock(ms))
    }
}

/// "1.5 MB".
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// The date separator text for `date`, in the language `tag`. The order of the
/// parts and the names come from ICU, for every language alike.
fn format_day(date: jiff::civil::Date, today: jiff::civil::Date, tag: &str) -> String {
    if date == today {
        return t("timeline.timestampToday").to_string();
    }
    if today.yesterday().ok() == Some(date) {
        return t("timeline.timestampYesterday").to_string();
    }
    icu_day(date, date.year() == today.year(), tag).unwrap_or_else(|| date.to_string())
}

fn icu_day(date: jiff::civil::Date, this_year: bool, tag: &str) -> Option<String> {
    use icu_datetime::{DateTimeFormatter, fieldsets, input::Date};
    let locale: icu_locale_core::Locale = tag.parse().ok()?;
    let month = u8::try_from(date.month()).ok()?;
    let day = u8::try_from(date.day()).ok()?;
    let input = Date::try_new_iso(i32::from(date.year()), month, day).ok()?;
    Some(if this_year {
        DateTimeFormatter::try_new(locale.into(), fieldsets::MDE::long())
            .ok()?
            .format(&input)
            .to_string()
    } else {
        DateTimeFormatter::try_new(locale.into(), fieldsets::YMD::long())
            .ok()?
            .format(&input)
            .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::{ImageFormat, format_day, image, size};

    #[core::prelude::v1::test]
    fn a_pictures_bytes_win_over_its_declared_type() {
        assert_eq!(
            image(Some("image/png"), &[0xff, 0xd8, 0xff]),
            ImageFormat::Jpeg
        );
        assert_eq!(image(Some("image/jpeg"), b"\x89PNG\r\n"), ImageFormat::Png);
        assert_eq!(image(Some("image/svg+xml"), b"<svg/>"), ImageFormat::Svg);
        assert_eq!(image(None, b""), ImageFormat::Png);
    }
    use jiff::civil::date;

    #[core::prelude::v1::test]
    fn sizes_are_short() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(5 * 1024 * 1024), "5.0 MB");
    }

    #[core::prelude::v1::test]
    fn dates_follow_the_language() {
        let today = date(2026, 12, 22);
        let day = date(2026, 12, 1); // a Tuesday
        let last_year = date(2025, 3, 4);
        for (tag, this_year, earlier) in [
            ("en", "Tuesday, December 1", "March 4, 2025"),
            ("ja", "12月1日火曜日", "2025年3月4日"),
            ("ko", "12월 1일 화요일", "2025년 3월 4일"),
            ("zh-Hans", "12月1日星期二", "2025年3月4日"),
            // Languages without a catalogue yet need no code here either.
            ("de", "Dienstag, 1. Dezember", "4. März 2025"),
        ] {
            assert_eq!(format_day(day, today, tag), this_year);
            assert_eq!(format_day(last_year, today, tag), earlier);
        }
    }
}
