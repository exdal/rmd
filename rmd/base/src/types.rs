pub use crate::interner::Symbol as Identifier;
use std::{
    hash::{Hash, Hasher},
    mem,
};

use crate::path::TreePath;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProcId(pub u32);

impl ProcId {
    pub const INVALID: Self = Self(u32::MAX);

    pub const fn is_valid(self) -> bool {
        self.0 != u32::MAX
    }

    pub const fn is_invalid(self) -> bool {
        self.0 == u32::MAX
    }
}

impl std::fmt::Display for ProcId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.is_valid() {
            true => write!(f, "%{}", self.0),
            false => f.write_str("%-"),
        }
    }
}

impl std::fmt::Debug for ProcId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// this points to an IR arena in Module
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IrNodeId(pub u32);

impl IrNodeId {
    pub const INVALID: Self = Self(u32::MAX);

    pub const fn is_valid(self) -> bool {
        self.0 != u32::MAX
    }

    pub const fn is_invalid(self) -> bool {
        self.0 == u32::MAX
    }
}

impl std::fmt::Display for IrNodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.is_valid() {
            true => write!(f, "%{}", self.0),
            false => f.write_str("%-"),
        }
    }
}

impl std::fmt::Debug for IrNodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// Declaration modifiers on a `var/`.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct VarModifiers {
    pub is_const: bool,
    pub is_final: bool,
    pub is_global: bool,
    pub is_static: bool,
    pub is_tmp: bool,
}

impl VarModifiers {
    /// `var/static` and `var/global` are the same thing (IN OUR COMPILER for the nerds out here)
    pub fn is_shared(&self) -> bool {
        self.is_static || self.is_global
    }
}

/// A constant-folded DM value.
///
/// The editor only ever needs the constant subset - `icon`, `icon_state`, `dir`, `pixel_x`, `name`
/// and friends are all literals in practice, and anything that isn't gets rendered as a placeholder.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    /// BYOND numbers are 32 bit floats, not doubles. Keep the precision loss visible.
    Num(f32),
    Text(String),
    /// `'icons/obj/items.dmi'`
    Resource(String),
    Path(TreePath),
    List(Vec<ListEntry>),
    /// The initializer exists but isn't a compile time constant.
    Unevaluated,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListEntry {
    pub key: Value,
    pub value: Option<Value>,
}

impl Hash for Value {
    fn hash<H: Hasher>(&self, state: &mut H) {
        mem::discriminant(self).hash(state);
        match self {
            Value::Null | Value::Unevaluated => {},
            // `0.0 == -0.0`
            Value::Num(v) => (if *v == 0.0 { 0 } else { v.to_bits() }).hash(state),
            Value::Text(s) | Value::Resource(s) => s.hash(state),
            Value::Path(p) => p.hash(state),
            Value::List(entries) => entries.hash(state),
        }
    }
}

impl Hash for ListEntry {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
        self.value.hash(state);
    }
}

impl Value {
    /// `list("a" = new /obj)` folds to a list that still holds an unevaluated entry
    pub fn is_constant(&self) -> bool {
        match self {
            Value::Unevaluated => false,
            Value::List(entries) => entries
                .iter()
                .all(|entry| entry.key.is_constant() && entry.value.as_ref().is_none_or(Value::is_constant)),
            _ => true,
        }
    }

    pub fn as_num(&self) -> Option<f32> {
        match self {
            Value::Num(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(s) | Value::Resource(s) => Some(s),
            _ => None,
        }
    }

    /// DM truthiness: `null`, `0` and `""` are false, everything else is true.
    pub fn is_truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Num(v) => *v != 0.0,
            Value::Text(s) => !s.is_empty(),
            _ => true,
        }
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Null => write!(f, "null"),
            Value::Num(v) => write!(f, "{v}"),
            Value::Text(s) => write!(f, "\"{s}\""),
            Value::Resource(s) => write!(f, "'{s}'"),
            Value::Path(p) => write!(f, "{p}"),
            Value::List(_) => write!(f, "list(...)"),
            Value::Unevaluated => write!(f, "<runtime>"),
        }
    }
}

pub const TEXT_MACRO: char = '\u{FFFD}';
pub const PROPER_MACRO: char = '\u{15}';
pub const IMPROPER_MACRO: char = '\u{16}';

pub fn strip_text_macros(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        // a lone U+FFFD is a raw invalid byte, which output keeps
        let is_macro = ch == TEXT_MACRO
            && chars
                .peek()
                .is_some_and(|code| TEXT_MACROS.iter().any(|(_, macro_code)| macro_code == code));
        if is_macro {
            chars.next();
        } else {
            out.push(ch);
        }
    }

    out
}

const TEXT_MACROS: [(&str, char); 2] = [("improper", IMPROPER_MACRO), ("proper", PROPER_MACRO)];

pub fn encode_text_macros(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let name = (ch == TEXT_MACRO)
            .then(|| {
                chars
                    .peek()
                    .and_then(|code| TEXT_MACROS.iter().find(|(_, macro_code)| macro_code == code))
            })
            .flatten();
        match name {
            Some((name, _)) => {
                chars.next();
                out.push('\\');
                out.push_str(name);
                out.push(' ');
            },
            None => out.push(ch),
        }
    }

    out
}

pub fn encode_string(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' | '"' => {
                escaped.push('\\');
                escaped.push(ch);
            },
            '\n' => escaped.push_str(r"\n"),
            '\t' => escaped.push_str(r"\t"),
            '\r' => escaped.push_str(r"\r"),
            _ => escaped.push(ch),
        }
    }

    encode_text_macros(&escaped)
}

fn text_macro(rest: &str) -> Option<(char, usize)> {
    TEXT_MACROS.into_iter().find_map(|(name, code)| {
        let after = rest.strip_prefix(name)?;
        if after.starts_with(|ch: char| ch.is_alphanumeric() || ch == '_') {
            return None;
        }

        Some((code, name.len() + usize::from(after.starts_with(' '))))
    })
}

pub fn decode_string(source: &str) -> String {
    let mut out = String::new();
    let mut chars = source.chars();

    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);

            continue;
        }

        if let Some((code, length)) = text_macro(chars.as_str()) {
            out.push(TEXT_MACRO);
            out.push(code);
            chars = chars.as_str()[length..].chars();

            continue;
        }

        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(ch @ ('\\' | '"' | '[' | ']' | '\'')) => out.push(ch),
            Some(ch) => {
                out.push('\\');
                out.push(ch);
            },
            None => out.push('\\'),
        }
    }

    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcKind {
    Proc,
    Verb,
    Override,
    /// `operator+`, `operator[]`, ...
    Operator,
}

#[derive(Debug, Clone)]
pub struct ProcParam<E> {
    pub spec: VarSpec<E>,
    pub default: Option<E>,
    /// `in list(...)`
    pub in_list: Option<E>,
}

#[derive(Default, Debug, Clone)]
pub struct TypeSpec {
    pub flags: InputType,
    pub path: Option<TreePath>,
}

#[derive(Debug, Clone)]
pub struct VarSpec<E> {
    pub name: Identifier,
    pub var_type: Option<TreePath>,
    pub modifiers: VarModifiers,
    /// `var/items[5][]`
    pub dimensions: Vec<Option<E>>,
    /// `as text|null` or `as /mob/player`
    pub as_type: Option<TypeSpec>,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputType(pub u32);

impl InputType {
    pub const ANYTHING: Self = Self(1 << 5);
    pub const AREA: Self = Self(1 << 13);
    pub const COLOR: Self = Self(1 << 7);
    pub const COMMAND_TEXT: Self = Self(1 << 8);
    pub const FILE: Self = Self(1 << 3);
    pub const ICON: Self = Self(1 << 6);
    pub const KEY: Self = Self(1 << 4);
    pub const MESSAGE: Self = Self(1 << 9);
    pub const MOB: Self = Self(1 << 1);
    pub const NONE: Self = Self(0);
    pub const NULL: Self = Self(1 << 10);
    pub const NUM: Self = Self(1 << 0);
    pub const OBJ: Self = Self(1 << 2);
    pub const PASSWORD: Self = Self(1 << 14);
    pub const PATH: Self = Self(1 << 16);
    pub const SOUND: Self = Self(1 << 15);
    pub const TEXT: Self = Self(1 << 11);
    pub const TURF: Self = Self(1 << 12);

    pub fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub fn from_word(word: &str) -> Option<Self> {
        Some(match word {
            "anything" => Self::ANYTHING,
            "area" => Self::AREA,
            "color" => Self::COLOR,
            "command_text" => Self::COMMAND_TEXT,
            "file" => Self::FILE,
            "icon" => Self::ICON,
            "key" => Self::KEY,
            "message" => Self::MESSAGE,
            "mob" => Self::MOB,
            "null" => Self::NULL,
            "num" => Self::NUM,
            "obj" => Self::OBJ,
            "password" => Self::PASSWORD,
            "path" => Self::PATH,
            "sound" => Self::SOUND,
            "text" => Self::TEXT,
            "turf" => Self::TURF,
            _ => return None,
        })
    }
}

impl std::ops::BitOr for InputType {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for InputType {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}
#[cfg(test)]
mod tests {
    use std::hash::{BuildHasher, RandomState};

    use super::{
        InputType, IrNodeId, ListEntry, ProcId, Value, decode_string, encode_string, encode_text_macros,
        strip_text_macros,
    };

    /// The disassembly form comes off `Display`, so `Debug` on a container prints it too.
    #[test]
    fn ids_print_as_their_disassembly_form() {
        assert_eq!(format!("{}", IrNodeId(3)), "%3");
        assert_eq!(format!("{:?}", IrNodeId(3)), "%3");
        assert_eq!(format!("{:?}", Some(IrNodeId(3))), "Some(%3)");
        assert_eq!(format!("{:?}", vec![ProcId(0), ProcId(1)]), "[%0, %1]");
    }

    #[test]
    fn an_invalid_id_is_distinguishable_and_prints_as_a_hole() {
        assert!(!IrNodeId::INVALID.is_valid());
        assert!(IrNodeId::INVALID.is_invalid());
        assert!(IrNodeId(0).is_valid());
        assert_eq!(format!("{}", IrNodeId::INVALID), "%-");
        assert_eq!(format!("{}", ProcId::INVALID), "%-");
    }

    #[test]
    fn equal_values_hash_the_same() {
        let hasher = RandomState::new();
        let list = |zero: f32| {
            Value::List(vec![ListEntry {
                key: Value::Text("a".into()),
                value: Some(Value::Num(zero)),
            }])
        };

        assert_eq!(Value::Num(0.0), Value::Num(-0.0));
        assert_eq!(hasher.hash_one(Value::Num(0.0)), hasher.hash_one(Value::Num(-0.0)));
        assert_eq!(hasher.hash_one(list(0.0)), hasher.hash_one(list(-0.0)));
        assert_ne!(
            hasher.hash_one(Value::Text("a".into())),
            hasher.hash_one(Value::Resource("a".into()))
        );
    }

    #[test]
    fn input_type_flags_combine_and_parse() {
        let flags = InputType::from_word("mob").expect("mob") | InputType::from_word("null").expect("null");

        assert!(flags.contains(InputType::MOB));
        assert!(flags.contains(InputType::NULL));
        assert!(!flags.contains(InputType::TURF));
        assert_eq!(InputType::from_word("nonsense"), None);
    }

    #[test]
    fn decodes_the_escapes_dm_defines() {
        assert_eq!(decode_string(r"a\nb"), "a\nb");
        assert_eq!(decode_string(r"a\tb"), "a\tb");
        assert_eq!(decode_string(r"a\rb"), "a\rb");
        assert_eq!(decode_string(r"a\\b"), r"a\b");
        assert_eq!(decode_string(r#"a\"b"#), "a\"b");
        assert_eq!(decode_string(r"a\'b"), "a'b");
    }

    /// `"\[x]"` is how DM writes a literal bracket where interpolation would otherwise start.
    #[test]
    fn decodes_escaped_interpolation_brackets() {
        assert_eq!(decode_string(r"\[x\]"), "[x]");
    }

    #[test]
    fn leaves_undefined_escapes_as_written() {
        assert_eq!(decode_string(r"a\qb"), r"a\qb");
        assert_eq!(decode_string(r"100\%"), r"100\%");
    }

    #[test]
    fn text_macros_become_a_marker_pair_and_eat_one_space() {
        assert_eq!(decode_string(r"\improper Widget"), "\u{FFFD}\u{16}Widget");
        assert_eq!(decode_string(r"\proper widget"), "\u{FFFD}\u{15}widget");
        assert_eq!(decode_string(r"\proper[x]"), "\u{FFFD}\u{15}[x]");
        assert_eq!(decode_string(r"\properly"), r"\properly");
        assert_eq!(decode_string(r"\improper"), "\u{FFFD}\u{16}");
        assert_eq!(strip_text_macros("a\u{FFFD}\u{16}b"), "ab");
        assert_eq!(strip_text_macros("\u{FFFD}ay1"), "\u{FFFD}ay1");
    }

    #[test]
    fn encoding_restores_the_source_spelling() {
        for source in [r"\improper Foo", r"\proper foo", "plain", r"a \improper b \proper c"] {
            assert_eq!(encode_text_macros(&decode_string(source)), source);
        }

        assert_eq!(encode_text_macros("a\u{FFFD}\u{17}b"), "a\u{FFFD}\u{17}b");
        assert_eq!(encode_text_macros("\u{FFFD}"), "\u{FFFD}");
    }

    #[test]
    fn encode_string_inverts_decode_string() {
        for source in [
            r#"\improper \"Bob\" the \\ builder"#,
            r"tab\there",
            r"\x stays",
            r"ends\\",
        ] {
            let decoded = decode_string(source);

            assert_eq!(decode_string(&encode_string(&decoded)), decoded, "{source}");
        }

        assert_eq!(
            encode_string(&decode_string(r#"\improper \"Bob\""#)),
            r#"\improper \"Bob\""#
        );
    }

    /// A string ending mid-escape must not drop the backslash or panic.
    #[test]
    fn a_trailing_backslash_survives() {
        assert_eq!(decode_string(r"ab\"), r"ab\");
        assert_eq!(decode_string(r"\"), r"\");
    }

    #[test]
    fn passes_through_text_with_no_escapes() {
        assert_eq!(decode_string(""), "");
        assert_eq!(decode_string("icon_state"), "icon_state");
    }
}
