// SPDX-License-Identifier: CC0-1.0

//! The ONE reading of a `printf` FORMAT in this workspace: what one format, with its
//! arguments, writes.
//!
//! # The rule this module implements
//!
//! `printf` "write[s] formatted output": its first operand is a format, and "the format
//! operand shall be used as the format string described in XBD File Format Notation" — so a
//! conversion specification in it is `%`, zero or more FLAGS, an optional minimum FIELD WIDTH,
//! an optional PRECISION and the character that names the conversion, and what the utility
//! writes for one is the argument rendered in exactly that form. That is why a program writes
//! a value with `printf` rather than with `echo`: `echo` writes the digits a value already
//! carries, while a conversion states the form the value is to TAKE — another BASE (`%x`,
//! `%X`, `%o`), a fixed width, zero padding, a precision — which is what a program composing
//! an identifier, a stamp or a column of a report needs. An identifier whose published form is
//! a fixed number of hexadecimal digits can be composed no other way.
//!
//! Two further rules of the utility are its own rather than one format's:
//!
//! * "The format operand shall be reused as often as necessary to satisfy the argument
//!   operands", so one format and three arguments write three renderings, while a format
//!   naming no conversion at all is written exactly once;
//! * "Any extra c, b, or s conversion specifications shall be evaluated as if a null string
//!   argument were supplied; other extra conversion specifications shall be evaluated as if a
//!   zero argument were supplied", so a conversion with no argument left writes the empty
//!   string or a zero rather than refusing the format.
//!
//! An argument a numeric conversion cannot read is worth zero, which is the value the utility
//! itself writes for one.
//!
//! # Who reads it
//!
//! Every session that performs caller-supplied shell text and provides the utility: the
//! session this workspace shares ([`crate::posix_shell_session::ShellSession`]) and the
//! container session of `…ecs…::state::container_shell`, whose walk is async and whose catalog
//! is its own. The rendering is a pure function of the format and the arguments, so two
//! sessions cannot write one format differently.
//!
//! # What is not performed
//!
//! A format this reading has no conversion or escape for answers [`None`], which every caller
//! reports as the utility's own refusal of the format — nothing written and a failing status —
//! rather than as text nothing composed. That refusal is THIS reading's (a shell of its own
//! writes an unknown escape out as the two characters it is): a form whose meaning is not
//! stated here is one nothing was performed of, which is the fail-closed default every catalog
//! of these sessions keeps. The bounds below are this emulator's, for the same
//! reason every other bound of a session is: a field width is a number the caller's format
//! carries, so what one rendering may materialise is bounded here rather than by that format.
//!
//! Nothing here opens a file, reads a path of the host or holds anything between calls.

/// How many bytes ONE rendering may take up: a field width or a precision past this is a form
/// this reading performs none of.
///
/// THIS NUMBER IS THE EMULATOR'S, not a limit of the utility: the width is a number the
/// caller's own format carries, so without a ceiling a format of a few characters would ask
/// this process for an unbounded allocation. A mebibyte is far past the longest line any
/// session of this workspace delivers, so no format a program legitimately writes is refused
/// by it.
pub const MAX_FIELD_WIDTH: usize = 1024 * 1024;

/// How many bytes one whole `printf` writes. THIS NUMBER IS THE EMULATOR'S, under
/// [`MAX_FIELD_WIDTH`]'s rule applied to the format as a whole rather than to one of its
/// conversions: a format carries as many specifications as the caller wrote, so their SUM is
/// bounded too, and a format whose rendering would go past this is performed by nothing.
pub const MAX_WRITTEN_BYTES: usize = 4 * MAX_FIELD_WIDTH;

/// The escapes a format — and a `%b` argument — carries, by the character after the backslash:
/// the control characters `printf` documents for them, beside the octal `\ddd` form read by
/// [`octal_escape`].
const ESCAPES: [(char, char); 8] = [
    ('\\', '\\'),
    ('a', '\u{7}'),
    ('b', '\u{8}'),
    ('f', '\u{c}'),
    ('n', '\n'),
    ('r', '\r'),
    ('t', '\t'),
    ('v', '\u{b}'),
];

/// The flag characters a conversion specification may carry before its width: "`-`" (left
/// justification), "`+`" and "` `" (how a sign is written), "`#`" (the alternative form) and
/// "`0`" (padding with zeros).
const FLAG_CHARACTERS: [char; 5] = ['-', '+', ' ', '#', '0'];

/// The conversions this reading performs, as the characters that name them: the string, the
/// character, the escaped string, the signed and unsigned integers in each of their bases, the
/// floating-point styles, and the per cent sign itself.
const CONVERSIONS: [char; 16] = [
    's', 'b', 'c', 'd', 'i', 'u', 'o', 'x', 'X', 'f', 'F', 'e', 'E', 'g', 'G', '%',
];

/// The conversion that writes one per cent sign and converts no argument: "`%%` — Output a
/// `<percent-sign>` character".
const PER_CENT_CONVERSION: char = '%';

/// How many digits a `\ddd` escape takes at most: "the character whose encoding is represented
/// by the one, two, or three-digit octal integer".
const MAX_OCTAL_ESCAPE_DIGITS: usize = 3;

/// The precision a floating-point conversion writes when its specification states none: "the
/// default precision shall be 6".
const DEFAULT_FLOAT_PRECISION: usize = 6;

/// The characters of the format being read, with the one after this position readable without
/// taking it.
type FormatCharacters<'a> = ::std::iter::Peekable<::std::str::Chars<'a>>;

/// `format` with `arguments` substituted, as `printf` writes it, or `None` for a format this
/// reading performs nothing of.
///
/// The format is reused while arguments remain, as the utility documents ([the module
/// docs](self)); a pass that consumes none of them is the last, so a format naming no
/// conversion writes its text once.
#[must_use]
pub fn printf_formatted(format: &str, arguments: &[String]) -> Option<String> {
    let mut written = String::new();
    let mut taken = arguments.iter().map(String::as_str);
    let mut remaining = arguments.len();
    loop {
        let before = remaining;
        let pass = one_pass(format, &mut taken, &mut remaining, &mut written)?;
        if pass == Pass::Ended || remaining == 0 || remaining == before {
            return Some(written);
        }
    }
}

/// Whether a pass over the format was written to its end or ENDED by the one escape that ends
/// the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pass {
    /// The format was written to its end.
    Whole,
    /// A `\c` in a `%b` argument ended the output: "the remaining characters in argument, any
    /// remaining string operands, and any characters in the format are ignored".
    Ended,
}

/// Write ONE pass over `format` into `written`, taking the arguments its conversions convert
/// from `taken` and counting them off `remaining`.
fn one_pass<'a>(
    format: &str,
    taken: &mut impl Iterator<Item = &'a str>,
    remaining: &mut usize,
    written: &mut String,
) -> Option<Pass> {
    let mut characters = format.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\\' => {
                let escaped = escape_written(&mut characters)?;
                push_bounded(written, &escaped)?;
            }
            '%' => {
                let specification = Specification::read(&mut characters, taken, remaining)?;
                if specification.conversion == PER_CENT_CONVERSION {
                    push_bounded(written, "%")?;
                    continue;
                }
                // Every conversion but `%%` converts an argument, and one with no argument
                // left converts the empty string ([the module docs](self)).
                let argument = match taken.next() {
                    Some(argument) => {
                        *remaining = remaining.saturating_sub(1);
                        argument
                    }
                    None => "",
                };
                let (text, ended) = specification.written(argument)?;
                push_bounded(written, &text)?;
                if ended {
                    return Some(Pass::Ended);
                }
            }
            plain => push_bounded(written, plain.encode_utf8(&mut [0_u8; 4]))?,
        }
    }
    Some(Pass::Whole)
}

/// Append `text` to `written`, or `None` once that would take the rendering past
/// [`MAX_WRITTEN_BYTES`].
fn push_bounded(written: &mut String, text: &str) -> Option<()> {
    if written.len().checked_add(text.len())? > MAX_WRITTEN_BYTES {
        return None;
    }
    written.push_str(text);
    Some(())
}

/// What the escape whose backslash was just read writes, `characters` being positioned on the
/// character after it — and `None` for an escape this reading performs nothing of.
fn escape_written(characters: &mut FormatCharacters<'_>) -> Option<String> {
    let next = characters.peek().copied()?;
    if let Some((_, written)) = ESCAPES.iter().find(|(escape, _)| *escape == next) {
        characters.next();
        return Some(written.to_string());
    }
    if next.is_digit(8) {
        return octal_escape(characters).map(String::from);
    }
    None
}

/// The character a `\ddd` escape names, `characters` being positioned on its first digit: "the
/// one, two, or three-digit octal integer" after the backslash, which `printf` also spells
/// with a leading zero (`\0ddd`).
fn octal_escape(characters: &mut FormatCharacters<'_>) -> Option<char> {
    if characters.peek().copied() == Some('0') {
        characters.next();
    }
    let mut digits = String::new();
    while digits.len() < MAX_OCTAL_ESCAPE_DIGITS {
        match characters.peek().copied() {
            Some(digit) if digit.is_digit(8) => {
                digits.push(digit);
                characters.next();
            }
            _ => break,
        }
    }
    if digits.is_empty() {
        // `\0` alone names the character whose encoding is zero, which is what a zero-digit
        // octal integer states.
        return char::from_u32(0);
    }
    char::from_u32(u32::from_str_radix(&digits, 8).ok()?)
}

/// ONE conversion specification: the flags, the field width and the precision written before
/// the character that names the conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Specification {
    /// `-`: "the result of the conversion shall be left-justified within the field".
    left_justified: bool,
    /// `+`: "the result of a signed conversion shall always begin with a sign".
    signed_always: bool,
    /// ` `: a sign written as a space where the value is not negative.
    space_for_sign: bool,
    /// `#`: "the value shall be converted to an alternative form" — the base prefix an octal
    /// or a hexadecimal conversion writes, and the radix character a floating-point one keeps.
    alternative: bool,
    /// `0`: "leading zeros … shall be used to pad to the field width".
    zero_padded: bool,
    /// The minimum field width the specification states, and `None` for one stating none.
    width: Option<usize>,
    /// The precision it states, and `None` for one stating none.
    precision: Option<usize>,
    /// The character that names the conversion.
    conversion: char,
}

impl Specification {
    /// The specification whose `%` was just read, `characters` being positioned after it — and
    /// `None` for one this reading performs nothing of.
    ///
    /// A width or a precision written as `*` is "taken from the argument list", so reading one
    /// consumes an argument before the value being converted is taken.
    fn read<'a>(
        characters: &mut FormatCharacters<'_>,
        taken: &mut impl Iterator<Item = &'a str>,
        remaining: &mut usize,
    ) -> Option<Self> {
        let mut specification = Self {
            left_justified: false,
            signed_always: false,
            space_for_sign: false,
            alternative: false,
            zero_padded: false,
            width: None,
            precision: None,
            conversion: PER_CENT_CONVERSION,
        };
        while let Some(flag) = characters.peek().copied().filter(is_flag) {
            match flag {
                '-' => specification.left_justified = true,
                '+' => specification.signed_always = true,
                ' ' => specification.space_for_sign = true,
                '#' => specification.alternative = true,
                _ => specification.zero_padded = true,
            }
            characters.next();
        }
        specification.width = read_count(characters, taken, remaining)?;
        if characters.peek().copied() == Some('.') {
            characters.next();
            specification.precision = Some(read_count(characters, taken, remaining)?.unwrap_or(0));
        }
        specification.conversion = characters.next()?;
        if !CONVERSIONS.contains(&specification.conversion) {
            return None;
        }
        Some(specification)
    }

    /// What this specification writes for `argument`, and whether the output ENDED there
    /// ([`Pass::Ended`]).
    fn written(&self, argument: &str) -> Option<(String, bool)> {
        match self.conversion {
            's' => Some((self.padded(&self.clipped(argument), "", "", false)?, false)),
            'b' => {
                let (text, ended) = escaped_argument(argument)?;
                Some((self.padded(&self.clipped(&text), "", "", false)?, ended))
            }
            'c' => {
                let character: String = argument.chars().take(1).collect();
                Some((self.padded(&character, "", "", false)?, false))
            }
            'd' | 'i' => {
                let value = integer_value(argument);
                let sign = self.sign_of(value < 0);
                let digits = self.digits(&value.unsigned_abs().to_string());
                Some((self.padded(&digits, &sign, "", true)?, false))
            }
            'u' => {
                let digits = self.digits(&unsigned_value(argument).to_string());
                Some((self.padded(&digits, "", "", true)?, false))
            }
            'o' => {
                let value = unsigned_value(argument);
                let digits = self.digits(&format!("{value:o}"));
                let prefix = if self.alternative && !digits.starts_with('0') {
                    "0"
                } else {
                    ""
                };
                Some((self.padded(&digits, "", prefix, true)?, false))
            }
            'x' | 'X' => {
                let value = unsigned_value(argument);
                let digits = if self.conversion == 'x' {
                    self.digits(&format!("{value:x}"))
                } else {
                    self.digits(&format!("{value:X}"))
                };
                let prefix = match (self.alternative, value, self.conversion) {
                    (true, 1.., 'x') => "0x",
                    (true, 1.., _) => "0X",
                    _ => "",
                };
                Some((self.padded(&digits, "", prefix, true)?, false))
            }
            _ => {
                let value = float_value(argument);
                let sign = self.sign_of(value.is_sign_negative());
                let digits = self.float_digits(value.abs());
                Some((self.padded(&digits, &sign, "", true)?, false))
            }
        }
    }

    /// The SIGN a signed conversion writes before its digits: the minus sign of a negative
    /// value, and for one that is not negative the sign or the space the flags asked for.
    fn sign_of(&self, negative: bool) -> String {
        if negative {
            "-".to_string()
        } else if self.signed_always {
            "+".to_string()
        } else if self.space_for_sign {
            " ".to_string()
        } else {
            String::new()
        }
    }

    /// `text` clipped to the precision this specification states, which for a string
    /// conversion is "the maximum number of bytes to be written".
    fn clipped(&self, text: &str) -> String {
        match self.precision {
            Some(precision) => text.chars().take(precision).collect(),
            None => text.to_string(),
        }
    }

    /// `digits` padded to the precision this specification states, which for an integer
    /// conversion is "the minimum number of digits to appear".
    fn digits(&self, digits: &str) -> String {
        let written = digits.chars().count();
        match self.precision {
            Some(precision) if written < precision => {
                format!("{}{digits}", "0".repeat(precision - written))
            }
            _ => digits.to_string(),
        }
    }

    /// `value` written in the form this floating-point conversion names, at the precision the
    /// specification states or the default one.
    fn float_digits(&self, value: f64) -> String {
        let precision = self.precision.unwrap_or(DEFAULT_FLOAT_PRECISION);
        match self.conversion {
            'f' | 'F' => format!("{value:.precision$}"),
            'e' | 'E' => exponential(value, precision, self.conversion == 'E', self.alternative),
            // `%g`/`%G`: "the style used depends on the value converted" — the exponential
            // style where the exponent is less than -4 or at least the precision, the fixed
            // style otherwise, with the trailing zeros of the fraction removed unless the
            // alternative form was asked for.
            _ => {
                let significant = precision.max(1);
                let exponent = decimal_exponent(value);
                let digits = i64::try_from(significant).unwrap_or(i64::MAX);
                let text = if exponent < -4 || i64::from(exponent) >= digits {
                    exponential(value, significant - 1, self.conversion == 'G', self.alternative)
                } else {
                    let places = usize::try_from(digits - 1 - i64::from(exponent)).unwrap_or(0);
                    format!("{value:.places$}")
                };
                if self.alternative {
                    text
                } else {
                    without_trailing_zeros(&text)
                }
            }
        }
    }

    /// `body`, behind `sign` and `prefix`, padded to the field width this specification
    /// states.
    ///
    /// The padding is the flags' own: a left-justified field is padded on the right with
    /// spaces, a zero-padded NUMERIC field has its zeros between the sign and the digits, and
    /// every other field is padded on the left with spaces. A width past [`MAX_FIELD_WIDTH`]
    /// is a form this reading performs none of.
    fn padded(&self, body: &str, sign: &str, prefix: &str, numeric: bool) -> Option<String> {
        let Some(width) = self.width else {
            return Some(format!("{sign}{prefix}{body}"));
        };
        if width > MAX_FIELD_WIDTH {
            return None;
        }
        let written = sign.chars().count() + prefix.chars().count() + body.chars().count();
        if written >= width {
            return Some(format!("{sign}{prefix}{body}"));
        }
        let padding = width - written;
        if self.left_justified {
            return Some(format!("{sign}{prefix}{body}{}", " ".repeat(padding)));
        }
        // "For d, i, o, u, x, X, a, A, e, E, f, F, g, and G conversions, leading zeros … shall
        // be used to pad to the field width"; the precision of an integer conversion states
        // that padding instead, so the zeros go where it put them.
        if self.zero_padded && numeric && self.precision.is_none() {
            return Some(format!("{sign}{prefix}{}{body}", "0".repeat(padding)));
        }
        Some(format!("{}{sign}{prefix}{body}", " ".repeat(padding)))
    }
}

/// Whether `character` is one of the flags a conversion specification may carry
/// ([`FLAG_CHARACTERS`]).
fn is_flag(character: &char) -> bool {
    FLAG_CHARACTERS.contains(character)
}

/// The field width or the precision written at this point of a specification: the digits of
/// it, or the argument an `*` takes it from — `Some(None)` where the specification states
/// none, and `None` for a count this reading performs nothing of (one past
/// [`MAX_FIELD_WIDTH`] among them).
fn read_count<'a>(
    characters: &mut FormatCharacters<'_>,
    taken: &mut impl Iterator<Item = &'a str>,
    remaining: &mut usize,
) -> Option<Option<usize>> {
    if characters.peek().copied() == Some('*') {
        characters.next();
        let stated = match taken.next() {
            Some(argument) => {
                *remaining = remaining.saturating_sub(1);
                argument
            }
            None => "",
        };
        let count = usize::try_from(integer_value(stated).max(0)).ok()?;
        return bounded_count(count);
    }
    let mut digits = String::new();
    while let Some(digit) = characters.peek().copied().filter(char::is_ascii_digit) {
        digits.push(digit);
        characters.next();
    }
    if digits.is_empty() {
        return Some(None);
    }
    bounded_count(digits.parse().ok()?)
}

/// `count` as a stated width or precision, and `None` once it is past [`MAX_FIELD_WIDTH`].
fn bounded_count(count: usize) -> Option<Option<usize>> {
    if count > MAX_FIELD_WIDTH {
        return None;
    }
    Some(Some(count))
}

/// `argument` with its escapes written, as a `%b` conversion writes it, and whether a `\c` in
/// it ended the output.
fn escaped_argument(argument: &str) -> Option<(String, bool)> {
    let mut written = String::new();
    let mut characters = argument.chars().peekable();
    while let Some(character) = characters.next() {
        if character != '\\' {
            written.push(character);
            continue;
        }
        if characters.peek().copied() == Some('c') {
            characters.next();
            return Some((written, true));
        }
        written.push_str(&escape_written(&mut characters)?);
    }
    Some((written, false))
}

/// The value an argument of a SIGNED integer conversion carries, which is zero for an argument
/// that is no integer ([the module docs](self)).
///
/// The spellings are the shell's own: the digits, with a sign, and the hexadecimal and octal
/// forms a shell word carries a number in.
fn integer_value(argument: &str) -> i64 {
    let text = argument.trim();
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let magnitude = i64::try_from(unsigned_digits(digits).unwrap_or(0)).unwrap_or(i64::MAX);
    if negative {
        -magnitude
    } else {
        magnitude
    }
}

/// The value an argument of an UNSIGNED integer conversion carries: a negative value is the
/// unsigned value of the same bits, which is what the utility writes for one.
fn unsigned_value(argument: &str) -> u64 {
    u64::from_ne_bytes(integer_value(argument).to_ne_bytes())
}

/// The magnitude `digits` states, in the base its prefix names: `0x`/`0X` hexadecimal, a
/// leading `0` octal, and decimal otherwise.
fn unsigned_digits(digits: &str) -> Option<u64> {
    if let Some(hexadecimal) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        return u64::from_str_radix(hexadecimal, 16).ok();
    }
    if digits.len() > 1 {
        if let Some(octal) = digits.strip_prefix('0') {
            if octal.chars().all(|digit| digit.is_digit(8)) {
                return u64::from_str_radix(octal, 8).ok();
            }
        }
    }
    digits.parse().ok()
}

/// The value an argument of a floating-point conversion carries, which is zero for an argument
/// that is no number.
fn float_value(argument: &str) -> f64 {
    match argument.trim().parse::<f64>() {
        Ok(value) if value.is_finite() => value,
        _ => 0.0,
    }
}

/// `value` in the exponential style: one digit before the radix character, `precision` digits
/// after it, and an exponent of at least two digits behind `e` (or `E`).
fn exponential(value: f64, precision: usize, upper_case: bool, keep_point: bool) -> String {
    let mut exponent = decimal_exponent(value);
    let scaled = scaled_by_exponent(value, exponent);
    let mut digits = format!("{scaled:.precision$}");
    // Rounding can carry the leading digit past ten (9.99 at a precision of one is 10.0), in
    // which case the exponent is one higher and the digits are written again.
    if digits.starts_with("10") {
        exponent += 1;
        digits = format!("{:.precision$}", scaled / 10.0);
    }
    if precision == 0 && keep_point {
        digits.push('.');
    }
    let marker = if upper_case { 'E' } else { 'e' };
    let sign = if exponent < 0 { '-' } else { '+' };
    format!("{digits}{marker}{sign}{:02}", exponent.abs())
}

/// The power of ten `value` leads with — its decimal exponent — and zero for a value of zero,
/// which is the exponent the exponential style writes for one.
///
/// Read off the shortest decimal spelling of the value rather than computed from a logarithm,
/// so no rounding of this module's own stands between the value and the digits it is written
/// with.
fn decimal_exponent(value: f64) -> i32 {
    if !value.is_finite() || value == 0.0 {
        return 0;
    }
    let spelled = format!("{value:e}");
    match spelled.split_once('e') {
        Some((_, exponent)) => exponent.parse().unwrap_or(0),
        None => 0,
    }
}

/// `value` divided by the power of ten `exponent` names, which is the one digit and the
/// fraction the exponential style writes.
fn scaled_by_exponent(value: f64, exponent: i32) -> f64 {
    if exponent == 0 {
        return value;
    }
    // The scaling is written as a division by a power of ten, which is exact for the powers a
    // double holds exactly and nearest otherwise — the same rounding the digits themselves
    // are written with.
    value / 10_f64.powi(exponent)
}

/// `text` with the trailing zeros of its fraction removed, which is what the `%g` style writes
/// where the alternative form was not asked for: "trailing zeros shall be removed from the
/// fractional portion of the result and the radix character shall be removed if there is no
/// fractional portion remaining".
fn without_trailing_zeros(text: &str) -> String {
    let (mantissa, exponent) = match text.find(['e', 'E']) {
        Some(at) => (&text[..at], &text[at..]),
        None => (text, ""),
    };
    if !mantissa.contains('.') {
        return text.to_string();
    }
    let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
    format!("{mantissa}{exponent}")
}

#[cfg(test)]
mod tests {
    use super::printf_formatted;

    /// `asked` as the argument vector a command line hands the utility.
    fn words(asked: &[&str]) -> Vec<String> {
        asked.iter().map(|word| (*word).to_string()).collect()
    }

    /// RULE: a conversion writes its argument in the form the specification states — the base,
    /// the field width, the padding and the precision — over a table of the forms a program
    /// writes.
    #[test]
    fn a_conversion_writes_the_form_it_states() {
        // (case, format, arguments, what it writes)
        let rows: [(&str, &str, &[&str], &str); 23] = [
            ("the argument as it is", "%s", &["value"], "value"),
            ("an integer", "%d", &["42"], "42"),
            ("a value that is no integer", "%d", &["none"], "0"),
            ("hexadecimal", "%x", &["255"], "ff"),
            ("hexadecimal in upper case", "%X", &["255"], "FF"),
            ("octal", "%o", &["8"], "10"),
            (
                "the epoch seconds of a trace id",
                "%08x",
                &["1700000000"],
                "6553f100",
            ),
            (
                "a fixed-width identifier",
                "1-%08x-%024x",
                &["1700000000", "1"],
                "1-6553f100-000000000000000000000001",
            ),
            ("a zero-padded field", "%05d", &["42"], "00042"),
            ("a left-justified field", "[%-5d]", &["42"], "[42   ]"),
            ("a space-padded field", "[%5d]", &["42"], "[   42]"),
            ("a sign always written", "%+d", &["42"], "+42"),
            ("a negative value", "%05d", &["-42"], "-0042"),
            ("the alternative hexadecimal form", "%#x", &["255"], "0xff"),
            ("a precision on digits", "%.5d", &["42"], "00042"),
            ("a precision on a string", "%.3s", &["abcdef"], "abc"),
            ("a width taken from an argument", "%*d", &["5", "42"], "   42"),
            ("a character", "%c", &["abc"], "a"),
            ("an unsigned value", "%u", &["42"], "42"),
            ("a fixed-point value", "%.3f", &["1.5"], "1.500"),
            ("an exponential value", "%e", &["1500"], "1.500000e+03"),
            ("the shortest style", "%g", &["1500"], "1500"),
            ("a per cent sign", "100%%", &[], "100%"),
        ];
        for (case, format, arguments, expected) in rows {
            let written = printf_formatted(format, &words(arguments));
            assert_eq!(
                written.as_deref(),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {written:?}"
            );
        }
    }

    /// RULE: the format is REUSED while arguments remain, and a conversion with no argument
    /// left writes the empty string or a zero.
    #[test]
    fn the_format_is_reused_while_arguments_remain() {
        // (case, format, arguments, what it writes)
        let rows: [(&str, &str, &[&str], &str); 5] = [
            (
                "one argument per pass",
                "%x\n",
                &["1", "2", "255"],
                "1\n2\nff\n",
            ),
            (
                "two arguments per pass",
                "%s=%s;",
                &["a", "1", "b", "2"],
                "a=1;b=2;",
            ),
            ("no argument at all", "plain\n", &[], "plain\n"),
            ("a conversion with no argument left", "%s:%s", &["a"], "a:"),
            ("a numeric conversion with none left", "%d:%d", &["7"], "7:0"),
        ];
        for (case, format, arguments, expected) in rows {
            let written = printf_formatted(format, &words(arguments));
            assert_eq!(
                written.as_deref(),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {written:?}"
            );
        }
    }

    /// RULE: the escapes of the format, and of a `%b` argument, write the characters they
    /// name, and a `\c` ends the output.
    #[test]
    fn the_escapes_write_the_characters_they_name() {
        // (case, format, arguments, what it writes)
        let rows: [(&str, &str, &[&str], &str); 5] = [
            ("a line ending", "a\\nb", &[], "a\nb"),
            ("a tab", "a\\tb", &[], "a\tb"),
            ("an octal escape", "\\101", &[], "A"),
            ("an escaped argument", "%b", &["a\\nb"], "a\nb"),
            ("an argument ending the output", "%bZ", &["a\\c"], "a"),
        ];
        for (case, format, arguments, expected) in rows {
            let written = printf_formatted(format, &words(arguments));
            assert_eq!(
                written.as_deref(),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {written:?}"
            );
        }
    }

    /// RULE: a format this reading has no conversion or escape for, and a field wider than the
    /// bound this module states, is performed by nothing.
    #[test]
    fn a_form_outside_this_reading_is_performed_by_nothing() {
        // (case, format, arguments)
        let rows: [(&str, &str, &[&str]); 5] = [
            ("a conversion that is no conversion", "%q", &["value"]),
            ("a specification with no conversion", "%5", &["value"]),
            ("an escape that is no escape", "\\q", &[]),
            ("a field past the bound", "%9999999d", &["1"]),
            ("a precision past the bound", "%.9999999d", &["1"]),
        ];
        for (case, format, arguments) in rows {
            let written = printf_formatted(format, &words(arguments));
            assert!(
                written.is_none(),
                "case {case:?}: expected nothing to be performed of it, got {written:?}"
            );
        }
    }
}
