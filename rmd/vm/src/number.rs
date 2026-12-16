fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t'..='\r')
}

fn split_sign(text: &str) -> (bool, &str) {
    match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    }
}

fn strip_hex_prefix(text: &str) -> Option<&str> {
    text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"))
}

fn digit_count(text: &str, radix: u32) -> usize {
    text.chars().take_while(|character| character.is_digit(radix)).count()
}

// like C's `atoi`, but a float so it can't overflow
fn exponent(text: &str) -> f64 {
    let (is_negative, text) = split_sign(text.trim_start_matches(is_space));
    let value = text[..digit_count(text, 10)].parse().unwrap_or(0.0);

    if is_negative { -value } else { value }
}

// like C's `strtoul`, a minus wraps around and a value too large is the largest one
fn unsigned(text: &str, radix: u32) -> Option<(u32, &str)> {
    let (is_negative, text) = split_sign(text.trim_start_matches(is_space));
    let text = match strip_hex_prefix(text) {
        Some(digits) if radix == 16 => digits,
        _ => text,
    };
    let (digits, rest) = text.split_at(digit_count(text, radix));
    if digits.is_empty() {
        return None;
    }

    let value = match u32::from_str_radix(digits, radix) {
        Ok(value) if is_negative => value.wrapping_neg(),
        Ok(value) => value,
        Err(_) => u32::MAX,
    };

    Some((value, rest))
}

fn hexadecimal(text: &str) -> f64 {
    let (whole, rest) = text.split_at(digit_count(text, 16));
    let (fraction, rest) = match rest.strip_prefix('.') {
        Some(rest) => rest.split_at(digit_count(rest, 16)),
        None => ("", rest),
    };
    let digits = whole.chars().chain(fraction.chars());
    let value = digits
        .filter_map(|digit| digit.to_digit(16))
        .fold(0.0, |value, digit| value * 16.0 + f64::from(digit));
    let power = rest.strip_prefix(['p', 'P']).map_or(0.0, exponent);

    value * (power - 4.0 * fraction.len() as f64).exp2()
}

fn decimal(text: &str) -> Option<f64> {
    let mut end = digit_count(text, 10);
    if text[end..].starts_with('.') {
        end += 1;
        end += digit_count(&text[end..], 10);
    }

    if let Some(power) = text[end..].strip_prefix(['e', 'E']) {
        let (_, digits) = split_sign(power);
        let count = digit_count(digits, 10);
        if count > 0 {
            end = text.len() - digits.len() + count;
        }
    }

    text[..end].parse().ok()
}

fn with_radix(text: &str, radix: u32) -> Option<f32> {
    let base = f64::from(radix);
    let (is_negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, mut rest) = unsigned(text, radix)?;
    let mut value = f64::from(whole);
    if let Some(fraction) = rest.strip_prefix('.') {
        rest = fraction;
        if let Some((digits, after)) = unsigned(fraction, radix) {
            value += f64::from(digits) / base.powf((fraction.len() - after.len()) as f64);
            rest = after;
        }
    }

    if let Some(power) = rest.strip_prefix(['e', 'E']) {
        value *= base.powf(exponent(power));
    }

    let value = value as f32;

    // only radix 10 can give -0
    Some(if is_negative { 0.0 - value } else { value })
}

/// The number at the start of `text`
pub fn parse_number(text: &str, radix: u32) -> Option<f32> {
    if radix != 10 {
        return with_radix(text, radix);
    }

    let (is_negative, text) = split_sign(text.trim_start_matches(is_space));
    let value = match strip_hex_prefix(text) {
        Some(digits) => hexadecimal(digits),
        None => decimal(text)?,
    };
    let value = if is_negative { -value } else { value } as f32;

    value.is_finite().then_some(value)
}
