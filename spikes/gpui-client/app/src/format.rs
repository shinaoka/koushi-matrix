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

const WEEKDAYS_JA: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];
const WEEKDAYS_ZH_HANS: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];
const WEEKDAYS_ZH_HANT: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];
const WEEKDAYS_EN: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS_EN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS_KO: [&str; 7] = ["일", "월", "화", "수", "목", "금", "토"];

/// The date separator text for `date`, in the language `tag`.
fn format_day(date: jiff::civil::Date, today: jiff::civil::Date, tag: &str) -> String {
    if date == today {
        return t("timeline.timestampToday").to_string();
    }
    if today.yesterday().ok() == Some(date) {
        return t("timeline.timestampYesterday").to_string();
    }
    let this_year = date.year() == today.year();
    let weekday = usize::try_from(date.weekday().to_sunday_zero_offset()).unwrap_or(0) % 7;
    let (y, m, d) = (date.year(), date.month(), date.day());
    match tag {
        "ja" => {
            let w = WEEKDAYS_JA[weekday];
            if this_year {
                format!("{m}月{d}日（{w}）")
            } else {
                format!("{y}年{m}月{d}日（{w}）")
            }
        }
        "zh-Hans" | "zh-Hant" => {
            let w = if tag == "zh-Hans" {
                WEEKDAYS_ZH_HANS[weekday]
            } else {
                WEEKDAYS_ZH_HANT[weekday]
            };
            if this_year {
                format!("{m}月{d}日 星期{w}")
            } else {
                format!("{y}年{m}月{d}日")
            }
        }
        "ko" => {
            let w = WEEKDAYS_KO[weekday];
            if this_year {
                format!("{m}월 {d}일 {w}요일")
            } else {
                format!("{y}년 {m}월 {d}일")
            }
        }
        _ => {
            let w = WEEKDAYS_EN[weekday];
            let month = MONTHS_EN[usize::from(m.unsigned_abs()).saturating_sub(1) % 12];
            if this_year {
                format!("{w}, {month} {d}")
            } else {
                format!("{month} {d}, {y}")
            }
        }
    }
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
        assert_eq!(format_day(day, today, "ja"), "12月1日（火）");
        assert_eq!(format_day(day, today, "ko"), "12월 1일 화요일");
        assert_eq!(format_day(day, today, "zh-Hans"), "12月1日 星期二");
        assert_eq!(
            format_day(date(2025, 3, 4), today, "ja"),
            "2025年3月4日（火）"
        );
        assert_eq!(format_day(date(2025, 3, 4), today, "ko"), "2025년 3월 4일");
    }
}
