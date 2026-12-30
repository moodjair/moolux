
// ───────────────────────────── Lexer ─────────────────────────────

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Unq,
    Sq,
    Dq,
    /// `<(command)`: the text is the command, the word a file that reads its output.
    ProcIn,
    /// `>(command)`: a file that writes into its input.
    ProcOut,
}

#[derive(Clone, Debug)]
pub struct Seg {
    pub text: String,
    pub kind: Kind,
}

pub type Word = Vec<Seg>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RKind {
    In,
    Out,
    Append,
    DupOut,
    DupIn,
    Here,
    HereStr,
}

#[derive(Clone, Debug)]
pub enum Tok {
    Word(Word),
    Pipe,
    AndIf,
    OrIf,
    Semi,
    DSemi,
    Amp,
    LParen,
    RParen,
    Nl,
    Redir(i32, RKind),
}

#[derive(Debug)]
pub enum ParseErr {
    Incomplete,
    Syntax(String),
}

pub(super) fn scan_balanced(c: &[char], mut i: usize, open: char, close: char) -> Option<usize> {
    // `i` points at the opening char; returns index just after the matching close.
    let mut depth = 0;
    while i < c.len() {
        match c[i] {
            '\\' => i += 1,
            '\'' if open == '(' => {
                i += 1;
                while i < c.len() && c[i] != '\'' {
                    i += 1;
                }
            }
            '"' if open == '(' || open == '{' => {
                i += 1;
                while i < c.len() && c[i] != '"' {
                    if c[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            ch if ch == open => depth += 1,
            ch if ch == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

pub(super) fn is_delim(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '|' | '&' | ';' | '(' | ')' | '<' | '>')
}

pub fn lex(src: &str) -> Result<Vec<Tok>, ParseErr> {
    let c: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut toks: Vec<Tok> = Vec::new();
    // pending heredocs: (token index, delimiter, strip tabs, expand)
    let mut pending: Vec<(usize, String, bool, bool)> = Vec::new();

    while i < c.len() {
        let ch = c[i];
        match ch {
            ' ' | '\t' | '\r' => i += 1,
            '\n' => {
                toks.push(Tok::Nl);
                i += 1;
                for (idx, delim, strip, expand) in pending.drain(..) {
                    let mut body = String::new();
                    let mut found = false;
                    while i < c.len() {
                        let mut j = i;
                        while j < c.len() && c[j] != '\n' {
                            j += 1;
                        }
                        let line: String = c[i..j].iter().collect();
                        i = if j < c.len() { j + 1 } else { j };
                        let cmp = if strip { line.trim_start_matches('\t') } else { line.as_str() };
                        if cmp == delim {
                            found = true;
                            break;
                        }
                        body.push_str(if strip { line.trim_start_matches('\t') } else { &line });
                        body.push('\n');
                    }
                    if !found {
                        return Err(ParseErr::Incomplete);
                    }
                    toks[idx] = Tok::Word(vec![Seg { text: body, kind: if expand { Kind::Dq } else { Kind::Sq } }]);
                }
            }
            '#' => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '|' => {
                if c.get(i + 1) == Some(&'|') {
                    toks.push(Tok::OrIf);
                    i += 2;
                } else {
                    toks.push(Tok::Pipe);
                    i += 1;
                }
            }
            '&' => {
                if c.get(i + 1) == Some(&'&') {
                    toks.push(Tok::AndIf);
                    i += 2;
                } else if c.get(i + 1) == Some(&'>') {
                    // &> file  => >file 2>&1
                    i += 2;
                    let kind = if c.get(i) == Some(&'>') {
                        i += 1;
                        RKind::Append
                    } else {
                        RKind::Out
                    };
                    toks.push(Tok::Redir(1, kind));
                    while i < c.len() && (c[i] == ' ' || c[i] == '\t') {
                        i += 1;
                    }
                    let (w, ni) = read_word(&c, i)?;
                    i = ni;
                    toks.push(Tok::Word(w));
                    toks.push(Tok::Redir(2, RKind::DupOut));
                    toks.push(Tok::Word(vec![Seg { text: "1".into(), kind: Kind::Unq }]));
                } else {
                    toks.push(Tok::Amp);
                    i += 1;
                }
            }
            ';' => {
                if c.get(i + 1) == Some(&';') {
                    toks.push(Tok::DSemi);
                    i += 2;
                } else {
                    toks.push(Tok::Semi);
                    i += 1;
                }
            }
            '(' => {
                toks.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                toks.push(Tok::RParen);
                i += 1;
            }
            '<' | '>' if c.get(i + 1) != Some(&'(') => {
                let (tok, ni) = lex_redir(&c, i, if ch == '<' { 0 } else { 1 }, &mut toks, &mut pending)?;
                i = ni;
                let _ = tok;
            }
            _ => {
                let (w, ni) = read_word(&c, i)?;
                i = ni;
                // fd-prefixed redirection: digits immediately followed by < or >
                let is_fd = w.len() == 1
                    && w[0].kind == Kind::Unq
                    && !w[0].text.is_empty()
                    && w[0].text.chars().all(|d| d.is_ascii_digit())
                    && matches!(c.get(i), Some('<') | Some('>'));
                if is_fd {
                    let fd: i32 = w[0].text.parse().unwrap_or(1);
                    let (_, ni2) = lex_redir(&c, i, fd, &mut toks, &mut pending)?;
                    i = ni2;
                } else {
                    toks.push(Tok::Word(w));
                }
            }
        }
    }
    if !pending.is_empty() {
        return Err(ParseErr::Incomplete);
    }
    Ok(toks)
}

pub(super) fn lex_redir(c: &[char], mut i: usize, default_fd: i32, toks: &mut Vec<Tok>, pending: &mut Vec<(usize, String, bool, bool)>) -> Result<((), usize), ParseErr> {
    let ch = c[i];
    i += 1;
    let next = c.get(i).copied();
    let kind;
    let mut strip = false;
    if ch == '<' {
        if next == Some('<') {
            i += 1;
            if c.get(i) == Some(&'<') {
                i += 1;
                kind = RKind::HereStr;
            } else {
                kind = RKind::Here;
                if c.get(i) == Some(&'-') {
                    strip = true;
                    i += 1;
                }
            }
        } else if next == Some('&') {
            i += 1;
            kind = RKind::DupIn;
        } else {
            kind = RKind::In;
        }
    } else if next == Some('>') {
        i += 1;
        kind = RKind::Append;
    } else if next == Some('&') {
        i += 1;
        kind = RKind::DupOut;
    } else if next == Some('|') {
        i += 1;
        kind = RKind::Out;
    } else {
        kind = RKind::Out;
    }
    toks.push(Tok::Redir(default_fd, kind));
    while i < c.len() && (c[i] == ' ' || c[i] == '\t') {
        i += 1;
    }
    if i >= c.len() {
        return Err(ParseErr::Syntax("syntax error near unexpected token `newline'".into()));
    }
    let (w, ni) = read_word(c, i)?;
    if kind == RKind::Here {
        let quoted = w.iter().any(|s| s.kind != Kind::Unq);
        let delim: String = w.iter().map(|s| s.text.clone()).collect();
        pending.push((toks.len(), delim, strip, !quoted));
        toks.push(Tok::Word(vec![]));
    } else {
        toks.push(Tok::Word(w));
    }
    Ok(((), ni))
}

pub(super) fn read_word(c: &[char], mut i: usize) -> Result<(Word, usize), ParseErr> {
    let mut segs: Word = Vec::new();
    let mut cur = String::new();
    fn flush(cur: &mut String, segs: &mut Word) {
        if !cur.is_empty() {
            segs.push(Seg { text: std::mem::take(cur), kind: Kind::Unq });
        }
    }
    while i < c.len() {
        let ch = c[i];
        if matches!(ch, '<' | '>') && c.get(i + 1) == Some(&'(') {
            flush(&mut cur, &mut segs);
            let end = scan_balanced(c, i + 1, '(', ')').ok_or(ParseErr::Incomplete)?;
            let kind = if ch == '<' { Kind::ProcIn } else { Kind::ProcOut };
            segs.push(Seg { text: c[i + 2..end - 1].iter().collect(), kind });
            i = end;
            continue;
        }
        if is_delim(ch) {
            break;
        }
        match ch {
            '\\' => {
                if i + 1 >= c.len() {
                    return Err(ParseErr::Incomplete);
                }
                let n = c[i + 1];
                i += 2;
                if n == '\n' {
                    continue;
                }
                flush(&mut cur, &mut segs);
                segs.push(Seg { text: n.to_string(), kind: Kind::Sq });
            }
            '\'' => {
                flush(&mut cur, &mut segs);
                let mut j = i + 1;
                while j < c.len() && c[j] != '\'' {
                    j += 1;
                }
                if j >= c.len() {
                    return Err(ParseErr::Incomplete);
                }
                segs.push(Seg { text: c[i + 1..j].iter().collect(), kind: Kind::Sq });
                i = j + 1;
            }
            '"' => {
                flush(&mut cur, &mut segs);
                let mut j = i + 1;
                let mut closed = false;
                while j < c.len() {
                    match c[j] {
                        '\\' => j += 2,
                        '"' => {
                            closed = true;
                            break;
                        }
                        '$' if c.get(j + 1) == Some(&'(') => match scan_balanced(c, j + 1, '(', ')') {
                            Some(e) => j = e,
                            None => return Err(ParseErr::Incomplete),
                        },
                        '$' if c.get(j + 1) == Some(&'{') => match scan_balanced(c, j + 1, '{', '}') {
                            Some(e) => j = e,
                            None => return Err(ParseErr::Incomplete),
                        },
                        '`' => {
                            j += 1;
                            while j < c.len() && c[j] != '`' {
                                j += 1;
                            }
                            j += 1;
                        }
                        _ => j += 1,
                    }
                }
                if !closed || j > c.len() {
                    return Err(ParseErr::Incomplete);
                }
                segs.push(Seg { text: c[i + 1..j].iter().collect(), kind: Kind::Dq });
                i = j + 1;
            }
            '`' => {
                let mut j = i + 1;
                while j < c.len() && c[j] != '`' {
                    j += 1;
                }
                if j >= c.len() {
                    return Err(ParseErr::Incomplete);
                }
                cur.extend(&c[i..=j]);
                i = j + 1;
            }
            '$' => {
                cur.push('$');
                i += 1;
                match c.get(i) {
                    Some('(') => match scan_balanced(c, i, '(', ')') {
                        Some(e) => {
                            cur.extend(&c[i..e]);
                            i = e;
                        }
                        None => return Err(ParseErr::Incomplete),
                    },
                    Some('{') => match scan_balanced(c, i, '{', '}') {
                        Some(e) => {
                            cur.extend(&c[i..e]);
                            i = e;
                        }
                        None => return Err(ParseErr::Incomplete),
                    },
                    Some('\'') => {
                        // $'...' ANSI-C quoting
                        cur.pop();
                        flush(&mut cur, &mut segs);
                        let mut j = i + 1;
                        let mut out = String::new();
                        while j < c.len() && c[j] != '\'' {
                            if c[j] == '\\' && j + 1 < c.len() {
                                j += 1;
                                out.push(match c[j] {
                                    'n' => '\n',
                                    't' => '\t',
                                    'r' => '\r',
                                    'e' => '\x1b',
                                    '0' => '\0',
                                    o => o,
                                });
                            } else {
                                out.push(c[j]);
                            }
                            j += 1;
                        }
                        if j >= c.len() {
                            return Err(ParseErr::Incomplete);
                        }
                        segs.push(Seg { text: out, kind: Kind::Sq });
                        i = j + 1;
                    }
                    _ => {}
                }
            }
            _ => {
                cur.push(ch);
                i += 1;
            }
        }
    }
    flush(&mut cur, &mut segs);
    if segs.is_empty() {
        // empty quoted word like "" or '' yields empty Sq seg above; truly empty only if nothing consumed
    }
    Ok((segs, i))
}
