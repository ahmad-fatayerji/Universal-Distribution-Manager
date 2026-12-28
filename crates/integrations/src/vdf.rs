//! A small, bounded parser for Valve's text `KeyValues` format (`.vdf`, `.acf`).
//!
//! The input is untrusted: size, nesting depth, entry count and token length
//! are all limited, and no input makes the parser panic.

use udm_core::{Error, ErrorKind, Result};

/// Largest file that is read at all.
pub const MAX_VDF_BYTES: usize = 4 * 1024 * 1024;
const MAX_DEPTH: usize = 32;
const MAX_ENTRIES: usize = 100_000;
const MAX_TOKEN_BYTES: usize = 32 * 1024;

/// A value: either text or a nested block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Block(Block),
}

/// Key and value pairs in file order. Keys compare without regard to case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Block(pub Vec<(String, Value)>);

impl Block {
    fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
    }

    /// The text value of the first entry called `key`.
    pub fn text(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(Value::Text(text)) => Some(text),
            _ => None,
        }
    }

    /// The nested block of the first entry called `key`.
    pub fn block(&self, key: &str) -> Option<&Block> {
        match self.get(key) {
            Some(Value::Block(block)) => Some(block),
            _ => None,
        }
    }
}

enum Token {
    Text(String),
    Open,
    Close,
}

/// Parses a whole document into its top-level block.
pub fn parse(bytes: &[u8]) -> Result<Block> {
    if bytes.len() > MAX_VDF_BYTES {
        return Err(too_big("the file is too large"));
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let mut lexer = Lexer { bytes, at: 0 };
    let mut entries = 0;
    parse_block(&mut lexer, 0, &mut entries)
}

fn parse_block(lexer: &mut Lexer, depth: usize, entries: &mut usize) -> Result<Block> {
    let mut block = Block::default();
    loop {
        let key = match lexer.next()? {
            Some(Token::Text(key)) => key,
            Some(Token::Close) if depth > 0 => return Ok(block),
            None if depth == 0 => return Ok(block),
            _ => return Err(broken()),
        };
        *entries += 1;
        if *entries > MAX_ENTRIES {
            return Err(too_big("the file has too many entries"));
        }
        let value = match lexer.next()? {
            Some(Token::Text(text)) => Value::Text(text),
            Some(Token::Open) if depth < MAX_DEPTH => Value::Block(parse_block(lexer, depth + 1, entries)?),
            Some(Token::Open) => return Err(too_big("the file is nested too deeply")),
            _ => return Err(broken()),
        };
        block.0.push((key, value));
    }
}

fn broken() -> Error {
    Error::malformed("the launcher file is damaged")
}

fn too_big(message: &str) -> Error {
    Error::new(ErrorKind::LimitExceeded, message)
}

struct Lexer<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Lexer<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    /// Skips white space, `//` comments and `[$PLATFORM]` conditions.
    fn skip(&mut self) {
        while let Some(byte) = self.peek() {
            let comment = byte == b'/' && self.bytes.get(self.at + 1) == Some(&b'/');
            if byte.is_ascii_whitespace() {
                self.at += 1;
            } else if comment || byte == b'[' {
                let end = if comment { b'\n' } else { b']' };
                while self.peek().is_some_and(|b| b != end) {
                    self.at += 1;
                }
                self.at = (self.at + 1).min(self.bytes.len());
            } else {
                break;
            }
        }
    }

    fn next(&mut self) -> Result<Option<Token>> {
        self.skip();
        let Some(byte) = self.peek() else { return Ok(None) };
        match byte {
            b'{' => {
                self.at += 1;
                Ok(Some(Token::Open))
            }
            b'}' => {
                self.at += 1;
                Ok(Some(Token::Close))
            }
            b'"' => self.quoted().map(Some),
            _ => self.bare().map(Some),
        }
    }

    fn quoted(&mut self) -> Result<Token> {
        self.at += 1;
        let mut out = Vec::new();
        loop {
            let byte = self.peek().ok_or_else(broken)?;
            self.at += 1;
            match byte {
                b'"' => return Ok(text(out)),
                b'\\' => {
                    let next = self.peek().ok_or_else(broken)?;
                    self.at += 1;
                    match next {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'\\' | b'"' => out.push(next),
                        other => out.extend([b'\\', other]),
                    }
                }
                other => out.push(other),
            }
            if out.len() > MAX_TOKEN_BYTES {
                return Err(too_big("the file holds an overlong value"));
            }
        }
    }

    fn bare(&mut self) -> Result<Token> {
        let start = self.at;
        while self.peek().is_some_and(|b| !b.is_ascii_whitespace() && !matches!(b, b'{' | b'}' | b'"')) {
            self.at += 1;
        }
        if self.at - start > MAX_TOKEN_BYTES {
            return Err(too_big("the file holds an overlong value"));
        }
        Ok(text(self.bytes[start..self.at].to_vec()))
    }
}

fn text(bytes: Vec<u8>) -> Token {
    Token::Text(String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn reads_nested_blocks_comments_and_escapes() {
        let source = br#"// header
            "libraryfolders"
            {
                "0" { "path" "D:\\Games \"A\"" [$WIN32] }
                bare value
            }"#;
        let root = parse(source).unwrap();
        let folders = root.block("LibraryFolders").unwrap();
        assert_eq!(folders.block("0").unwrap().text("PATH"), Some(r#"D:\Games "A""#));
        assert_eq!(folders.text("bare"), Some("value"));
        assert_eq!(folders.text("0"), None);
    }

    #[test]
    fn refuses_damaged_and_oversized_input() {
        for bad in [&b"\"a\""[..], b"\"a\" {", b"}", b"\"a\" \"unterminated", b"{ }", b"\"a\" }"] {
            assert_eq!(parse(bad).unwrap_err().kind(), ErrorKind::Malformed, "{bad:?}");
        }
        let deep = "a {".repeat(1000);
        assert_eq!(parse(deep.as_bytes()).unwrap_err().kind(), ErrorKind::LimitExceeded);
        let long = format!("a \"{}\"", "x".repeat(MAX_TOKEN_BYTES + 1));
        assert_eq!(parse(long.as_bytes()).unwrap_err().kind(), ErrorKind::LimitExceeded);
        let many = "a b\n".repeat(MAX_ENTRIES + 1);
        assert_eq!(parse(many.as_bytes()).unwrap_err().kind(), ErrorKind::LimitExceeded);
        assert_eq!(parse(&vec![b' '; MAX_VDF_BYTES + 1]).unwrap_err().kind(), ErrorKind::LimitExceeded);
    }

    proptest! {
        #[test]
        fn never_panics(bytes in proptest::collection::vec(prop_oneof![
            Just(b'"'), Just(b'{'), Just(b'}'), Just(b'\\'), Just(b'/'), Just(b'['), Just(b' '), Just(b'\n'), any::<u8>()
        ], 0..400)) {
            let _ = parse(&bytes);
        }
    }
}
