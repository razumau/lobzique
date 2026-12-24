//! The values of the built-in types (XSD 1.0, part 2): their lexical forms, equality
//! and order.

use std::cmp::Ordering;

/// Fractions of a second are kept to this many digits.
const SECOND: i128 = 1_000_000_000_000_000_000;
const DAY: i128 = 86_400 * SECOND;
/// Longer years and parts of durations would overflow the sums. They are not
/// supported, so they are not valid.
const MAX_DIGITS: usize = 11;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Primitive {
    String,
    Boolean,
    Decimal,
    Float,
    Double,
    Duration,
    DateTime,
    Time,
    Date,
    YearMonth,
    Year,
    MonthDay,
    Day,
    Month,
    HexBinary,
    Base64Binary,
    AnyUri,
    QName,
    Notation,
}

/// A value of a primitive type, or a list of them. Values of different primitive types
/// are never equal.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Value {
    String(String),
    AnyUri(String),
    Boolean(bool),
    Decimal(Decimal),
    /// The bits, with one zero and one NaN
    Float(u32),
    Double(u64),
    Duration(Duration),
    Moment(Primitive, Moment),
    HexBinary(Vec<u8>),
    Base64Binary(Vec<u8>),
    Name(Primitive, Option<String>, String),
    List(Vec<Value>),
}

/// Without leading zeros in `integer` or trailing ones in `fraction`
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Decimal {
    is_negative: bool,
    pub integer: String,
    pub fraction: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Duration {
    months: i128,
    rest: i128,
}

/// A point on the time line, in UTC if it has a time zone
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Moment {
    time: i128,
    has_zone: bool,
}

/// The namespace of a prefix, or of none. `Err` if the prefix has none.
pub(super) type Namespaces<'a> = &'a dyn Fn(Option<&str>) -> Result<Option<String>, ()>;

impl Value {
    /// `text` has its white space normalized.
    pub fn parse(primitive: Primitive, text: &str, namespaces: Namespaces) -> Option<Value> {
        Some(match primitive {
            Primitive::String => Value::String(text.to_owned()),
            Primitive::AnyUri => Value::AnyUri(text.to_owned()),
            Primitive::Boolean => match text {
                "true" | "1" => Value::Boolean(true),
                "false" | "0" => Value::Boolean(false),
                _ => return None,
            },
            Primitive::Decimal => Value::Decimal(Decimal::parse(text)?),
            Primitive::Float => {
                let value: f32 = float(text)?.parse().ok()?;
                let value = if value == 0.0 { 0.0 } else { value };
                Value::Float(value.to_bits())
            }
            Primitive::Double => {
                let value: f64 = float(text)?.parse().ok()?;
                let value = if value == 0.0 { 0.0 } else { value };
                Value::Double(value.to_bits())
            }
            Primitive::Duration => Value::Duration(Duration::parse(text)?),
            Primitive::HexBinary => Value::HexBinary(hex(text)?),
            Primitive::Base64Binary => Value::Base64Binary(base64(text)?),
            Primitive::QName | Primitive::Notation => {
                let (prefix, local) = match text.split_once(':') {
                    Some((prefix, local)) => (Some(prefix), local),
                    None => (None, text),
                };
                if !is_nc_name(local) || !prefix.is_none_or(is_nc_name) {
                    return None;
                }
                Value::Name(primitive, namespaces(prefix).ok()?, local.to_owned())
            }
            Primitive::DateTime
            | Primitive::Time
            | Primitive::Date
            | Primitive::YearMonth
            | Primitive::Year
            | Primitive::MonthDay
            | Primitive::Day
            | Primitive::Month => Value::Moment(primitive, Moment::parse(primitive, text)?),
        })
    }

    /// None if neither is less than the other, or the type has no order.
    pub fn compare(&self, other: &Value) -> Option<Ordering> {
        match (self, other) {
            (Value::Decimal(a), Value::Decimal(b)) => Some(a.compare(b)),
            (Value::Float(a), Value::Float(b)) => {
                f32::from_bits(*a).partial_cmp(&f32::from_bits(*b))
            }
            (Value::Double(a), Value::Double(b)) => {
                f64::from_bits(*a).partial_cmp(&f64::from_bits(*b))
            }
            (Value::Duration(a), Value::Duration(b)) => a.compare(b),
            (Value::Moment(_, a), Value::Moment(_, b)) => a.compare(b),
            _ => None,
        }
    }

    /// What the length facets count
    pub fn length(&self) -> Option<usize> {
        Some(match self {
            Value::String(text) | Value::AnyUri(text) => text.chars().count(),
            Value::HexBinary(bytes) | Value::Base64Binary(bytes) => bytes.len(),
            Value::List(items) => items.len(),
            _ => return None,
        })
    }
}

pub(super) fn is_nc_name(text: &str) -> bool {
    is_name(text) && !text.contains(':')
}

pub(super) fn is_name(text: &str) -> bool {
    use crate::xml::cursor::{is_name_char, is_name_start};
    text.starts_with(is_name_start) && text.chars().all(is_name_char)
}

impl Decimal {
    pub fn parse(text: &str) -> Option<Decimal> {
        let (is_negative, digits) = match text.strip_prefix('-') {
            Some(digits) => (true, digits),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (integer, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        if integer.is_empty() && fraction.is_empty() || !is_digits(integer) || !is_digits(fraction)
        {
            return None;
        }
        let integer = integer.trim_start_matches('0');
        let fraction = fraction.trim_end_matches('0');
        Some(Decimal {
            is_negative: is_negative && !(integer.is_empty() && fraction.is_empty()),
            integer: integer.to_owned(),
            fraction: fraction.to_owned(),
        })
    }

    fn compare(&self, other: &Decimal) -> Ordering {
        let magnitude = || {
            let lengths = self.integer.len().cmp(&other.integer.len());
            lengths
                .then_with(|| self.integer.cmp(&other.integer))
                .then_with(|| self.fraction.cmp(&other.fraction))
        };
        match (self.is_negative, other.is_negative) {
            (false, false) => magnitude(),
            (true, true) => magnitude().reverse(),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
        }
    }
}

/// Whether there are only digits, or nothing.
fn is_digits(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_digit())
}

/// A lexical form of `float` as Rust parses it
fn float(text: &str) -> Option<&str> {
    match text {
        "INF" | "-INF" | "NaN" => return Some(text),
        _ => {}
    }
    let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    Decimal::parse(mantissa)?;
    let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
    (!digits.is_empty() && is_digits(digits)).then_some(text)
}

fn hex(text: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = text
        .chars()
        .map(|char| char.to_digit(16).map(|digit| digit as u8))
        .collect::<Option<_>>()?;
    let (pairs, rest) = digits.as_chunks::<2>();
    rest.is_empty()
        .then(|| pairs.iter().map(|[high, low]| high << 4 | low).collect())
}

/// The grammar of 3.2.16 allows white space between characters, and in the last one
/// before the padding only bits that are used.
fn base64(text: &str) -> Option<Vec<u8>> {
    let text: Vec<u8> = text.bytes().filter(|&byte| byte != b' ').collect();
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let padding = text.iter().rev().take_while(|&&byte| byte == b'=').count();
    if padding > 2 {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0_u32, 0);
    for byte in &text[..text.len() - padding] {
        let digit = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(digit);
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    (bits == 0).then_some(bytes)
}

/// Reads the parts of dates and durations.
struct Reader<'a>(&'a str);

impl<'a> Reader<'a> {
    fn take(&mut self, prefix: char) -> bool {
        match self.0.strip_prefix(prefix) {
            Some(rest) => {
                self.0 = rest;
                true
            }
            None => false,
        }
    }

    fn expect(&mut self, prefix: char) -> Option<()> {
        self.take(prefix).then_some(())
    }

    fn digits(&mut self) -> &'a str {
        let end = self.0.bytes().position(|byte| !byte.is_ascii_digit());
        let (digits, rest) = self.0.split_at(end.unwrap_or(self.0.len()));
        self.0 = rest;
        digits
    }

    fn two_digits(&mut self) -> Option<i128> {
        let (digits, rest) = self.0.split_at_checked(2)?;
        self.0 = rest;
        is_digits(digits).then(|| digits.parse().ok())?
    }

    /// The digits after a `.`, as a part of a second
    fn fraction(&mut self) -> Option<i128> {
        let digits = self.digits();
        let kept = &digits[..digits.len().min(18)];
        let value: i128 = kept.parse().ok()?;
        Some(value * 10_i128.pow(18 - kept.len() as u32))
    }
}

impl Duration {
    fn parse(text: &str) -> Option<Duration> {
        let mut reader = Reader(text);
        let is_negative = reader.take('-');
        reader.expect('P')?;
        let (mut months, mut rest) = (0, 0);
        let mut units = [('Y', 12), ('M', 1), ('D', 0)].iter();
        let mut is_empty = true;
        while reader.0.starts_with(|char: char| char.is_ascii_digit()) {
            let count = number(reader.digits())?;
            let unit = reader.0.chars().next()?;
            let (_, factor) = units.find(|(name, _)| *name == unit)?;
            reader.take(unit);
            match unit {
                'D' => rest += count * DAY,
                _ => months += count * factor,
            }
            is_empty = false;
        }
        if reader.take('T') {
            is_empty = true;
            let mut units = [('H', 3600), ('M', 60), ('S', 1)].iter();
            while reader.0.starts_with(|char: char| char.is_ascii_digit()) {
                let count = number(reader.digits())?;
                let fraction = match reader.take('.') {
                    true => Some(reader.fraction()?),
                    false => None,
                };
                let unit = reader.0.chars().next()?;
                let (_, factor) = units.find(|(name, _)| *name == unit)?;
                if fraction.is_some() && unit != 'S' {
                    return None;
                }
                reader.take(unit);
                rest += count * factor * SECOND + fraction.unwrap_or(0);
                is_empty = false;
            }
        }
        if is_empty || !reader.0.is_empty() {
            return None;
        }
        let sign = if is_negative { -1 } else { 1 };
        Some(Duration {
            months: sign * months,
            rest: sign * rest,
        })
    }

    /// 3.2.6.2: added to four dates that differ in the lengths of the months after them.
    fn compare(&self, other: &Duration) -> Option<Ordering> {
        let orders = [(1696, 9), (1697, 2), (1903, 3), (1903, 7)].map(|(year, month)| {
            let end = |duration: &Duration| {
                let months = i128::from(year * 12 + month - 1) + duration.months;
                let day = days(months.div_euclid(12), months.rem_euclid(12) + 1, 1);
                day * DAY + duration.rest
            };
            end(self).cmp(&end(other))
        });
        orders
            .iter()
            .all(|order| *order == orders[0])
            .then_some(orders[0])
    }
}

fn number(digits: &str) -> Option<i128> {
    let significant = digits.trim_start_matches('0');
    match digits.is_empty() || significant.len() > MAX_DIGITS {
        true => None,
        false => Some(significant.parse().unwrap_or(0)),
    }
}

/// Days since 1970-01-01, in the Gregorian calendar with a year 0
fn days(year: i128, month: i128, day: i128) -> i128 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468
}

fn days_in_month(year: i128, month: i128) -> i128 {
    match month {
        2 if year.rem_euclid(4) == 0
            && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0) =>
        {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl Moment {
    fn parse(primitive: Primitive, text: &str) -> Option<Moment> {
        use Primitive::{Date, DateTime, Day, Month, MonthDay, Time, Year, YearMonth};
        let mut reader = Reader(text);
        // A leap year that starts what has no year
        let (mut year, mut month, mut day, mut time) = (1972, 1, 1, 0);
        if matches!(primitive, DateTime | Date | YearMonth | Year) {
            let is_negative = reader.take('-');
            let digits = reader.digits();
            if digits.len() < 4 || digits.len() > 4 && digits.starts_with('0') {
                return None;
            }
            year = number(digits)?;
            if year == 0 {
                return None;
            }
            if is_negative {
                // The year before 1 is -1.
                year = 1 - year;
            }
        } else if primitive != Time {
            reader.expect('-')?;
        }
        if matches!(primitive, DateTime | Date | YearMonth | MonthDay | Month) {
            reader.expect('-')?;
            month = reader
                .two_digits()
                .filter(|month| (1..=12).contains(month))?;
        }
        if primitive == Day {
            reader.expect('-')?;
        }
        if matches!(primitive, DateTime | Date | MonthDay | Day) {
            reader.expect('-')?;
            let last = days_in_month(year, month);
            day = reader.two_digits().filter(|day| (1..=last).contains(day))?;
        }
        if primitive == DateTime {
            reader.expect('T')?;
        }
        if matches!(primitive, DateTime | Time) {
            time = reader.time()?;
            if primitive == Time {
                time %= DAY;
            }
        }
        let zone = reader.zone()?;
        reader.0.is_empty().then(|| Moment {
            time: days(year, month, day) * DAY + time - zone.unwrap_or(0) * 60 * SECOND,
            has_zone: zone.is_some(),
        })
    }

    /// 3.2.7.4: without a time zone it can be 14 hours earlier or later.
    fn compare(&self, other: &Moment) -> Option<Ordering> {
        const MARGIN: i128 = 14 * 3600 * SECOND;
        if self.has_zone == other.has_zone || (self.time - other.time).abs() > MARGIN {
            Some(self.time.cmp(&other.time))
        } else {
            None
        }
    }
}

impl Reader<'_> {
    fn time(&mut self) -> Option<i128> {
        let hours = self.two_digits()?;
        self.expect(':')?;
        let minutes = self.two_digits().filter(|&minutes| minutes < 60)?;
        self.expect(':')?;
        let seconds = self.two_digits().filter(|&seconds| seconds < 60)?;
        let fraction = match self.take('.') {
            true => self.fraction()?,
            false => 0,
        };
        let time = (hours * 3600 + minutes * 60 + seconds) * SECOND + fraction;
        (time <= DAY).then_some(time)
    }

    /// Minutes from UTC. `None` if it is malformed, `Some(None)` if there is none.
    fn zone(&mut self) -> Option<Option<i128>> {
        if self.0.is_empty() {
            return Some(None);
        }
        if self.take('Z') {
            return Some(Some(0));
        }
        let sign = if self.take('-') { -1 } else { 1 };
        if sign == 1 {
            self.expect('+')?;
        }
        let hours = self.two_digits()?;
        self.expect(':')?;
        let minutes = self.two_digits().filter(|&minutes| minutes < 60)?;
        let offset = hours * 60 + minutes;
        (offset <= 14 * 60).then_some(Some(sign * offset))
    }
}

#[cfg(test)]
mod tests {
    use super::{Primitive, Value};
    use std::cmp::Ordering::{self, Equal, Greater, Less};

    fn value(primitive: Primitive, text: &str) -> Option<Value> {
        let namespaces = |prefix: Option<&str>| match prefix {
            None => Ok(None),
            Some("a" | "b") => Ok(Some("urn:a".to_owned())),
            Some(_) => Err(()),
        };
        Value::parse(primitive, text, &namespaces)
    }

    #[test]
    fn lexical_forms() {
        use Primitive::*;
        for (primitive, valid, invalid) in [
            (Boolean, "true false 1 0", "TRUE yes"),
            (Decimal, "1 -1.50 +.5 5. 007", ". + 1e5 INF 1,5"),
            (Double, "1 -1.5e+3 .5E-9 INF -INF NaN 1e999", "+INF inf nan 1e e5 1e1.5 infinity"),
            (Duration, "P1Y P1M P1D PT1H PT1.5S -P1Y2M3DT4H5M6.7S P0Y", "P PT P1 1Y P1DT P1S PT1.5H PT1.S P1M1Y P-1Y P1Y1Y"),
            (DateTime, "2024-02-29T23:59:59Z 2024-01-01T24:00:00 12024-01-01T00:00:00.123456789012345678901-14:00 -0001-01-01T00:00:00",
             "2023-02-29T00:00:00 0000-01-01T00:00:00 2024-01-01 2024-01-01T24:00:01 2024-01-01T00:00:60 02024-01-01T00:00:00 2024-01-01T00:00:00+14:01 2024-01-01T00:00:00. 2024-01-01T00:00:00z 2024-1-1T00:00:00 +2024-01-01T00:00:00 99999999999999999999-01-01T00:00:00"),
            (Date, "2024-12-31 2024-12-31+01:00", "2024-13-01 2024-00-01 2024-01-00 24-01-01"),
            (Time, "00:00:00 24:00:00 23:59:59.9Z", "25:00:00 1:00:00 00:00"),
            (YearMonth, "2024-01", "2024"),
            (Year, "2024 -2024Z", "24 2024-01"),
            (MonthDay, "--02-29 --12-31Z", "--02-30 -02-01 02-01"),
            (Day, "---31", "---32 --31"),
            (Month, "--12 --01Z", "--13 --1 -01"),
            (HexBinary, "0aFF", "0 0g"),
            (Base64Binary, "YWJj YQ== YWI=", "YWJ YR== ==== YWJj= Y=== YW=j YWJ*"),
            (QName, "x a:x", "1 a: :x a:b:c c:x"),
        ] {
            for text in valid.split(' ') {
                assert!(value(primitive, text).is_some(), "{primitive:?} {text}");
            }
            for text in invalid.split(' ') {
                assert!(value(primitive, text).is_none(), "{primitive:?} {text}");
            }
        }
        for primitive in [Boolean, Decimal, Double, Duration, DateTime, QName] {
            assert!(value(primitive, "").is_none(), "{primitive:?}");
            assert!(value(primitive, "×").is_none(), "{primitive:?}");
        }
        assert_eq!(value(HexBinary, ""), Some(Value::HexBinary(Vec::new())));
        assert_eq!(value(Base64Binary, "Y W J j"), value(Base64Binary, "YWJj"));
    }

    #[test]
    fn equal_values() {
        use Primitive::*;
        for (primitive, one, other) in [
            (Boolean, "true", "1"),
            (Decimal, "-0.0", "0"),
            (Decimal, "010.10", "10.1"),
            (Double, "1e2", "100"),
            (Double, "-0", "0"),
            (Duration, "P1Y", "P12M"),
            (Duration, "P1D", "PT24H"),
            (
                DateTime,
                "2023-12-31T24:00:00Z",
                "2024-01-01T02:00:00+02:00",
            ),
            (Time, "24:00:00", "00:00:00"),
            (QName, "a:x", "b:x"),
        ] {
            assert_eq!(
                value(primitive, one),
                value(primitive, other),
                "{one} {other}"
            );
        }
        assert_ne!(value(Decimal, "1"), value(Double, "1"));
    }

    #[test]
    fn order() {
        use Primitive::*;
        let cases: [(Primitive, &str, Option<Ordering>, &str); 17] = [
            (Decimal, "2", Some(Less), "10"),
            (Decimal, "-2", Some(Greater), "-10"),
            (Decimal, "-1", Some(Less), "0.5"),
            (Decimal, "1.05", Some(Less), "1.5"),
            (Double, "-INF", Some(Less), "0"),
            (Double, "NaN", None, "0"),
            (Duration, "P1M", None, "P30D"),
            (Duration, "P1M", Some(Greater), "P27D"),
            (Duration, "P1M", Some(Less), "P32D"),
            (Duration, "P1Y", Some(Equal), "P12M"),
            (Duration, "-P1D", Some(Less), "PT0S"),
            (
                DateTime,
                "2024-01-01T00:00:00",
                None,
                "2024-01-01T10:00:00Z",
            ),
            (
                DateTime,
                "2024-01-01T00:00:00",
                Some(Less),
                "2024-01-02T00:00:00Z",
            ),
            (
                DateTime,
                "-0001-12-31T00:00:00Z",
                Some(Less),
                "0001-01-01T00:00:00Z",
            ),
            (Date, "2024-02-28", Some(Less), "2024-03-01"),
            (MonthDay, "--02-29", Some(Less), "--03-01"),
            (String, "a", None, "b"),
        ];
        for (primitive, one, order, other) in cases {
            let values = [one, other].map(|text| value(primitive, text).unwrap());
            assert_eq!(values[0].compare(&values[1]), order, "{one} {other}");
        }
    }
}
