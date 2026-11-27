// SPDX-License-Identifier: MIT OR Apache-2.0

//! Exact arithmetic on decimals in their canonical text form (`-1234.50`),
//! for the formulas of the expression AST (plan 5.3). The SQL compiler
//! leaves the same operations to PostgreSQL's `numeric`; both are held to
//! the same vectors. No floating point anywhere.
//!
//! Division is the one operation that cannot be exact: both sides cut the
//! quotient after [`DIV_PLACES`] decimal places, toward zero, and division
//! by zero has no value. `round` rounds half away from zero, as
//! PostgreSQL's `round(numeric, int)` does.

/// Decimal places of a quotient.
pub const DIV_PLACES: usize = 10;

/// A decimal: sign, the digits of its magnitude as an integer (most
/// significant first, no leading zeros, empty for zero), and how many of
/// them are after the point.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Dec {
    negative: bool,
    digits: Vec<u8>,
    scale: usize,
}

fn trimmed(mut digits: Vec<u8>) -> Vec<u8> {
    let first = digits.iter().position(|d| *d != 0).unwrap_or(digits.len());
    digits.drain(..first);
    digits
}

fn parse(s: &str) -> Option<Dec> {
    let (negative, body) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (whole, fraction) = body.split_once('.').unwrap_or((body, ""));
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if body.contains('.') && (fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let digits: Vec<u8> = whole
        .bytes()
        .chain(fraction.bytes())
        .map(|b| b - b'0')
        .collect();
    let digits = trimmed(digits);
    Some(Dec {
        negative: negative && !digits.is_empty(),
        digits,
        scale: fraction.len(),
    })
}

/// The canonical text: no trailing zeros after the point, no point without
/// digits after it, `0` for zero.
fn text(d: &Dec) -> String {
    let mut digits: Vec<u8> = d.digits.clone();
    let mut scale = d.scale;
    while scale > 0 && digits.last() == Some(&0) {
        digits.pop();
        scale -= 1;
    }
    if digits.is_empty() {
        return "0".into();
    }
    while digits.len() <= scale {
        digits.insert(0, 0);
    }
    let point = digits.len() - scale;
    let mut out = String::new();
    if d.negative {
        out.push('-');
    }
    for (at, digit) in digits.iter().enumerate() {
        if at == point {
            out.push('.');
        }
        out.push((b'0' + digit) as char);
    }
    out
}

fn compare_mag(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

fn add_mag(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len().max(b.len()) + 1);
    let (mut i, mut j, mut carry) = (a.len(), b.len(), 0u8);
    while i > 0 || j > 0 || carry > 0 {
        let x = if i > 0 {
            i -= 1;
            a[i]
        } else {
            0
        };
        let y = if j > 0 {
            j -= 1;
            b[j]
        } else {
            0
        };
        let s = x + y + carry;
        out.push(s % 10);
        carry = s / 10;
    }
    out.reverse();
    trimmed(out)
}

/// `a - b` for `a >= b`.
fn sub_mag(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len());
    let (mut i, mut j, mut borrow) = (a.len(), b.len(), 0i8);
    while i > 0 {
        i -= 1;
        let y = if j > 0 {
            j -= 1;
            b[j] as i8
        } else {
            0
        };
        let mut d = a[i] as i8 - y - borrow;
        borrow = 0;
        if d < 0 {
            d += 10;
            borrow = 1;
        }
        out.push(d as u8);
    }
    out.reverse();
    trimmed(out)
}

fn mul_mag(a: &[u8], b: &[u8]) -> Vec<u8> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut acc = vec![0u32; a.len() + b.len()];
    for (i, x) in a.iter().enumerate().rev() {
        for (j, y) in b.iter().enumerate().rev() {
            acc[i + j + 1] += u32::from(*x) * u32::from(*y);
        }
    }
    for k in (1..acc.len()).rev() {
        let carry = acc[k] / 10;
        acc[k] %= 10;
        acc[k - 1] += carry;
    }
    trimmed(acc.into_iter().map(|d| d as u8).collect())
}

/// The integer quotient of two magnitudes, cut toward zero.
fn div_mag(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut quotient = Vec::with_capacity(a.len());
    let mut rest: Vec<u8> = Vec::new();
    for digit in a {
        rest.push(*digit);
        rest = trimmed(rest);
        let mut q = 0u8;
        while compare_mag(&rest, b) != std::cmp::Ordering::Less {
            rest = sub_mag(&rest, b);
            q += 1;
        }
        quotient.push(q);
    }
    trimmed(quotient)
}

/// Both magnitudes with the same scale.
fn aligned(a: &Dec, b: &Dec) -> (Vec<u8>, Vec<u8>, usize) {
    let scale = a.scale.max(b.scale);
    let widen = |d: &Dec| {
        let mut digits = d.digits.clone();
        if !digits.is_empty() {
            digits.extend(std::iter::repeat_n(0, scale - d.scale));
        }
        digits
    };
    (widen(a), widen(b), scale)
}

fn signed_add(a: &Dec, b: &Dec) -> Dec {
    let (x, y, scale) = aligned(a, b);
    if a.negative == b.negative {
        let digits = add_mag(&x, &y);
        return Dec {
            negative: a.negative && !digits.is_empty(),
            digits,
            scale,
        };
    }
    // Different signs: the larger magnitude decides.
    let (big, small, negative) = match compare_mag(&x, &y) {
        std::cmp::Ordering::Less => (y, x, b.negative),
        _ => (x, y, a.negative),
    };
    let digits = sub_mag(&big, &small);
    Dec {
        negative: negative && !digits.is_empty(),
        digits,
        scale,
    }
}

fn binary(a: &str, b: &str, f: impl Fn(&Dec, &Dec) -> Option<Dec>) -> Option<String> {
    Some(text(&f(&parse(a)?, &parse(b)?)?))
}

pub fn add(a: &str, b: &str) -> Option<String> {
    binary(a, b, |x, y| Some(signed_add(x, y)))
}

pub fn sub(a: &str, b: &str) -> Option<String> {
    binary(a, b, |x, y| {
        let minus = Dec {
            negative: !y.negative && !y.digits.is_empty(),
            ..y.clone()
        };
        Some(signed_add(x, &minus))
    })
}

pub fn mul(a: &str, b: &str) -> Option<String> {
    binary(a, b, |x, y| {
        let digits = mul_mag(&x.digits, &y.digits);
        Some(Dec {
            negative: x.negative != y.negative && !digits.is_empty(),
            digits,
            scale: x.scale + y.scale,
        })
    })
}

/// `a / b` cut after [`DIV_PLACES`] places toward zero; None for `b = 0`.
pub fn div(a: &str, b: &str) -> Option<String> {
    binary(a, b, |x, y| {
        if y.digits.is_empty() {
            return None;
        }
        // (x · 10^(places + y.scale)) / (y · 10^x.scale), an integer.
        let mut top = x.digits.clone();
        top.extend(std::iter::repeat_n(0, DIV_PLACES + y.scale));
        let mut bottom = y.digits.clone();
        bottom.extend(std::iter::repeat_n(0, x.scale));
        let digits = div_mag(&top, &bottom);
        Some(Dec {
            negative: x.negative != y.negative && !digits.is_empty(),
            digits,
            scale: DIV_PLACES,
        })
    })
}

pub fn neg(a: &str) -> Option<String> {
    let d = parse(a)?;
    Some(text(&Dec {
        negative: !d.negative && !d.digits.is_empty(),
        ..d
    }))
}

/// `a` rounded to `places` decimal places, half away from zero.
pub fn round(a: &str, places: usize) -> Option<String> {
    let d = parse(a)?;
    if d.scale <= places {
        return Some(text(&d));
    }
    let cut = d.scale - places;
    let keep = d.digits.len().saturating_sub(cut);
    let first_dropped = if d.digits.len() >= cut {
        d.digits[keep]
    } else {
        0
    };
    let mut digits = d.digits[..keep].to_vec();
    if first_dropped >= 5 {
        digits = add_mag(&digits, &[1]);
    }
    let digits = trimmed(digits);
    Some(text(&Dec {
        negative: d.negative && !digits.is_empty(),
        digits,
        scale: places,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_differences_products_and_quotients_are_exact() {
        assert_eq!(add("1.50", "2.25").as_deref(), Some("3.75"));
        assert_eq!(add("-1.5", "1.5").as_deref(), Some("0"));
        assert_eq!(add("-3", "1.25").as_deref(), Some("-1.75"));
        assert_eq!(sub("1", "3.5").as_deref(), Some("-2.5"));
        assert_eq!(sub("0.1", "0.3").as_deref(), Some("-0.2"));
        assert_eq!(mul("0.1", "0.2").as_deref(), Some("0.02"));
        assert_eq!(mul("-12.5", "4").as_deref(), Some("-50"));
        assert_eq!(mul("0", "-4").as_deref(), Some("0"));
        assert_eq!(div("10", "4").as_deref(), Some("2.5"));
        assert_eq!(div("1", "3").as_deref(), Some("0.3333333333"));
        assert_eq!(div("-2", "3").as_deref(), Some("-0.6666666666"));
        assert_eq!(div("1", "0"), None);
        assert_eq!(div("0", "7").as_deref(), Some("0"));
        assert_eq!(div("1.5", "0.25").as_deref(), Some("6"));
        let big = "123456789012345678901234567890123456789012345678901234567890";
        assert_eq!(mul(big, "1").as_deref(), Some(big));
        assert_eq!(
            add(big, "1").as_deref(),
            Some("123456789012345678901234567890123456789012345678901234567891")
        );
        assert_eq!(neg("-0.50").as_deref(), Some("0.5"));
        assert_eq!(neg("0").as_deref(), Some("0"));
        assert_eq!(round("2.5", 0).as_deref(), Some("3"));
        assert_eq!(round("-2.5", 0).as_deref(), Some("-3"));
        assert_eq!(round("2.449", 1).as_deref(), Some("2.4"));
        assert_eq!(round("9.996", 2).as_deref(), Some("10"));
        assert_eq!(round("0.004", 2).as_deref(), Some("0"));
        assert_eq!(round("1.2", 4).as_deref(), Some("1.2"));
        assert_eq!(add("1e3", "1"), None);
        assert_eq!(add("", "1"), None);
    }
}
