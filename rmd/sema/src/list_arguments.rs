use ast::{Expression, ExpressionId, constant::fold};
use base::types::Value;
use prelude::Intrinsic;

use crate::{
    error::{SemaError, SemaErrorKind},
    walk::{ProcContext, Visitor},
};

#[derive(Default)]
pub(crate) struct ListArguments {
    pub(crate) errors: Vec<SemaError>,
}

impl Visitor for ListArguments {
    fn expression(&mut self, proc: &ProcContext, id: ExpressionId, expression: &Expression) {
        let (args, is_alist) = match expression {
            Expression::List(args) => (args, false),
            Expression::Call { callee, args } if proc.called_intrinsic(*callee) == Some(Intrinsic::CtorAlist) => {
                (args, true)
            },
            _ => return,
        };

        for arg in args {
            let is_arglist = arg.value.is_some_and(|value| {
                matches!(
                    proc.ast.get_expr(value),
                    Some(Expression::Call { callee, .. })
                        if proc.called_intrinsic(*callee) == Some(Intrinsic::Arglist)
                )
            });
            let has_number_key = arg.key.is_some_and(|key| matches!(fold(proc.ast, key), Value::Num(_)));

            let kind = if is_arglist {
                SemaErrorKind::MisplacedArglist
            } else if has_number_key && !is_alist {
                SemaErrorKind::NumberListKey
            } else {
                continue;
            };

            self.errors.push(SemaError::new(kind, proc.location_of(id)));
        }
    }
}
