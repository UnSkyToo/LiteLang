//! Speculation never runs recovery, consumes a real token, or creates AST nodes.
use super::*;

struct Cursor<'s> {
    token: Token<'s>,
    lexer: Lexer<'s>,
}

impl Cursor<'_> {
    fn advance(&mut self) -> Option<()> {
        self.token = self.lexer.next_token().ok()?;
        Some(())
    }

    fn name(&mut self) -> Option<()> {
        is_identifier(self.token).then_some(())?;
        self.advance()
    }

    fn require(&mut self, text: &str) -> Option<()> {
        (self.token.text == text).then_some(())?;
        self.advance()
    }

    // Only a complete head followed by => disambiguates [x] and (x).
    fn bindings(&mut self, close: &str, captures: bool) -> Option<()> {
        self.advance()?;
        if !captures && self.token.text == close {
            return self.advance();
        }
        loop {
            if self.token.text == "mut" || (!captures && self.token.text == "move") {
                self.advance()?;
            }
            self.name()?;
            if self.token.text != "," {
                return self.require(close);
            }
            self.advance()?;
        }
    }

    fn lambda(&mut self) -> Option<()> {
        if self.token.text == "[" {
            self.bindings("]", true)?;
        }
        if self.token.text == "(" {
            self.bindings(")", false)?;
        } else {
            self.name()?;
        }
        (self.token.text == "=>").then_some(())
    }

    fn type_list(&mut self, depth: usize, close: &str) -> Option<()> {
        loop {
            if close == ")" && matches!(self.token.text, "mut" | "move") {
                self.advance()?;
            }
            self.ty(depth)?;
            if self.token.text != "," {
                return self.require(close);
            }
            self.advance()?;
        }
    }

    // Limit even unsuccessful trials on long comparison and function chains.
    fn ty(&mut self, depth: usize) -> Option<()> {
        if depth > 64 {
            return None;
        }
        if function_mode(self.token, &self.lexer).is_some() {
            while self.token.text != "(" {
                self.advance()?;
            }
            self.advance()?;
            if self.token.text == ")" {
                self.advance()?;
            } else {
                self.type_list(depth + 1, ")")?;
            }
            self.require("->")?;
            self.ty(depth + 1)?;
            if self.token.text == "throws" {
                self.advance()?;
                self.ty(depth + 1)?;
            }
            return Some(());
        }
        self.name()?;
        while self.token.text == "." {
            self.advance()?;
            self.name()?;
        }
        if self.token.text == "<" {
            self.advance()?;
            self.type_list(depth + 1, ">")?;
        }
        if self.token.text == "?" {
            self.advance()?;
        }
        Some(())
    }
}

pub(super) fn lambda(token: Token<'_>, lexer: &Lexer<'_>) -> bool {
    Cursor {
        token,
        lexer: lexer.clone(),
    }
    .lambda()
    .is_some()
}

pub(super) fn generic_suffix(mut lexer: Lexer<'_>) -> Option<&str> {
    let token = lexer.next_token().ok()?;
    let mut cursor = Cursor { token, lexer };
    cursor.type_list(1, ">")?;
    Some(cursor.token.text)
}

pub(super) fn function_mode(token: Token<'_>, lexer: &Lexer<'_>) -> Option<FnMode> {
    let mut probe = lexer.clone();
    let mode = match token.text {
        "fn" => FnMode::Plain,
        "borrow" => match probe.next_token().ok()?.text {
            "fn" => FnMode::Borrow,
            "mut" if probe.next_token().ok()?.text == "fn" => FnMode::BorrowMut,
            _ => return None,
        },
        _ => return None,
    };
    (probe.next_token().ok()?.text == "(").then_some(mode)
}
