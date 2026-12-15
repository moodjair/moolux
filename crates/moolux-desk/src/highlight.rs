//! Colours for the text editor: comments, strings, numbers and keywords, a line at a time.

const COMMENT: u32 = 0x7f8a7f;
const STRING: u32 = 0xc8884a;
const NUMBER: u32 = 0x4a92c4;
const WORD: u32 = 0xa878c8;

pub struct Language {
    /// What starts a comment that runs to the end of the line.
    comments: &'static [&'static str],
    keywords: &'static [&'static str],
    /// Lines starting with "#" are headings, and nothing else is coloured.
    markdown: bool,
}

const RUST: Language = Language { comments: &["//"], keywords: &["as", "async", "await", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while"], markdown: false };
const SHELL: Language = Language { comments: &["#"], keywords: &["case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if", "in", "local", "return", "then", "until", "while"], markdown: false };
const PYTHON: Language = Language { comments: &["#"], keywords: &["and", "as", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return", "True", "try", "while", "with", "yield"], markdown: false };
const DATA: Language = Language { comments: &["#"], keywords: &["true", "false", "null", "yes", "no"], markdown: false };
const JSON: Language = Language { comments: &[], keywords: &["true", "false", "null"], markdown: false };
const CONF: Language = Language { comments: &["#", ";"], keywords: &["true", "false", "yes", "no", "on", "off"], markdown: false };
const MARKDOWN: Language = Language { comments: &[], keywords: &[], markdown: true };

/// What a file of this name is written in, when it is one that is coloured.
pub fn language(path: &str) -> Option<&'static Language> {
    let name = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    Some(match name.rsplit_once('.')?.1 {
        "rs" => &RUST,
        "sh" => &SHELL,
        "py" => &PYTHON,
        "json" => &JSON,
        "toml" | "yaml" | "yml" => &DATA,
        "conf" | "ini" => &CONF,
        "md" => &MARKDOWN,
        _ => return None,
    })
}

/// A colour for each character of the line; `plain` for the rest.
pub fn colours(line: &[char], lang: &Language, plain: u32) -> Vec<u32> {
    let mut out = vec![plain; line.len()];
    if lang.markdown {
        if line.first() == Some(&'#') {
            out.fill(WORD);
        }
        return out;
    }
    let mut i = 0;
    while i < line.len() {
        let c = line[i];
        // A "#" inside a word, as in "$#" or "a#b", starts no comment.
        let after_space = i == 0 || line[i - 1].is_whitespace();
        if lang.comments.iter().any(|m| (after_space || *m == "//") && m.chars().enumerate().all(|(k, ch)| line.get(i + k) == Some(&ch))) {
            out[i..].fill(COMMENT);
            break;
        }
        let end = if c == '"' || (c == '\'' && quoted(line, i)) {
            let mut j = i + 1;
            while j < line.len() && line[j] != c {
                j += if line[j] == '\\' { 2 } else { 1 };
            }
            let end = (j + 1).min(line.len());
            out[i..end].fill(STRING);
            end
        } else if c.is_alphanumeric() || c == '_' {
            let end = i + line[i..].iter().take_while(|c| c.is_alphanumeric() || **c == '_').count();
            let word: String = line[i..end].iter().collect();
            if c.is_ascii_digit() {
                out[i..end].fill(NUMBER);
            } else if lang.keywords.contains(&word.as_str()) {
                out[i..end].fill(WORD);
            }
            end
        } else {
            i + 1
        };
        i = end;
    }
    out
}

/// An apostrophe that opens a quotation: not one within a word ("don't"), and with a
/// partner further on (not a Rust lifetime).
fn quoted(line: &[char], at: usize) -> bool {
    (at == 0 || !line[at - 1].is_alphanumeric()) && line[at + 1..].contains(&'\'') && line.get(at.wrapping_sub(1)) != Some(&'&') && line.get(at.wrapping_sub(1)) != Some(&'<')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(text: &str, name: &str) -> String {
        let line: Vec<char> = text.chars().collect();
        colours(&line, language(name).unwrap(), 0)
            .into_iter()
            .map(|c| match c {
                COMMENT => 'c',
                STRING => 's',
                NUMBER => 'n',
                WORD => 'k',
                _ => '.',
            })
            .collect()
    }

    #[test]
    fn words_strings_numbers_and_comments() {
        assert_eq!(marks("let a = 42; // no", "x.rs"), "kkk.....nn..ccccc");
        assert_eq!(marks("s=\"a # b\" # c", "x.sh"), "..sssssss.ccc");
        assert_eq!(marks("echo $# don't", "x.sh"), ".............");
        assert_eq!(marks("# Title", "x.md"), "kkkkkkk");
        assert!(language("notes.txt").is_none() && language("Makefile").is_none());
    }
}
