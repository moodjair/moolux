use super::*;

// ───────────── arithmetic parser ─────────────

pub(super) struct ArithParser<'a> {
    pub(super) t: Vec<char>,
    pub(super) i: usize,
    pub(super) sh: &'a mut Shell,
}

impl<'a> ArithParser<'a> {
    pub(super) fn ws(&mut self) {
        while self.i < self.t.len() && self.t[self.i].is_whitespace() {
            self.i += 1;
        }
    }

    pub(super) fn peek_op(&mut self) -> Option<String> {
        self.ws();
        let rest: String = self.t[self.i..].iter().take(2).collect();
        for op in ["**", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||"] {
            if rest.starts_with(op) {
                return Some(op.to_string());
            }
        }
        rest.chars().next().filter(|c| "+-*/%<>&|^?:".contains(*c)).map(|c| c.to_string())
    }

    pub(super) fn prec(op: &str) -> i32 {
        match op {
            "||" => 1,
            "&&" => 2,
            "|" => 3,
            "^" => 4,
            "&" => 5,
            "==" | "!=" => 6,
            "<" | ">" | "<=" | ">=" => 7,
            "<<" | ">>" => 8,
            "+" | "-" => 9,
            "*" | "/" | "%" => 10,
            "**" => 11,
            _ => -1,
        }
    }

    pub(super) fn parse_expr(&mut self, min: i32) -> i64 {
        let mut lhs = self.parse_unary();
        loop {
            let Some(op) = self.peek_op() else { break };
            if op == "?" || op == ":" {
                break;
            }
            let p = Self::prec(&op);
            if p < 0 || p < min {
                break;
            }
            self.i += op.len();
            let rhs = self.parse_expr(p + 1);
            lhs = match op.as_str() {
                "+" => lhs.wrapping_add(rhs),
                "-" => lhs.wrapping_sub(rhs),
                "*" => lhs.wrapping_mul(rhs),
                "/" => {
                    if rhs == 0 {
                        0
                    } else {
                        lhs / rhs
                    }
                }
                "%" => {
                    if rhs == 0 {
                        0
                    } else {
                        lhs % rhs
                    }
                }
                "**" => lhs.wrapping_pow(rhs.max(0) as u32),
                "<<" => lhs << (rhs & 63),
                ">>" => lhs >> (rhs & 63),
                "<" => (lhs < rhs) as i64,
                ">" => (lhs > rhs) as i64,
                "<=" => (lhs <= rhs) as i64,
                ">=" => (lhs >= rhs) as i64,
                "==" => (lhs == rhs) as i64,
                "!=" => (lhs != rhs) as i64,
                "&&" => (lhs != 0 && rhs != 0) as i64,
                "||" => (lhs != 0 || rhs != 0) as i64,
                "&" => lhs & rhs,
                "|" => lhs | rhs,
                "^" => lhs ^ rhs,
                _ => lhs,
            };
        }
        self.ws();
        if min == 0 && self.i < self.t.len() && self.t[self.i] == '?' {
            self.i += 1;
            let a = self.parse_expr(0);
            self.ws();
            if self.i < self.t.len() && self.t[self.i] == ':' {
                self.i += 1;
            }
            let b = self.parse_expr(0);
            return if lhs != 0 { a } else { b };
        }
        lhs
    }

    pub(super) fn parse_unary(&mut self) -> i64 {
        self.ws();
        if self.i >= self.t.len() {
            return 0;
        }
        match self.t[self.i] {
            '-' => {
                self.i += 1;
                -self.parse_unary()
            }
            '+' => {
                self.i += 1;
                self.parse_unary()
            }
            '!' => {
                self.i += 1;
                (self.parse_unary() == 0) as i64
            }
            '~' => {
                self.i += 1;
                !self.parse_unary()
            }
            '(' => {
                self.i += 1;
                let v = self.parse_expr(0);
                self.ws();
                if self.i < self.t.len() && self.t[self.i] == ')' {
                    self.i += 1;
                }
                v
            }
            c if c.is_ascii_digit() => {
                let start = self.i;
                while self.i < self.t.len() && (self.t[self.i].is_ascii_alphanumeric()) {
                    self.i += 1;
                }
                let s: String = self.t[start..self.i].iter().collect();
                if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                    i64::from_str_radix(h, 16).unwrap_or(0)
                } else if s.len() > 1 && s.starts_with('0') {
                    i64::from_str_radix(&s[1..], 8).unwrap_or(0)
                } else {
                    s.parse().unwrap_or(0)
                }
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let start = self.i;
                while self.i < self.t.len() && (self.t[self.i].is_ascii_alphanumeric() || self.t[self.i] == '_') {
                    self.i += 1;
                }
                let name: String = self.t[start..self.i].iter().collect();
                let v = self.sh.get_var(&name);
                v.trim().parse().unwrap_or(0)
            }
            _ => {
                self.i += 1;
                0
            }
        }
    }
}
