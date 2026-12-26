//! Rust Markdown parser: a source-compiled PARG interpreter.
//!
//! The sealed `ceradoc-markdown` PARG artifact carries Ruby-tier
//! `CustomRef` atoms (block-nesting scopes, fence state, inline
//! lookbehinds, code spans) that the portable parsanol engine rejects.
//! This module compiles the artifact's PARG source
//! (`ceradoc/grammar/ceradoc-markdown.parg`, embedded at compile time)
//! into a small expression graph and executes it with a PEG interpreter
//! that implements the same semantics — including the custom atoms
//! ported from `parser/grammar_runtime.rb` — and the Parslet result
//! flattening (`CanFlatten`) the Ruby engine applies.
//!
//! Pure Rust, no filesystem and no Ruby: wasm-compatible.

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

const MD_GRAMMAR_SOURCE: &str =
    include_str!("../grammar/ceradoc-markdown.parg");

// ---------------------------------------------------------------------------
// PARG source tokenizer / parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Str(String),
    Num(u64),
    XRange(u32, u32),
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Slash,
    Star,
    Bang,
    Amp,
    Eq,
    Colon,
    Newline,
    Eof,
}

fn tokenize(source: &str) -> Result<Vec<Tok>, String> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b' ' | b'\t' | b'\r' => {
                i += 1;
            }
            b'\n' => {
                out.push(Tok::Newline);
                i += 1;
            }
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'(' => {
                out.push(Tok::LParen);
                i += 1;
            }
            b')' => {
                out.push(Tok::RParen);
                i += 1;
            }
            b'[' => {
                out.push(Tok::LBracket);
                i += 1;
            }
            b']' => {
                out.push(Tok::RBracket);
                i += 1;
            }
            b'{' => {
                out.push(Tok::LBrace);
                i += 1;
            }
            b'}' => {
                out.push(Tok::RBrace);
                i += 1;
            }
            b'/' => {
                out.push(Tok::Slash);
                i += 1;
            }
            b'*' => {
                out.push(Tok::Star);
                i += 1;
            }
            b'!' => {
                out.push(Tok::Bang);
                i += 1;
            }
            b'&' => {
                out.push(Tok::Amp);
                i += 1;
            }
            b'=' => {
                out.push(Tok::Eq);
                i += 1;
            }
            b':' => {
                out.push(Tok::Colon);
                i += 1;
            }
            b'"' => {
                i += 1;
                let mut s = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    let c = bytes[i];
                    if c == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    }
                    if c == b'\\' {
                        i += 1;
                        if i >= bytes.len() {
                            return Err("unterminated escape in string".to_string());
                        }
                        let esc = bytes[i];
                        i += 1;
                        match esc {
                            b'n' => s.push('\n'),
                            b'r' => s.push('\r'),
                            b't' => s.push('\t'),
                            b'"' => s.push('"'),
                            b'\'' => s.push('\''),
                            b'\\' => s.push('\\'),
                            b'x' => {
                                if i + 2 > bytes.len() {
                                    return Err("bad \\x escape".to_string());
                                }
                                let hex = std::str::from_utf8(&bytes[i..i + 2])
                                    .map_err(|_| "bad \\x escape".to_string())?;
                                let cp = u32::from_str_radix(hex, 16)
                                    .map_err(|_| "bad \\x escape".to_string())?;
                                i += 2;
                                if let Some(ch) = char::from_u32(cp) {
                                    s.push(ch);
                                }
                            }
                            other => s.push(other as char),
                        }
                    } else {
                        // consume one UTF-8 char
                        let ch = source[i..].chars().next().unwrap();
                        s.push(ch);
                        i += ch.len_utf8();
                    }
                }
                if !closed {
                    return Err("unterminated string literal".to_string());
                }
                out.push(Tok::Str(s));
            }
            b'%' if i + 1 < bytes.len() && bytes[i + 1] == b'x' => {
                i += 2;
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                    i += 1;
                }
                if i == start {
                    return Err("bad %x literal".to_string());
                }
                let lo = u32::from_str_radix(&source[start..i], 16)
                    .map_err(|_| "bad %x literal".to_string())?;
                let mut hi = lo;
                if i < bytes.len()
                    && bytes[i] == b'-'
                    && i + 1 < bytes.len()
                    && bytes[i + 1].is_ascii_hexdigit()
                {
                    i += 1;
                    let hstart = i;
                    while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                        i += 1;
                    }
                    hi = u32::from_str_radix(&source[hstart..i], 16)
                        .map_err(|_| "bad %x range".to_string())?;
                }
                out.push(Tok::XRange(lo, hi));
            }
            b'0'..=b'9' => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let n: u64 = source[start..i]
                    .parse()
                    .map_err(|_| "bad number".to_string())?;
                out.push(Tok::Num(n));
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
                {
                    i += 1;
                }
                out.push(Tok::Ident(source[start..i].to_string()));
            }
            other => {
                return Err(format!(
                    "unexpected character {:?} at offset {i}",
                    other as char
                ));
            }
        }
    }
    out.push(Tok::Eof);
    Ok(out)
}

#[derive(Debug, Clone)]
enum AstExpr {
    Str(String),
    Chars(Vec<(u32, u32)>),
    Seq(Vec<AstExpr>),
    Alt(Vec<AstExpr>),
    Rep {
        atom: Box<AstExpr>,
        min: usize,
        max: Option<usize>,
        maybe: bool,
    },
    Named {
        name: String,
        atom: Box<AstExpr>,
    },
    Look {
        atom: Box<AstExpr>,
        positive: bool,
    },
    Ref(String),
    StateSet {
        slot: String,
        value: Option<String>,
        expr: Option<Box<AstExpr>>,
    },
}

struct SourceParser {
    toks: Vec<Tok>,
    i: usize,
    depth: usize,
}

impl SourceParser {
    fn peek(&self) -> &Tok {
        self.toks.get(self.i).unwrap_or(&Tok::Eof)
    }

    fn advance(&mut self) -> Tok {
        let tok = self.peek().clone();
        if self.i < self.toks.len() {
            self.i += 1;
        }
        tok
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Tok::Newline) {
            self.advance();
        }
    }

    fn expect_ident(&mut self) -> Result<String, String> {
        match self.advance() {
            Tok::Ident(s) => Ok(s),
            other => Err(format!("expected identifier, got {other:?}")),
        }
    }

    fn expect(&mut self, tok: Tok) -> Result<(), String> {
        let got = self.advance();
        if got == tok {
            Ok(())
        } else {
            Err(format!("expected {tok:?}, got {got:?}"))
        }
    }

    fn parse_grammar(&mut self) -> Result<(Vec<(String, AstExpr)>, Vec<(String, String)>), String> {
        self.skip_newlines();
        match self.advance() {
            Tok::Ident(s) if s == "grammar" => {}
            other => return Err(format!("expected `grammar`, got {other:?}")),
        }
        let _name = self.expect_ident()?;
        match self.advance() {
            Tok::Ident(s) if s == "version" => {}
            other => return Err(format!("expected `version`, got {other:?}")),
        }
        match self.advance() {
            Tok::Str(_) => {}
            other => return Err(format!("expected version string, got {other:?}")),
        }
        self.expect(Tok::LBrace)?;
        let mut rules = Vec::new();
        let mut entries = Vec::new();
        loop {
            self.skip_newlines();
            match self.peek().clone() {
                Tok::RBrace => {
                    self.advance();
                    break;
                }
                Tok::Eof => return Err("unexpected EOF in grammar body".to_string()),
                Tok::Ident(kw) if kw == "custom" => {
                    self.advance();
                    let _custom_name = self.expect_ident()?;
                    self.expect(Tok::Eq)?;
                    match self.advance() {
                        Tok::Str(_) => {}
                        other => return Err(format!("expected custom class string, got {other:?}")),
                    }
                }
                Tok::Ident(kw) if kw == "state" => {
                    self.advance();
                    let _slot = self.expect_ident()?;
                    self.expect(Tok::Colon)?;
                    let _ty = self.expect_ident()?;
                }
                Tok::Ident(kw) if kw == "entry" => {
                    self.advance();
                    let entry_name = self.expect_ident()?;
                    self.expect(Tok::Colon)?;
                    let rule_name = self.expect_ident()?;
                    entries.push((entry_name, rule_name));
                }
                Tok::Ident(rule_name) => {
                    self.advance();
                    self.expect(Tok::Eq)?;
                    let expr = self.parse_alt()?;
                    rules.push((rule_name, expr));
                }
                other => return Err(format!("unexpected token in grammar body: {other:?}")),
            }
        }
        Ok((rules, entries))
    }

    fn parse_alt(&mut self) -> Result<AstExpr, String> {
        let mut branches = vec![self.parse_seq()?];
        while matches!(self.peek(), Tok::Slash) {
            self.advance();
            branches.push(self.parse_seq()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap())
        } else {
            Ok(AstExpr::Alt(branches))
        }
    }

    fn parse_seq(&mut self) -> Result<AstExpr, String> {
        let mut items = Vec::new();
        loop {
            while self.depth > 0 && matches!(self.peek(), Tok::Newline) {
                self.advance();
            }
            match self.peek() {
                Tok::RParen | Tok::RBracket | Tok::Slash | Tok::Eof | Tok::RBrace
                | Tok::Newline => break,
                _ => items.push(self.parse_postfix()?),
            }
        }
        if items.is_empty() {
            return Err("empty expression".to_string());
        }
        if items.len() == 1 {
            Ok(items.pop().unwrap())
        } else {
            Ok(AstExpr::Seq(items))
        }
    }

    fn parse_postfix(&mut self) -> Result<AstExpr, String> {
        let mut expr = self.parse_prefix()?;
        loop {
            match self.peek() {
                Tok::Ident(s) if s == "as" => {
                    self.advance();
                    let name = self.expect_ident()?;
                    expr = AstExpr::Named {
                        name,
                        atom: Box::new(expr),
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_prefix(&mut self) -> Result<AstExpr, String> {
        match self.peek() {
            Tok::Bang => {
                self.advance();
                let inner = self.parse_rep_or_primary()?;
                Ok(AstExpr::Look {
                    atom: Box::new(inner),
                    positive: false,
                })
            }
            Tok::Amp => {
                self.advance();
                let inner = self.parse_rep_or_primary()?;
                Ok(AstExpr::Look {
                    atom: Box::new(inner),
                    positive: true,
                })
            }
            _ => self.parse_rep_or_primary(),
        }
    }

    fn parse_rep_or_primary(&mut self) -> Result<AstExpr, String> {
        match self.peek().clone() {
            Tok::Num(n) => {
                if matches!(self.toks.get(self.i + 1), Some(Tok::Star)) {
                    self.advance();
                    self.advance();
                    let max = match self.peek() {
                        Tok::Num(m) => {
                            let m = *m;
                            self.advance();
                            Some(m as usize)
                        }
                        _ => None,
                    };
                    let atom = self.parse_primary()?;
                    let min = n as usize;
                    Ok(AstExpr::Rep {
                        atom: Box::new(atom),
                        min,
                        max,
                        maybe: min == 0 && max == Some(1),
                    })
                } else {
                    Err(format!("unexpected number {:?}", n))
                }
            }
            Tok::Star => {
                self.advance();
                let max = match self.peek() {
                    Tok::Num(m) => {
                        let m = *m;
                        self.advance();
                        Some(m as usize)
                    }
                    _ => None,
                };
                let atom = self.parse_primary()?;
                Ok(AstExpr::Rep {
                    atom: Box::new(atom),
                    min: 0,
                    max,
                    maybe: max == Some(1),
                })
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<AstExpr, String> {
        match self.advance() {
            Tok::Str(s) => Ok(AstExpr::Str(s)),
            Tok::XRange(lo, hi) => Ok(AstExpr::Chars(vec![(lo, hi)])),
            Tok::LParen => {
                self.depth += 1;
                let inner = self.parse_alt()?;
                while matches!(self.peek(), Tok::Newline) {
                    self.advance();
                }
                self.depth -= 1;
                self.expect(Tok::RParen)?;
                Ok(inner)
            }
            Tok::LBracket => {
                self.depth += 1;
                let inner = self.parse_alt()?;
                while matches!(self.peek(), Tok::Newline) {
                    self.advance();
                }
                self.depth -= 1;
                self.expect(Tok::RBracket)?;
                Ok(AstExpr::Rep {
                    atom: Box::new(inner),
                    min: 0,
                    max: Some(1),
                    maybe: true,
                })
            }
            Tok::Ident(name) if name == "set" => {
                let slot = self.expect_ident()?;
                self.expect(Tok::Eq)?;
                let expr = self.parse_rep_or_primary()?;
                Ok(AstExpr::StateSet {
                    slot,
                    value: None,
                    expr: Some(Box::new(expr)),
                })
            }
            Tok::Ident(name) => match name.as_str() {
                "ALPHA" => Ok(AstExpr::Chars(vec![(0x41, 0x5a), (0x61, 0x7a)])),
                "DIGIT" => Ok(AstExpr::Chars(vec![(0x30, 0x39)])),
                "HEXDIG" => Ok(AstExpr::Chars(vec![
                    (0x30, 0x39),
                    (0x41, 0x46),
                    (0x61, 0x66),
                ])),
                _ => Ok(AstExpr::Ref(name)),
            },
            other => Err(format!("unexpected token in expression: {other:?}")),
        }
    }
}

const CUSTOM_NAMES: &[&str] = &[
    "line_ending",
    "blank_line",
    "ign_ws_rep",
    "ign_thematic_chars",
    "ign_thematic_in_list",
    "ign_blank_line_verbatim",
    "const_hr",
    "const_ln_empty",
    "const_empty",
    "continuation",
    "bq_scope",
    "p_scope",
    "u_ws_char",
    "u_punct_char",
    "lb_any",
    "lb_any_neg",
    "lb_ws",
    "lb_ws_neg",
    "lb_punct",
    "lb_punct_neg",
    "lb_wspunct",
    "nul_byte",
    "code_span_atom",
    "ign_backslash",
    "ign_amp_hash",
    "ign_amp",
    "ign_semi",
    "ign_x",
    "fence_info",
    "fence_close_marker",
    "consume_fenced_indent",
    "list_block_ul",
    "list_block_ol",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CustomKind {
    LineEnding,
    BlankLine,
    IgnWsRep,
    IgnThematicChars,
    IgnThematicInList,
    IgnBlankLineVerbatim,
    ConstHr,
    ConstLnEmpty,
    ConstEmpty,
    Continuation,
    BqScope,
    PScope,
    UnicodeWsChar,
    UnicodePunctChar,
    LbAny,
    LbAnyNeg,
    LbWs,
    LbWsNeg,
    LbPunct,
    LbPunctNeg,
    LbWsPunct,
    NulByte,
    CodeSpan,
    IgnBackslash,
    IgnAmpHash,
    IgnAmp,
    IgnSemi,
    IgnX,
    FenceInfo,
    FenceClose,
    ConsumeFencedIndent,
    ListBlockUl,
    ListBlockOl,
}

fn custom_kind(name: &str) -> Option<CustomKind> {
    Some(match name {
        "line_ending" => CustomKind::LineEnding,
        "blank_line" => CustomKind::BlankLine,
        "ign_ws_rep" => CustomKind::IgnWsRep,
        "ign_thematic_chars" => CustomKind::IgnThematicChars,
        "ign_thematic_in_list" => CustomKind::IgnThematicInList,
        "ign_blank_line_verbatim" => CustomKind::IgnBlankLineVerbatim,
        "const_hr" => CustomKind::ConstHr,
        "const_ln_empty" => CustomKind::ConstLnEmpty,
        "const_empty" => CustomKind::ConstEmpty,
        "continuation" => CustomKind::Continuation,
        "bq_scope" => CustomKind::BqScope,
        "p_scope" => CustomKind::PScope,
        "u_ws_char" => CustomKind::UnicodeWsChar,
        "u_punct_char" => CustomKind::UnicodePunctChar,
        "lb_any" => CustomKind::LbAny,
        "lb_any_neg" => CustomKind::LbAnyNeg,
        "lb_ws" => CustomKind::LbWs,
        "lb_ws_neg" => CustomKind::LbWsNeg,
        "lb_punct" => CustomKind::LbPunct,
        "lb_punct_neg" => CustomKind::LbPunctNeg,
        "lb_wspunct" => CustomKind::LbWsPunct,
        "nul_byte" => CustomKind::NulByte,
        "code_span_atom" => CustomKind::CodeSpan,
        "ign_backslash" => CustomKind::IgnBackslash,
        "ign_amp_hash" => CustomKind::IgnAmpHash,
        "ign_amp" => CustomKind::IgnAmp,
        "ign_semi" => CustomKind::IgnSemi,
        "ign_x" => CustomKind::IgnX,
        "fence_info" => CustomKind::FenceInfo,
        "fence_close_marker" => CustomKind::FenceClose,
        "consume_fenced_indent" => CustomKind::ConsumeFencedIndent,
        "list_block_ul" => CustomKind::ListBlockUl,
        "list_block_ol" => CustomKind::ListBlockOl,
        _ => return None,
    })
}

#[derive(Debug, Clone)]
enum Expr {
    Str(String),
    Chars(Vec<(u32, u32)>),
    Seq(Vec<Expr>),
    Alt(Vec<Expr>),
    Rep {
        atom: Box<Expr>,
        min: usize,
        max: Option<usize>,
        maybe: bool,
    },
    Named {
        name: String,
        atom: Box<Expr>,
    },
    Look {
        atom: Box<Expr>,
        positive: bool,
    },
    Rule(usize),
    Custom(CustomKind),
    StateSet {
        slot: String,
        value: Option<String>,
        expr: Option<Box<Expr>>,
    },
}

pub(crate) struct MdGrammar {
    rules: Vec<Expr>,
    rule_index: HashMap<String, usize>,
    entries: HashMap<String, usize>,
}

fn resolve_ast(
    expr: AstExpr,
    rules: &[(String, AstExpr)],
    rule_index: &HashMap<String, usize>,
) -> Result<Expr, String> {
    Ok(match expr {
        AstExpr::Str(s) => Expr::Str(s),
        AstExpr::Chars(r) => Expr::Chars(r),
        AstExpr::Seq(items) => Expr::Seq(
            items
                .into_iter()
                .map(|e| resolve_ast(e, rules, rule_index))
                .collect::<Result<_, _>>()?,
        ),
        AstExpr::Alt(items) => Expr::Alt(
            items
                .into_iter()
                .map(|e| resolve_ast(e, rules, rule_index))
                .collect::<Result<_, _>>()?,
        ),
        AstExpr::Rep {
            atom,
            min,
            max,
            maybe,
        } => Expr::Rep {
            atom: Box::new(resolve_ast(*atom, rules, rule_index)?),
            min,
            max,
            maybe,
        },
        AstExpr::Named { name, atom } => Expr::Named {
            name,
            atom: Box::new(resolve_ast(*atom, rules, rule_index)?),
        },
        AstExpr::Look { atom, positive } => Expr::Look {
            atom: Box::new(resolve_ast(*atom, rules, rule_index)?),
            positive,
        },
        AstExpr::Ref(name) => {
            if let Some(kind) = custom_kind(&name) {
                if CUSTOM_NAMES.contains(&name.as_str()) {
                    Expr::Custom(kind)
                } else {
                    Expr::Custom(kind)
                }
            } else if let Some(&idx) = rule_index.get(&name) {
                Expr::Rule(idx)
            } else {
                return Err(format!("unresolved rule {name}"));
            }
        }
        AstExpr::StateSet { slot, value, expr } => Expr::StateSet {
            slot,
            value,
            expr: match expr {
                Some(e) => Some(Box::new(resolve_ast(*e, rules, rule_index)?)),
                None => None,
            },
        },
    })
}

fn compile_grammar() -> MdGrammar {
    let tokens = tokenize(MD_GRAMMAR_SOURCE).expect("markdown PARG source tokenizes");
    let mut parser = SourceParser {
        toks: tokens,
        i: 0,
        depth: 0,
    };
    let (ast_rules, entry_pairs) = parser
        .parse_grammar()
        .expect("markdown PARG source parses");
    let mut rule_index = HashMap::new();
    for (i, (name, _)) in ast_rules.iter().enumerate() {
        rule_index.insert(name.clone(), i);
    }
    let mut rules = Vec::with_capacity(ast_rules.len());
    for (_, ast) in &ast_rules {
        rules.push(
            resolve_ast(ast.clone(), &ast_rules, &rule_index)
                .expect("markdown PARG rules resolve"),
        );
    }
    let mut entries = HashMap::new();
    for (entry_name, rule_name) in entry_pairs {
        let idx = *rule_index
            .get(&rule_name)
            .unwrap_or_else(|| panic!("entry {entry_name} names unknown rule {rule_name}"));
        entries.insert(entry_name, idx);
    }
    MdGrammar {
        rules,
        rule_index,
        entries,
    }
}

fn grammar() -> &'static MdGrammar {
    static GRAMMAR: OnceLock<MdGrammar> = OnceLock::new();
    GRAMMAR.get_or_init(compile_grammar)
}

// ---------------------------------------------------------------------------
// Raw parse values and Parslet flattening (Ruby CanFlatten)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tag {
    Sequence,
    Repetition,
    Maybe,
}

#[derive(Debug, Clone)]
enum Raw {
    Nil,
    Bool(bool),
    Str(String),
    Slice {
        content: String,
        offset: usize,
        has_input: bool,
    },
    Tag {
        tag: Tag,
        items: Vec<Raw>,
    },
    Array(Vec<Raw>),
    Hash(Vec<(String, Raw)>),
}

fn raw_ruby_to_s(v: &Raw, input: &str) -> String {
    match v {
        Raw::Nil => String::new(),
        Raw::Bool(b) => b.to_string(),
        Raw::Str(s) => s.clone(),
        Raw::Slice { content, .. } => content.clone(),
        Raw::Array(items) => {
            let parts: Vec<String> = items.iter().map(|i| raw_ruby_inspect(i, input)).collect();
            format!("[{}]", parts.join(", "))
        }
        Raw::Hash(pairs) => {
            let parts: Vec<String> = pairs
                .iter()
                .map(|(k, v)| format!("{} => {}", k, raw_ruby_inspect(v, input)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Raw::Tag { .. } => String::new(),
    }
}

fn ruby_inspect_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0}' => out.push_str("\\u0000"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn raw_ruby_inspect(v: &Raw, input: &str) -> String {
    match v {
        Raw::Nil => "nil".to_string(),
        Raw::Bool(b) => b.to_string(),
        Raw::Str(s) => ruby_inspect_str(s),
        Raw::Slice { content, offset, .. } => format!("{}@{}", ruby_inspect_str(content), offset),
        Raw::Array(items) => {
            let parts: Vec<String> = items.iter().map(|i| raw_ruby_inspect(i, input)).collect();
            format!("[{}]", parts.join(", "))
        }
        Raw::Hash(pairs) => {
            let parts: Vec<String> = pairs
                .iter()
                .map(|(k, v)| format!("{} => {}", k, raw_ruby_inspect(v, input)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Raw::Tag { .. } => String::new(),
    }
}

fn maybe_or_empty(v: Raw) -> Raw {
    match v {
        Raw::Nil => Raw::Str(String::new()),
        Raw::Bool(false) => Raw::Str(String::new()),
        other => other,
    }
}

fn flatten(v: Raw, input: &str, named: bool) -> Raw {
    match v {
        Raw::Tag { tag, items } => match tag {
            Tag::Sequence => {
                if items.len() == 1 {
                    flatten(items.into_iter().next().unwrap(), input, false)
                } else {
                    let list: Vec<Raw> =
                        items.into_iter().map(|x| flatten(x, input, false)).collect();
                    flatten_sequence(list, input)
                }
            }
            Tag::Maybe => {
                if items.len() == 1 {
                    let flat = flatten(items.into_iter().next().unwrap(), input, false);
                    if named {
                        flat
                    } else {
                        maybe_or_empty(flat)
                    }
                } else {
                    let mut iter = items.into_iter().map(|x| flatten(x, input, false));
                    match iter.next() {
                        None => {
                            if named {
                                Raw::Nil
                            } else {
                                Raw::Str(String::new())
                            }
                        }
                        Some(v) => {
                            if named {
                                v
                            } else {
                                maybe_or_empty(v)
                            }
                        }
                    }
                }
            }
            Tag::Repetition => {
                let list: Vec<Raw> =
                    items.into_iter().map(|x| flatten(x, input, false)).collect();
                flatten_repetition(list, named, input)
            }
        },
        other => other,
    }
}

fn flatten_sequence(list: Vec<Raw>, input: &str) -> Raw {
    let mut result: Option<Raw> = None;
    for item in list {
        if matches!(item, Raw::Nil) {
            continue;
        }
        result = Some(match result {
            None => item,
            Some(acc) => merge_fold(acc, item, input),
        });
    }
    result.unwrap_or_else(|| Raw::Str(String::new()))
}

fn merge_fold(left: Raw, right: Raw, input: &str) -> Raw {
    let l_slice = matches!(left, Raw::Slice { .. });
    let r_slice = matches!(right, Raw::Slice { .. });
    let l_str = matches!(left, Raw::Str(_)) || l_slice;
    let r_str = matches!(right, Raw::Str(_)) || r_slice;

    let same = matches!(
        (&left, &right),
        (Raw::Hash(_), Raw::Hash(_))
            | (Raw::Array(_), Raw::Array(_))
            | (Raw::Str(_), Raw::Str(_))
            | (Raw::Slice { .. }, Raw::Slice { .. })
            | (Raw::Bool(_), Raw::Bool(_))
            | (Raw::Nil, Raw::Nil)
    );
    if same {
        return match (left, right) {
            (Raw::Hash(mut lp), Raw::Hash(rp)) => {
                for (k, v) in rp {
                    if let Some(existing) = lp.iter_mut().find(|(ek, _)| *ek == k) {
                        existing.1 = v;
                    } else {
                        lp.push((k, v));
                    }
                }
                Raw::Hash(lp)
            }
            (Raw::Array(mut li), Raw::Array(ri)) => {
                li.extend(ri);
                Raw::Array(li)
            }
            (Raw::Str(mut ls), Raw::Str(rs)) => {
                ls.push_str(&rs);
                Raw::Str(ls)
            }
            (
                Raw::Slice {
                    content: lc,
                    offset: lo,
                    has_input: lh,
                },
                Raw::Slice {
                    content: rc,
                    has_input: _, ..
                },
            ) => Raw::Slice {
                content: format!("{lc}{rc}"),
                offset: lo,
                has_input: lh,
            },
            (Raw::Bool(a), Raw::Bool(b)) => Raw::Bool(a || b),
            (Raw::Nil, Raw::Nil) => Raw::Nil,
            _ => unreachable!(),
        };
    }

    if l_str && r_str {
        if r_slice {
            return right;
        }
        if l_slice {
            return left;
        }
        let ls = raw_ruby_to_s(&left, input);
        let rs = raw_ruby_to_s(&right, input);
        return Raw::Str(format!("{ls}{rs}"));
    }
    if r_str {
        return left;
    }
    if l_str {
        return right;
    }

    if matches!(right, Raw::Hash(_)) {
        let mut out = match left {
            Raw::Array(items) => items,
            other => vec![other],
        };
        out.push(right);
        return Raw::Array(out);
    }
    if matches!(left, Raw::Hash(_)) {
        let mut out = vec![left];
        match right {
            Raw::Array(items) => out.extend(items),
            other => out.push(other),
        }
        return Raw::Array(out);
    }

    // Fallback: hoist both into an array (Ruby would raise on some
    // combinations; none occur in the Markdown grammar).
    Raw::Array(vec![left, right])
}

fn flatten_repetition(list: Vec<Raw>, named: bool, input: &str) -> Raw {
    let has_hash = list.iter().any(|e| matches!(e, Raw::Hash(_)));
    let has_array = list.iter().any(|e| matches!(e, Raw::Array(_)));
    if has_hash {
        return Raw::Array(
            list.into_iter()
                .filter(|e| matches!(e, Raw::Hash(_)))
                .collect(),
        );
    }
    if has_array {
        let mut flat = Vec::new();
        for e in list {
            if let Raw::Array(items) = e {
                flat.extend(items);
            }
        }
        return Raw::Array(flat);
    }
    if named && list.is_empty() {
        return Raw::Array(Vec::new());
    }
    join_string_list(list, input)
}

fn join_string_list(list: Vec<Raw>, input: &str) -> Raw {
    let mut first_slice: Option<(usize, bool)> = None;
    let mut content: Option<String> = None;
    for e in list {
        if let Raw::Nil = e {
            continue;
        }
        if first_slice.is_none() {
            if let Raw::Slice {
                offset, has_input, ..
            } = &e
            {
                first_slice = Some((*offset, *has_input));
            }
        }
        let piece = match &e {
            Raw::Slice { content, .. } => content.clone(),
            other => raw_ruby_to_s(other, input),
        };
        match &mut content {
            Some(c) => c.push_str(&piece),
            None => content = Some(piece),
        }
    }
    let content = match content {
        Some(c) => c,
        None => return Raw::Str(String::new()),
    };
    if let Some((offset, has_input)) = first_slice {
        Raw::Slice {
            content,
            offset,
            has_input,
        }
    } else {
        Raw::Str(content)
    }
}

// ---------------------------------------------------------------------------
// JSON conversion
// ---------------------------------------------------------------------------

fn line_and_column(input: &str, offset: usize) -> (usize, usize) {
    // The Ruby PARG interpreter's Slice positions go through
    // Parsanol::Source::LineCache, whose column is the BYTE offset from
    // the start of the line plus one (unlike the String-backed path).
    let offset = offset.min(input.len());
    let before = &input[..offset];
    let line = before.matches('\n').count() + 1;
    let line_start = match before.rfind('\n') {
        Some(idx) => idx + 1,
        None => 0,
    };
    (line, offset - line_start + 1)
}

fn raw_to_json(raw: &Raw, input: &str, slices_as_objects: bool) -> Value {
    match raw {
        Raw::Nil => Value::Null,
        Raw::Bool(b) => Value::Bool(*b),
        Raw::Str(s) => Value::String(s.clone()),
        Raw::Slice {
            content,
            offset,
            has_input,
        } => {
            if slices_as_objects && *has_input {
                let (line, column) = line_and_column(input, *offset);
                let mut map = Map::new();
                map.insert("value".to_string(), Value::String(content.clone()));
                map.insert("line".to_string(), Value::Number((line as i64).into()));
                map.insert(
                    "column".to_string(),
                    Value::Number((column as i64).into()),
                );
                map.insert("offset".to_string(), Value::Number((*offset as i64).into()));
                map.insert(
                    "length".to_string(),
                    Value::Number((content.chars().count() as i64).into()),
                );
                Value::Object(map)
            } else {
                // Binding-layer plain value: keep the slice's text and
                // offset in a sentinel object so Ruby `to_s`/`inspect`
                // semantics on raw arrays/hashes stay reproducible.
                let mut map = Map::new();
                map.insert("$slice".to_string(), Value::String(content.clone()));
                map.insert(
                    "$offset".to_string(),
                    Value::Number((*offset as i64).into()),
                );
                Value::Object(map)
            }
        }
        Raw::Array(items) => Value::Array(
            items
                .iter()
                .map(|i| raw_to_json(i, input, slices_as_objects))
                .collect(),
        ),
        Raw::Hash(pairs) => {
            let mut map = Map::new();
            for (k, v) in pairs {
                map.insert(k.clone(), raw_to_json(v, input, slices_as_objects));
            }
            Value::Object(map)
        }
        Raw::Tag { items, .. } => Value::Array(
            items
                .iter()
                .map(|i| raw_to_json(i, input, slices_as_objects))
                .collect(),
        ),
    }
}

// ---------------------------------------------------------------------------
// Capture scope (Ruby Parsanol::Scope) and continuation stack
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum ContPiece {
    Rule(usize),
    BqCont,
}

#[derive(Debug, Clone)]
enum CapVal {
    Cont(Vec<ContPiece>),
    Block(String),
    Text(String),
}

struct CaptureScope {
    frames: Vec<HashMap<String, CapVal>>,
    log: Vec<(usize, String, Option<CapVal>)>,
    frame_marks: Vec<usize>,
    checkpoints: usize,
}

impl CaptureScope {
    fn new() -> Self {
        Self {
            frames: vec![HashMap::new()],
            log: Vec::new(),
            frame_marks: Vec::new(),
            checkpoints: 0,
        }
    }

    fn get(&self, key: &str) -> Option<&CapVal> {
        for frame in self.frames.iter().rev() {
            if let Some(v) = frame.get(key) {
                return Some(v);
            }
        }
        None
    }

    fn set(&mut self, key: &str, value: CapVal) {
        let depth = self.frames.len() - 1;
        if self.checkpoints > 0 {
            let had = self.frames[depth].get(key).cloned();
            self.log.push((depth, key.to_string(), had));
        }
        self.frames[depth].insert(key.to_string(), value);
    }

    fn checkpoint(&mut self) -> usize {
        self.checkpoints += 1;
        self.log.len()
    }

    fn settle(&mut self) {
        if self.checkpoints > 0 {
            self.checkpoints -= 1;
        }
        if self.checkpoints == 0 {
            self.log.clear();
        }
    }

    fn commit(&mut self, _mark: usize) {
        self.settle();
    }

    fn rollback(&mut self, mark: usize) {
        while self.log.len() > mark {
            if let Some((depth, key, previous)) = self.log.pop() {
                if depth < self.frames.len() {
                    match previous {
                        Some(v) => {
                            self.frames[depth].insert(key, v);
                        }
                        None => {
                            self.frames[depth].remove(&key);
                        }
                    }
                }
            }
        }
        self.settle();
    }

    fn push(&mut self) {
        self.frame_marks.push(self.log.len());
        self.frames.push(HashMap::new());
    }

    fn pop(&mut self) {
        let mark = self.frame_marks.pop().unwrap_or(0);
        if self.log.len() > mark {
            self.log.truncate(mark);
        }
        self.frames.pop();
    }
}

// ---------------------------------------------------------------------------
// Unicode character classes (the inline custom atoms)
// ---------------------------------------------------------------------------

fn regex_ws() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"^[\p{Zs}\t\r\n\f]$").unwrap())
}

fn regex_punct() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"^[\p{P}\p{S}]$").unwrap())
}

fn is_unicode_ws(c: char) -> bool {
    regex_ws().is_match(&c.to_string())
}

fn is_unicode_punct(c: char) -> bool {
    regex_punct().is_match(&c.to_string())
}

// ---------------------------------------------------------------------------
// PEG interpreter
// ---------------------------------------------------------------------------

struct Matcher<'a> {
    input: &'a str,
    scope: CaptureScope,
}

#[derive(Debug, Clone, Copy)]
struct ListLineMark {
    indent: usize,
    ordered: bool,
    content_start: usize,
}

fn char_at(input: &str, pos: usize) -> Option<(char, usize)> {
    if pos >= input.len() {
        return None;
    }
    let ch = input[pos..].chars().next()?;
    Some((ch, ch.len_utf8()))
}

fn match_char_class(ranges: &[(u32, u32)], c: char) -> bool {
    let cp = c as u32;
    ranges.iter().any(|&(lo, hi)| cp >= lo && cp <= hi)
}

impl<'a> Matcher<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input,
            scope: CaptureScope::new(),
        }
    }

    fn eval_rule(
        &mut self,
        cg: &MdGrammar,
        name: &str,
        pos: usize,
        consume_all: bool,
    ) -> Option<(usize, Raw)> {
        let idx = *cg.rule_index.get(name)?;
        let expr = &cg.rules[idx];
        self.eval(cg, expr, pos, consume_all)
    }

    fn eval(
        &mut self,
        cg: &MdGrammar,
        expr: &Expr,
        pos: usize,
        consume_all: bool,
    ) -> Option<(usize, Raw)> {
        let outcome = self.eval_inner(cg, expr, pos, consume_all);
        match outcome {
            Some((end, value)) => {
                if consume_all && end != self.input.len() {
                    None
                } else {
                    Some((end, value))
                }
            }
            None => None,
        }
    }

    fn eval_inner(
        &mut self,
        cg: &MdGrammar,
        expr: &Expr,
        pos: usize,
        consume_all: bool,
    ) -> Option<(usize, Raw)> {
        match expr {
            Expr::Str(pattern) => {
                if self.input[pos..].starts_with(pattern.as_str()) {
                    let end = pos + pattern.len();
                    Some((
                        end,
                        Raw::Slice {
                            content: pattern.clone(),
                            offset: pos,
                            has_input: true,
                        },
                    ))
                } else {
                    None
                }
            }
            Expr::Chars(ranges) => {
                let (ch, len) = char_at(self.input, pos)?;
                if match_char_class(ranges, ch) {
                    Some((
                        pos + len,
                        Raw::Slice {
                            content: ch.to_string(),
                            offset: pos,
                            has_input: true,
                        },
                    ))
                } else {
                    None
                }
            }
            Expr::Seq(items) => {
                let mark = self.scope.checkpoint();
                let mut current = pos;
                let mut values = Vec::with_capacity(items.len());
                let last = items.len().saturating_sub(1);
                for (idx, item) in items.iter().enumerate() {
                    match self.eval(cg, item, current, consume_all && idx == last) {
                        Some((end, value)) => {
                            current = end;
                            values.push(value);
                        }
                        None => {
                            self.scope.rollback(mark);
                            return None;
                        }
                    }
                }
                self.scope.commit(mark);
                Some((
                    current,
                    Raw::Tag {
                        tag: Tag::Sequence,
                        items: values,
                    },
                ))
            }
            Expr::Alt(branches) => {
                for branch in branches {
                    let mark = self.scope.checkpoint();
                    match self.eval(cg, branch, pos, consume_all) {
                        Some(result) => {
                            self.scope.commit(mark);
                            return Some(result);
                        }
                        None => self.scope.rollback(mark),
                    }
                }
                None
            }
            Expr::Rep {
                atom,
                min,
                max,
                maybe,
            } => {
                let outer = self.scope.checkpoint();
                let mut current = pos;
                let mut items: Vec<Raw> = Vec::new();
                let mut count = 0usize;
                loop {
                    if let Some(m) = max {
                        if count >= *m {
                            break;
                        }
                    }
                    let iteration_start = current;
                    let iter_mark = self.scope.checkpoint();
                    match self.eval(cg, atom, iteration_start, false) {
                        Some((end, value)) => {
                            self.scope.commit(iter_mark);
                            items.push(value);
                            count += 1;
                            current = end;
                            if end == iteration_start {
                                break;
                            }
                        }
                        None => {
                            self.scope.rollback(iter_mark);
                            break;
                        }
                    }
                }
                if count < *min {
                    self.scope.rollback(outer);
                    return None;
                }
                if consume_all && current != self.input.len() {
                    self.scope.rollback(outer);
                    return None;
                }
                self.scope.commit(outer);
                Some((
                    current,
                    Raw::Tag {
                        tag: if *maybe { Tag::Maybe } else { Tag::Repetition },
                        items,
                    },
                ))
            }
            Expr::Named { name, atom } => {
                let (end, value) = self.eval(cg, atom, pos, consume_all)?;
                let flat = flatten(value, self.input, true);
                Some((end, Raw::Hash(vec![(name.clone(), flat)])))
            }
            Expr::Look { atom, positive } => {
                let mark = self.scope.checkpoint();
                let inner = self.eval(cg, atom, pos, consume_all);
                self.scope.rollback(mark);
                let matched = inner.is_some();
                if matched == *positive {
                    Some((pos, Raw::Nil))
                } else {
                    None
                }
            }
            Expr::Rule(idx) => {
                let rule_expr = &cg.rules[*idx];
                self.eval(cg, rule_expr, pos, consume_all)
            }
            Expr::StateSet { slot, value, expr } => {
                if let Some(expr) = expr {
                    let start = pos;
                    let (end, value) = self.eval(cg, expr, pos, false)?;
                    let span = self.input[start..end].to_string();
                    self.scope.set(slot, CapVal::Text(span));
                    Some((end, value))
                } else {
                    let text = value.clone().unwrap_or_default();
                    self.scope.set(slot, CapVal::Text(text));
                    Some((pos, Raw::Str(String::new())))
                }
            }
            Expr::Custom(kind) => self.eval_custom(cg, *kind, pos, consume_all),
        }
    }

    fn apply_cont_chain(
        &mut self,
        cg: &MdGrammar,
        chain: &[ContPiece],
        pos: usize,
    ) -> Option<usize> {
        let mut current = pos;
        for piece in chain {
            let next = match piece {
                ContPiece::Rule(idx) => {
                    let expr = &cg.rules[*idx];
                    let (end, _) = self.eval(cg, expr, current, false)?;
                    end
                }
                ContPiece::BqCont => self.apply_bq_cont(cg, current)?,
            };
            current = next;
        }
        Some(current)
    }

    fn apply_bq_cont(&mut self, cg: &MdGrammar, pos: usize) -> Option<usize> {
        if let Some((end, _)) = self.eval_rule(cg, "block_quote_marker", pos, false) {
            return Some(end);
        }
        let is_paragraph = matches!(self.scope.get("block"), Some(CapVal::Block(b)) if b == "paragraph");
        if !is_paragraph {
            return None;
        }
        let (end, _) = self.eval_rule(cg, "lazy_continuation", pos, false)?;
        Some(end)
    }

    fn eval_custom(
        &mut self,
        cg: &MdGrammar,
        kind: CustomKind,
        pos: usize,
        _consume_all: bool,
    ) -> Option<(usize, Raw)> {
        match kind {
            CustomKind::LineEnding => {
                let (end, _) = self.eval_rule(cg, "line_ending_raw", pos, false)?;
                Some((end, Raw::Nil))
            }
            CustomKind::BlankLine => {
                let (end, _) = self.eval_rule(cg, "blank_line_raw", pos, false)?;
                Some((end, Raw::Nil))
            }
            CustomKind::IgnWsRep => {
                let (end, _) = self.eval_rule(cg, "whitespace_repeat", pos, false)?;
                Some((end, Raw::Nil))
            }
            CustomKind::IgnThematicChars => {
                let (end, _) = self.eval_rule(cg, "thematic_break_chars", pos, false)?;
                Some((end, Raw::Nil))
            }
            CustomKind::IgnThematicInList => {
                let (end, _) = self.eval_rule(cg, "thematic_break_in_list", pos, false)?;
                Some((end, Raw::Nil))
            }
            CustomKind::IgnBlankLineVerbatim => {
                let (end, _) = self.eval_rule(cg, "blank_line_verbatim", pos, false)?;
                Some((end, Raw::Nil))
            }
            CustomKind::ConstHr => Some((pos, Raw::Hash(vec![("hr".into(), Raw::Bool(true))]))),
            CustomKind::ConstLnEmpty => {
                Some((pos, Raw::Hash(vec![("ln".into(), Raw::Str(String::new()))])))
            }
            CustomKind::ConstEmpty => Some((pos, Raw::Str(String::new()))),
            CustomKind::Continuation => {
                let cont = self.scope.get("cont").cloned();
                match cont {
                    Some(CapVal::Cont(chain)) => {
                        let end = self.apply_cont_chain(cg, &chain, pos)?;
                        Some((end, Raw::Nil))
                    }
                    _ => {
                        let (end, _) = self.eval_rule(cg, "any_char_present", pos, false)?;
                        Some((end, Raw::Nil))
                    }
                }
            }
            CustomKind::BqScope => {
                self.scope.push();
                let own = ContPiece::BqCont;
                let chain = match self.scope.get("cont").cloned() {
                    Some(CapVal::Cont(mut existing)) => {
                        existing.push(own);
                        existing
                    }
                    _ => vec![own],
                };
                self.scope.set("cont", CapVal::Cont(chain));
                self.scope.set("block", CapVal::Block("block_quote".into()));
                let result = self.eval_rule(cg, "block_quote_body", pos, false);
                self.scope.pop();
                match result {
                    Some((end, value)) => Some((end, value)),
                    None => None,
                }
            }
            CustomKind::PScope => {
                self.scope.push();
                let para_cont = *cg.rule_index.get("paragraph_cont")?;
                let own = ContPiece::Rule(para_cont);
                let chain = match self.scope.get("cont").cloned() {
                    Some(CapVal::Cont(mut existing)) => {
                        existing.push(own);
                        existing
                    }
                    _ => vec![own],
                };
                self.scope.set("cont", CapVal::Cont(chain));
                self.scope.set("block", CapVal::Block("paragraph".into()));
                let result = self.eval_rule(cg, "paragraph_body", pos, false);
                self.scope.pop();
                match result {
                    Some((end, value)) => Some((end, value)),
                    None => None,
                }
            }
            CustomKind::UnicodeWsChar => {
                let (ch, len) = char_at(self.input, pos)?;
                if is_unicode_ws(ch) {
                    Some((
                        pos + len,
                        Raw::Slice {
                            content: ch.to_string(),
                            offset: pos,
                            has_input: true,
                        },
                    ))
                } else {
                    None
                }
            }
            CustomKind::UnicodePunctChar => {
                let (ch, len) = char_at(self.input, pos)?;
                if is_unicode_punct(ch) {
                    Some((
                        pos + len,
                        Raw::Slice {
                            content: ch.to_string(),
                            offset: pos,
                            has_input: true,
                        },
                    ))
                } else {
                    None
                }
            }
            CustomKind::LbAny => {
                if pos > 0 {
                    Some((pos, Raw::Nil))
                } else {
                    None
                }
            }
            CustomKind::LbAnyNeg => {
                if pos == 0 {
                    Some((pos, Raw::Nil))
                } else {
                    None
                }
            }
            CustomKind::LbWs => {
                let prev = self.input[..pos].chars().next_back();
                if prev.is_some_and(is_unicode_ws) {
                    Some((pos, Raw::Nil))
                } else {
                    None
                }
            }
            CustomKind::LbWsNeg => {
                let prev = self.input[..pos].chars().next_back();
                if !prev.is_some_and(is_unicode_ws) {
                    Some((pos, Raw::Nil))
                } else {
                    None
                }
            }
            CustomKind::LbPunct => {
                let prev = self.input[..pos].chars().next_back();
                if prev.is_some_and(is_unicode_punct) {
                    Some((pos, Raw::Nil))
                } else {
                    None
                }
            }
            CustomKind::LbPunctNeg => {
                let prev = self.input[..pos].chars().next_back();
                if !prev.is_some_and(is_unicode_punct) {
                    Some((pos, Raw::Nil))
                } else {
                    None
                }
            }
            CustomKind::LbWsPunct => {
                let prev = self.input[..pos].chars().next_back();
                if prev.is_some_and(|c| is_unicode_ws(c) || is_unicode_punct(c)) {
                    Some((pos, Raw::Nil))
                } else {
                    None
                }
            }
            CustomKind::NulByte => {
                if self.input[pos..].starts_with('\0') {
                    Some((pos + 1, Raw::Str("\u{FFFD}".to_string())))
                } else {
                    None
                }
            }
            CustomKind::CodeSpan => self.match_code_span(pos),
            CustomKind::IgnBackslash => {
                self.match_literal_ignored("\\", pos)
            }
            CustomKind::IgnAmpHash => self.match_literal_ignored("&#", pos),
            CustomKind::IgnAmp => self.match_literal_ignored("&", pos),
            CustomKind::IgnSemi => self.match_literal_ignored(";", pos),
            CustomKind::IgnX => {
                let (ch, len) = char_at(self.input, pos)?;
                if ch == 'x' || ch == 'X' {
                    Some((pos + len, Raw::Nil))
                } else {
                    None
                }
            }
            CustomKind::FenceInfo => {
                let fence = match self.scope.get("fence") {
                    Some(CapVal::Text(t)) => t.clone(),
                    _ => String::new(),
                };
                let name = if fence.starts_with('`') {
                    "fence_info_backtick"
                } else {
                    "fence_info_tilde"
                };
                self.eval_rule(cg, name, pos, false)
            }
            CustomKind::FenceClose => {
                let fence = match self.scope.get("fence") {
                    Some(CapVal::Text(t)) => t.clone(),
                    _ => String::new(),
                };
                if fence.is_empty() {
                    return Some((pos, Raw::Nil));
                }
                if !self.input[pos..].starts_with(&fence) {
                    return None;
                }
                let mut current = pos + fence.len();
                let first = fence.chars().next().unwrap();
                while let Some((ch, len)) = char_at(self.input, current) {
                    if ch == first {
                        current += len;
                    } else {
                        break;
                    }
                }
                Some((current, Raw::Nil))
            }
            CustomKind::ConsumeFencedIndent => {
                let indent = match self.scope.get("fence_indent") {
                    Some(CapVal::Text(t)) => t.chars().count(),
                    _ => 0,
                };
                if indent > 0 {
                    let mut current = pos;
                    let mut slices = Vec::new();
                    for _ in 0..indent {
                        if let Some((ch, len)) = char_at(self.input, current) {
                            if ch == ' ' {
                                slices.push(Raw::Slice {
                                    content: " ".to_string(),
                                    offset: current,
                                    has_input: true,
                                });
                                current += len;
                            } else {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                    Some((
                        current,
                        Raw::Tag {
                            tag: Tag::Repetition,
                            items: slices,
                        },
                    ))
                } else {
                    self.eval_rule(cg, "any_char_present", pos, false)
                }
            }
            CustomKind::ListBlockUl => self.parse_list_block(cg, pos, false),
            CustomKind::ListBlockOl => self.parse_list_block(cg, pos, true),
        }
    }

    // -----------------------------------------------------------------------
    // Indentation-aware list parsing (unordered_list / ordered_list)
    // -----------------------------------------------------------------------

    fn line_content_end_at(&self, pos: usize) -> (usize, usize) {
        let bytes = self.input.as_bytes();
        let mut i = pos;
        while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
            i += 1;
        }
        let content_end = i;
        let next = if i >= bytes.len() {
            i
        } else if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            i + 2
        } else {
            i + 1
        };
        (content_end, next)
    }

    fn parse_list_line_mark(
        &self,
        line_start: usize,
        allow_tab: bool,
        max_indent: Option<usize>,
    ) -> Option<ListLineMark> {
        let bytes = self.input.as_bytes();
        let mut i = line_start;
        let mut indent = 0usize;
        while i < bytes.len() {
            match bytes[i] {
                b' ' => {
                    indent += 1;
                    i += 1;
                }
                b'\t' if allow_tab => {
                    indent += 4;
                    i += 1;
                }
                _ => break,
            }
        }
        if let Some(max) = max_indent {
            if indent > max {
                return None;
            }
        }
        if i >= bytes.len() {
            return None;
        }
        let ordered = match bytes[i] {
            b'-' | b'*' | b'+' => {
                i += 1;
                false
            }
            b'1'..=b'9' => {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i >= bytes.len() || (bytes[i] != b'.' && bytes[i] != b')') {
                    return None;
                }
                i += 1;
                true
            }
            _ => return None,
        };
        let spaces_start = i;
        while i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
        if i == spaces_start {
            return None;
        }
        Some(ListLineMark {
            indent,
            ordered,
            content_start: i,
        })
    }

    fn advance_logical_line(&mut self, cg: &MdGrammar, after_line: usize) -> Option<usize> {
        match self.scope.get("cont").cloned() {
            Some(CapVal::Cont(chain)) => self.apply_cont_chain(cg, &chain, after_line),
            _ => {
                if after_line < self.input.len() {
                    Some(after_line)
                } else {
                    None
                }
            }
        }
    }

    fn rule_matches_at(&mut self, cg: &MdGrammar, rule: &str, pos: usize) -> bool {
        let mark = self.scope.checkpoint();
        let matched = self.eval_rule(cg, rule, pos, false).is_some();
        self.scope.rollback(mark);
        matched
    }

    fn parse_list_block(
        &mut self,
        cg: &MdGrammar,
        pos: usize,
        ordered: bool,
    ) -> Option<(usize, Raw)> {
        let first = self.parse_list_line_mark(pos, false, Some(3))?;
        if first.ordered != ordered {
            return None;
        }
        let (ce, _) = self.line_content_end_at(first.content_start);
        if first.content_start >= ce {
            return None;
        }
        self.parse_list_level(cg, first, ordered, first.indent, true)
    }

    fn parse_list_level(
        &mut self,
        cg: &MdGrammar,
        first_mark: ListLineMark,
        ordered: bool,
        base_indent: usize,
        top_level: bool,
    ) -> Option<(usize, Raw)> {
        let mut items: Vec<Raw> = Vec::new();
        let mut mark = first_mark;
        let mut list_end = mark.content_start;
        loop {
            let (content_end, next_phys) = self.line_content_end_at(mark.content_start);
            if mark.content_start >= content_end {
                if items.is_empty() {
                    return None;
                }
                break;
            }
            let thematic = self.rule_matches_at(cg, "thematic_break_in_list", mark.content_start);
            let mut p_lines: Vec<(usize, String)> = Vec::new();
            let mut after_line = next_phys;
            if !thematic {
                p_lines.push((
                    mark.content_start,
                    self.input[mark.content_start..content_end].to_string(),
                ));
                loop {
                    let Some(ls) = self.advance_logical_line(cg, after_line) else {
                        break;
                    };
                    if ls >= self.input.len() {
                        break;
                    }
                    let (ce, np) = self.line_content_end_at(ls);
                    if self.input[ls..ce].bytes().all(|b| b == b' ' || b == b'\t') {
                        break;
                    }
                    if self.parse_list_line_mark(ls, true, None).is_some() {
                        break;
                    }
                    if self.rule_matches_at(cg, "list_interrupt", ls) {
                        break;
                    }
                    let slice = &self.input[ls..ce];
                    let (slice_start, text) = if slice.starts_with("    ") {
                        (ls + 4, self.input[ls + 4..ce].to_string())
                    } else if slice.starts_with('\t') {
                        (ls + 1, self.input[ls + 1..ce].to_string())
                    } else {
                        (ls, slice.to_string())
                    };
                    p_lines.push((slice_start, text));
                    after_line = np;
                }
            }
            let mut cursor = after_line;
            let mut cursor_after = after_line;
            let mut sublist: Option<Raw> = None;
            let mut next_item: Option<(usize, ListLineMark)> = None;
            let mut blanks = 0usize;
            loop {
                let Some(ls) = self.advance_logical_line(cg, cursor) else {
                    break;
                };
                if ls >= self.input.len() {
                    break;
                }
                let (ce, np) = self.line_content_end_at(ls);
                if self.input[ls..ce].bytes().all(|b| b == b' ' || b == b'\t') {
                    blanks += 1;
                    if blanks > 1 || np <= cursor {
                        break;
                    }
                    cursor = np;
                    continue;
                }
                if blanks == 0 && self.rule_matches_at(cg, "thematic_break", ls) {
                    break;
                }
                let Some(next_mark) = self.parse_list_line_mark(ls, true, None) else {
                    break;
                };
                let (mce, _) = self.line_content_end_at(next_mark.content_start);
                if next_mark.content_start >= mce {
                    break;
                }
                let same_kind = next_mark.ordered == ordered;
                if blanks > 0 {
                    // One blank line may separate sibling items (the
                    // grammar's `[blank_line] unordered_list_item`); it does
                    // not start a nested list.
                    let sibling = same_kind
                        && if top_level {
                            next_mark.indent <= 3
                        } else {
                            next_mark.indent == base_indent
                        };
                    if sibling {
                        next_item = Some((ls, next_mark));
                    }
                    break;
                }
                if next_mark.indent > base_indent {
                    let Some((nested_end, nested_raw)) = self.parse_list_level(
                        cg,
                        next_mark,
                        next_mark.ordered,
                        next_mark.indent,
                        false,
                    ) else {
                        break;
                    };
                    sublist = Some(nested_raw);
                    cursor = nested_end;
                    cursor_after = nested_end;
                    continue;
                }
                let sibling = same_kind
                    && (next_mark.indent == base_indent
                        || (top_level && next_mark.indent < base_indent && next_mark.indent <= 3));
                if sibling {
                    next_item = Some((ls, next_mark));
                }
                break;
            }
            let li_value = if thematic {
                Raw::Hash(vec![("hr".to_string(), Raw::Bool(true))])
            } else {
                let p_val = if p_lines.len() == 1 {
                    Raw::Hash(vec![(
                        "ln".to_string(),
                        Raw::Slice {
                            content: p_lines[0].1.clone(),
                            offset: p_lines[0].0,
                            has_input: true,
                        },
                    )])
                } else {
                    Raw::Array(
                        p_lines
                            .iter()
                            .map(|(off, text)| {
                                Raw::Hash(vec![(
                                    "ln".to_string(),
                                    Raw::Slice {
                                        content: text.clone(),
                                        offset: *off,
                                        has_input: true,
                                    },
                                )])
                            })
                            .collect(),
                    )
                };
                let p_node = Raw::Hash(vec![("p".to_string(), p_val)]);
                if let Some(sub) = sublist {
                    Raw::Array(vec![p_node, sub])
                } else {
                    p_node
                }
            };
            items.push(Raw::Hash(vec![("li".to_string(), li_value)]));
            list_end = cursor_after;
            if let Some((_next_line, next_mark)) = next_item {
                mark = next_mark;
            } else {
                break;
            }
        }
        if items.is_empty() {
            return None;
        }
        let key = if ordered { "ol" } else { "ul" };
        Some((
            list_end,
            Raw::Hash(vec![(key.to_string(), Raw::Array(items))]),
        ))
    }

    fn match_literal_ignored(&self, literal: &str, pos: usize) -> Option<(usize, Raw)> {
        if self.input[pos..].starts_with(literal) {
            Some((pos + literal.len(), Raw::Nil))
        } else {
            None
        }
    }

    fn match_code_span(&mut self, pos: usize) -> Option<(usize, Raw)> {
        // open_guard = Lookbehind.new(1, '`', positive: false)
        if pos >= 1 && self.input.as_bytes()[pos - 1] == b'`' {
            return None;
        }
        // opener = Str.new('`').repeat(1).capture(:code_opener).ignore
        if !self.input[pos..].starts_with('`') {
            return None;
        }
        let mut opener_len = 0usize;
        while pos + opener_len < self.input.len()
            && self.input.as_bytes()[pos + opener_len] == b'`'
        {
            opener_len += 1;
        }
        let opener = "`".repeat(opener_len);
        let content_start = pos + opener_len;

        // closer = Lookbehind(1, '`', positive: false) >> Str(opener).ignore
        //          >> Str('`').absent?
        // content = (closer.absent? >> any).repeat(1).as(:code_raw)
        let mut current = content_start;
        let mut content = String::new();
        loop {
            // closer.absent? — body requires closer NOT match at `current`
            let closer_match = |cpos: usize, input: &str| -> bool {
                let prev_ok = !(cpos >= 1 && input.as_bytes()[cpos - 1] == b'`');
                if !prev_ok {
                    return false;
                }
                if !input[cpos..].starts_with(opener.as_str()) {
                    return false;
                }
                let after = cpos + opener_len;
                // Str('`').absent? — next char is not a backtick
                !(after < input.len() && input.as_bytes()[after] == b'`')
            };
            if closer_match(current, self.input) {
                break;
            }
            let (ch, len) = char_at(self.input, current)?;
            // Re.new('.') with Regexp::MULTILINE matches any character
            content.push(ch);
            current += len;
            let _ = len;
        }
        if content.is_empty() {
            // repeat(1): at least one content character
            return None;
        }
        // content >> closer
        let closer_ok = {
            let cpos = current;
            let prev_ok = !(cpos >= 1 && self.input.as_bytes()[cpos - 1] == b'`');
            prev_ok
                && self.input[cpos..].starts_with(opener.as_str())
                && !(cpos + opener_len < self.input.len()
                    && self.input.as_bytes()[cpos + opener_len] == b'`')
        };
        if !closer_ok {
            return None;
        }
        let end = current + opener_len;
        Some((
            end,
            Raw::Hash(vec![(
                "code_raw".to_string(),
                Raw::Slice {
                    content,
                    offset: content_start,
                    has_input: true,
                },
            )]),
        ))
    }
}

// ---------------------------------------------------------------------------
// Entry parse helpers
// ---------------------------------------------------------------------------

/// Parse a named grammar entry and return the Parslet-flattened raw tree
/// as JSON (with Slice objects carrying offsets, matching Ruby's
/// `parse.to_json`).
pub fn parse_entry_raw(entry: &str, input: &str) -> Result<Value, String> {
    if input.is_empty() {
        // The Ruby runtime's native fast path wins on empty input (the
        // zero-iteration root repetition never reaches a CustomRef) and
        // yields a zero-length Slice witness.
        return Ok(Value::Object({
            let mut map = Map::new();
            map.insert("value".into(), Value::String(String::new()));
            map.insert("line".into(), Value::Number(1.into()));
            map.insert("column".into(), Value::Number(1.into()));
            map.insert("offset".into(), Value::Number(0.into()));
            map.insert("length".into(), Value::Number(0.into()));
            map
        }));
    }
    let cg = grammar();
    let root_idx = *cg
        .entries
        .get(entry)
        .ok_or_else(|| format!("unknown markdown grammar entry {entry:?}"))?;
    let mut matcher = Matcher::new(input);
    let root_expr = &cg.rules[root_idx];
    // Root is applied with consume_all = true (Base#parse default).
    match matcher.eval(cg, root_expr, 0, true) {
        Some((_end, raw)) => {
            let flat = flatten(raw, input, false);
            Ok(raw_to_json(&flat, input, true))
        }
        None => Err(format!("markdown {entry} parse failed")),
    }
}

/// Parse a named grammar entry and return the flattened raw tree with
/// slices collapsed to their text (the value shape the binding hooks
/// consume).
pub(crate) fn parse_entry_plain(entry: &str, input: &str) -> Result<Value, String> {
    let cg = grammar();
    let root_idx = *cg
        .entries
        .get(entry)
        .ok_or_else(|| format!("unknown markdown grammar entry {entry:?}"))?;
    let mut matcher = Matcher::new(input);
    let root_expr = &cg.rules[root_idx];
    match matcher.eval(cg, root_expr, 0, true) {
        Some((_end, raw)) => {
            let flat = flatten(raw, input, false);
            Ok(raw_to_json(&flat, input, false))
        }
        None => Err(format!("markdown {entry} parse failed")),
    }
}

// ---------------------------------------------------------------------------
// Inline post-processor (Ruby InlinePostProcessor)
// ---------------------------------------------------------------------------

fn ruby_to_i_base(text: &str, base: u32) -> u32 {
    let trimmed = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let mut chars = trimmed.chars().peekable();
    let mut sign: i64 = 1;
    if let Some(&c) = chars.peek() {
        if c == '-' {
            sign = -1;
            chars.next();
        } else if c == '+' {
            chars.next();
        }
    }
    let mut value: i64 = 0;
    while let Some(&c) = chars.peek() {
        let digit = match c.to_digit(base) {
            Some(d) => d as i64,
            None => break,
        };
        value = value.saturating_mul(base as i64).saturating_add(digit);
        chars.next();
    }
    let signed = value.saturating_mul(sign);
    if signed <= 0 {
        0
    } else if signed > u32::MAX as i64 {
        0
    } else {
        signed as u32
    }
}

fn unicode_codepoint(base: u32, string: &str) -> String {
    let i = ruby_to_i_base(string, base);
    if i == 0 {
        return "\u{FFFD}".to_string();
    }
    match char::from_u32(i) {
        Some(c) => c.to_string(),
        None => "\u{FFFD}".to_string(),
    }
}

fn lookup_entity(name: &str) -> String {
    match crate::md_entities::lookup(name) {
        Some(v) => v.to_string(),
        None => format!("&{name};"),
    }
}

fn process_code_string(string: &str) -> String {
    let replaced: String = string.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
    let chars: Vec<char> = replaced.chars().collect();
    if chars.len() > 2 && chars[0] == ' ' && chars[chars.len() - 1] == ' ' {
        chars[1..chars.len() - 1].iter().collect()
    } else {
        replaced
    }
}

fn normalize_dynamic_captures(node: &Value) -> Value {
    if slice_parts(node).is_some() {
        return node.clone();
    }
    match node {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(normalize_dynamic_captures)
                .collect::<Vec<_>>(),
        ),
        Value::Object(map) => {
            if map.len() == 1 {
                let (key, value) = map.iter().next().unwrap();
                let as_string = match value {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    other => ruby_to_s(other),
                };
                match key.as_str() {
                    "dec_entity" => return Value::String(unicode_codepoint(10, &as_string)),
                    "hex_entity" => return Value::String(unicode_codepoint(16, &as_string)),
                    "entity_name" => return Value::String(lookup_entity(&as_string)),
                    "code_raw" => {
                        let mut out = Map::new();
                        out.insert(
                            "code".to_string(),
                            Value::String(process_code_string(&as_string)),
                        );
                        return Value::Object(out);
                    }
                    _ => {}
                }
            }
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(k.clone(), normalize_dynamic_captures(v));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

pub(crate) fn slice_parts(v: &Value) -> Option<(&str, i64)> {
    let map = v.as_object()?;
    let content = map.get("$slice")?.as_str()?;
    let offset = map.get("$offset")?.as_i64()?;
    Some((content, offset))
}

pub(crate) fn is_hash_value(v: &Value) -> bool {
    v.is_object() && slice_parts(v).is_none()
}

fn is_simple_symbol(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn symbol_inspect(name: &str) -> String {
    if is_simple_symbol(name) {
        format!(":{name}")
    } else {
        format!(":{}", ruby_inspect_str(name))
    }
}

fn symbol_key_inspect(name: &str) -> String {
    if is_simple_symbol(name) {
        format!("{name}:")
    } else {
        format!("{}:", ruby_inspect_str(name))
    }
}

fn json_ruby_to_s(v: &Value) -> String {
    if let Some((content, _)) = slice_parts(v) {
        return content.to_string();
    }
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(_) | Value::Object(_) => json_ruby_inspect(v),
    }
}

pub(crate) fn json_ruby_inspect(v: &Value) -> String {
    if let Some((content, offset)) = slice_parts(v) {
        return format!("{}@{}", ruby_inspect_str(content), offset);
    }
    match v {
        Value::Null => "nil".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => ruby_inspect_str(s),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(json_ruby_inspect).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{} {}", symbol_key_inspect(k), json_ruby_inspect(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

pub(crate) fn ruby_symbol_inspect(name: &str) -> String {
    symbol_inspect(name)
}

pub(crate) fn ruby_to_s(v: &Value) -> String {
    json_ruby_to_s(v)
}

fn obj_get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn get_delim_char(elem: &Value) -> Option<String> {
    obj_get(elem, "char").and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn can_open_emphasis(elem: &Value) -> bool {
    let map = match elem.as_object() {
        Some(m) => m,
        None => return false,
    };
    if !map.get("left_flanking").and_then(Value::as_bool).unwrap_or(false) {
        return false;
    }
    let ch = map.get("char").and_then(Value::as_str).unwrap_or("");
    if ch != "_" {
        return true;
    }
    let right = map
        .get("right_flanking")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let preceded = map
        .get("preceded_by_punc")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    !right || (right && preceded)
}

fn can_close_emphasis(elem: &Value) -> bool {
    let map = match elem.as_object() {
        Some(m) => m,
        None => return false,
    };
    if !map.get("right_flanking").and_then(Value::as_bool).unwrap_or(false) {
        return false;
    }
    let ch = map.get("char").and_then(Value::as_str).unwrap_or("");
    if ch != "_" {
        return true;
    }
    let left = map
        .get("left_flanking")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let followed = map
        .get("followed_by_punc")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    !left || (left && followed)
}

fn rule_of_three(opener: &Value, closer: &Value) -> bool {
    let opener_both = can_open_emphasis(opener) && can_close_emphasis(opener);
    let closer_both = can_open_emphasis(closer) && can_close_emphasis(closer);
    if !(opener_both || closer_both) {
        return true;
    }
    let olen = obj_get(opener, "length").and_then(Value::as_i64).unwrap_or(0);
    let clen = obj_get(closer, "length").and_then(Value::as_i64).unwrap_or(0);
    ((olen % 3 == 0) && (clen % 3 == 0)) || ((olen + clen) % 3 != 0)
}

fn used_delims_to_text(elems: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for elem in elems {
        if let Some(map) = elem.as_object() {
            if map.contains_key("char") {
                let length = map.get("length").and_then(Value::as_i64).unwrap_or(0);
                if length < 1 {
                    continue;
                }
                let ch = map.get("char").and_then(Value::as_str).unwrap_or("");
                let text: String = ch.repeat(length as usize);
                let mut item = Map::new();
                item.insert("text".to_string(), Value::String(text));
                out.push(Value::Object(item));
                continue;
            }
        }
        out.push(elem.clone());
    }
    out
}

fn build_delim_stack(tree: &mut Vec<Value>) -> Vec<usize> {
    let mut delim_stack = Vec::new();
    for idx in 0..tree.len() {
        let is_hash = is_hash_value(&tree[idx]);
        let len_is_one = match &tree[idx] {
            Value::Array(a) => a.len() == 1,
            Value::String(s) => s.chars().count() == 1,
            Value::Object(_) => true,
            Value::Null => false,
            _ => false,
        };
        if !(is_hash || !len_is_one) {
            // Ruby: `next unless elem.is_a?(Hash) || elem.length != 1`
            continue;
        }
        if !is_hash {
            continue;
        }
        let first_key = tree[idx]
            .as_object()
            .and_then(|m| m.keys().next().cloned())
            .unwrap_or_default();
        let mut key = first_key;
        let mut outer_key: Option<String> = None;
        if matches!(key.as_str(), "rsp" | "rpp" | "rfp") {
            outer_key = Some(key.clone());
            let inner = tree[idx].as_object().unwrap().get(&key).cloned();
            if let Some(inner) = inner {
                tree[idx] = inner;
            }
            key = tree[idx]
                .as_object()
                .and_then(|m| m.keys().next().cloned())
                .unwrap_or_default();
        }
        if !matches!(key.as_str(), "bfdr" | "lfdr" | "rfdr" | "nfdr") {
            continue;
        }
        delim_stack.push(idx);
        let delim_value = tree[idx]
            .as_object()
            .and_then(|m| m.get(&key))
            .cloned()
            .unwrap_or(Value::Null);
        let delim_str = match &delim_value {
            Value::String(s) => s.clone(),
            other => json_ruby_to_s(other),
        };
        let char_str = delim_str.chars().next().map(|c| c.to_string()).unwrap_or_default();
        let length = delim_str.chars().count() as i64;
        let obj = tree[idx].as_object_mut().unwrap();
        obj.insert("char".to_string(), Value::String(char_str));
        obj.insert("length".to_string(), Value::Number(length.into()));
        obj.insert(
            "left_flanking".to_string(),
            Value::Bool(matches!(key.as_str(), "bfdr" | "lfdr")),
        );
        obj.insert(
            "right_flanking".to_string(),
            Value::Bool(matches!(key.as_str(), "bfdr" | "rfdr")),
        );
        obj.insert(
            "preceded_by_punc".to_string(),
            Value::Bool(matches!(
                outer_key.as_deref(),
                Some("rsp") | Some("rpp")
            )),
        );
        obj.insert(
            "followed_by_punc".to_string(),
            Value::Bool(matches!(outer_key.as_deref(), Some("rsp") | Some("rfp"))),
        );
    }
    delim_stack
}

fn process_emphasis(mut tree: Vec<Value>) -> Vec<Value> {
    let mut delim_stack = build_delim_stack(&mut tree);
    let mut cur_pos: usize = 0;
    let mut openers_bottom: HashMap<String, usize> = HashMap::new();
    openers_bottom.insert("*".to_string(), 0);
    openers_bottom.insert("_".to_string(), 0);

    loop {
        // closer_offset = delim_stack[cur_pos..].index { |i| can_close_emphasis(tree[i]) }
        let closer_offset = if cur_pos < delim_stack.len() {
            delim_stack[cur_pos..]
                .iter()
                .position(|&i| can_close_emphasis(&tree[i]))
        } else {
            None
        };
        let closer_offset = match closer_offset {
            Some(o) => o,
            None => break,
        };
        cur_pos += closer_offset;
        let closer_idx = delim_stack[cur_pos];
        let closer_char = get_delim_char(&tree[closer_idx]).unwrap_or_default();
        let opener_bottom = *openers_bottom.get(&closer_char).unwrap_or(&0);

        // opener_to_cur = delim_stack.slice(opener_bottom, cur_pos - opener_bottom)
        let slice_len = cur_pos.saturating_sub(opener_bottom);
        let opener_to_cur: Vec<usize> = if opener_bottom <= delim_stack.len() {
            delim_stack
                .iter()
                .skip(opener_bottom)
                .take(slice_len)
                .copied()
                .collect()
        } else {
            Vec::new()
        };
        let opener_offset = opener_to_cur.iter().rposition(|&i| {
            can_open_emphasis(&tree[i])
                && get_delim_char(&tree[i]).as_deref() == Some(closer_char.as_str())
                && rule_of_three(&tree[i], &tree[closer_idx])
        });

        if let Some(offset) = opener_offset {
            let opener_idx = delim_stack[opener_bottom + offset];
            let opener_len = obj_get(&tree[opener_idx], "length")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let closer_len = obj_get(&tree[closer_idx], "length")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let strong = opener_len > 1 && closer_len > 1;

            // contents_range = (opener_idx + 1)..(closer_idx - 1)
            let contents: Vec<Value> = if opener_idx + 1 <= closer_idx.saturating_sub(1) {
                let start = opener_idx + 1;
                let end_exclusive = closer_idx; // inclusive closer_idx - 1
                if end_exclusive <= tree.len() && start <= end_exclusive {
                    let removed: Vec<Value> = tree.drain(start..end_exclusive).collect();
                    removed
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            let contents_size = contents.len();
            let converted = used_delims_to_text(&contents);
            let wrap_key = if strong { "strong" } else { "emph" };
            let mut wrapped = Map::new();
            wrapped.insert(wrap_key.to_string(), Value::Array(converted));
            if opener_idx + 1 <= tree.len() {
                tree.insert(opener_idx + 1, Value::Object(wrapped));
            } else {
                tree.push(Value::Object(wrapped));
            }

            // middle = (opener_bottom + opener_offset + 1)..(cur_pos - 1)
            let middle_start = opener_bottom + offset + 1;
            let middle_end_exclusive = cur_pos; // inclusive cur_pos - 1
            let middle_size = if middle_start < middle_end_exclusive {
                let remove_end = middle_end_exclusive.min(delim_stack.len());
                if middle_start < remove_end {
                    let count = remove_end - middle_start;
                    delim_stack.drain(middle_start..remove_end);
                    count
                } else {
                    0
                }
            } else {
                0
            };

            // delim_stack.map! { |i| i <= opener_idx ? i : (i - contents_range.size + 1) }
            for i in delim_stack.iter_mut() {
                if *i > opener_idx {
                    let shift = contents_size as isize - 1;
                    *i = ((*i as isize) - shift) as usize;
                }
            }
            cur_pos -= middle_size;

            // if (opener[:length] -= strong ? 2 : 1).zero?
            let opener_new = opener_len - if strong { 2 } else { 1 };
            if let Some(obj) = tree[opener_idx].as_object_mut() {
                obj.insert("length".to_string(), Value::Number(opener_new.into()));
            }
            if opener_new == 0 {
                let idx = opener_bottom + offset;
                if idx < delim_stack.len() {
                    delim_stack.remove(idx);
                }
                cur_pos = cur_pos.saturating_sub(1);
            }

            // delim_stack.slice!(cur_pos) if (closer[:length] -= ...).zero?
            // `closer` is an object reference in Ruby, so the mutation
            // lands on its new tree position after the removal/insertion.
            let closer_new = closer_len - if strong { 2 } else { 1 };
            let closer_tree_idx = (closer_idx as isize - contents_size as isize + 1) as usize;
            if let Some(obj) = tree.get_mut(closer_tree_idx).and_then(Value::as_object_mut) {
                obj.insert("length".to_string(), Value::Number(closer_new.into()));
            }
            if closer_new == 0 {
                if cur_pos < delim_stack.len() {
                    delim_stack.remove(cur_pos);
                }
            }
        } else {
            // Ruby bug preserved: `openers_bottom[closer[:chr]] = cur_pos - 1`
            // (closer[:chr] is nil — never a '*'/'_' key).
            let opener_key = obj_get(&tree[closer_idx], "chr")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            if let Some(key) = opener_key {
                openers_bottom.insert(key, cur_pos.saturating_sub(1));
            }
            if can_open_emphasis(&tree[closer_idx]) {
                cur_pos += 1;
            } else {
                if cur_pos < delim_stack.len() {
                    delim_stack.remove(cur_pos);
                }
            }
        }
    }
    used_delims_to_text(&tree)
}

/// Parse inline Markdown through the `inline` entry and run the
/// AST-phase post-processing (entity/code decoding + CommonMark emphasis
/// resolution), returning the plain value tree.
pub(crate) fn parse_inline_plain(input: &str) -> Result<Value, String> {
    let raw = parse_entry_plain("inline", input)?;
    Ok(postprocess_inline(raw))
}

pub(crate) fn postprocess_inline(tree: Value) -> Value {
    let normalized = normalize_dynamic_captures(&tree);
    match normalized {
        Value::Array(items) => Value::Array(process_emphasis(items)),
        other => other,
    }
}

