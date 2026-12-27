use super::{Diagnostic, Result, Span};

#[derive(Clone, Copy)]
pub(super) struct Token<'s> {
    pub text: &'s str,
    pub span: Span,
}

pub(super) struct Lexer<'s> {
    source: &'s str,
    pos: usize,
}

impl<'s> Lexer<'s> {
    pub fn new(source: &'s str) -> Self {
        Self {
            source,
            pos: if source.starts_with('\u{feff}') { 3 } else { 0 },
        }
    }

    fn rest(&self) -> &'s str {
        &self.source[self.pos..]
    }

    fn token(&self, start: usize) -> Token<'s> {
        Token {
            text: &self.source[start..self.pos],
            span: Span::new(start, self.pos),
        }
    }

    pub fn next(&mut self) -> Result<Token<'s>> {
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
        self.pos += match input {
            [] => 0,
            [b'a'..=b'z' | b'A'..=b'Z' | b'_', ..] => input
                .iter()
                .take_while(|&&b| b.is_ascii_alphanumeric() || b == b'_')
                .count(),
            [b'0'..=b'9', ..] => input.iter().take_while(|b| b.is_ascii_digit()).count(),
            [b'=' | b'!' | b'<' | b'>' | b'+' | b'-', b'=', ..]
            | [b'&', b'&', ..]
            | [b'|', b'|', ..]
            | [b'$', b'"', ..] => 2,
            [b, ..] if b"{}()[],;.?+-*/%<>=!\"".contains(b) => 1,
            _ => {
                let ch = self.rest().chars().next().unwrap();
                let span = Span::new(start, start + ch.len_utf8());
                return Err(
                    Diagnostic::new("E0001", span, format!("无法识别的字符 {ch:?}")).into(),
                );
            }
        };
        Ok(self.token(start))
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
                Some('\\') => text.push(self.escape()?),
                Some(c @ ('{' | '}')) if interpolate && self.source[pos + 1..].starts_with(c) => {
                    text.push(c);
                    self.pos += 2;
                }
                Some('}') if interpolate => {
                    return Err(Diagnostic::new(
                        "E0003",
                        Span::new(pos, pos + 1),
                        "插值字符串中单独的 } 没有对应的 {，输出右花括号请写 }}",
                    )
                    .into());
                }
                Some(c) if c == '"' || (interpolate && c == '{') => {
                    return Ok((text, Span::new(start, pos), self.next()?));
                }
                Some(c) => {
                    text.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    fn escape(&mut self) -> Result<char> {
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
            Some(c @ ('\\' | '"')) => Ok(c),
            Some('u') => {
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
                    Span::new(start, self.pos),
                    "无效的 Unicode 标量转义",
                )
                .into())
            }
            _ => {
                Err(Diagnostic::new("E0004", Span::new(start, self.pos), "无效的字符串转义").into())
            }
        }
    }
}
