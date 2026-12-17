use base::{
    location::{LineTable, Location, SourceLine},
    number,
    path::TreePath,
    types::{Identifier, VarModifiers},
};

pub use lexer::token::ContextMacro;

use crate::parser::{ParseResult, Parser};

pub mod constant;
pub mod error;
pub mod intrinsic;
pub mod parser;
pub mod precedence;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ExpressionId(u32);

impl ExpressionId {
    pub const ROOT: Self = Self(0);

    pub fn new(index: usize) -> Option<Self> {
        u32::try_from(index).ok().map(Self)
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }
}

pub struct AST {
    pub declarations: Vec<Declaration>,
    pub expressions: Vec<Expression>,
    pub expression_lines: LineTable<ExpressionId>,
}

impl AST {
    pub fn new(declarations: Vec<Declaration>, expressions: Vec<Expression>) -> Self {
        Self {
            declarations,
            expressions,
            expression_lines: LineTable::default(),
        }
    }

    pub fn get_expr(&self, expr_id: ExpressionId) -> Option<&Expression> {
        self.expressions.get(expr_id.index())
    }

    pub fn expression_line_near(&self, expr_id: ExpressionId, hint: &mut usize) -> Option<SourceLine> {
        self.expression_lines.get_near(expr_id, hint)
    }
}

#[derive(Debug, Clone)]
pub enum Declaration {
    Type {
        path: TreePath,
        body: Vec<Declaration>,
        location: Location,
    },

    Var {
        path: TreePath,
        var_type: Option<TreePath>,
        modifiers: VarModifiers,
        dimensions: Vec<Option<ExpressionId>>,
        as_type: Option<TypeSpec>,
        in_list: Option<ExpressionId>,
        initializer: Option<ExpressionId>,
        location: Location,
    },

    Proc {
        path: TreePath,
        kind: ProcKind,
        params: Vec<ProcParam>,
        variadic: bool,
        return_type: Option<TypeSpec>,
        body: Option<Vec<Statement>>,
        location: Location,
    },

    /// `icon_state = "sword"`
    Override {
        name: Identifier,
        value: ExpressionId,
        location: Location,
    },
}

pub use base::types::{InputType, ProcKind, TypeSpec};

pub type VarSpec = base::types::VarSpec<ExpressionId>;
pub type ProcParam = base::types::ProcParam<ExpressionId>;

#[derive(Debug, Clone)]
pub enum Statement {
    Empty,

    Expression(ExpressionId),

    /// `A << B`
    Output {
        target: ExpressionId,
        value: ExpressionId,
    },

    /// `A >> B`
    Input {
        source: ExpressionId,
        destination: ExpressionId,
    },

    Var {
        spec: VarSpec,
        initializer: Option<ExpressionId>,
        in_list: Option<ExpressionId>,
    },

    Return(Option<ExpressionId>),

    If {
        branches: Vec<(ExpressionId, Vec<Statement>)>,
        else_branch: Option<Vec<Statement>>,
    },

    While {
        condition: ExpressionId,
        body: Vec<Statement>,
    },

    DoWhile {
        body: Vec<Statement>,
        condition: ExpressionId,
    },

    For(Box<ForLoop>),

    Switch {
        value: ExpressionId,
        cases: Vec<SwitchCase>,
        default: Option<Vec<Statement>>,
    },

    /// `spawn(5)`
    Spawn {
        delay: Option<ExpressionId>,
        body: Vec<Statement>,
    },

    TryCatch {
        try_body: Vec<Statement>,
        catch_param: Option<VarSpec>,
        catch_body: Vec<Statement>,
    },

    Throw(ExpressionId),
    Del(ExpressionId),

    /// `set waitfor = FALSE`, `set name = "..."`, `set src in view(1)`
    Setting {
        name: Identifier,
        mode: SettingMode,
        value: ExpressionId,
    },

    Break(Option<Identifier>),
    Continue(Option<Identifier>),
    Goto(Identifier),
    Label {
        name: Identifier,
        body: Vec<Statement>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingMode {
    /// `set x = y`
    Assign,
    /// `set x in y`
    In,
}

#[derive(Debug, Clone)]
pub enum ForLoop {
    /// `for(var/i = 0, i < 10, i++)`
    Standard {
        init: Option<Box<Statement>>,
        condition: Option<ExpressionId>,
        step: Option<Box<Statement>>,
        body: Vec<Statement>,
    },

    /// `for(var/mob/M in world)`
    List {
        key: Option<LoopBinding>,
        value: LoopBinding,
        /// `for(var/client/C)`
        list: Option<ExpressionId>,
        body: Vec<Statement>,
    },

    /// `for(var/i = 1 to 10 step 2)`
    Range {
        variable: LoopBinding,
        start: ExpressionId,
        end: ExpressionId,
        step: Option<ExpressionId>,
        body: Vec<Statement>,
    },
}

#[derive(Debug, Clone)]
pub enum LoopBinding {
    /// `for(var/mob/M in world)`
    Declare(VarSpec),
    /// `for(M in world)`, `for(. in L)`, `for(holder.entry in L)`
    Assign {
        target: ExpressionId,
        as_type: Option<TypeSpec>,
    },
}

#[derive(Debug, Clone)]
pub struct SwitchCase {
    pub values: Vec<SwitchValue>,
    pub body: Vec<Statement>,
}

#[derive(Debug, Clone)]
pub enum SwitchValue {
    Value(ExpressionId),
    /// `if(1 to 5)`
    Range(ExpressionId, ExpressionId),
}

#[derive(Debug, Clone)]
pub enum Expression {
    Literal(Literal),
    Identifier(Identifier),
    /// `/obj/item/sword`
    Path(TreePath),
    /// `src`, `usr`, `world`, `global`, `args`
    Builtin(Builtin),

    /// `__TYPE__`, `__IMPLIED_TYPE__`, `__PROC__`
    ContextMacro(ContextMacro),

    /// `f((a = 1))`
    Grouped(ExpressionId),

    /// `"you have [n] credits"`
    InterpString {
        chunks: Vec<String>,
        /// "a[]b"`, `"a[/* c */]b"`
        /// dude what the fuck
        expressions: Vec<Option<ExpressionId>>,
    },

    Unary {
        op: UnaryOp,
        operand: ExpressionId,
    },

    Binary {
        op: BinaryOp,
        lhs_expr: ExpressionId,
        rhs_expr: ExpressionId,
    },

    /// `value in start to end step step`
    InRange {
        value: ExpressionId,
        start: ExpressionId,
        end: ExpressionId,
        step: Option<ExpressionId>,
    },

    /// `1 to 10 step 2`
    Range {
        start: ExpressionId,
        end: ExpressionId,
        step: Option<ExpressionId>,
    },

    Assign {
        kind: AssignmentKind,
        lhs_expr: ExpressionId,
        rhs_expr: ExpressionId,
    },

    Ternary {
        condition: ExpressionId,
        true_expr: ExpressionId,
        false_expr: ExpressionId,
    },

    /// `a.b`, `a:b`, `a?.b`
    Field {
        object: ExpressionId,
        name: Identifier,
        access: AccessKind,
    },

    /// `a[i]`, `a?[i]`
    Index {
        object: ExpressionId,
        index: ExpressionId,
        conditional: bool,
    },

    Call {
        callee: ExpressionId,
        args: Vec<Argument>,
    },

    /// `new /obj/item(loc)`, `new(loc)`
    New {
        type_expr: Option<ExpressionId>,
        args: Vec<Argument>,
    },

    /// `/obj/item { name = "custom" }`
    ModifiedType {
        path: TreePath,
        overrides: Vec<(Identifier, ExpressionId)>,
    },

    /// `list(1, 2, "a" = 3)`
    List(Vec<Argument>),

    Pick(Vec<PickValue>),

    /// `input(usr, "pick") as text`
    Input {
        args: Vec<Argument>,
        input_type: InputType,
        in_list: Option<ExpressionId>,
    },
}

impl Expression {
    pub fn for_each_child(&self, mut visit: impl FnMut(ExpressionId)) {
        fn arguments(args: &[Argument], visit: &mut impl FnMut(ExpressionId)) {
            for argument in args {
                argument.key.into_iter().chain(argument.value).for_each(&mut *visit);
            }
        }

        match self {
            Self::Literal(_) | Self::Identifier(_) | Self::Path(_) | Self::Builtin(_) | Self::ContextMacro(_) => {},
            Self::Grouped(inner) => visit(*inner),
            Self::InterpString { expressions, .. } => expressions.iter().flatten().copied().for_each(visit),
            Self::Unary { operand, .. } => visit(*operand),
            Self::Binary { lhs_expr, rhs_expr, .. } | Self::Assign { lhs_expr, rhs_expr, .. } => {
                visit(*lhs_expr);
                visit(*rhs_expr);
            },
            Self::InRange {
                value,
                start,
                end,
                step,
            } => [*value, *start, *end].into_iter().chain(*step).for_each(visit),
            Self::Range { start, end, step } => [*start, *end].into_iter().chain(*step).for_each(visit),
            Self::Ternary {
                condition,
                true_expr,
                false_expr,
            } => [*condition, *true_expr, *false_expr].into_iter().for_each(visit),
            Self::Field { object, .. } => visit(*object),
            Self::Index { object, index, .. } => {
                visit(*object);
                visit(*index);
            },
            Self::Call { callee, args } => {
                visit(*callee);
                arguments(args, &mut visit);
            },
            Self::New { type_expr, args } => {
                type_expr.iter().copied().for_each(&mut visit);
                arguments(args, &mut visit);
            },
            Self::ModifiedType { overrides, .. } => overrides.iter().map(|(_, value)| *value).for_each(visit),
            Self::List(args) => arguments(args, &mut visit),
            Self::Pick(values) => {
                for pick in values {
                    pick.weight.iter().copied().for_each(&mut visit);
                    visit(pick.value);
                }
            },
            Self::Input { args, in_list, .. } => {
                arguments(args, &mut visit);
                in_list.iter().copied().for_each(visit);
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct Argument {
    pub key: Option<ExpressionId>,
    pub value: Option<ExpressionId>,
}

#[derive(Debug, Clone)]
pub struct PickValue {
    /// `pick(10; "rare", "common")`
    pub weight: Option<ExpressionId>,
    pub value: ExpressionId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessKind {
    /// `.`
    Dot,
    /// `:`
    Colon,
    /// `?.`
    SafeDot,
    /// `?:`
    SafeColon,
    /// `::`
    Scope,
}

impl AccessKind {
    pub fn is_safe(self) -> bool {
        matches!(self, Self::SafeDot | Self::SafeColon)
    }

    /// The same access on something that can't be null
    pub fn unchecked(self) -> Self {
        match self {
            Self::SafeDot => Self::Dot,
            Self::SafeColon => Self::Colon,
            Self::Dot | Self::Colon | Self::Scope => self,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Src,
    Usr,
    World,
    Global,
    Args,
    Callee,
    Caller,
    ThisProc,
    SuperProc,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    Null,
    Bool(bool),
    Num(f32),
    String(String),
    Resource(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    BitNot,
    PreIncrement,
    PreDecrement,
    PostIncrement,
    PostDecrement,
    Reference,
    Dereference,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignmentKind {
    Assign,
    CompoundAdd,
    CompoundSub,
    CompoundMul,
    CompoundDiv,
    CompoundMod,
    CompoundFloatMod,
    CompoundPow,
    CompoundAnd,
    CompoundOr,
    CompoundXor,
    CompoundShl,
    CompoundShr,
    LogicalAndSet,
    LogicalOrSet,
    AssignInto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    FloatMod,
    Pow,

    BitAnd,
    BitXor,
    BitOr,

    CompGreater,
    CompLess,
    CompEq,
    CompNotEq,
    CompGreaterEq,
    CompLessEq,
    CompEquiv,
    CompNotEquiv,
    CompThreeWay,

    LogicalAnd,
    LogicalOr,

    ShiftLeft,
    ShiftRight,

    In,
}

fn integer(value: f32) -> u32 {
    const LIMIT: f32 = 2_147_483_648.0;

    if value > LIMIT {
        i32::MAX as u32
    } else if value < -LIMIT {
        -i32::MAX as u32
    } else if value.is_nan() {
        i32::MIN as u32
    } else {
        value as i64 as u32
    }
}

/// `x >>= n` also shifts in the bits that `x >> n` drops first
pub fn shift_right_in_place(value: f32, count: f32) -> f32 {
    (integer(value).wrapping_shr(count as u32) & number::BIT_MASK) as f32
}

pub fn fold_number(op: BinaryOp, lhs: f32, rhs: f32) -> Option<f32> {
    use BinaryOp::*;

    if matches!(op, Div | FloatMod) && rhs == 0.0 {
        return None;
    }

    let boolean = |value: bool| if value { 1.0 } else { 0.0 };
    let float = |result: f32| number::f32(result, &[lhs, rhs]);
    let bits = |value: u32| (value & number::BIT_MASK) as f32;

    Some(match op {
        Add => float(lhs + rhs),
        Sub => float(lhs - rhs),
        Mul => float(lhs * rhs),
        Div => float(lhs / rhs),
        Mod => (integer(lhs) as i32).checked_rem(integer(rhs) as i32)? as f32,
        FloatMod => float(lhs % rhs),
        Pow => float(lhs.powf(rhs)),
        BitAnd => bits(integer(lhs) & integer(rhs)),
        BitOr => bits(integer(lhs) | integer(rhs)),
        BitXor => bits(integer(lhs) ^ integer(rhs)),
        ShiftLeft => bits(integer(lhs).wrapping_shl(rhs as u32)),
        ShiftRight => bits((integer(lhs) & number::BIT_MASK).wrapping_shr(rhs as u32)),
        CompLess => boolean(lhs < rhs),
        CompLessEq => boolean(lhs <= rhs),
        CompGreater => boolean(lhs > rhs),
        CompGreaterEq => boolean(lhs >= rhs),
        CompThreeWay => {
            if lhs < rhs {
                -1.0
            } else if lhs > rhs {
                1.0
            } else {
                0.0
            }
        },
        CompEq | CompNotEq | CompEquiv | CompNotEquiv | LogicalAnd | LogicalOr | In => return None,
    })
}

pub fn fold_unary_number(op: UnaryOp, value: f32) -> Option<f32> {
    match op {
        UnaryOp::Neg => Some(-value),
        UnaryOp::BitNot => Some((!integer(value) & number::BIT_MASK) as f32),
        UnaryOp::PreIncrement | UnaryOp::PostIncrement => fold_number(BinaryOp::Add, value, 1.0),
        UnaryOp::PreDecrement | UnaryOp::PostDecrement => fold_number(BinaryOp::Sub, value, 1.0),
        UnaryOp::Not | UnaryOp::Reference | UnaryOp::Dereference => None,
    }
}

pub fn parse(tokens: &[(lexer::token::Token<'_>, Location)]) -> ParseResult<AST> {
    let mut parser = Parser::new(tokens);

    parser.parse()
}

#[cfg(test)]
mod tests {
    use super::{BinaryOp, UnaryOp, fold_number, fold_unary_number, shift_right_in_place};

    #[test]
    fn folds_arithmetic() {
        assert_eq!(fold_number(BinaryOp::Add, 1.0, 2.0), Some(3.0));
        assert_eq!(fold_number(BinaryOp::Sub, 1.0, 2.0), Some(-1.0));
        assert_eq!(fold_number(BinaryOp::Mul, 3.0, 2.0), Some(6.0));
        assert_eq!(fold_number(BinaryOp::Div, 1.0, 4.0), Some(0.25));
        assert_eq!(fold_number(BinaryOp::Pow, 2.0, 3.0), Some(8.0));
    }

    #[test]
    fn mod_truncates_and_float_mod_does_not() {
        assert_eq!(fold_number(BinaryOp::Mod, 7.9, 3.9), Some(1.0));
        assert_eq!(fold_number(BinaryOp::FloatMod, 7.5, 2.0), Some(1.5));
        assert_eq!(fold_number(BinaryOp::Mod, 1e12, 1000.0), Some(647.0));
    }

    #[test]
    fn declines_division_by_zero() {
        assert_eq!(fold_number(BinaryOp::Div, 1.0, 0.0), None);
        assert_eq!(fold_number(BinaryOp::FloatMod, 1.0, 0.0), None);
        assert_eq!(fold_number(BinaryOp::Mod, 1.0, 0.0), None);
        assert_eq!(fold_number(BinaryOp::Mod, 1.0, 0.5), None);
    }

    #[test]
    fn bitwise_ops_use_24_bits() {
        assert_eq!(fold_number(BinaryOp::BitAnd, 12.0, 10.0), Some(8.0));
        assert_eq!(fold_number(BinaryOp::BitOr, 12.0, 10.0), Some(14.0));
        assert_eq!(fold_number(BinaryOp::BitXor, 12.0, 10.0), Some(6.0));
        assert_eq!(fold_number(BinaryOp::BitAnd, -1.0, 7.0), Some(7.0));
        assert_eq!(fold_number(BinaryOp::BitOr, -5.7, 8.0), Some(16_777_211.0));
        assert_eq!(fold_number(BinaryOp::BitOr, 16_777_220.0, 8.0), Some(12.0));
        assert_eq!(fold_number(BinaryOp::BitXor, 2_147_483_648.0, 3.0), Some(3.0));
        assert_eq!(fold_number(BinaryOp::BitXor, f32::INFINITY, 3.0), Some(16_777_212.0));
        assert_eq!(fold_number(BinaryOp::BitOr, f32::NEG_INFINITY, 8.0), Some(9.0));
    }

    #[test]
    fn shifts_wrap_the_count_at_32() {
        assert_eq!(fold_number(BinaryOp::ShiftLeft, 1.0, 4.0), Some(16.0));
        assert_eq!(fold_number(BinaryOp::ShiftLeft, 1.0, 24.0), Some(0.0));
        assert_eq!(fold_number(BinaryOp::ShiftLeft, 1.0, 33.0), Some(2.0));
        assert_eq!(fold_number(BinaryOp::ShiftLeft, -1.0, 1.0), Some(16_777_214.0));
        assert_eq!(fold_number(BinaryOp::ShiftLeft, 5.0, -1.0), Some(5.0));
        assert_eq!(fold_number(BinaryOp::ShiftRight, 256.0, 4.0), Some(16.0));
        assert_eq!(fold_number(BinaryOp::ShiftRight, 256.0, 32.0), Some(256.0));
        assert_eq!(fold_number(BinaryOp::ShiftRight, -1.0, 1.0), Some(8_388_607.0));
        assert_eq!(shift_right_in_place(-1.0, 3.0), 16_777_215.0);
        assert_eq!(shift_right_in_place(16_777_216.0, 3.0), 2_097_152.0);
    }

    #[test]
    fn comparisons_yield_booleans() {
        assert_eq!(fold_number(BinaryOp::CompLess, 1.0, 2.0), Some(1.0));
        assert_eq!(fold_number(BinaryOp::CompLessEq, 2.0, 1.0), Some(0.0));
        assert_eq!(fold_number(BinaryOp::CompGreater, 2.0, 1.0), Some(1.0));
        assert_eq!(fold_number(BinaryOp::CompGreaterEq, 1.0, 2.0), Some(0.0));
        assert_eq!(fold_number(BinaryOp::CompThreeWay, 1.0, 2.0), Some(-1.0));
        assert_eq!(fold_number(BinaryOp::CompThreeWay, 2.0, 1.0), Some(1.0));
        assert_eq!(fold_number(BinaryOp::CompThreeWay, 2.0, 2.0), Some(0.0));
    }

    #[test]
    fn declines_non_numeric_ops() {
        assert_eq!(fold_number(BinaryOp::CompEq, 1.0, 1.0), None);
        assert_eq!(fold_number(BinaryOp::LogicalAnd, 1.0, 1.0), None);
        assert_eq!(fold_number(BinaryOp::In, 1.0, 1.0), None);
    }

    #[test]
    fn fresh_nan_has_the_sign_bit_set() {
        let result = fold_number(BinaryOp::Sub, f32::INFINITY, f32::INFINITY).unwrap();
        assert!(result.is_nan());
        assert!(result.is_sign_negative());

        let propagated = fold_number(BinaryOp::Sub, f32::from_bits(0x7FC0_0000), 1.0).unwrap();
        assert_eq!(propagated.to_bits(), 0x7FC0_0000);
    }

    #[test]
    fn folds_unary() {
        assert_eq!(fold_unary_number(UnaryOp::Neg, 2.0), Some(-2.0));
        assert_eq!(fold_unary_number(UnaryOp::BitNot, 0.0), Some(16_777_215.0));
        assert_eq!(fold_unary_number(UnaryOp::BitNot, 1.0), Some(16_777_214.0));
        assert_eq!(fold_unary_number(UnaryOp::BitNot, -5.7), Some(4.0));
        assert_eq!(fold_unary_number(UnaryOp::PostIncrement, 1.5), Some(2.5));
        assert_eq!(fold_unary_number(UnaryOp::PreDecrement, 0.0), Some(-1.0));
        assert_eq!(fold_unary_number(UnaryOp::Not, 1.0), None);
    }
}
