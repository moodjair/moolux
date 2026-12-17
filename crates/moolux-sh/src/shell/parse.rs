use super::*;

// ───────────────────────────── AST & Parser ─────────────────────────────

#[derive(Clone, Debug)]
pub struct Redir {
    pub fd: i32,
    pub kind: RKind,
    pub target: Word,
}

#[derive(Clone, Debug, Default)]
pub struct SimpleCmd {
    pub assigns: Vec<(String, Word)>,
    pub words: Vec<Word>,
    pub redirs: Vec<Redir>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AoOp {
    And,
    Or,
}

#[derive(Clone, Debug)]
pub enum Node {
    Simple(SimpleCmd),
    Pipeline(bool, Vec<Node>),
    AndOr(Box<Node>, Vec<(AoOp, Node)>),
    List(Vec<(Node, bool)>),
    If(Vec<(Node, Node)>, Option<Box<Node>>),
    While(Box<Node>, Box<Node>, bool),
    For(String, Option<Vec<Word>>, Box<Node>),
    Case(Word, Vec<(Vec<Word>, Node)>),
    Group(Box<Node>),
    Subshell(Box<Node>),
    FuncDef(String, Rc<Node>),
    Redirected(Box<Node>, Vec<Redir>),
}

pub struct Parser {
    pub(super) toks: Vec<Tok>,
    pub(super) i: usize,
}

pub(super) fn kw_of(t: &Tok) -> Option<&str> {
    if let Tok::Word(w) = t {
        if w.len() == 1 && w[0].kind == Kind::Unq {
            return Some(w[0].text.as_str());
        }
    }
    None
}

impl Parser {
    pub fn new(toks: Vec<Tok>) -> Self {
        Parser { toks, i: 0 }
    }

    pub(super) fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.i)
    }

    pub(super) fn at_kw(&self, kw: &str) -> bool {
        self.peek().and_then(kw_of) == Some(kw)
    }

    pub(super) fn skip_nl(&mut self) {
        while matches!(self.peek(), Some(Tok::Nl)) {
            self.i += 1;
        }
    }

    pub(super) fn expect_kw(&mut self, kw: &str) -> Result<(), ParseErr> {
        self.skip_nl_if(kw);
        match self.peek() {
            None => Err(ParseErr::Incomplete),
            Some(t) if kw_of(t) == Some(kw) => {
                self.i += 1;
                Ok(())
            }
            Some(_) => Err(ParseErr::Syntax(format!("syntax error: expected `{}'", kw))),
        }
    }

    pub(super) fn skip_nl_if(&mut self, _kw: &str) {
        while matches!(self.peek(), Some(Tok::Nl) | Some(Tok::Semi)) {
            self.i += 1;
        }
    }

    pub fn parse_program(&mut self) -> Result<Node, ParseErr> {
        let n = self.parse_list(&[])?;
        if self.i < self.toks.len() {
            return Err(ParseErr::Syntax(match &self.toks[self.i] {
                Tok::RParen => "syntax error near unexpected token `)'".into(),
                Tok::DSemi => "syntax error near unexpected token `;;'".into(),
                t => format!("syntax error near unexpected token `{}'", kw_of(t).unwrap_or("?")),
            }));
        }
        Ok(n)
    }

    pub(super) fn at_stop(&self, stops: &[&str]) -> bool {
        match self.peek() {
            None => true,
            Some(Tok::RParen) => stops.contains(&")"),
            Some(Tok::DSemi) => stops.contains(&";;"),
            Some(t) => match kw_of(t) {
                Some(k) => stops.contains(&k),
                None => false,
            },
        }
    }

    pub(super) fn parse_list(&mut self, stops: &[&str]) -> Result<Node, ParseErr> {
        let mut items = Vec::new();
        loop {
            while matches!(self.peek(), Some(Tok::Nl) | Some(Tok::Semi)) {
                self.i += 1;
            }
            if self.peek().is_none() {
                if stops.is_empty() {
                    break;
                }
                return Err(ParseErr::Incomplete);
            }
            if self.at_stop(stops) {
                break;
            }
            if matches!(self.peek(), Some(Tok::RParen) | Some(Tok::DSemi)) {
                break;
            }
            let node = self.parse_and_or()?;
            let mut bg = false;
            match self.peek() {
                Some(Tok::Amp) => {
                    bg = true;
                    self.i += 1;
                }
                Some(Tok::Semi) | Some(Tok::Nl) => self.i += 1,
                _ => {}
            }
            items.push((node, bg));
        }
        Ok(Node::List(items))
    }

    pub(super) fn parse_and_or(&mut self) -> Result<Node, ParseErr> {
        let first = self.parse_pipeline()?;
        let mut rest = Vec::new();
        loop {
            let op = match self.peek() {
                Some(Tok::AndIf) => AoOp::And,
                Some(Tok::OrIf) => AoOp::Or,
                _ => break,
            };
            self.i += 1;
            self.skip_nl();
            if self.peek().is_none() {
                return Err(ParseErr::Incomplete);
            }
            rest.push((op, self.parse_pipeline()?));
        }
        Ok(if rest.is_empty() { first } else { Node::AndOr(Box::new(first), rest) })
    }

    pub(super) fn parse_pipeline(&mut self) -> Result<Node, ParseErr> {
        let mut negate = false;
        if self.at_kw("!") {
            negate = true;
            self.i += 1;
        }
        let mut cmds = vec![self.parse_command()?];
        while matches!(self.peek(), Some(Tok::Pipe)) {
            self.i += 1;
            self.skip_nl();
            if self.peek().is_none() {
                return Err(ParseErr::Incomplete);
            }
            cmds.push(self.parse_command()?);
        }
        if cmds.len() == 1 && !negate {
            Ok(cmds.pop().unwrap())
        } else {
            Ok(Node::Pipeline(negate, cmds))
        }
    }

    pub(super) fn parse_redirs(&mut self) -> Result<Vec<Redir>, ParseErr> {
        let mut v = Vec::new();
        while let Some(Tok::Redir(fd, kind)) = self.peek().cloned() {
            self.i += 1;
            match self.peek().cloned() {
                Some(Tok::Word(w)) => {
                    self.i += 1;
                    v.push(Redir { fd, kind, target: w });
                }
                None => return Err(ParseErr::Incomplete),
                _ => return Err(ParseErr::Syntax("syntax error: missing redirection target".into())),
            }
        }
        Ok(v)
    }

    pub(super) fn wrap_redirs(&mut self, n: Node) -> Result<Node, ParseErr> {
        let r = self.parse_redirs()?;
        Ok(if r.is_empty() { n } else { Node::Redirected(Box::new(n), r) })
    }

    pub(super) fn parse_command(&mut self) -> Result<Node, ParseErr> {
        match self.peek() {
            None => return Err(ParseErr::Incomplete),
            Some(Tok::LParen) => {
                self.i += 1;
                let body = self.parse_list(&[")"])?;
                if !matches!(self.peek(), Some(Tok::RParen)) {
                    return Err(ParseErr::Incomplete);
                }
                self.i += 1;
                let n = Node::Subshell(Box::new(body));
                return self.wrap_redirs(n);
            }
            _ => {}
        }
        let kw = self.peek().and_then(kw_of).map(|s| s.to_string());
        match kw.as_deref() {
            Some("if") => {
                self.i += 1;
                let mut conds = Vec::new();
                let c = self.parse_list(&["then"])?;
                self.expect_kw("then")?;
                let b = self.parse_list(&["elif", "else", "fi"])?;
                conds.push((c, b));
                let mut else_b = None;
                loop {
                    if self.at_kw("elif") {
                        self.i += 1;
                        let c = self.parse_list(&["then"])?;
                        self.expect_kw("then")?;
                        let b = self.parse_list(&["elif", "else", "fi"])?;
                        conds.push((c, b));
                    } else if self.at_kw("else") {
                        self.i += 1;
                        else_b = Some(Box::new(self.parse_list(&["fi"])?));
                    } else {
                        break;
                    }
                }
                self.expect_kw("fi")?;
                let n = Node::If(conds, else_b);
                self.wrap_redirs(n)
            }
            Some(k @ ("while" | "until")) => {
                let until = k == "until";
                self.i += 1;
                let c = self.parse_list(&["do"])?;
                self.expect_kw("do")?;
                let b = self.parse_list(&["done"])?;
                self.expect_kw("done")?;
                let n = Node::While(Box::new(c), Box::new(b), until);
                self.wrap_redirs(n)
            }
            Some("for") => {
                self.i += 1;
                let var = match self.peek() {
                    Some(Tok::Word(w)) => w.iter().map(|s| s.text.clone()).collect::<String>(),
                    None => return Err(ParseErr::Incomplete),
                    _ => return Err(ParseErr::Syntax("syntax error in for".into())),
                };
                self.i += 1;
                while matches!(self.peek(), Some(Tok::Nl)) {
                    self.i += 1;
                }
                let mut items = None;
                if self.at_kw("in") {
                    self.i += 1;
                    let mut v = Vec::new();
                    while let Some(Tok::Word(w)) = self.peek().cloned() {
                        self.i += 1;
                        v.push(w);
                    }
                    items = Some(v);
                }
                self.skip_nl_if("do");
                self.expect_kw("do")?;
                let b = self.parse_list(&["done"])?;
                self.expect_kw("done")?;
                let n = Node::For(var, items, Box::new(b));
                self.wrap_redirs(n)
            }
            Some("case") => {
                self.i += 1;
                let w = match self.peek().cloned() {
                    Some(Tok::Word(w)) => w,
                    None => return Err(ParseErr::Incomplete),
                    _ => return Err(ParseErr::Syntax("syntax error in case".into())),
                };
                self.i += 1;
                self.skip_nl();
                self.expect_kw("in")?;
                let mut arms = Vec::new();
                loop {
                    self.skip_nl_if("esac");
                    if self.at_kw("esac") {
                        self.i += 1;
                        break;
                    }
                    if self.peek().is_none() {
                        return Err(ParseErr::Incomplete);
                    }
                    if matches!(self.peek(), Some(Tok::LParen)) {
                        self.i += 1;
                    }
                    let mut pats = Vec::new();
                    loop {
                        match self.peek().cloned() {
                            Some(Tok::Word(w)) => {
                                self.i += 1;
                                pats.push(w);
                            }
                            None => return Err(ParseErr::Incomplete),
                            _ => return Err(ParseErr::Syntax("syntax error in case pattern".into())),
                        }
                        match self.peek() {
                            Some(Tok::Pipe) => self.i += 1,
                            Some(Tok::RParen) => {
                                self.i += 1;
                                break;
                            }
                            None => return Err(ParseErr::Incomplete),
                            _ => return Err(ParseErr::Syntax("syntax error in case pattern".into())),
                        }
                    }
                    let body = self.parse_list(&[";;", "esac"])?;
                    if matches!(self.peek(), Some(Tok::DSemi)) {
                        self.i += 1;
                    }
                    arms.push((pats, body));
                }
                let n = Node::Case(w, arms);
                self.wrap_redirs(n)
            }
            Some("{") => {
                self.i += 1;
                let b = self.parse_list(&["}"])?;
                self.expect_kw("}")?;
                let n = Node::Group(Box::new(b));
                self.wrap_redirs(n)
            }
            Some("function") => {
                self.i += 1;
                let name = match self.peek() {
                    Some(Tok::Word(w)) => w.iter().map(|s| s.text.clone()).collect::<String>(),
                    None => return Err(ParseErr::Incomplete),
                    _ => return Err(ParseErr::Syntax("syntax error in function".into())),
                };
                self.i += 1;
                if matches!(self.peek(), Some(Tok::LParen)) {
                    self.i += 1;
                    if matches!(self.peek(), Some(Tok::RParen)) {
                        self.i += 1;
                    }
                }
                self.skip_nl();
                let body = self.parse_command()?;
                Ok(Node::FuncDef(name, Rc::new(body)))
            }
            _ => {
                // function definition: name ( ) body
                if let (Some(Tok::Word(w)), Some(Tok::LParen), Some(Tok::RParen)) = (self.toks.get(self.i), self.toks.get(self.i + 1), self.toks.get(self.i + 2)) {
                    if w.len() == 1 && w[0].kind == Kind::Unq {
                        let name = w[0].text.clone();
                        self.i += 3;
                        self.skip_nl();
                        let body = self.parse_command()?;
                        return Ok(Node::FuncDef(name, Rc::new(body)));
                    }
                }
                self.parse_simple()
            }
        }
    }

    pub(super) fn parse_simple(&mut self) -> Result<Node, ParseErr> {
        let mut sc = SimpleCmd::default();
        loop {
            match self.peek().cloned() {
                Some(Tok::Word(w)) => {
                    if sc.words.is_empty() {
                        if let Some((name, val)) = split_assign(&w) {
                            self.i += 1;
                            sc.assigns.push((name, val));
                            continue;
                        }
                    }
                    self.i += 1;
                    sc.words.push(w);
                }
                Some(Tok::Redir(fd, kind)) => {
                    self.i += 1;
                    match self.peek().cloned() {
                        Some(Tok::Word(w)) => {
                            self.i += 1;
                            sc.redirs.push(Redir { fd, kind, target: w });
                        }
                        None => return Err(ParseErr::Incomplete),
                        _ => return Err(ParseErr::Syntax("syntax error: missing redirection target".into())),
                    }
                }
                _ => break,
            }
        }
        if sc.words.is_empty() && sc.assigns.is_empty() && sc.redirs.is_empty() {
            return Err(ParseErr::Syntax(match self.peek() {
                Some(Tok::Pipe) => "syntax error near unexpected token `|'".into(),
                Some(Tok::AndIf) => "syntax error near unexpected token `&&'".into(),
                Some(Tok::OrIf) => "syntax error near unexpected token `||'".into(),
                Some(Tok::Amp) => "syntax error near unexpected token `&'".into(),
                Some(t) => format!("syntax error near unexpected token `{}'", kw_of(t).unwrap_or("?")),
                None => "syntax error".into(),
            }));
        }
        Ok(Node::Simple(sc))
    }
}

pub(super) fn split_assign(w: &Word) -> Option<(String, Word)> {
    let first = w.first()?;
    if first.kind != Kind::Unq {
        return None;
    }
    let eq = first.text.find('=')?;
    let name = &first.text[..eq];
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || name.chars().next().unwrap().is_ascii_digit() {
        return None;
    }
    let mut val: Word = Vec::new();
    let rest = &first.text[eq + 1..];
    if !rest.is_empty() {
        val.push(Seg { text: rest.to_string(), kind: Kind::Unq });
    }
    val.extend(w.iter().skip(1).cloned());
    Some((name.to_string(), val))
}

#[cfg(test)]
#[path = "../../../mangle.rs"]
mod mangle;

#[cfg(test)]
mod broken {
    use super::*;

    #[test]
    fn broken_input_does_not_panic() {
        let seeds: &[&[u8]] = &[b"for i in $(seq 1 3); do echo \"${i:-x}\" | cat >> f 2>&1; done", b"case $x in a|b) f() { :; };; *) if [ -n \"$((1+2))\" ]; then (cd /; ls) & fi;; esac\ncat <<EOF\nx\nEOF\n"];
        for b in super::mangle::inputs(seeds) {
            if let Ok(toks) = lex(&String::from_utf8_lossy(&b)) {
                let _ = Parser { toks, i: 0 }.parse_program();
            }
        }
    }
}
