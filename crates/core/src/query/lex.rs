//! The first pass: the query text to tokens.
//!
//! What a character means depends on where a term starts, which a character parser does
//! not see (`OR` is a keyword only as a whole word, `file:` is an operator only at the start
//! of a term, a word stops at `]` only inside a property). So the text is cut into tokens
//! here, and `grammar` parses the tokens with `chumsky`. The pass never recurses, which is
//! what lets the depth limit be counted before the parser runs.

use chumsky::span::SimpleSpan;

use super::ast::Op;
use super::error::{Issue, QueryErrorKind};

/// A token of the query text.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Tok {
    LParen,
    RParen,
    /// A `-` that negates the term after it.
    Neg,
    /// `OR`, as a whole word.
    Or,
    /// An operator's name and colon, with a value right after.
    Op(Op),
    /// An operator's name and colon with no value after: `tag: x`.
    OpBare(Op),
    Word(String),
    Phrase(String),
    Regex(String),
    /// A phrase or regex that was never closed. The error is already reported.
    Bad,
    /// `[`, when it starts a property.
    PropOpen,
    /// The name right after `[`.
    PropName(String),
    /// The colon right after a property's name.
    Colon,
    /// `]`, inside a property.
    PropClose,
}

pub(super) type Spanned = (Tok, SimpleSpan);

/// A character that ends a word.
fn is_white(c: char) -> bool {
    c.is_whitespace()
}

fn is_word_char(c: char) -> bool {
    !(is_white(c) || matches!(c, '"' | '(' | ')'))
}

fn is_prop_char(c: char) -> bool {
    !(is_white(c) || matches!(c, '"' | '(' | ')' | '[' | ']' | ':'))
}

/// Where a token starts, which decides what a word may be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    /// Where any term may start.
    Term,
    /// Right after a `-`: a word is a word, even `OR`.
    AfterNeg,
    /// Right after an operator's colon: no operator and no `OR`.
    OpValue,
}

struct Lexer<'a> {
    text: &'a str,
    pos: usize,
    /// How many `[` of properties are open: inside them a word stops at `]`.
    props: usize,
    start: Start,
    out: Vec<Spanned>,
    issues: Vec<Issue>,
}

/// Cuts the text into tokens. Errors of the text itself come back with them; the tokens
/// still stand for the whole text, so that the parser can report what comes after.
pub(super) fn lex(text: &str) -> (Vec<Spanned>, Vec<Issue>) {
    let mut lexer = Lexer {
        text,
        pos: 0,
        props: 0,
        start: Start::Term,
        out: Vec::new(),
        issues: Vec::new(),
    };
    lexer.run();
    (lexer.out, lexer.issues)
}

impl Lexer<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.pos..].chars().next()
    }

    /// The character after the next one.
    fn peek2(&self) -> Option<char> {
        let mut chars = self.text[self.pos..].chars();
        chars.next();
        chars.next()
    }

    fn skip_white(&mut self) {
        while self.peek().is_some_and(is_white) {
            self.pos += self.peek().map_or(0, char::len_utf8);
        }
    }

    fn push(&mut self, tok: Tok, from: usize) {
        self.out.push((tok, SimpleSpan::from(from..self.pos)));
    }

    fn run(&mut self) {
        loop {
            self.skip_white();
            let Some(c) = self.peek() else { break };
            let start = std::mem::replace(&mut self.start, Start::Term);
            self.token(c, start);
        }
    }

    fn token(&mut self, c: char, start: Start) {
        let from = self.pos;
        match c {
            '(' => {
                self.pos += 1;
                self.push(Tok::LParen, from);
            }
            ')' => {
                self.pos += 1;
                self.push(Tok::RParen, from);
            }
            '"' => match self.phrase() {
                Some(s) => self.push(Tok::Phrase(s), from),
                None => self.push(Tok::Bad, from),
            },
            '/' => match self.regex() {
                Some(s) => self.push(Tok::Regex(s), from),
                None => self.push(Tok::Bad, from),
            },
            '-' if start != Start::OpValue => self.dash(),
            '[' if self.peek2() != Some('[') && start != Start::OpValue => self.prop_open(),
            ']' if self.props > 0 => {
                self.pos += 1;
                self.props -= 1;
                self.push(Tok::PropClose, from);
            }
            _ => self.word(start),
        }
    }

    /// A `-`: a negation, unless white space, `)` or the end follows. Then it is the word
    /// `-` (rule 3 of the grammar).
    fn dash(&mut self) {
        let from = self.pos;
        self.pos += 1;
        let ends = match self.peek() {
            None => true,
            Some(c) => is_white(c) || c == ')' || (c == ']' && self.props > 0),
        };
        if ends {
            self.push(Tok::Word("-".to_owned()), from);
        } else {
            self.push(Tok::Neg, from);
            self.start = Start::AfterNeg;
        }
    }

    /// A phrase, with the cursor on its opening quote. `None` when it is never closed.
    fn phrase(&mut self) -> Option<String> {
        let from = self.pos;
        self.pos += 1;
        let mut s = String::new();
        loop {
            match self.peek() {
                None => {
                    self.issues.push(Issue::new(
                        QueryErrorKind::UnclosedQuote,
                        from..self.text.len(),
                    ));
                    return None;
                }
                Some('"') => {
                    self.pos += 1;
                    return Some(s);
                }
                Some('\\') => {
                    if let Some(c @ ('"' | '\\')) = self.peek2() {
                        s.push(c);
                        self.pos += 2;
                    } else {
                        s.push('\\');
                        self.pos += 1;
                    }
                }
                Some(c) => {
                    s.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    /// A regex, with the cursor on its opening slash. `None` when it is never closed.
    fn regex(&mut self) -> Option<String> {
        let from = self.pos;
        self.pos += 1;
        let mut s = String::new();
        loop {
            match self.peek() {
                None => {
                    self.issues.push(Issue::new(
                        QueryErrorKind::UnclosedRegex,
                        from..self.text.len(),
                    ));
                    return None;
                }
                Some('/') => {
                    self.pos += 1;
                    return Some(s);
                }
                Some('\\') => match self.peek2() {
                    Some('/') => {
                        s.push('/');
                        self.pos += 2;
                    }
                    Some(c) => {
                        s.push('\\');
                        s.push(c);
                        self.pos += 1 + c.len_utf8();
                    }
                    None => {
                        self.pos += 1;
                    }
                },
                Some(c) => {
                    s.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    /// The operator whose name and colon start at the cursor.
    fn op_here(&self) -> Option<Op> {
        let rest = &self.text[self.pos..];
        Op::ALL.into_iter().find(|op| {
            rest.strip_prefix(op.name())
                .is_some_and(|after| after.starts_with(':'))
        })
    }

    /// Whether the cursor, just after an operator's colon, is on a value.
    fn value_here(&self) -> bool {
        match self.peek() {
            None | Some('-') => false,
            Some('(' | '"' | '/') => true,
            Some('[') => self.peek2() == Some('['),
            Some(']') => self.props == 0,
            Some(c) => is_word_char(c),
        }
    }

    /// An operator, `OR` or a word, with the cursor on its first character.
    fn word(&mut self, start: Start) {
        let from = self.pos;
        if start != Start::OpValue
            && let Some(op) = self.op_here()
        {
            self.pos += op.name().len() + 1;
            if self.value_here() {
                self.push(Tok::Op(op), from);
                self.start = Start::OpValue;
            } else {
                self.push(Tok::OpBare(op), from);
            }
            return;
        }
        // A word starts with anything but white space, `(`, `)` and `"`: the caller has
        // handled those. A first `[` is the `[[` of a wikilink; a first `/` or `-` cannot
        // get here except right after an operator, where the word may hold them.
        while let Some(c) = self.peek() {
            if !is_word_char(c) || (c == ']' && self.props > 0) {
                break;
            }
            self.pos += c.len_utf8();
        }
        if self.pos == from {
            // Only `]` in a property can stop a word at its first character, and `token`
            // has taken that. Keep the cursor moving whatever happens.
            self.pos += self.peek().map_or(0, char::len_utf8);
        }
        let word = &self.text[from..self.pos];
        let tok = if start == Start::Term && word == "OR" {
            Tok::Or
        } else {
            Tok::Word(word.to_owned())
        };
        self.push(tok, from);
    }

    /// `[`, the start of a property, and its name and colon when they follow.
    fn prop_open(&mut self) {
        let from = self.pos;
        self.pos += 1;
        self.props += 1;
        self.push(Tok::PropOpen, from);
        self.skip_white();
        let name_from = self.pos;
        let named = match self.peek() {
            Some('"') => {
                match self.phrase() {
                    Some(name) => self.push(Tok::PropName(name), name_from),
                    None => self.push(Tok::Bad, name_from),
                }
                true
            }
            Some(c) if is_prop_char(c) => {
                while self.peek().is_some_and(is_prop_char) {
                    self.pos += self.peek().map_or(0, char::len_utf8);
                }
                let name = self.text[name_from..self.pos].to_owned();
                self.push(Tok::PropName(name), name_from);
                true
            }
            _ => false,
        };
        if named {
            self.skip_white();
            if self.peek() == Some(':') {
                let colon = self.pos;
                self.pos += 1;
                self.push(Tok::Colon, colon);
            }
        }
    }
}
