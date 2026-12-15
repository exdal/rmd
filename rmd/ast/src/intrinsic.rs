use crate::{AST, Expression, Literal, SettingMode, Statement};

pub const INTRINSIC_MARKER: &str = "__demir_intrin";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntrinsicMarkerError {
    Duplicate,
    Invalid,
}

pub fn intrinsic_marker(ast: &AST, body: &[Statement]) -> Result<Option<String>, IntrinsicMarkerError> {
    let markers = body
        .iter()
        .filter_map(|statement| match statement {
            Statement::Setting { name, mode, value } if name.as_str() == INTRINSIC_MARKER => Some((*mode, *value)),
            _ => None,
        })
        .collect::<Vec<_>>();

    if markers.len() > 1 {
        return Err(IntrinsicMarkerError::Duplicate);
    }

    let Some((SettingMode::Assign, id)) = markers.first() else {
        if !markers.is_empty() {
            return Err(IntrinsicMarkerError::Invalid);
        }

        return Ok(None);
    };

    let Some(expression) = ast.get_expr(*id) else {
        return Ok(None);
    };

    let Expression::Literal(Literal::String(name)) = expression else {
        return Err(IntrinsicMarkerError::Invalid);
    };

    Ok(Some(name.clone()))
}
