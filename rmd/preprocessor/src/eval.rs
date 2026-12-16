use base::location::Location;

use lexer::token::Token;

/// `((1))`, `!!1`
const MAX_DEPTH: usize = 128;

/// `defined(X)`, `fexists("x")`
pub struct Context<'ctx> {
    pub is_defined: &'ctx dyn Fn(&str) -> bool,
    pub file_exists: &'ctx dyn Fn(&str) -> bool,
}

pub struct Complaint {
    pub location: Location,
    pub message: String,
}

/// `#if 1 + 2`
pub fn evaluate(tokens: &[(Token<'_>, Location)], context: &Context<'_>) -> (Option<f32>, Vec<Complaint>) {
    let mut parser = Parser {
        tokens,
        index: 0,
        context,
        complaints: Vec::new(),
        depth: 0,
        too_deep: None,
    };

    let value = parser.expression();
    if let Some(location) = parser.too_deep {
        let message = "expression is nested too deeply".to_owned();

        return (None, vec![Complaint { location, message }]);
    }

    if let Some(token) = parser.current() {
        let location = parser.location();
        parser.complain(location, format!("unexpected token: {token}"));
    }

    (value, parser.complaints)
}

/// BYOND:tm: holds 24 bits for the "integers" so `~0` is 16777215 and not -1_u32
const BIT_WIDTH_MASK: i32 = 0xFF_FFFF;

fn to_int(value: f32) -> i32 {
    value as i32
}

fn from_int(value: i32) -> f32 {
    value as f32
}

struct Parser<'a, 'ctx> {
    tokens: &'a [(Token<'a>, Location)],
    index: usize,
    context: &'ctx Context<'ctx>,
    complaints: Vec<Complaint>,
    depth: usize,
    too_deep: Option<Location>,
}

impl<'a> Parser<'a, '_> {
    fn current(&self) -> Option<Token<'a>> {
        self.tokens.get(self.index).map(|(t, _)| *t)
    }

    fn location(&self) -> Location {
        self.tokens
            .get(self.index)
            .or_else(|| self.tokens.last())
            .map(|(_, l)| *l)
            .unwrap_or_default()
    }

    fn advance(&mut self) {
        self.index += 1;
    }

    fn check(&mut self, token: Token<'a>) -> bool {
        if self.current() == Some(token) {
            self.advance();
            return true;
        }

        false
    }

    fn check_any(&mut self, tokens: &[Token<'a>]) -> Option<Token<'a>> {
        let current = self.current()?;
        if tokens.contains(&current) {
            self.advance();
            return Some(current);
        }

        None
    }

    fn complain(&mut self, location: Location, message: impl Into<String>) {
        self.complaints.push(Complaint {
            location,
            message: message.into(),
        });
    }

    fn expression(&mut self) -> Option<f32> {
        self.logical_or()
    }

    fn logical_or(&mut self) -> Option<f32> {
        let mut left = self.logical_and()?;
        while self.check(Token::LogicalOr) {
            let Some(right) = self.logical_and() else {
                let location = self.location();
                self.complain(location, "expected a second value");
                break;
            };

            left = f32::from(u8::from(left != 0.0 || right != 0.0));
        }

        Some(left)
    }

    fn logical_and(&mut self) -> Option<f32> {
        let mut left = self.bit_or()?;
        while self.check(Token::LogicalAnd) {
            let Some(right) = self.bit_or() else {
                let location = self.location();
                self.complain(location, "expected a second value");
                break;
            };

            left = f32::from(u8::from(left != 0.0 && right != 0.0));
        }

        Some(left)
    }

    fn bit_or(&mut self) -> Option<f32> {
        let mut left = self.bit_xor()?;
        while self.check(Token::BitOr) {
            let Some(right) = self.bit_xor() else {
                let location = self.location();
                self.complain(location, "expected a second value");
                break;
            };

            left = from_int(to_int(left) | to_int(right));
        }

        Some(left)
    }

    fn bit_xor(&mut self) -> Option<f32> {
        let mut left = self.bit_and()?;
        while self.check(Token::BitXor) {
            let Some(right) = self.bit_and() else {
                let location = self.location();
                self.complain(location, "expected a second value");
                break;
            };

            left = from_int(to_int(left) ^ to_int(right));
        }

        Some(left)
    }

    fn bit_and(&mut self) -> Option<f32> {
        let mut left = self.equality()?;
        while self.check(Token::BitAnd) {
            let Some(right) = self.equality() else {
                let location = self.location();
                self.complain(location, "expected a second value");
                break;
            };

            left = from_int(to_int(left) & to_int(right));
        }

        Some(left)
    }

    fn equality(&mut self) -> Option<f32> {
        let mut left = self.relational()?;
        while let Some(operator) =
            self.check_any(&[Token::CompareEqual, Token::CompareNotEqual, Token::CompareNotEqualAlt])
        {
            let Some(right) = self.relational() else {
                let location = self.location();
                self.complain(location, "expected a second value");
                break;
            };

            left = match operator {
                Token::CompareEqual => f32::from(u8::from(left == right)),
                _ => f32::from(u8::from(left != right)),
            };
        }

        Some(left)
    }

    fn relational(&mut self) -> Option<f32> {
        let mut left = self.shift()?;
        while let Some(operator) = self.check_any(&[
            Token::AngleLeft,
            Token::LessEqual,
            Token::AngleRight,
            Token::GreaterEqual,
        ]) {
            let Some(right) = self.shift() else {
                let location = self.location();
                self.complain(location, "expected a second value");
                break;
            };

            left = f32::from(u8::from(match operator {
                Token::AngleLeft => left < right,
                Token::LessEqual => left <= right,
                Token::AngleRight => left > right,
                _ => left >= right,
            }));
        }

        Some(left)
    }

    fn shift(&mut self) -> Option<f32> {
        let mut left = self.additive()?;
        while let Some(operator) = self.check_any(&[Token::ShiftLeft, Token::ShiftRight]) {
            let Some(right) = self.additive() else {
                let location = self.location();
                self.complain(location, "expected a second value");
                break;
            };

            let Ok(count) = u32::try_from(to_int(right)) else {
                left = 0.0;
                continue;
            };

            let shifted = if operator == Token::ShiftLeft {
                to_int(left).checked_shl(count)
            } else {
                to_int(left).checked_shr(count)
            };

            left = from_int(shifted.unwrap_or(0));
        }

        Some(left)
    }

    fn additive(&mut self) -> Option<f32> {
        let mut left = self.multiplicative()?;
        while let Some(operator) = self.check_any(&[Token::Add, Token::Sub]) {
            let Some(right) = self.multiplicative() else {
                let location = self.location();
                self.complain(location, "expected a second value");
                break;
            };

            left = if operator == Token::Add {
                left + right
            } else {
                left - right
            };
        }

        Some(left)
    }

    fn multiplicative(&mut self) -> Option<f32> {
        let mut left = self.unary()?;
        while let Some(operator) = self.check_any(&[Token::Mul, Token::Slash, Token::Modulo]) {
            let Some(right) = self.unary() else {
                let location = self.location();
                self.complain(location, "expected a second value");
                break;
            };

            left = match operator {
                Token::Mul => left * right,
                Token::Slash => left / right,
                _ => left % right,
            };
        }

        Some(left)
    }

    fn unary(&mut self) -> Option<f32> {
        if self.depth >= MAX_DEPTH {
            self.too_deep = Some(self.location());

            return None;
        }

        self.depth += 1;
        let value = self.unary_inner();
        self.depth -= 1;

        value
    }

    fn unary_inner(&mut self) -> Option<f32> {
        if self.check(Token::Exclaim) {
            let value = self.unary()?;

            return Some(f32::from(u8::from(value == 0.0)));
        }

        if self.check(Token::BitNot) {
            let value = self.unary()?;

            return Some(from_int(!to_int(value) & BIT_WIDTH_MASK));
        }

        self.sign()
    }

    fn sign(&mut self) -> Option<f32> {
        let mut is_negative = false;
        while let Some(operator) = self.check_any(&[Token::Add, Token::Sub]) {
            is_negative ^= operator == Token::Sub;
        }

        let value = self.primary()?;

        Some(if is_negative { -value } else { value })
    }

    fn primary(&mut self) -> Option<f32> {
        let location = self.location();

        match self.current()? {
            Token::ParenLeft => {
                self.advance();
                let inner = self.expression();
                if !self.check(Token::ParenRight) {
                    self.complain(location, "expected ')' to close expression");
                }

                inner
            },
            token if token.word() == Some("defined") => {
                self.advance();
                let name = self.call_argument(location, "defined")?.word();
                let Some(name) = name else {
                    self.complain(location, "defined() expects a macro name");
                    return Some(0.0);
                };

                Some(f32::from(u8::from((self.context.is_defined)(name))))
            },
            token if token.word() == Some("fexists") => {
                self.advance();
                let path = self.call_argument(location, "fexists")?;
                let Some(path) = path.text().filter(|_| path.is_literal()) else {
                    self.complain(location, "fexists() expects a file path");
                    return Some(0.0);
                };

                Some(f32::from(u8::from((self.context.file_exists)(path))))
            },
            Token::Null | Token::False => {
                self.advance();

                Some(0.0)
            },
            Token::True => {
                self.advance();

                Some(1.0)
            },
            Token::IntegerLiteral(text) | Token::FloatingPointLiteral(text) => {
                self.advance();
                match text.parse::<f32>() {
                    Ok(value) => Some(value),
                    Err(_) => {
                        self.complain(location, format!("'{text}' is not a number"));
                        Some(0.0)
                    },
                }
            },
            Token::HexLiteral(text) => {
                self.advance();
                match u32::from_str_radix(text.trim_start_matches("0x").trim_start_matches("0X"), 16) {
                    Ok(value) => Some(value as f32),
                    Err(_) => {
                        self.complain(location, format!("'{text}' is not a number"));
                        Some(0.0)
                    },
                }
            },
            token if token.is_identifier() => {
                self.advance();

                Some(0.0)
            },
            token if token.is_literal() => {
                self.advance();
                self.complain(location, "strings are not valid in preprocessor expressions");

                Some(0.0)
            },
            token => {
                self.advance();
                self.complain(location, format!("'{token}' is not valid in a preprocessor expression"));

                Some(0.0)
            },
        }
    }

    /// `defined(X)`, `fexists("x")`
    fn call_argument(&mut self, location: Location, name: &str) -> Option<Token<'a>> {
        if !self.check(Token::ParenLeft) {
            self.complain(location, format!("expected '(' to begin {name}() expression"));
            return None;
        }

        let argument = self.current()?;
        self.advance();

        if !self.check(Token::ParenRight) {
            self.complain(location, format!("expected ')' to end {name}() expression"));
        }

        Some(argument)
    }
}

#[cfg(test)]
mod tests {
    use lexer::{token::Token, tokenize};

    use crate::eval::{Complaint, Context, evaluate};

    fn run(source: &str, defined: &[&str]) -> (Option<f32>, Vec<Complaint>) {
        let (tokens, errors) = tokenize(source);
        assert!(errors.is_empty(), "lexer errors in {source:?}");

        let tokens: Vec<_> = tokens
            .into_iter()
            .filter(|(token, _)| !token.is_layout() && *token != Token::Eof)
            .collect();

        let is_defined = |name: &str| defined.contains(&name);
        let file_exists = |_: &str| false;

        evaluate(
            &tokens,
            &Context {
                is_defined: &is_defined,
                file_exists: &file_exists,
            },
        )
    }

    #[track_caller]
    fn value(source: &str) -> f32 {
        let (value, complaints) = run(source, &[]);
        let messages: Vec<_> = complaints.iter().map(|c| c.message.as_str()).collect();
        assert!(messages.is_empty(), "{source:?} complained: {messages:?}");

        value.unwrap_or_else(|| panic!("{source:?} did not evaluate"))
    }

    #[test]
    fn power_is_not_an_operator() {
        let (value, complaints) = run("2 ** 3 ** 2", &[]);
        let messages: Vec<_> = complaints.iter().map(|c| c.message.as_str()).collect();

        assert_eq!(value, Some(2.0));
        assert_eq!(messages, ["unexpected token: **"]);
    }

    #[test]
    fn an_expression_nested_too_deeply_is_a_complaint() {
        let sources = [
            format!("{}1{}", "(".repeat(5000), ")".repeat(5000)),
            format!("{}1", "!".repeat(5000)),
            format!("{}1", "~".repeat(5000)),
        ];

        for source in sources {
            let (value, complaints) = run(&source, &[]);
            let messages: Vec<_> = complaints.iter().map(|c| c.message.as_str()).collect();

            assert_eq!(value, None);
            assert_eq!(messages, ["expression is nested too deeply"]);
        }

        assert_eq!(value(&format!("{}1", "- ".repeat(5001))), -1.0);
    }

    #[test]
    fn bitwise_operators() {
        assert_eq!(value("6 & 2"), 2.0);
        assert_eq!(value("4 | 1"), 5.0);
        assert_eq!(value("6 ^ 3"), 5.0);
        assert_eq!(value("~0"), 16777215.0);
        assert_eq!(value("~1"), 16777214.0);
        assert_eq!(value("1 << 3"), 8.0);
        assert_eq!(value("64 >> 2"), 16.0);
    }

    #[test]
    fn bitwise_truncates_to_an_integer() {
        assert_eq!(value("6.9 & 3"), 2.0);
        assert_eq!(value("1 << 2.9"), 4.0);
    }

    #[test]
    fn bitwise_precedence() {
        // `&` binds tighter than `^`, which binds tighter than `|`.
        assert_eq!(value("1 | 2 ^ 3 & 3"), 1.0);
        assert_eq!(value("(1 | 2) ^ 3 & 3"), 0.0);

        // `&&` binds looser than any of them.
        assert_eq!(value("0 && 1 | 2"), 0.0);
        assert_eq!(value("1 && 4 & 4"), 1.0);

        // `&` binds looser than `==`, the way C has it.
        assert_eq!(value("2 & 2 == 2"), 0.0);
        assert_eq!(value("(2 & 2) == 2"), 1.0);

        // Shifts bind tighter than the comparisons and looser than `+`.
        assert_eq!(value("1 << 2 > 3"), 1.0);
        assert_eq!(value("1 << 1 + 1"), 4.0);
    }

    #[test]
    fn shift_count_out_of_range_is_zero() {
        assert_eq!(value("1 << 64"), 0.0);
        assert_eq!(value("1 << -1"), 0.0);
        assert_eq!(value("1 >> 64"), 0.0);
        assert_eq!(value("1 >> -1"), 0.0);
    }

    #[test]
    fn undefined_identifier_is_zero() {
        assert_eq!(value("UNDEFINED_THING"), 0.0);
        assert_eq!(value("UNDEFINED_THING & 2"), 0.0);
        assert_eq!(value("!UNDEFINED_THING"), 1.0);
    }

    #[test]
    fn defined_still_reads_the_context() {
        let (value, complaints) = run("defined(HAS_IT) && !defined(LACKS_IT)", &["HAS_IT"]);
        assert!(complaints.is_empty());
        assert_eq!(value, Some(1.0));
    }

    #[test]
    fn a_string_is_still_a_complaint() {
        let (_, complaints) = run("\"nope\"", &[]);
        assert_eq!(complaints.len(), 1);
    }

    /// `#if FLAGS & 2` with `FLAGS` at 6 used to fail with "trailing tokens" and take the branch.
    #[test]
    fn flag_test_no_longer_leaves_trailing_tokens() {
        let (value, complaints) = run("6 & 2", &[]);
        assert!(complaints.is_empty());
        assert_eq!(value, Some(2.0));

        let (value, complaints) = run("6 & 8", &[]);
        assert!(complaints.is_empty());
        assert_eq!(value, Some(0.0));
    }
}
