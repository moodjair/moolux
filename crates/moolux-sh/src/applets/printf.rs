//! `printf` as bash's builtin has it.

use std::io::Write;

use super::datecmd;
use super::text::unescape_format;

type Res = Result<i32, String>;

/// An argument read as a number: what could be made of it, and whether that was all of it.
fn integer(s: &str) -> (i128, Result<(), &'static str>) {
    let bad = Err("invalid number");
    // `'a` and `"a` are the code of the character.
    if let Some(rest) = s.strip_prefix(['\'', '"']) {
        return (rest.chars().next().map_or(0, |c| c as i128), Ok(()));
    }
    let t = s.trim_start();
    if t.is_empty() {
        return (0, if s.is_empty() { Ok(()) } else { bad });
    }
    let (negative, t) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let (radix, digits) = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        (16, h)
    } else if t.len() > 1 && t.starts_with('0') {
        (8, &t[1..])
    } else {
        (10, t)
    };
    let end = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
    let mut value: i128 = 0;
    for d in digits[..end].chars().filter_map(|c| c.to_digit(radix)) {
        value = (value * radix as i128 + d as i128).min(u64::MAX as i128 + 1);
    }
    let value = if negative { -value } else { value };
    (value, if end == digits.len() && end > 0 { Ok(()) } else { bad })
}

fn float(s: &str) -> (f64, Result<(), &'static str>) {
    if s.is_empty() {
        return (0.0, Ok(()));
    }
    if s.starts_with(['\'', '"']) || s.trim_start_matches(['-', '+']).starts_with("0x") {
        let (v, ok) = integer(s);
        return (v as f64, ok);
    }
    // The longest leading part that is a number counts, as with strtod.
    let t = s.trim_start();
    let end = (0..=t.len()).rev().filter(|&i| t.is_char_boundary(i)).find(|&i| t[..i].parse::<f64>().is_ok());
    match end {
        Some(i) => (t[..i].parse().unwrap_or(0.0), if i == t.len() { Ok(()) } else { Err("invalid number") }),
        None => (0.0, Err("invalid number")),
    }
}

/// `1.5e4` as C writes it: `1.5e+04`.
fn exponent_form(v: f64, precision: usize) -> (String, i32) {
    let s = format!("{:.*e}", precision, v);
    let (mantissa, exp) = s.split_once('e').unwrap_or((s.as_str(), "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    (format!("{}e{}{:02}", mantissa, if exp < 0 { '-' } else { '+' }, exp.abs()), exp)
}

fn trim_zeros(s: &str) -> String {
    let (mantissa, exp) = match s.find('e') {
        Some(i) => s.split_at(i),
        None => (s, ""),
    };
    if !mantissa.contains('.') {
        return s.to_string();
    }
    format!("{}{}", mantissa.trim_end_matches('0').trim_end_matches('.'), exp)
}

/// The digits of a floating conversion, without the sign.
fn float_body(conv: char, v: f64, precision: Option<usize>, alternate: bool) -> String {
    let v = v.abs();
    let mut out = if v.is_nan() {
        "nan".to_string()
    } else if v.is_infinite() {
        "inf".to_string()
    } else {
        match conv.to_ascii_lowercase() {
            'f' => format!("{:.*}", precision.unwrap_or(6), v),
            'e' => exponent_form(v, precision.unwrap_or(6)).0,
            _ => {
                let p = precision.unwrap_or(6).max(1);
                let (scientific, exp) = exponent_form(v, p - 1);
                let s = if exp < -4 || exp >= p as i32 {
                    scientific
                } else {
                    format!("{:.*}", (p as i32 - 1 - exp).max(0) as usize, v)
                };
                if alternate {
                    s
                } else {
                    trim_zeros(&s)
                }
            }
        }
    };
    if conv.is_ascii_uppercase() {
        out = out.to_ascii_uppercase();
    }
    out
}

#[derive(Default)]
struct Spec {
    left: bool,
    zero: bool,
    plus: bool,
    space: bool,
    alternate: bool,
    width: usize,
    precision: Option<usize>,
}

impl Spec {
    /// `sign` and `prefix` stay in front of the zeros that pad to the width.
    fn pad(&self, out: &mut String, sign: &str, body: &str, numeric: bool) {
        // Widths count screen columns, so tables with accents and CJK line up.
        let used = sign.len() + crate::unicode::str_width(body);
        let fill = self.width.saturating_sub(used);
        if self.left {
            out.push_str(sign);
            out.push_str(body);
            out.push_str(&" ".repeat(fill));
        } else if self.zero && numeric {
            out.push_str(sign);
            out.push_str(&"0".repeat(fill));
            out.push_str(body);
        } else {
            out.push_str(&" ".repeat(fill));
            out.push_str(sign);
            out.push_str(body);
        }
    }

    fn sign(&self, negative: bool) -> &'static str {
        if negative {
            "-"
        } else if self.plus {
            "+"
        } else if self.space {
            " "
        } else {
            ""
        }
    }
}

struct Printer<'a> {
    fmt: Vec<char>,
    args: &'a [String],
    used: usize,
    out: String,
    status: i32,
}

impl Printer<'_> {
    fn next(&mut self) -> String {
        let a = self.args.get(self.used).cloned();
        self.used += a.is_some() as usize;
        a.unwrap_or_default()
    }

    fn complain(&mut self, arg: &str, why: &str) {
        eprintln!("printf: {}: {}", arg, why);
        self.status = 1;
    }

    /// One pass over the format. `false` when the output is to end here.
    fn pass(&mut self) -> Result<bool, String> {
        let mut i = 0;
        let mut literal = String::new();
        while i < self.fmt.len() {
            if self.fmt[i] != '%' {
                literal.push(self.fmt[i]);
                i += 1;
                continue;
            }
            self.out.push_str(&unescape_format(&literal));
            literal.clear();
            i += 1;
            if self.fmt.get(i) == Some(&'%') {
                self.out.push('%');
                i += 1;
                continue;
            }
            let mut spec = Spec::default();
            while let Some(&f) = self.fmt.get(i).filter(|c| "-0+ #".contains(**c)) {
                match f {
                    '-' => spec.left = true,
                    '0' => spec.zero = true,
                    '+' => spec.plus = true,
                    ' ' => spec.space = true,
                    _ => spec.alternate = true,
                }
                i += 1;
            }
            if self.fmt.get(i) == Some(&'*') {
                i += 1;
                let n = integer(&self.next()).0;
                spec.left |= n < 0;
                spec.width = n.unsigned_abs().min(10_000) as usize;
            } else {
                spec.width = self.number(&mut i).unwrap_or(0).min(10_000);
            }
            if self.fmt.get(i) == Some(&'.') {
                i += 1;
                spec.precision = if self.fmt.get(i) == Some(&'*') {
                    i += 1;
                    let n = integer(&self.next()).0;
                    (n >= 0).then(|| n.min(100) as usize)
                } else {
                    Some(self.number(&mut i).unwrap_or(0).min(100))
                };
            }
            // Length modifiers mean nothing here: every number is 64 bits.
            while self.fmt.get(i).is_some_and(|c| "hljztL".contains(*c)) && i + 1 < self.fmt.len() {
                i += 1;
            }
            let Some(&conv) = self.fmt.get(i) else {
                return Err("missing format character".into());
            };
            i += 1;
            match conv {
                's' => {
                    let v = self.next();
                    let v = match spec.precision {
                        Some(p) => v.chars().take(p).collect(),
                        None => v,
                    };
                    spec.pad(&mut self.out, "", &v, false);
                }
                'b' => {
                    let arg = self.next();
                    let (v, stop) = super::text::unescape(&arg);
                    spec.pad(&mut self.out, "", &v, false);
                    if stop {
                        return Ok(false);
                    }
                }
                'c' => {
                    // No argument gives a NUL byte, as in bash.
                    let v: String = self.next().chars().next().unwrap_or('\0').to_string();
                    spec.pad(&mut self.out, "", &v, false);
                }
                '(' => {
                    let close = (i..self.fmt.len()).find(|&j| self.fmt[j] == ')' && self.fmt.get(j + 1) == Some(&'T'));
                    let Some(close) = close else {
                        return Err("`(': invalid format character".into());
                    };
                    let form: String = self.fmt[i..close].iter().collect();
                    i = close + 2;
                    let arg = self.next();
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs() as i64);
                    // No argument, -1 and -2 all mean about now.
                    let secs = match integer(&arg).0 {
                        _ if arg.is_empty() => now,
                        -1 | -2 => now,
                        n => n as i64,
                    };
                    let v = datecmd::format(secs, 0, if form.is_empty() { "%X" } else { &form });
                    spec.pad(&mut self.out, "", &v, false);
                }
                'd' | 'i' | 'u' | 'x' | 'X' | 'o' => {
                    let arg = self.next();
                    let (mut v, ok) = integer(&arg);
                    if let Err(why) = ok {
                        self.complain(&arg, why);
                    }
                    let signed = matches!(conv, 'd' | 'i');
                    let limit = if signed { i64::MAX as i128 } else { u64::MAX as i128 };
                    if v > limit || v < -(u64::MAX as i128) || (signed && v < i64::MIN as i128) {
                        self.complain(&arg, "Numerical result out of range");
                        v = if v < 0 { i64::MIN as i128 } else { limit };
                    }
                    let magnitude = if signed { v.unsigned_abs() as u64 } else { v as u64 };
                    let mut digits = match conv {
                        'x' => format!("{:x}", magnitude),
                        'X' => format!("{:X}", magnitude),
                        'o' => format!("{:o}", magnitude),
                        _ => magnitude.to_string(),
                    };
                    if let Some(p) = spec.precision {
                        spec.zero = false;
                        if p == 0 && magnitude == 0 {
                            digits.clear();
                        }
                        digits = format!("{:0>width$}", digits, width = p);
                    }
                    let prefix = match conv {
                        'x' if spec.alternate && magnitude != 0 => "0x",
                        'X' if spec.alternate && magnitude != 0 => "0X",
                        'o' if spec.alternate && !digits.starts_with('0') => "0",
                        _ if signed => spec.sign(v < 0),
                        _ => "",
                    };
                    spec.pad(&mut self.out, prefix, &digits, true);
                }
                'f' | 'F' | 'e' | 'E' | 'g' | 'G' => {
                    let arg = self.next();
                    let (v, ok) = float(&arg);
                    if let Err(why) = ok {
                        self.complain(&arg, why);
                    }
                    let body = float_body(conv, v, spec.precision, spec.alternate);
                    let sign = spec.sign(v.is_sign_negative() && !v.is_nan());
                    spec.pad(&mut self.out, sign, &body, v.is_finite());
                }
                other => return Err(format!("`{}': invalid format character", other)),
            }
        }
        self.out.push_str(&unescape_format(&literal));
        Ok(true)
    }

    fn number(&self, i: &mut usize) -> Option<usize> {
        let mut n: Option<usize> = None;
        while let Some(d) = self.fmt.get(*i).and_then(|c| c.to_digit(10)) {
            n = Some(n.unwrap_or(0).saturating_mul(10).saturating_add(d as usize));
            *i += 1;
        }
        n
    }
}

pub(super) fn run(args: &[String]) -> Res {
    let args = match args.first() {
        Some(a) if a == "--" => &args[1..],
        _ => args,
    };
    let (fmt, rest) = args.split_first().ok_or("usage: printf FORMAT [ARG...]")?;
    let mut p = Printer { fmt: fmt.chars().collect(), args: rest, used: 0, out: String::new(), status: 0 };
    let mut result = Ok(());
    loop {
        let before = p.used;
        match p.pass() {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => {
                result = Err(e);
                break;
            }
        }
        // The format is reused while it keeps consuming arguments.
        if p.used >= p.args.len() || p.used == before {
            break;
        }
    }
    std::io::stdout().write_all(&crate::unicode::to_bytes(&p.out)).map_err(|e| e.to_string())?;
    result.map(|_| p.status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_as_c_reads_them() {
        assert_eq!(integer("0x10"), (16, Ok(())));
        assert_eq!(integer("010"), (8, Ok(())));
        assert_eq!(integer("-3"), (-3, Ok(())));
        assert_eq!(integer("'a"), (97, Ok(())));
        assert_eq!(integer("1.5").0, 1);
        assert!(integer("1.5").1.is_err());
        assert!(integer("abc").1.is_err());
        assert_eq!(float_body('g', 1e6, None, false), "1e+06");
        assert_eq!(float_body('g', 1e5, None, false), "100000");
        assert_eq!(float_body('g', 1.0, Some(3), true), "1.00");
        assert_eq!(float_body('e', 12345.6789, Some(2), false), "1.23e+04");
    }
}
