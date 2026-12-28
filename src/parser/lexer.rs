use super::{Diagnostic, FileId, Result, Span};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Word,
    Digits,
    Symbol,
    Byte(u8),
    Char(char),
    StringStart,
    InterpolatedStart,
    Eof,
}

#[derive(Clone, Copy, PartialEq)]
enum Literal {
    Byte,
    Char,
    String,
}

#[derive(Clone, Copy)]
pub struct Token<'s> {
    pub kind: TokenKind,
    pub text: &'s str,
    pub span: Span,
}

#[derive(Clone)]
pub struct Lexer<'s> {
    source: &'s str,
    pos: usize,
    file: FileId,
}

impl<'s> Lexer<'s> {
    pub fn new(source: &'s str, file: FileId) -> Self {
        Self {
            source,
            file,
            pos: if source.starts_with('\u{feff}') { 3 } else { 0 },
        }
    }

    fn rest(&self) -> &'s str {
        &self.source[self.pos..]
    }

    fn token(&self, start: usize, kind: TokenKind) -> Token<'s> {
        Token {
            kind,
            text: &self.source[start..self.pos],
            span: Span::at(self.file, start, self.pos),
        }
    }

    pub fn next_token(&mut self) -> Result<Token<'s>> {
        loop {
            self.pos += self
                .rest()
                .bytes()
                .take_while(u8::is_ascii_whitespace)
                .count();
            if !self.rest().starts_with("//") {
                break;
            }
            self.pos += self.rest().find(['\r', '\n']).unwrap_or(self.rest().len());
        }

        let start = self.pos;
        let input = self.rest().as_bytes();
        use TokenKind::*;
        let (kind, len) = match input {
            [] => (Eof, 0),
            [b'b', b'\'', ..] => return self.single_quoted(Literal::Byte),
            [b'\'', ..] => return self.single_quoted(Literal::Char),
            [b'a'..=b'z' | b'A'..=b'Z' | b'_', ..] => (
                Word,
                input
                    .iter()
                    .take_while(|&&b| b.is_ascii_alphanumeric() || b == b'_')
                    .count(),
            ),
            [b'0'..=b'9', ..] => (
                Digits,
                input.iter().take_while(|b| b.is_ascii_digit()).count(),
            ),
            [b'=' | b'!' | b'<' | b'>' | b'+' | b'-', b'=', ..]
            | [b'=' | b'-', b'>', ..]
            | [b'?', b'.' | b'?', ..]
            | [b'.', b'.', ..]
            | [b'&', b'&', ..]
            | [b'|', b'|', ..] => (Symbol, 2),
            [b'$', b'"', ..] => (InterpolatedStart, 2),
            [b'"', ..] => (StringStart, 1),
            [b, ..] if b"{}()[],;:.?^+-*/%<>=!".contains(b) => (Symbol, 1),
            _ => {
                let ch = self.rest().chars().next().unwrap();
                let span = Span::at(self.file, start, start + ch.len_utf8());
                return Err(
                    Diagnostic::new("E0001", span, format!("无法识别的字符 {ch:?}")).into(),
                );
            }
        };
        self.pos += len;
        Ok(self.token(start, kind))
    }

    fn single_quoted(&mut self, literal: Literal) -> Result<Token<'s>> {
        let start = self.pos;
        let byte = literal == Literal::Byte;
        self.pos += if byte { 2 } else { 1 };
        let mut value = None;
        let mut multiple = false;
        while let Some(ch) = self.rest().chars().next() {
            let decoded = match ch {
                '\r' | '\n' => break,
                '\'' => {
                    self.pos += 1;
                    if let Some(c) = value
                        && !multiple
                    {
                        let kind = if byte {
                            TokenKind::Byte(c as u8)
                        } else {
                            TokenKind::Char(c)
                        };
                        return Ok(self.token(start, kind));
                    }
                    break;
                }
                '\\' => self.escape(literal)?,
                c if byte && !matches!(c, ' '..='~') => {
                    let span = Span::at(self.file, self.pos, self.pos + c.len_utf8());
                    return Err(Diagnostic::new(
                        "E0010",
                        span,
                        "字节字面量只能直接写可打印的 ASCII 字符",
                    )
                    .suggest(
                        "char_literal",
                        format!(
                            "字符可写为 {c:?}，其 UTF-8 字节为 {:02X?}",
                            c.encode_utf8(&mut [0; 4]).as_bytes()
                        ),
                    )
                    .suggest("byte_escape", r"单个字节可用 b'\xHH' 指定十六进制值")
                    .into());
                }
                c => {
                    self.pos += c.len_utf8();
                    c
                }
            };
            multiple |= value.replace(decoded).is_some();
        }
        Err(Diagnostic::new(
            "E0009",
            Span::at(self.file, start, self.pos),
            "单引号字面量须在本行闭合且恰好包含一个字节或字符",
        )
        .into())
    }

    // Entered immediately after the opening quote or an interpolation's closing brace.
    // Leave the delimiter as the next parser token, without skipping any literal spaces.
    pub fn string_part(&mut self, opening: Token<'s>) -> Result<(String, Span, Token<'s>)> {
        let interpolate = opening.text == "$\"";
        let start = self.pos;
        let mut text = String::new();
        loop {
            let pos = self.pos;
            match self.rest().chars().next() {
                None | Some('\r' | '\n') => {
                    return Err(
                        Diagnostic::new("E0002", opening.span, "字符串缺少结束双引号").into(),
                    );
                }
                Some('\\') => text.push(self.escape(Literal::String)?),
                Some(c @ ('{' | '}')) if interpolate && self.source[pos + 1..].starts_with(c) => {
                    text.push(c);
                    self.pos += 2;
                }
                Some('}') if interpolate => {
                    return Err(Diagnostic::new(
                        "E0003",
                        Span::at(self.file, pos, pos + 1),
                        "插值字符串中单独的 } 没有对应的 {，输出右花括号请写 }}",
                    )
                    .into());
                }
                Some(c) if c == '"' || (interpolate && c == '{') => {
                    return Ok((text, Span::at(self.file, start, pos), self.next_token()?));
                }
                Some(c) => {
                    text.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    fn escape(&mut self, literal: Literal) -> Result<char> {
        let start = self.pos;
        self.pos += 1;
        let ch = self.rest().chars().next();
        if let Some(c) = ch {
            self.pos += c.len_utf8();
        }
        match ch {
            Some('n') => Ok('\n'),
            Some('r') => Ok('\r'),
            Some('t') => Ok('\t'),
            Some('0') => Ok('\0'),
            Some('\\') => Ok('\\'),
            Some('"') if literal == Literal::String => Ok('"'),
            Some('\'') if literal != Literal::String => Ok('\''),
            Some('x') if literal == Literal::Byte => {
                let digits = self.pos;
                self.pos += self
                    .rest()
                    .bytes()
                    .take(2)
                    .take_while(u8::is_ascii_hexdigit)
                    .count();
                if self.pos - digits == 2 {
                    return Ok(u8::from_str_radix(&self.source[digits..self.pos], 16)
                        .unwrap()
                        .into());
                }
                Err(Diagnostic::new(
                    "E0004",
                    Span::at(self.file, start, self.pos),
                    r"\x 后需要两位十六进制数字",
                )
                .into())
            }
            Some('u') if literal != Literal::Byte => {
                let braced = self.rest().starts_with('{');
                self.pos += usize::from(braced);
                let digits = self.pos;
                let limit = if braced { 6 } else { 4 };
                self.pos += self
                    .rest()
                    .bytes()
                    .take(limit)
                    .take_while(u8::is_ascii_hexdigit)
                    .count();
                let hex = &self.source[digits..self.pos];
                let complete = if braced && self.rest().starts_with('}') {
                    self.pos += 1;
                    true
                } else {
                    !braced && hex.len() == 4
                };
                if complete
                    && let Ok(value) = u32::from_str_radix(hex, 16)
                    && let Some(c) = char::from_u32(value)
                {
                    return Ok(c);
                }
                Err(Diagnostic::new(
                    "E0004",
                    Span::at(self.file, start, self.pos),
                    "无效的 Unicode 标量转义",
                )
                .into())
            }
            _ => Err(Diagnostic::new(
                "E0004",
                Span::at(self.file, start, self.pos),
                "无效的字面量转义",
            )
            .into()),
        }
    }
}
