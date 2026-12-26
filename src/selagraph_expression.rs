//! The Selagraph expression reader: expression text → the typed AST the
//! Selagraph model carries (`Model::BinaryExpression`, `Model::PathStep`,
//! …), the Rust twin of `Ceradoc::Selagraph::Expression::Parser`.
//!
//! ```text
//!   expression  := or
//!   or          := and ( "or" and )*
//!   and         := not ( "and" not )*
//!   not         := "not" not | comparison
//!   comparison  := postfix ( ( "~=" | "==" | "!=" | ">=" | "<=" | ">" | "<" ) postfix )?
//!   postfix     := atom ( "." ident | "(" args ")" | "[" expression "]" )*
//!   atom        := STRING | INTEGER | "true" | "false" | "nil"
//!                | "for" ident "in" expression [ "where" expression ] "{" body "}"
//!                | "(" expression ")" | ident
//! ```
//!
//! The reader is total over the language it defines: text it cannot read is
//! an `Err`, which the caller turns into an absent AST exactly as the Ruby
//! parser's `ParseError` becomes a diagnostic rather than a failed document
//! parse.

use serde_json::{Map, Value};

use crate::wire;

/// A token of the expression language.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    String(String),
    Integer(i64),
    Keyword(String),
    Ident(String),
    Operator(String),
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Dot,
    Semicolon,
    Eof,
}

const KEYWORDS: [&str; 9] = [
    "for", "in", "where", "and", "or", "not", "true", "false", "nil",
];

const OPERATORS: [&str; 7] = ["~=", "==", "!=", ">=", "<=", ">", "<"];

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
}

/// Read `text` into its typed AST, or `None` when it is empty or unreadable
/// (`Ceradoc::Selagraph::Parser#parse_expression`).
pub(crate) fn parse(text: &str, layer: &str) -> Option<Value> {
    if text.is_empty() {
        return None;
    }
    let tokens = tokenize(text)?;
    let mut reader = Reader {
        tokens,
        index: 0,
        layer,
    };
    match reader.parse() {
        Ok(expression) if !expression.is_null() => Some(expression),
        _ => None,
    }
}

struct Reader<'a> {
    tokens: Vec<(Token, String, usize)>,
    index: usize,
    layer: &'a str,
}

type ReadResult = Result<Value, String>;

impl Reader<'_> {
    fn parse(&mut self) -> ReadResult {
        if self.at_end() {
            return Ok(Value::Null);
        }
        let expression = self.parse_or()?;
        if !self.at_end() {
            return Err(self.unexpected());
        }
        Ok(expression)
    }

    // -- tree construction --------------------------------------------------

    fn parse_or(&mut self) -> ReadResult {
        let mut node = self.parse_and()?;
        while self.keyword("or") {
            self.advance();
            let right = self.parse_and()?;
            node = self.binary("or", node, right);
        }
        Ok(node)
    }

    fn parse_and(&mut self) -> ReadResult {
        let mut node = self.parse_not()?;
        while self.keyword("and") {
            self.advance();
            let right = self.parse_not()?;
            node = self.binary("and", node, right);
        }
        Ok(node)
    }

    fn parse_not(&mut self) -> ReadResult {
        if !self.keyword("not") {
            return self.parse_comparison();
        }
        self.advance();
        let operand = self.parse_not()?;
        Ok(self.mat(
            "UnaryExpression",
            [
                ("operator", Value::String("not".to_string())),
                ("operand", operand),
            ],
        ))
    }

    fn parse_comparison(&mut self) -> ReadResult {
        let left = self.parse_postfix()?;
        if !self.current_is_operator() {
            return Ok(left);
        }
        let operator = self.advance();
        let right = self.parse_postfix()?;
        Ok(self.binary(&operator, left, right))
    }

    fn parse_postfix(&mut self) -> ReadResult {
        let mut node = self.parse_atom()?;
        loop {
            if self.current_is(&Token::Dot) {
                self.advance();
                let name = self.expect_ident()?;
                node = self.append_step(node, &name)?;
            } else if self.current_is(&Token::LParen) {
                node = self.parse_call(node)?;
            } else if self.current_is(&Token::LBracket) {
                let predicate = self.parse_bracketed_predicate()?;
                node = self.append_predicate(node, predicate)?;
            } else {
                break;
            }
        }
        Ok(node)
    }

    fn parse_atom(&mut self) -> ReadResult {
        match self.current().0.clone() {
            Token::String(_) => {
                let token = self.advance_token();
                Ok(literal(&token, "string", self.layer))
            }
            Token::Integer(_) => {
                let token = self.advance_token();
                Ok(literal(&token, "integer", self.layer))
            }
            Token::Keyword(_) => self.parse_keyword_atom(),
            Token::Ident(_) => {
                let token = self.advance_token();
                let Token::Ident(name) = token.0 else {
                    unreachable!("checked above");
                };
                let step = self.mat("PathStep", [("name", Value::String(name))]);
                Ok(self.mat(
                    "PathExpression",
                    [("steps", Value::Array(vec![step]))],
                ))
            }
            Token::LParen => {
                self.advance();
                let expression = self.parse_or()?;
                self.expect(Token::RParen)?;
                Ok(expression)
            }
            Token::LBracket => self.parse_list(),
            _ => Err(self.unexpected()),
        }
    }

    fn parse_keyword_atom(&mut self) -> ReadResult {
        let Token::Keyword(value) = self.current().0.clone() else {
            unreachable!("checked by the caller");
        };
        match value.as_str() {
            "true" | "false" => {
                let token = self.advance_token();
                Ok(literal(&token, "boolean", self.layer))
            }
            "nil" => {
                let token = self.advance_token();
                Ok(literal(&token, "nil", self.layer))
            }
            "for" => self.parse_for(),
            _ => Err(self.unexpected()),
        }
    }

    fn parse_for(&mut self) -> ReadResult {
        self.expect_keyword("for")?;
        let variable = self.expect_ident()?;
        self.expect_keyword("in")?;
        let source = self.parse_or()?;
        let where_clause = self.parse_where()?;
        let body = self.parse_for_body()?;
        Ok(self.mat(
            "ForExpression",
            [
                ("variable", Value::String(variable)),
                ("source", source),
                ("where", where_clause),
                ("body", Value::Array(body)),
            ],
        ))
    }

    fn parse_where(&mut self) -> ReadResult {
        if !self.keyword("where") {
            return Ok(Value::Null);
        }
        self.advance();
        self.parse_or()
    }

    fn parse_for_body(&mut self) -> Result<Vec<Value>, String> {
        self.expect(Token::LBrace)?;
        let mut body = Vec::new();
        while !self.current_is(&Token::RBrace) && !self.at_end() {
            body.push(self.parse_or()?);
            if self.current_is(&Token::Semicolon) {
                self.advance();
            }
        }
        self.expect(Token::RBrace)?;
        Ok(body)
    }

    fn parse_call(&mut self, node: Value) -> ReadResult {
        let name = self.callable_name(&node)?;
        self.expect(Token::LParen)?;
        let arguments = self.parse_arguments()?;
        Ok(self.mat(
            "CallExpression",
            [
                ("name", Value::String(name)),
                ("arguments", Value::Array(arguments)),
            ],
        ))
    }

    fn parse_arguments(&mut self) -> Result<Vec<Value>, String> {
        let mut arguments = Vec::new();
        if !self.current_is(&Token::RParen) {
            loop {
                arguments.push(self.parse_or()?);
                if !self.current_is(&Token::Comma) {
                    break;
                }
                self.advance();
            }
        }
        self.expect(Token::RParen)?;
        Ok(arguments)
    }

    fn parse_list(&mut self) -> ReadResult {
        self.expect(Token::LBracket)?;
        let mut items = Vec::new();
        while !self.current_is(&Token::RBracket) && !self.at_end() {
            items.push(self.parse_or()?);
            if self.current_is(&Token::Comma) {
                self.advance();
            }
        }
        self.expect(Token::RBracket)?;
        Ok(self.mat("ListExpression", [("items", Value::Array(items))]))
    }

    fn parse_bracketed_predicate(&mut self) -> ReadResult {
        self.expect(Token::LBracket)?;
        let predicate = self.parse_or()?;
        self.expect(Token::RBracket)?;
        Ok(predicate)
    }

    /// Only a named path can be called, and a path with a predicate cannot
    /// (`callable_name`).
    fn callable_name(&self, node: &Value) -> Result<String, String> {
        if !is_model(node, "PathExpression") {
            return Err("only a named path can be called".to_string());
        }
        let steps = steps_of(node);
        if steps
            .iter()
            .any(|step| predicates_of(step).iter().any(|value| !value.is_null()))
        {
            return Err("a path with a predicate cannot be called".to_string());
        }
        Ok(steps
            .iter()
            .filter_map(|step| {
                step.get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect::<Vec<_>>()
            .join("."))
    }

    fn append_step(&self, node: Value, name: &str) -> ReadResult {
        if !is_model(&node, "PathExpression") {
            return Err(format!(
                "cannot take the step {name:?} of a non-path expression"
            ));
        }
        let mut steps = steps_of(&node);
        steps.push(self.mat("PathStep", [("name", Value::String(name.to_string()))]));
        Ok(self.mat("PathExpression", [("steps", Value::Array(steps))]))
    }

    fn append_predicate(&self, node: Value, predicate: Value) -> ReadResult {
        if !is_model(&node, "PathExpression") {
            return Err("a predicate attaches to a path step".to_string());
        }
        let mut steps = steps_of(&node);
        let Some(last) = steps.pop() else {
            return Err("a predicate attaches to a path step".to_string());
        };
        let mut predicates = predicates_of(&last);
        predicates.push(predicate);
        let name = last.get("name").cloned().unwrap_or(Value::Null);
        steps.push(self.mat(
            "PathStep",
            [
                ("name", name),
                ("predicates", Value::Array(predicates)),
            ],
        ));
        Ok(self.mat("PathExpression", [("steps", Value::Array(steps))]))
    }

    fn binary(&self, operator: &str, left: Value, right: Value) -> Value {
        self.mat(
            "BinaryExpression",
            [
                ("operator", Value::String(operator.to_string())),
                ("left", left),
                ("right", right),
            ],
        )
    }

    fn mat<const N: usize>(&self, model: &str, pairs: [(&str, Value); N]) -> Value {
        let mut attrs = Map::new();
        for (key, value) in pairs {
            attrs.insert(key.to_string(), value);
        }
        wire::materialize(self.layer, model, &attrs)
    }

    // -- token helpers ------------------------------------------------------

    fn current(&self) -> &(Token, String, usize) {
        &self.tokens[self.index.min(self.tokens.len() - 1)]
    }

    fn current_is(&self, token: &Token) -> bool {
        self.current().0 == *token
    }

    fn current_is_operator(&self) -> bool {
        matches!(self.current().0, Token::Operator(_))
    }

    fn keyword(&self, word: &str) -> bool {
        matches!(&self.current().0, Token::Keyword(value) if value == word)
    }

    fn at_end(&self) -> bool {
        self.current_is(&Token::Eof)
    }

    fn advance(&mut self) -> String {
        self.advance_token().1
    }

    fn advance_token(&mut self) -> (Token, String, usize) {
        let token = self.tokens[self.index.min(self.tokens.len() - 1)].clone();
        self.index += 1;
        token
    }

    fn expect(&mut self, token: Token) -> Result<(), String> {
        if !self.current_is(&token) {
            return Err(self.unexpected());
        }
        self.advance_token();
        Ok(())
    }

    fn expect_ident(&mut self) -> Result<String, String> {
        if !matches!(self.current().0, Token::Ident(_)) {
            return Err(self.unexpected());
        }
        Ok(self.advance())
    }

    fn expect_keyword(&mut self, word: &str) -> Result<(), String> {
        if !self.keyword(word) {
            return Err(format!("expected {word:?}"));
        }
        self.advance_token();
        Ok(())
    }

    fn unexpected(&self) -> String {
        let (token, value, position) = self.current();
        let described = match token {
            Token::Eof => "end of expression".to_string(),
            _ => format!("{value:?}"),
        };
        format!("unexpected {described} at position {position}")
    }
}

fn is_model(value: &Value, name: &str) -> bool {
    matches!(
        value.as_object(),
        Some(map) if map.get("model").and_then(Value::as_str) == Some(name)
    )
}

fn steps_of(node: &Value) -> Vec<Value> {
    node.get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn predicates_of(step: &Value) -> Vec<Value> {
    step.get("predicates")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// A literal keeps its source spelling and states its type
/// (`Model::LiteralExpression`).
fn literal(token: &(Token, String, usize), literal_type: &str, layer: &str) -> Value {
    let value = match &token.0 {
        Token::Integer(number) => number.to_string(),
        _ => token.1.clone(),
    };
    let mut attrs = Map::new();
    attrs.insert("value".to_string(), Value::String(value));
    attrs.insert(
        "literal_type".to_string(),
        Value::String(literal_type.to_string()),
    );
    wire::materialize(layer, "LiteralExpression", &attrs)
}

/// The lexer: strings, integers, identifiers/keywords, and the operator and
/// punctuation symbols (`tokenize`).
fn tokenize(text: &str) -> Option<Vec<(Token, String, usize)>> {
    let characters: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut position = 0usize;
    while position < characters.len() {
        let character = characters[position];
        if character.is_whitespace() {
            position += 1;
        } else if character == '"' {
            let start = position;
            let (value, next) = read_string(&characters, position)?;
            position = next;
            tokens.push((Token::String(value.clone()), value, start));
        } else if character.is_ascii_digit()
            || (character == '-' && characters.get(position + 1).is_some_and(|c| c.is_ascii_digit()))
        {
            let start = position;
            let (number, next) = read_integer(&characters, position);
            position = next;
            tokens.push((Token::Integer(number), number.to_string(), start));
        } else if is_ident_start(character) {
            let start = position;
            let (token, value, next) = read_ident(&characters, position);
            position = next;
            tokens.push((token, value, start));
        } else {
            let start = position;
            let (token, value, next) = read_symbol(&characters, position)?;
            position = next;
            tokens.push((token, value, start));
        }
    }
    tokens.push((Token::Eof, String::new(), characters.len()));
    Some(tokens)
}

fn read_string(characters: &[char], position: usize) -> Option<(String, usize)> {
    let mut position = position + 1;
    let mut value = String::new();
    while position < characters.len() && characters[position] != '"' {
        if characters[position] == '\\' {
            position += 1;
            value.push(unescape(*characters.get(position)?)?);
        } else {
            value.push(characters[position]);
        }
        position += 1;
    }
    if position >= characters.len() {
        return None;
    }
    Some((value, position + 1))
}

fn unescape(character: char) -> Option<char> {
    match character {
        'n' => Some('\n'),
        't' => Some('\t'),
        'r' => Some('\r'),
        other => Some(other),
    }
}

fn read_integer(characters: &[char], position: usize) -> (i64, usize) {
    let start = position;
    let mut position = position;
    if characters[position] == '-' {
        position += 1;
    }
    while position < characters.len() && characters[position].is_ascii_digit() {
        position += 1;
    }
    let text: String = characters[start..position].iter().collect();
    (crate::hooks::ruby_to_i(&text), position)
}

fn read_ident(characters: &[char], position: usize) -> (Token, String, usize) {
    let start = position;
    let mut position = position + 1;
    while position < characters.len() && is_ident_char(characters[position]) {
        position += 1;
    }
    let value: String = characters[start..position].iter().collect();
    let token = if KEYWORDS.contains(&value.as_str()) {
        Token::Keyword(value.clone())
    } else {
        Token::Ident(value.clone())
    };
    (token, value, position)
}

fn read_symbol(characters: &[char], position: usize) -> Option<(Token, String, usize)> {
    let two: String = characters[position..(position + 2).min(characters.len())]
        .iter()
        .collect();
    if OPERATORS.contains(&two.as_str()) {
        return Some((Token::Operator(two.clone()), two, position + 2));
    }
    let character = characters[position];
    let token = match character {
        '>' | '<' => Token::Operator(character.to_string()),
        '(' => Token::LParen,
        ')' => Token::RParen,
        '[' => Token::LBracket,
        ']' => Token::RBracket,
        '{' => Token::LBrace,
        '}' => Token::RBrace,
        ',' => Token::Comma,
        '.' => Token::Dot,
        ';' => Token::Semicolon,
        _ => return None,
    };
    Some((token, character.to_string(), position + 1))
}
