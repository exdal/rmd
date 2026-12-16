use base::{
    path::TreePath,
    types::{Identifier, ProcId},
};
use rustc_hash::{FxHashMap, FxHasher};
use std::{
    cmp::Ordering,
    hash::{Hash, Hasher},
    ops::Range,
    sync::Arc,
};

use crate::{external::ExternalFunction, heap::ObjectId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ListId(pub u32);

/// an item of a list and the value it is associated with
pub(crate) type Entry = (GenericValue, Option<GenericValue>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IteratorId(pub u32);

#[derive(Debug, Clone, PartialEq)]
pub struct RangeValue {
    pub start: f32,
    pub end: f32,
    pub step: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModifiedType {
    pub path: TreePath,
    pub overrides: Vec<(Identifier, GenericValue)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcRef {
    pub src: Src,
    pub proc: ProcId,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Src {
    #[default]
    None,
    Object(ObjectId),
    List(ListId),
}

impl Src {
    pub fn value(self) -> GenericValue {
        match self {
            Self::None => GenericValue::Null,
            Self::Object(id) => GenericValue::Object(id),
            Self::List(id) => GenericValue::List(id),
        }
    }

    pub fn object(self) -> Option<ObjectId> {
        match self {
            Self::Object(id) => Some(id),
            _ => None,
        }
    }

    pub fn list(self) -> Option<ListId> {
        match self {
            Self::List(id) => Some(id),
            _ => None,
        }
    }
}

impl From<Option<ObjectId>> for Src {
    fn from(id: Option<ObjectId>) -> Self {
        id.map_or(Self::None, Self::Object)
    }
}

#[derive(Debug, Clone, Default)]
pub enum GenericValue {
    #[default]
    Null,
    Num(f32),
    Text(Arc<str>),
    Resource(Arc<str>),
    Path(Box<TreePath>),
    Proc(ProcRef),
    External(Arc<ExternalFunction>),
    List(ListId),
    Iterator(IteratorId),
    Range(RangeValue),
    ModifiedType(Box<ModifiedType>),
    ArgList(ListId),
    Object(ObjectId),
    World,
    Global,
    Omitted,
}

impl GenericValue {
    pub fn truthy(&self) -> bool {
        match self {
            Self::Null | Self::Omitted => false,
            Self::Num(n) => *n != 0.0,
            Self::Text(s) => !s.is_empty(),
            _ => true,
        }
    }

    pub fn num(&self) -> Option<f32> {
        match self {
            Self::Null => Some(0.0),
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(s) | Self::Resource(s) => Some(s),
            _ => None,
        }
    }

    pub fn object(&self) -> Option<ObjectId> {
        match self {
            Self::Object(id) => Some(*id),
            _ => None,
        }
    }

    pub fn display(&self) -> String {
        match self {
            Self::Null | Self::Omitted => String::new(),
            Self::Num(n) => number_text(*n),
            Self::Text(s) | Self::Resource(s) => s.to_string(),
            Self::Path(p) => p.spelled(),
            Self::List(_) => "/list".into(),
            Self::ArgList(_) => "/list".into(),
            Self::Iterator(_) => "[iterator]".into(),
            Self::Range(range) => format!("{} to {} step {}", range.start, range.end, range.step),
            Self::ModifiedType(value) => value.path.to_string(),
            Self::Object(id) => format!("[object {}]", id.0),
            Self::Proc(p) => format!("[proc {}]", p.proc.0),
            Self::External(function) => format!("[external {}]", function.name),
            Self::World => "world".into(),
            Self::Global => "global".into(),
        }
    }
}

impl From<f32> for GenericValue {
    fn from(n: f32) -> Self {
        Self::Num(n)
    }
}

impl From<bool> for GenericValue {
    fn from(b: bool) -> Self {
        Self::Num(if b { 1.0 } else { 0.0 })
    }
}

impl From<&str> for GenericValue {
    fn from(s: &str) -> Self {
        Self::Text(s.into())
    }
}

impl From<String> for GenericValue {
    fn from(s: String) -> Self {
        Self::Text(s.into())
    }
}

impl PartialEq for GenericValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null)
            | (Self::Omitted, Self::Omitted)
            | (Self::World, Self::World)
            | (Self::Global, Self::Global) => true,
            (Self::Num(a), Self::Num(b)) => a == b,
            (Self::Text(a), Self::Text(b)) | (Self::Resource(a), Self::Resource(b)) => a == b,
            (Self::Path(a), Self::Path(b)) => {
                a.segments == b.segments
                    && a.flags
                        .intersects(base::path::PathFlags::IS_PROC | base::path::PathFlags::IS_VERB)
                        == b.flags
                            .intersects(base::path::PathFlags::IS_PROC | base::path::PathFlags::IS_VERB)
            },
            (Self::List(a), Self::List(b)) => a == b,
            (Self::ArgList(a), Self::ArgList(b)) => a == b,
            (Self::Iterator(a), Self::Iterator(b)) => a == b,
            (Self::Range(a), Self::Range(b)) => a == b,
            (Self::ModifiedType(a), Self::ModifiedType(b)) => a == b,
            (Self::Object(a), Self::Object(b)) => a == b,
            (Self::Proc(a), Self::Proc(b)) => a == b,
            (Self::External(a), Self::External(b)) => a == b,
            _ => false,
        }
    }
}

impl GenericValue {
    pub(crate) fn hash_key(&self) -> u64 {
        let mut hash = FxHasher::default();
        self.hash_into(&mut hash);
        hash.finish()
    }

    pub(crate) fn hash_into(&self, hash: &mut impl Hasher) {
        std::mem::discriminant(self).hash(hash);
        match self {
            Self::Num(n) => (if *n == 0.0 { 0 } else { n.to_bits() }).hash(hash),
            Self::Text(s) | Self::Resource(s) => s.hash(hash),
            Self::Path(p) => {
                p.segments.hash(hash);
                p.flags
                    .intersects(base::path::PathFlags::IS_PROC | base::path::PathFlags::IS_VERB)
                    .hash(hash);
            },
            Self::List(id) => id.hash(hash),
            Self::ArgList(id) => id.hash(hash),
            Self::Iterator(id) => id.hash(hash),
            Self::Range(range) => {
                range.start.to_bits().hash(hash);
                range.end.to_bits().hash(hash);
                range.step.to_bits().hash(hash);
            },
            Self::ModifiedType(value) => {
                value.path.segments.hash(hash);
                for (name, value) in &value.overrides {
                    name.hash(hash);
                    value.hash_into(hash);
                }
            },
            Self::Object(id) => id.hash(hash),
            Self::Proc(p) => {
                p.src.hash(hash);
                p.proc.hash(hash);
            },
            Self::External(function) => {
                function.library.hash(hash);
                function.name.hash(hash);
            },
            _ => {},
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ListKind {
    #[default]
    List,
    Alist,
    /// `D.vars`, whose indexes read and write `D`'s own vars
    Vars(ObjectId),
}

#[derive(Debug, Clone, Default)]
pub struct ListData {
    pub entries: Vec<(GenericValue, Option<GenericValue>)>,
    pub kind: ListKind,
    index: FxHashMap<u64, Vec<usize>>,
}

impl PartialEq for ListData {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.entries == other.entries
    }
}

impl ListData {
    pub fn new(entries: Vec<(GenericValue, Option<GenericValue>)>) -> Self {
        let mut list = Self::default();
        list.replace(entries);
        list
    }

    pub fn alist(entries: Vec<(GenericValue, Option<GenericValue>)>) -> Self {
        let mut list = Self {
            kind: ListKind::Alist,
            ..Self::default()
        };
        list.replace(entries);
        list
    }

    pub fn is_alist(&self) -> bool {
        self.kind == ListKind::Alist
    }

    pub fn replace(&mut self, entries: Vec<(GenericValue, Option<GenericValue>)>) {
        self.index.clear();
        self.entries.clear();
        self.entries.reserve(entries.len());
        for (key, value) in entries {
            self.push(key, value);
        }
    }

    pub fn reindex(&mut self) {
        self.index.clear();
        for (i, (key, _)) in self.entries.iter().enumerate() {
            self.index.entry(key.hash_key()).or_default().push(i);
        }
    }

    /// each argument writes to its own position, so in `list("a" = 1, "a" = 2, "b")` the "b" is out of bounds
    pub fn literal(arguments: impl IntoIterator<Item = (Option<GenericValue>, GenericValue)>) -> Option<Self> {
        let mut list = Self::default();
        for (position, (key, value)) in arguments.into_iter().enumerate() {
            let index = match key {
                None => position,
                Some(GenericValue::Num(number)) => (number as usize).wrapping_sub(1),
                Some(key) => {
                    list.set(key, value);
                    continue;
                },
            };

            if index == list.entries.len() {
                list.push(value, None);
            } else {
                list.set_item(index, value)?;
            }
        }

        Some(list)
    }

    /// an alist holds each key once, so `A += "a"` keeps its value and `A += list("a" = 9)` changes it
    pub fn push(&mut self, key: GenericValue, value: Option<GenericValue>) {
        // `list() + alist(5 = 1)` keeps the 5 without its value
        let value = value.filter(|_| self.is_alist() || !matches!(key, GenericValue::Num(_)));
        let held = self.position(&key);
        if value.is_some() && held.is_some() {
            self.associate(&key, value.clone());
        }

        if self.is_alist() {
            if held.is_none() {
                self.append(key, Some(value.unwrap_or_default()));
            }

            return;
        }

        let value = value.or_else(|| self.entries.get(held?)?.1.clone());
        self.append(key, value);
    }

    fn append(&mut self, key: GenericValue, value: Option<GenericValue>) {
        self.index.entry(key.hash_key()).or_default().push(self.entries.len());
        self.entries.push((key, value));
    }

    /// a value belongs to its key, so every copy of the key has the same one
    pub fn associate(&mut self, key: &GenericValue, value: Option<GenericValue>) {
        for index in self.index.get(&key.hash_key()).into_iter().flatten() {
            if let Some((held, association)) = self.entries.get_mut(*index)
                && held == key
            {
                association.clone_from(&value);
            }
        }
    }

    /// `L[key] = value`
    pub fn set(&mut self, key: GenericValue, value: GenericValue) {
        if self.contains(&key) {
            self.associate(&key, Some(value));
        } else {
            self.push(key, Some(value));
        }
    }

    /// `L[index + 1] = item`
    pub fn set_item(&mut self, index: usize, item: GenericValue) -> Option<()> {
        let value = self.position(&item).and_then(|held| self.entries.get(held)?.1.clone());
        let replaced = std::mem::replace(self.entries.get_mut(index)?, (item, value));
        forget_value(&mut self.entries, &replaced);
        self.reindex();

        Some(())
    }

    pub fn position(&self, key: &GenericValue) -> Option<usize> {
        self.index
            .get(&key.hash_key())?
            .iter()
            .copied()
            .find(|i| self.entries.get(*i).is_some_and(|(k, _)| k == key))
    }

    pub fn get(&self, key: &GenericValue) -> GenericValue {
        self.position(key)
            .and_then(|i| self.entries.get(i))
            .and_then(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    pub fn contains(&self, value: &GenericValue) -> bool {
        self.position(value).is_some()
    }

    /// the entries in the order a loop sees them
    pub fn ordered(&self) -> Vec<Entry> {
        let mut entries = self.entries.clone();
        if self.is_alist() {
            entries.sort_by(|(left, _), (right, _)| alist_order(left, right));
        }

        entries
    }
}

/// an alist goes through null, texts, other keys and then numbers from low to high
fn alist_order(left: &GenericValue, right: &GenericValue) -> Ordering {
    // TODO: move this to somewhere global, I bet this is going to be used somewhere in the future
    let group = |key: &GenericValue| match key {
        GenericValue::Null => 0,
        GenericValue::Text(_) => 1,
        GenericValue::Num(_) => 3,
        _ => 2,
    };

    match (left, right) {
        (GenericValue::Num(left), GenericValue::Num(right)) => left.total_cmp(right),
        _ => group(left).cmp(&group(right)),
    }
}

/// removing one copy of a key takes the value away from the copies that are left
pub(crate) fn forget_value(entries: &mut [Entry], removed: &Entry) {
    if removed.1.is_none() {
        return;
    }

    for (key, value) in entries {
        if *key == removed.0 {
            *value = None;
        }
    }
}

pub(crate) fn remove_range(entries: &mut Vec<Entry>, range: Range<usize>) {
    let removed = entries.drain(range).collect::<Vec<_>>();
    for entry in &removed {
        forget_value(entries, entry);
    }
}

pub(crate) fn remove_last(entries: &mut Vec<Entry>, item: &GenericValue) -> bool {
    let Some(index) = entries.iter().rposition(|(key, _)| key == item) else {
        return false;
    };

    let removed = entries.remove(index);
    forget_value(entries, &removed);

    true
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AppearanceLighting {
    #[default]
    Normal,
    Emissive,
    Blocker,
    OverlayLight,
    OverlayLightSubtract,
}

impl AppearanceLighting {
    pub(crate) const fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Self::Blocker, _) | (_, Self::Blocker) => Self::Blocker,
            (Self::Emissive, _) | (_, Self::Emissive) => Self::Emissive,
            (Self::OverlayLightSubtract, _) | (_, Self::OverlayLightSubtract) => Self::OverlayLightSubtract,
            (Self::OverlayLight, _) | (_, Self::OverlayLight) => Self::OverlayLight,
            _ => Self::Normal,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppearanceDelta {
    pub vars: Vec<(Identifier, base::types::Value)>,
    pub overlays: Vec<AppearanceDelta>,
    pub underlays: Vec<AppearanceDelta>,
    pub lighting: AppearanceLighting,
}

impl From<i32> for GenericValue {
    fn from(n: i32) -> Self {
        Self::Num(n as f32)
    }
}

impl From<usize> for GenericValue {
    fn from(n: usize) -> Self {
        Self::Num(n as f32)
    }
}

pub(crate) const MAX_EXACT_INTEGER: f32 = 16_777_216.0;

// no `f32` has more significant digits than this
const MAX_SIGNIFICANT_DIGITS: usize = 112;

pub fn number_text(n: f32) -> String {
    if n.trunc() == n && n.abs() <= MAX_EXACT_INTEGER {
        return (n as i64).to_string();
    }

    significant_text(n, 6)
}

/// Like C's `%g`, which is what `num2text()` gives without a radix
pub fn significant_text(n: f32, digits: usize) -> String {
    if n.is_nan() {
        return if n.is_sign_negative() { "-nan" } else { "nan" }.into();
    }

    if n.is_infinite() {
        return if n < 0.0 { "-inf" } else { "inf" }.into();
    }

    let digits = digits.clamp(1, MAX_SIGNIFICANT_DIGITS);
    let value = f64::from(n);
    let scientific = format!("{value:.*e}", digits - 1);
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent = exponent.parse::<i32>().unwrap_or(0);
    if (-4..digits as i32).contains(&exponent) {
        let fixed = format!("{value:.*}", (digits as i32 - 1 - exponent) as usize);

        return strip_zeros(&fixed).into();
    }

    let sign = if exponent < 0 { '-' } else { '+' };

    format!("{}e{sign}{:02}", strip_zeros(mantissa), exponent.abs())
}

/// The whole part of `n` in another radix, padded with zeros up to `digits`
pub fn radix_text(n: f32, digits: usize, radix: u32) -> String {
    // nan ends up as the largest value too
    let mut rest = if n.abs() < u32::MAX as f32 {
        n.abs() as u32
    } else {
        u32::MAX
    };
    // a zero without padding is only written out in these two
    let digits = digits.clamp(usize::from(matches!(radix, 10 | 16)), 32);
    let mut text = Vec::new();
    while rest > 0 || text.len() < digits {
        text.extend(char::from_digit(rest % radix, radix));
        rest /= radix;
    }

    if n < 0.0 {
        text.push('-');
    }

    text.iter().rev().collect()
}

fn strip_zeros(text: &str) -> &str {
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        text
    }
}

#[cfg(test)]
mod number_text_tests {
    use super::number_text;

    #[test]
    fn whole_numbers_print_as_integers_up_to_two_to_the_24th() {
        assert_eq!(number_text(0.0), "0");
        assert_eq!(number_text(-0.0), "0");
        assert_eq!(number_text(-3.0), "-3");
        assert_eq!(number_text(16_777_216.0), "16777216");
        assert_eq!(number_text(16_777_217.0), "16777216");
        assert_eq!(number_text(1e7), "10000000");
    }

    #[test]
    fn everything_else_follows_printf_six_significant_digits() {
        let cases = [
            (0.1, "0.1"),
            (1.0 / 3.0, "0.333333"),
            (123_456.7, "123457"),
            (-2.25, "-2.25"),
            (0.0001, "0.0001"),
            (1e-5, "1e-05"),
            (1e-7, "1e-07"),
            (1e8, "1e+08"),
            (-1e8, "-1e+08"),
            (2_147_483_647.0, "2.14748e+09"),
            (1e10, "1e+10"),
            (1e30, "1e+30"),
            (3.4e38, "3.4e+38"),
            (999_999.5, "1e+06"),
        ];
        for (number, text) in cases {
            assert_eq!(number_text(number), text, "{number:e}");
        }
    }

    #[test]
    fn non_finite_numbers_print_like_c() {
        assert_eq!(number_text(f32::INFINITY), "inf");
        assert_eq!(number_text(f32::NEG_INFINITY), "-inf");
        assert_eq!(number_text(f32::NAN), "nan");
        assert_eq!(number_text(-f32::NAN), "-nan");
    }

    #[test]
    fn the_text_parses_back() {
        for text in ["1e+08", "1e-05", "2.14748e+09"] {
            assert!(text.parse::<f32>().is_ok(), "{text}");
        }
    }
}
