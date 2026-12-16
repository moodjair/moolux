//! `sort`, with the orderings and key fields of GNU sort (bytes are compared as in the C
//! locale).

use std::cmp::Ordering;
use std::fs;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{self, BufRead, Write};

use super::longopts;
use super::{each_input, Opts};

type Res = Result<i32, String>;

/// How two pieces of text are put in order.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Order {
    numeric: bool,
    general: bool,
    human: bool,
    version: bool,
    month: bool,
    random: bool,
    dictionary: bool,
    printable: bool,
    fold: bool,
    reverse: bool,
    skip_start: bool,
    skip_end: bool,
}

impl Order {
    /// Take one option letter; false when it is not an ordering.
    fn set(&mut self, letter: char, end: bool) -> bool {
        match letter {
            'n' => self.numeric = true,
            'g' => self.general = true,
            'h' => self.human = true,
            'V' => self.version = true,
            'M' => self.month = true,
            'R' => self.random = true,
            'd' => self.dictionary = true,
            'i' => self.printable = true,
            'f' => self.fold = true,
            'r' => self.reverse = true,
            'b' if end => self.skip_end = true,
            'b' => self.skip_start = true,
            _ => return false,
        }
        true
    }
}

/// `-k F[.C][OPTS][,F[.C][OPTS]]`, counted from 1.
#[derive(Debug, PartialEq)]
struct Key {
    start_field: usize,
    start_char: usize,
    end_field: Option<usize>,
    /// 0 = the last character of the end field.
    end_char: usize,
    order: Order,
}

fn parse_key(spec: &str, global: Order) -> Result<Key, String> {
    let bad = || format!("invalid key '{}'", spec);
    let mut order = Order::default();
    let mut own = false;
    let mut part = |text: &str, end: bool| -> Result<(usize, Option<usize>), String> {
        let split = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
        for letter in text[split..].chars() {
            if !order.set(letter, end) {
                return Err(bad());
            }
            own = true;
        }
        let (field, ch) = match text[..split].split_once('.') {
            Some((f, c)) => (f, Some(c.parse().map_err(|_| bad())?)),
            None => (&text[..split], None),
        };
        match field.parse() {
            Ok(n) if n > 0 => Ok((n, ch)),
            _ => Err(bad()),
        }
    };
    let (start, end) = match spec.split_once(',') {
        Some((a, b)) => (a, Some(b)),
        None => (spec, None),
    };
    let (start_field, start_char) = part(start, false)?;
    let end = end.map(|e| part(e, true)).transpose()?;
    Ok(Key {
        start_field,
        start_char: start_char.unwrap_or(1).max(1),
        end_field: end.map(|e| e.0),
        end_char: end.and_then(|e| e.1).unwrap_or(0),
        order: if own { order } else { global },
    })
}

/// Where each field begins and ends. Without a separator a field starts with the blanks
/// before it.
fn fields(line: &[u8], separator: Option<u8>) -> Vec<(usize, usize)> {
    let blank = |b: &u8| *b == b' ' || *b == b'\t';
    let mut out = Vec::new();
    if let Some(s) = separator {
        let mut start = 0;
        for piece in line.split(|b| *b == s) {
            out.push((start, start + piece.len()));
            start += piece.len() + 1;
        }
        return out;
    }
    let mut at = 0;
    while at < line.len() {
        let start = at;
        while line.get(at).is_some_and(blank) {
            at += 1;
        }
        while at < line.len() && !blank(&line[at]) {
            at += 1;
        }
        out.push((start, at));
    }
    out
}

fn extract<'a>(line: &'a [u8], key: &Key, separator: Option<u8>) -> &'a [u8] {
    let all = fields(line, separator);
    let skip = |from: usize, to: usize| from + line[from..to].iter().take_while(|b| **b == b' ' || **b == b'\t').count();
    let Some(&(mut from, to)) = all.get(key.start_field - 1) else { return &[] };
    if key.order.skip_start {
        from = skip(from, to);
    }
    from = (from + key.start_char - 1).min(line.len());
    let end = match key.end_field.and_then(|n| all.get(n - 1)) {
        None => line.len(),
        Some(&(_, to)) if key.end_char == 0 => to,
        Some(&(mut first, to)) => {
            if key.order.skip_end {
                first = skip(first, to);
            }
            (first + key.end_char).min(line.len())
        }
    };
    if from < end {
        &line[from..end]
    } else {
        &[]
    }
}

fn trim_start(mut s: &[u8]) -> &[u8] {
    while let [b' ' | b'\t', rest @ ..] = s {
        s = rest;
    }
    s
}

/// The number at the start: blanks, a minus sign, digits, a point and digits.
fn number(s: &[u8]) -> (f64, &[u8]) {
    let s = trim_start(s);
    let mut end = usize::from(s.first() == Some(&b'-'));
    let mut point = false;
    while let Some(&b) = s.get(end) {
        if b == b'.' && !point {
            point = true;
        } else if !b.is_ascii_digit() {
            break;
        }
        end += 1;
    }
    let value = std::str::from_utf8(&s[..end]).ok().and_then(|t| t.parse().ok()).unwrap_or(0.0);
    (value, &s[end..])
}

/// `-g`: anything strtod would read; text that is no number comes first.
fn general(s: &[u8]) -> Option<f64> {
    let s = trim_start(s);
    let text = String::from_utf8_lossy(&s[..s.len().min(64)]).into_owned();
    (1..=text.len()).rev().filter(|&n| text.is_char_boundary(n)).find_map(|n| text[..n].parse().ok())
}

/// `-h`: the sign, then the size of the suffix, then the number.
fn human(s: &[u8]) -> (i32, i32, f64) {
    let (value, rest) = number(s);
    let unit = rest.first().and_then(|b| b"KMGTPEZY".iter().position(|u| *u == b.to_ascii_uppercase())).map_or(0, |p| p as i32 + 1);
    let sign = if value > 0.0 {
        1
    } else if value < 0.0 {
        -1
    } else {
        0
    };
    (sign, unit * sign, value)
}

fn month(s: &[u8]) -> usize {
    let s = trim_start(s);
    let start: Vec<u8> = s.iter().take(3).map(u8::to_ascii_uppercase).collect();
    ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"].iter().position(|m| m.as_bytes() == start).map_or(0, |p| p + 1)
}

/// Version order: runs of digits count as numbers; `~` comes before everything, even the
/// end; letters come before other signs.
pub fn version_order(a: &[u8], b: &[u8]) -> Ordering {
    let rank = |c: Option<&u8>| match c {
        Some(b'~') => -1,
        None => 0,
        Some(c) if c.is_ascii_digit() => 0,
        Some(c) if c.is_ascii_alphabetic() => i32::from(*c),
        Some(c) => i32::from(*c) + 256,
    };
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        while a.get(i).is_some_and(|c| !c.is_ascii_digit()) || b.get(j).is_some_and(|c| !c.is_ascii_digit()) {
            let order = rank(a.get(i)).cmp(&rank(b.get(j)));
            if order.is_ne() {
                return order;
            }
            i += 1;
            j += 1;
        }
        let digits = |s: &[u8], at: &mut usize| -> (usize, usize) {
            while s.get(*at) == Some(&b'0') {
                *at += 1;
            }
            let start = *at;
            while s.get(*at).is_some_and(u8::is_ascii_digit) {
                *at += 1;
            }
            (start, *at)
        };
        let (x, y) = (digits(a, &mut i), digits(b, &mut j));
        let order = (x.1 - x.0).cmp(&(y.1 - y.0)).then_with(|| a[x.0..x.1].cmp(&b[y.0..y.1]));
        if order.is_ne() {
            return order;
        }
    }
    Ordering::Equal
}

fn compare_text(a: &[u8], b: &[u8], o: Order, seed: &RandomState) -> Ordering {
    let kept = |c: &u8| (!o.dictionary || c.is_ascii_alphanumeric() || *c == b' ' || *c == b'\t') && (!o.printable || (0x20..0x7f).contains(c));
    let fold = |c: u8| if o.fold { c.to_ascii_uppercase() } else { c };
    let (a, b) = if o.skip_start { (trim_start(a), trim_start(b)) } else { (a, b) };
    let order = if o.numeric {
        number(a).0.total_cmp(&number(b).0)
    } else if o.general {
        match (general(a), general(b)) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            (x, y) => x.is_some().cmp(&y.is_some()),
        }
    } else if o.human {
        let (x, y) = (human(a), human(b));
        x.0.cmp(&y.0).then(x.1.cmp(&y.1)).then(x.2.total_cmp(&y.2))
    } else if o.month {
        month(a).cmp(&month(b))
    } else if o.version {
        version_order(a, b)
    } else if o.random {
        let hash = |s: &[u8]| {
            let mut h = seed.build_hasher();
            h.write(s);
            h.finish()
        };
        hash(a).cmp(&hash(b)).then_with(|| a.cmp(b))
    } else {
        a.iter().filter(|c| kept(c)).map(|c| fold(*c)).cmp(b.iter().filter(|c| kept(c)).map(|c| fold(*c)))
    };
    if o.reverse {
        order.reverse()
    } else {
        order
    }
}

struct Sorter {
    keys: Vec<Key>,
    separator: Option<u8>,
    global: Order,
    seed: RandomState,
}

impl Sorter {
    /// The keys only; lines that are equal here are "the same" for `-u`.
    fn by_keys(&self, a: &[u8], b: &[u8]) -> Ordering {
        if self.keys.is_empty() {
            return compare_text(a, b, self.global, &self.seed);
        }
        self.keys.iter().fold(Ordering::Equal, |order, key| {
            order.then_with(|| compare_text(extract(a, key, self.separator), extract(b, key, self.separator), key.order, &self.seed))
        })
    }

    /// Keys, then the whole line as the last resort.
    fn full(&self, a: &[u8], b: &[u8]) -> Ordering {
        self.by_keys(a, b).then_with(|| if self.global.reverse { b.cmp(a) } else { a.cmp(b) })
    }
}

pub fn sort(args: &[String]) -> Res {
    let args = longopts::expand("sort", args);
    let o = Opts::parse(&args, "bdfghiMnRrVcCmsuz", "ktoST98")?;
    let mut global = Order::default();
    for letter in "bdfghiMnRrV".chars() {
        if o.has(letter) {
            global.set(letter, false);
            if letter == 'b' {
                global.set(letter, true);
            }
        }
    }
    let separator = match o.value('t') {
        None => None,
        Some("\\0") => Some(0),
        Some(s) if s.len() == 1 => Some(s.as_bytes()[0]),
        Some(s) => return Err(format!("multi-character tab '{}'", s)),
    };
    let sorter = Sorter {
        keys: o.values('k').iter().map(|k| parse_key(k, global)).collect::<Result<_, _>>()?,
        separator,
        global,
        seed: RandomState::new(),
    };
    let end = if o.has('z') { 0 } else { b'\n' };
    let mut all: Vec<Vec<u8>> = Vec::new();
    let rc = each_input("sort", &o.args, |_, r| {
        for line in r.split(end) {
            all.push(line?);
        }
        Ok(())
    });
    let (unique, stable) = (o.has('u'), o.has('s'));
    if o.has('c') || o.has('C') {
        let disorder = (1..all.len()).find(|&i| {
            let order = if unique || stable { sorter.by_keys(&all[i - 1], &all[i]) } else { sorter.full(&all[i - 1], &all[i]) };
            order.is_gt() || (unique && order.is_eq())
        });
        let Some(i) = disorder else { return Ok(rc) };
        if o.has('c') {
            let name = o.args.first().map_or("-", String::as_str);
            eprintln!("sort: {}:{}: disorder: {}", name, i + 1, String::from_utf8_lossy(&all[i]));
        }
        return Ok(1);
    }
    if unique || stable {
        all.sort_by(|a, b| sorter.by_keys(a, b));
    } else {
        all.sort_by(|a, b| sorter.full(a, b));
    }
    if unique {
        all.dedup_by(|a, b| sorter.by_keys(a, b).is_eq());
    }
    let out: Box<dyn Write> = match o.value('o') {
        Some(p) => Box::new(fs::File::create(super::path(p)).map_err(|e| format!("{}: {}", p, e))?),
        None => Box::new(io::stdout()),
    };
    let mut out = io::BufWriter::new(out);
    for line in all {
        out.write_all(&line).and_then(|()| out.write_all(&[end])).map_err(|e| e.to_string())?;
    }
    out.flush().map_err(|e| e.to_string())?;
    Ok(rc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(global: &str, keys: &[&str], separator: Option<u8>, lines: &[&str]) -> Vec<String> {
        let mut order = Order::default();
        global.chars().for_each(|c| {
            order.set(c, false);
        });
        let s = Sorter { keys: keys.iter().map(|k| parse_key(k, order).unwrap()).collect(), separator, global: order, seed: RandomState::new() };
        let mut all: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        all.sort_by(|a, b| s.full(a.as_bytes(), b.as_bytes()));
        all
    }

    #[test]
    fn orderings() {
        assert_eq!(sorted("V", &[], None, &["v1.10", "v1.2", "v1.9", "v1.2~rc1"]), ["v1.2~rc1", "v1.2", "v1.9", "v1.10"]);
        assert_eq!(sorted("h", &[], None, &["1G", "512", "2M", "1K", "-1K"]), ["-1K", "512", "1K", "2M", "1G"]);
        assert_eq!(sorted("M", &[], None, &["Mar", "x", "Jan"]), ["x", "Jan", "Mar"]);
        assert_eq!(sorted("g", &[], None, &["1e3", "9", "no"]), ["no", "9", "1e3"]);
    }

    #[test]
    fn keys() {
        assert_eq!(sorted("", &["2nr", "1,1"], None, &["b 2", "a 1", "c 3"]), ["c 3", "b 2", "a 1"]);
        assert_eq!(sorted("", &["2,2r"], Some(b':'), &["a:x", "d:z", "b:y"]), ["d:z", "b:y", "a:x"]);
        assert_eq!(sorted("", &["1.2,1.2"], None, &["ab", "ba"]), ["ba", "ab"]);
        assert!(parse_key("0", Order::default()).is_err());
        assert!(parse_key("1x", Order::default()).is_err());
    }
}
