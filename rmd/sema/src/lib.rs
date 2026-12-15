pub mod error;
mod istype;
mod list_arguments;
mod walk;

use base::{
    location::Location,
    path::{PathFlags, TreePath},
    types::{Identifier, InputType, TypeSpec, Value, VarModifiers},
    vars::{self, NAME},
};
use std::str::FromStr;

use ast::{
    AST, Declaration, Expression, ExpressionId, Literal, Statement,
    constant::fold,
    intrinsic::{INTRINSIC_MARKER, IntrinsicMarkerError, intrinsic_marker},
};
use objtree::{ObjectTree, ParamDecl, ProcDecl, ResolvedVarType, SEALED_TYPES, TypeId, VarDecl, VarTypeKind};
use prelude::{Intrinsic, IntrinsicType};
use rustc_hash::FxHashMap;

use crate::{
    error::{SemaError, SemaErrorKind},
    istype::ImplicitIstype,
    list_arguments::ListArguments,
};

pub struct Analyzer<'a> {
    ast: &'a mut AST,
    tree: ObjectTree,
    errors: Vec<SemaError>,
    var_facts: FxHashMap<(TypeId, Identifier), VarFacts>,
}

#[derive(Default)]
struct VarFacts {
    /// `var/x = null as text|null`
    annotation: Option<TypeSpec>,
    /// `var/x = TRUE`
    initializer_type: Option<VarTypeKind>,
    /// `var/x = list()`
    builds_object: bool,
}

impl VarFacts {
    /// `v = 1` above `var/v = 2`
    fn overrides_declaration_below(&self, modifiers: VarModifiers, declaration_builds_object: bool) -> bool {
        if modifiers.is_const {
            return false;
        }

        self.builds_object || !(modifiers.is_shared() || declaration_builds_object)
    }
}

impl<'a> Analyzer<'a> {
    pub fn new(ast: &'a mut AST) -> Self {
        Self {
            ast,
            tree: ObjectTree::new(),
            errors: Vec::new(),
            var_facts: FxHashMap::default(),
        }
    }

    pub fn errors(&self) -> &[SemaError] {
        &self.errors
    }

    pub fn add(&mut self) {
        let declarations = std::mem::take(&mut self.ast.declarations);
        let root = TreePath::default();
        for declaration in &declarations {
            self.walk(declaration, &root);
        }

        self.ast.declarations = declarations;
    }

    pub fn finish(mut self) -> (ObjectTree, Vec<SemaError>) {
        self.tree.resolve_parent_types();
        self.inherit_override_declarations();
        self.resolve_names();
        self.resolve_var_types();
        self.tree.number_shared_vars();
        self.check_expressions();

        (self.tree, self.errors)
    }

    fn check_expressions(&mut self) {
        let mut checks = (ImplicitIstype::default(), ListArguments::default());
        walk::walk_expressions(self.ast, &self.tree, &mut checks);
        let (istype, lists) = checks;

        self.resolve_implicit_istype(istype);
        self.errors.extend(lists.errors);
    }

    fn inherit_override_declarations(&mut self) {
        let inherited = self
            .tree
            .iter()
            .flat_map(|decl| {
                decl.vars.values().filter(|var| !var.declared).filter_map(|var| {
                    let declaration = self.tree.ancestors(decl.id).find_map(|ancestor| {
                        ancestor
                            .vars
                            .get(&var.name)
                            .filter(|ancestor_var| ancestor_var.declared)
                    })?;

                    Some((
                        decl.id,
                        var.name.clone(),
                        declaration.declared_type.clone(),
                        declaration.modifiers,
                    ))
                })
            })
            .collect::<Vec<_>>();

        for (id, name, declared_type, modifiers) in inherited {
            if let Some(var) = self.tree.get_mut(id).and_then(|decl| decl.vars.get_mut(&name)) {
                var.declared_type = declared_type;
                var.modifiers = modifiers;
            }
        }
    }

    fn resolve_names(&mut self) {
        let Some(atom_ty) = self.tree.roots().atom else {
            return;
        };

        let name = Identifier::from(NAME);
        let resolved = self
            .tree
            .iter()
            .filter_map(|decl| {
                let is_default_named =
                    decl.id != atom_ty && !decl.vars.contains_key(&name) && self.tree.is_subtype_of(decl.id, atom_ty);
                if !is_default_named {
                    return None;
                }

                let inherited = self.tree.var_inherited(decl.id, &name);
                let default = decl.path.name()?.as_str().replace('_', " ");
                let var = VarDecl {
                    name: name.clone(),
                    declared_type: inherited.and_then(|var| var.declared_type.clone()),
                    modifiers: inherited.map(|var| var.modifiers).unwrap_or_default(),
                    value: Value::Text(default),
                    declared: false,
                    location: decl.location.get(),
                    resolved_type: None,
                    shared: None,
                };

                Some((decl.id, var))
            })
            .collect::<Vec<_>>();

        for (id, var) in resolved {
            if let Some(decl) = self.tree.get_mut(id) {
                decl.vars.insert(name.clone(), var);
            }
        }
    }

    fn resolve_var_types(&mut self) {
        let resolved = self
            .tree
            .iter()
            .flat_map(|decl| {
                decl.vars.keys().map(|name| {
                    let ty = resolve_var_type(&self.tree, &self.var_facts, decl.id, name);
                    (decl.id, name.clone(), ty)
                })
            })
            .collect::<Vec<_>>();

        for (id, name, ty) in resolved {
            if let Some(var) = self.tree.get_mut(id).and_then(|decl| decl.vars.get_mut(&name)) {
                var.resolved_type = Some(ty);
            }
        }
    }

    /// only the prelude file that defines a sealed type can put something under it
    fn reject_member(
        &mut self, sealed: impl IntoIterator<Item = IntrinsicType>, owner: &TreePath, name: Option<&Identifier>,
        location: Location,
    ) {
        let sealed = sealed
            .into_iter()
            .find_map(|ty| self.tree.leading_type(owner, ty))
            .filter(|sealed| sealed.location.get().file != location.file)
            .and_then(|sealed| sealed.path.name().cloned());

        if let (Some(sealed), Some(name)) = (sealed, name.cloned()) {
            let kind = SemaErrorKind::SealedDerivedType { sealed, name };
            self.errors.push(SemaError::new(kind, location));
        }
    }

    fn reject_assignment(&mut self, owner: &TreePath, name: Option<&Identifier>, location: Location) {
        // the only var of a sealed type that a codebase can set
        let is_savefile_version = name.is_some_and(|name| name.as_str() == vars::BYOND_VERSION)
            && self
                .tree
                .leading_type(owner, IntrinsicType::Savefile)
                .is_some_and(|savefile| savefile.path.segments == owner.segments);

        if !is_savefile_version {
            self.reject_member(SEALED_TYPES, owner, name, location);
        }
    }

    fn walk(&mut self, declaration: &Declaration, prefix: &TreePath) {
        match declaration {
            Declaration::Type { path, body, location } => {
                let full = prefix.concat(path);
                // `/world` takes procs but no types
                self.reject_member(
                    SEALED_TYPES.into_iter().chain([IntrinsicType::World]),
                    &TreePath::new(full.declaration_owner().to_vec(), true),
                    full.name(),
                    *location,
                );
                self.tree.define(&full, *location);

                for child in body {
                    self.walk(child, &full);
                }
            },

            Declaration::Var {
                path,
                var_type,
                as_type,
                modifiers,
                dimensions,
                initializer,
                location,
                ..
            } => {
                let owner = prefix.concat(&TreePath::new(path.declaration_owner().to_vec(), path.absolute));
                let declares = path.flags.contains(PathFlags::IS_VAR);
                match declares {
                    true => self.reject_member(SEALED_TYPES, &owner, path.name(), *location),
                    false => self.reject_assignment(&owner, path.name(), *location),
                }
                let id = self.tree.register(&owner, *location);

                let Some(name) = path.name().cloned() else {
                    return;
                };

                let inherited = (!declares)
                    .then(|| self.tree.var_inherited(id, &name).cloned())
                    .flatten();
                let declared_type = var_type
                    .clone()
                    .or_else(|| inherited.as_ref().and_then(|var| var.declared_type.clone()));
                let modifiers = if declares {
                    *modifiers
                } else {
                    inherited.as_ref().map(|var| var.modifiers).unwrap_or(*modifiers)
                };
                let sized = initializer.is_none() && !dimensions.is_empty();
                let value = match *initializer {
                    Some(expr) => fold(self.ast, expr),
                    None if sized => Value::Unevaluated,
                    None => Value::Null,
                };
                let builds_object = sized || initializer.is_some_and(|expr| builds_object(self.ast, &self.tree, expr));
                let Some(decl) = self.tree.get_mut(id) else {
                    return;
                };

                let is_already_declared = decl.vars.get(&name).is_some_and(|var| var.declared);
                if declares && is_already_declared {
                    self.errors
                        .push(SemaError::new(SemaErrorKind::DuplicateVar(name.clone()), *location));
                }

                let key = (id, name.clone());
                if declares
                    && let Some(overridden) = decl.vars.get_mut(&name).filter(|var| !var.declared)
                    && self
                        .var_facts
                        .get(&key)
                        .is_some_and(|facts| facts.overrides_declaration_below(modifiers, builds_object))
                {
                    overridden.declared = true;
                    overridden.declared_type = declared_type;
                    overridden.modifiers = modifiers;
                    self.var_facts.entry(key).or_default().annotation = as_type.clone();

                    return;
                }

                let annotation = match as_type {
                    Some(spec) => Some(spec.clone()),
                    None if declares => None,
                    None => self.var_facts.get(&key).and_then(|facts| facts.annotation.clone()),
                };
                let initializer_type = initializer.and_then(|expr| initializer_type(self.ast, expr, &value));
                self.var_facts.insert(
                    key,
                    VarFacts {
                        annotation,
                        initializer_type,
                        builds_object,
                    },
                );

                decl.vars.insert(
                    name.clone(),
                    VarDecl {
                        name,
                        declared_type,
                        modifiers,
                        value,
                        declared: declares || is_already_declared,
                        location: *location,
                        resolved_type: None,
                        shared: None,
                    },
                );
            },

            Declaration::Proc {
                path,
                kind,
                params,
                body,
                variadic,
                return_type,
                location,
            } => {
                let owner = prefix.concat(&TreePath::new(path.declaration_owner().to_vec(), path.absolute));
                self.reject_member(SEALED_TYPES, &owner, path.name(), *location);
                let id = self.tree.register(&owner, *location);

                let Some(name) = path.name().cloned() else {
                    return;
                };
                let intrinsic = self.intrinsic(body.as_deref().unwrap_or_default(), *location);

                let params = params
                    .iter()
                    .map(|param| ParamDecl {
                        name: param.spec.name.clone(),
                        var_type: param.spec.var_type.clone(),
                        as_type: param.spec.as_type.clone(),
                    })
                    .collect();
                let Some(decl) = self.tree.get_mut(id) else {
                    return;
                };

                decl.procs.insert(
                    name.clone(),
                    ProcDecl {
                        name,
                        params,
                        kind: *kind,
                        variadic: *variadic,
                        return_type: return_type.clone(),
                        intrinsic,
                        location: *location,
                    },
                );
            },

            Declaration::Override { name, value, location } => {
                self.reject_assignment(prefix, Some(name), *location);
                let id = self.tree.register(prefix, *location);
                let folded = fold(self.ast, *value);

                // `parent_type = /some/path`
                if name.as_str() == vars::PARENT_TYPE {
                    match folded {
                        Value::Path(path) if !self.tree.is_special_type(&path) => {
                            if let Some(decl) = self.tree.get_mut(id) {
                                decl.parent_type = Some(path);
                            }
                        },
                        value => {
                            let kind = SemaErrorKind::IllegalParentType(value);
                            self.errors.push(SemaError::new(kind, *location));
                        },
                    }

                    return;
                }

                // `__demir_intrin = "Matrix"`
                if name.as_str() == INTRINSIC_MARKER {
                    let intrinsic = match &folded {
                        Value::Text(name) => name.parse().map_err(SemaErrorKind::UnknownIntrinsic),
                        _ => Err(SemaErrorKind::InvalidIntrinsic),
                    };

                    match intrinsic {
                        Ok(intrinsic) => self.tree.set_intrinsic_type(intrinsic, id),
                        Err(kind) => self.errors.push(SemaError::new(kind, *location)),
                    }

                    // nothing should come after intrinsics, they are handled inside VM natively
                    // should this be added in docs? probably?
                    // TODO: docs

                    return;
                }

                let inherited = self.tree.var_inherited(id, name).cloned();
                let declared_type = inherited.as_ref().and_then(|var| var.declared_type.clone());
                let modifiers = inherited.as_ref().map(|var| var.modifiers).unwrap_or_default();
                let builds_object = builds_object(self.ast, &self.tree, *value);

                let Some(decl) = self.tree.get_mut(id) else {
                    return;
                };

                let is_already_declared = decl.vars.get(name).is_some_and(|var| var.declared);
                let initializer_type = initializer_type(self.ast, *value, &folded);
                let facts = self.var_facts.entry((id, name.clone())).or_default();
                facts.initializer_type = initializer_type;
                facts.builds_object = builds_object;

                decl.vars.insert(
                    name.clone(),
                    VarDecl {
                        name: name.clone(),
                        declared_type,
                        modifiers,
                        value: folded,
                        declared: is_already_declared,
                        location: *location,
                        resolved_type: None,
                        shared: None,
                    },
                );
            },
        }
    }

    fn intrinsic(&mut self, body: &[Statement], location: base::location::Location) -> Option<Intrinsic> {
        let kind = match intrinsic_marker(self.ast, body) {
            Ok(Some(name)) => match Intrinsic::from_str(&name) {
                Ok(intrinsic) => return Some(intrinsic),
                Err(_) => SemaErrorKind::UnknownIntrinsic(name),
            },
            Ok(None) => return None,
            Err(IntrinsicMarkerError::Duplicate) => SemaErrorKind::DuplicateIntrinsic,
            Err(IntrinsicMarkerError::Invalid) => SemaErrorKind::InvalidIntrinsic,
        };

        self.errors.push(SemaError::new(kind, location));
        None
    }
}

pub fn check_undeclared_overrides(tree: &ObjectTree) -> Vec<SemaError> {
    let mut errors = Vec::new();

    for decl in tree.iter() {
        let Some(parent) = decl.parent else {
            continue;
        };

        for var in decl.vars.values() {
            if !var.declared && tree.var_inherited(parent, &var.name).is_none() {
                errors.push(SemaError::new(
                    SemaErrorKind::UndeclaredVar(var.name.clone()),
                    var.location,
                ));
            }
        }
    }

    errors
}

fn resolve_var_type(
    tree: &ObjectTree, facts: &FxHashMap<(TypeId, Identifier), VarFacts>, id: TypeId, name: &Identifier,
) -> ResolvedVarType {
    let chain = tree
        .ancestors(id)
        .filter_map(|decl| {
            let var = decl.vars.get(name)?;
            Some((var, facts.get(&(decl.id, name.clone()))))
        })
        .collect::<Vec<_>>();
    for (var, facts) in &chain {
        if let Some(spec) = facts.and_then(|facts| facts.annotation.as_ref()) {
            let mut resolved = resolve_spec(tree, spec);
            if resolved.kinds.is_empty()
                && spec.flags == InputType::NULL
                && spec.path.is_none()
                && let Some(path) = &var.declared_type
            {
                resolved.kinds = resolve_path(tree, path).kinds;
            }

            return resolved;
        }

        if var.declared
            && let Some(path) = &var.declared_type
        {
            return resolve_path(tree, path);
        }
    }

    let initializer_type = |facts: Option<&VarFacts>| facts.and_then(|facts| facts.initializer_type);
    let is_boolean = chain
        .iter()
        .any(|(_, facts)| initializer_type(*facts) == Some(VarTypeKind::Bool))
        && chain
            .iter()
            .all(|(var, _)| matches!(var.value, Value::Null | Value::Unevaluated | Value::Num(0.0 | 1.0)));
    let mut kind = None;
    let mut is_nullable = false;
    for (var, facts) in chain {
        if var.value == Value::Null {
            is_nullable = true;
        }

        let current = match initializer_type(facts) {
            Some(VarTypeKind::Bool | VarTypeKind::Number) if is_boolean => VarTypeKind::Bool,
            Some(VarTypeKind::Bool) => VarTypeKind::Number,
            Some(current) => current,
            None => continue,
        };
        if kind.is_some_and(|previous| previous != current) {
            return ResolvedVarType {
                kinds: Vec::new(),
                nullable: is_nullable,
            };
        }

        kind = Some(current);
    }

    ResolvedVarType {
        kinds: kind.into_iter().collect(),
        nullable: is_nullable,
    }
}

fn initializer_type(ast: &AST, expr: ExpressionId, value: &Value) -> Option<VarTypeKind> {
    if is_boolean_literal(ast, expr) {
        return Some(VarTypeKind::Bool);
    }

    value_kind(value)
}

/// byond runs these after it sets the constants
fn builds_object(ast: &AST, tree: &ObjectTree, expr: ExpressionId) -> bool {
    match ast.get_expr(expr) {
        Some(Expression::List(_) | Expression::New { .. }) => true,
        Some(Expression::Grouped(inner)) => builds_object(ast, tree, *inner),
        // `/proc/matrix() as /matrix`
        Some(Expression::Call { callee, .. }) => {
            let Some(Expression::Identifier(name)) = ast.get_expr(*callee) else {
                return false;
            };

            tree.proc_inherited(TypeId::ROOT, name)
                .and_then(|proc| proc.return_type.as_ref())
                .is_some_and(|ty| ty.path.is_some() || ty.flags.contains(InputType::FILE))
        },
        _ => false,
    }
}

fn is_boolean_literal(ast: &AST, expr: ExpressionId) -> bool {
    match ast.get_expr(expr) {
        Some(Expression::Literal(Literal::Bool(_))) => true,
        Some(Expression::Grouped(inner)) => is_boolean_literal(ast, *inner),
        _ => false,
    }
}

fn value_kind(value: &Value) -> Option<VarTypeKind> {
    match value {
        Value::Num(_) => Some(VarTypeKind::Number),
        Value::Text(_) => Some(VarTypeKind::Text),
        Value::Resource(_) => Some(VarTypeKind::Resource),
        Value::Path(_) => Some(VarTypeKind::Path),
        Value::List(_) => Some(VarTypeKind::List),
        Value::Null | Value::Unevaluated => None,
    }
}

/// `var/list/mob/L` declares a list, rest of the path is type of its contents
fn list_type(tree: &ObjectTree, path: &TreePath) -> Option<TypeId> {
    tree.leading_type(path, IntrinsicType::List).map(|list| list.id)
}

fn resolve_path(tree: &ObjectTree, path: &TreePath) -> ResolvedVarType {
    let kind = list_type(tree, path)
        .map(|_| VarTypeKind::List)
        .or_else(|| tree.id_of(path).map(VarTypeKind::Object));

    ResolvedVarType {
        kinds: kind.into_iter().collect(),
        nullable: true,
    }
}

fn resolve_spec(tree: &ObjectTree, spec: &TypeSpec) -> ResolvedVarType {
    if spec.flags.contains(InputType::ANYTHING) {
        return ResolvedVarType {
            kinds: Vec::new(),
            nullable: true,
        };
    }

    let mut kinds = spec
        .path
        .as_ref()
        .map(|path| resolve_path(tree, path).kinds)
        .unwrap_or_default();
    let mut add = |flag, kind| {
        if spec.flags.contains(flag) && !kinds.contains(&kind) {
            kinds.push(kind);
        }
    };
    add(InputType::NUM, VarTypeKind::Number);
    add(InputType::TEXT, VarTypeKind::Text);
    add(InputType::MESSAGE, VarTypeKind::Text);
    add(InputType::COLOR, VarTypeKind::Text);
    add(InputType::COMMAND_TEXT, VarTypeKind::Text);
    add(InputType::KEY, VarTypeKind::Text);
    add(InputType::PASSWORD, VarTypeKind::Text);
    add(InputType::ICON, VarTypeKind::Resource);
    add(InputType::FILE, VarTypeKind::Resource);
    add(InputType::SOUND, VarTypeKind::Resource);
    add(InputType::PATH, VarTypeKind::Path);
    for (flag, root) in [
        (InputType::AREA, tree.roots().area),
        (InputType::MOB, tree.roots().mob),
        (InputType::OBJ, tree.roots().obj),
        (InputType::TURF, tree.roots().turf),
    ] {
        if spec.flags.contains(flag)
            && let Some(id) = root
        {
            let kind = VarTypeKind::Object(id);
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
    }

    ResolvedVarType {
        kinds,
        nullable: spec.flags.contains(InputType::NULL),
    }
}

pub fn analyze(ast: &mut AST) -> (ObjectTree, Vec<SemaError>) {
    let mut analyzer = Analyzer::new(ast);
    analyzer.add();

    analyzer.finish()
}

pub fn lookup_var<'a>(tree: &'a ObjectTree, path: &TreePath, name: &Identifier) -> Option<&'a Value> {
    let id = tree.id_of(path)?;

    tree.var_inherited(id, name).map(|var| &var.value)
}

#[cfg(test)]
mod tests {
    macro_rules! fixture {
        ($path:literal) => {
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/", $path))
        };
    }

    use base::location::FileId;
    use lexer::token::Token;
    use objtree::TypeLocation;

    use super::*;

    fn analyze_source(source: &str) -> (ObjectTree, Vec<SemaError>) {
        analyze_files(&[source])
    }

    fn analyze_files(sources: &[&str]) -> (ObjectTree, Vec<SemaError>) {
        let mut tokens = Vec::new();
        for (file, source) in sources.iter().enumerate() {
            let (file_tokens, lexer_errors) = lexer::tokenize(source);
            assert!(lexer_errors.is_empty(), "{lexer_errors:?}");

            // the previous file's end of file
            tokens.pop();
            tokens.extend(file_tokens.into_iter().map(|(token, mut location)| {
                location.file = FileId(file as u32);

                match token {
                    Token::Identifier("TRUE") => (Token::True, location),
                    Token::Identifier("FALSE") => (Token::False, location),
                    token => (token, location),
                }
            }));
        }
        let mut ast = ast::parse(&tokens).expect("fixture should parse");

        analyze(&mut ast)
    }

    #[test]
    fn a_type_is_located_at_its_first_block_not_its_first_mention() {
        let (tree, errors) = analyze_source(fixture!(
            "programs/a_type_is_located_at_its_first_block_not_its_first_mention.dm"
        ));
        assert!(errors.is_empty(), "{errors:?}");
        let location = |path: &str| tree.get_by_path(&TreePath::parse(path)).unwrap().location;

        assert!(matches!(location("/obj/machinery"), TypeLocation::Defined(at) if at.begin.line == 3));
        assert!(matches!(location("/obj/machinery/door"), TypeLocation::Implied(at) if at.begin.line == 1));
    }

    #[test]
    fn resolves_variable_types_after_inheritance_and_forward_declarations() {
        let (tree, errors) = analyze_source(fixture!(
            "programs/resolves_variable_types_after_inheritance_and_forward_declarations.dm"
        ));
        assert!(errors.is_empty(), "{errors:?}");
        let child = tree.id_of(&TreePath::parse("/datum/child")).unwrap();
        let mob = tree.id_of(&TreePath::parse("/mob")).unwrap();
        let alist = tree.intrinsic_type(IntrinsicType::Alist).unwrap();
        let kind = |name: &str| tree.resolved_var_type(child, &name.into()).unwrap().clone();

        assert_eq!(kind("target").single(), Some(VarTypeKind::Object(mob)));
        assert_eq!(kind("items").single(), Some(VarTypeKind::List));
        assert_eq!(kind("materials").single(), Some(VarTypeKind::List));
        assert_eq!(kind("pairs").single(), Some(VarTypeKind::Object(alist)));
        assert_eq!(kind("title").single(), Some(VarTypeKind::Text));
        assert!(kind("title").nullable);
        assert_eq!(kind("choice").kinds, [VarTypeKind::Number, VarTypeKind::Text]);
        assert_eq!(kind("nullable_target").single(), Some(VarTypeKind::Object(mob)));
        assert_eq!(kind("health").single(), Some(VarTypeKind::Number));
        assert!(kind("mixed").kinds.is_empty());
        assert_eq!(kind("path_value").single(), Some(VarTypeKind::Path));
        assert_eq!(kind("flag").single(), Some(VarTypeKind::Bool));
        assert_eq!(kind("mixed_flag").single(), Some(VarTypeKind::Bool));
        assert_eq!(kind("loose_flag").single(), Some(VarTypeKind::Number));
        assert_eq!(kind("counted").single(), Some(VarTypeKind::Number));
    }

    #[test]
    fn only_type_statics_and_globals_are_shared() {
        let (tree, errors) = analyze_source(fixture!("programs/only_type_statics_and_globals_are_shared.dm"));
        assert!(errors.is_empty(), "{errors:?}");
        let counter = tree.id_of(&TreePath::parse("/datum/counter")).unwrap();
        let shared = |ty: TypeId, name: &str| tree.var_inherited(ty, &name.into()).unwrap().shared;

        assert_eq!(shared(TypeId::ROOT, "top"), None);
        assert_eq!(shared(counter, "plain"), None);
        assert!(shared(counter, "count").is_some());
        assert!(shared(counter, "total").is_some());
        assert_ne!(shared(counter, "count"), shared(counter, "total"));
    }

    #[test]
    fn absolute_var_assignment_overrides_an_existing_declaration() {
        let source = fixture!("programs/absolute-var-assignment-overrides-an-existing-declaration.dm");
        let (tree, errors) = analyze_source(source);
        assert!(errors.is_empty(), "{errors:?}");
        let client = tree.id_of(&TreePath::parse("/client")).expect("/client type");
        let script = tree.var(client, &"script".into()).expect("script var");

        assert_eq!(script.value, Value::Text("override".into()));
    }

    #[test]
    fn an_override_above_its_declaration_keeps_its_value() {
        let source = fixture!("programs/an_override_above_its_declaration_keeps_its_value.dm");
        let (tree, errors) = analyze_source(source);
        assert!(errors.is_empty(), "{errors:?}");
        let thing = tree.id_of(&TreePath::parse("/datum/thing")).expect("thing type");
        let var = |name: &str| tree.var(thing, &name.into()).expect("thing var");

        for name in ["path_form", "block_form", "without_value"] {
            assert_eq!(var(name).value, Value::Text("override".into()), "{name}");
            assert!(var(name).declared, "{name}");
        }

        assert_eq!(var("overridden_twice").value, Value::Text("late".into()));

        let typed = var("typed");
        assert_eq!(typed.value, Value::Null);
        assert_eq!(
            typed.declared_type.as_ref().map(ToString::to_string).as_deref(),
            Some("/datum/thing")
        );
        assert!(typed.modifiers.is_tmp);
        assert_eq!(
            var("annotated")
                .resolved_type
                .as_ref()
                .and_then(ResolvedVarType::single),
            Some(VarTypeKind::Text)
        );
    }

    #[test]
    fn repeated_var_declarations_remain_an_error() {
        let source = fixture!("programs/repeated-var-declarations-remain-an-error.dm");
        let (_, errors) = analyze_source(source);

        assert!(matches!(
            errors.as_slice(),
            [SemaError {
                kind: SemaErrorKind::DuplicateVar(name),
                ..
            }] if name.as_str() == "script"
        ));
    }

    #[test]
    fn list_arguments_are_checked() {
        let (_, errors) = analyze_source(fixture!("programs/list_arguments_are_checked.dm"));
        let errors = errors
            .iter()
            .map(|error| format!("{}: {}", error.location.begin.line, error.kind))
            .collect::<Vec<_>>();
        let number_key = "list: numbers are not allowed as list keys except in alist()";
        let arglist = "arglist() cannot be used in a list() or alist()";

        assert_eq!(
            errors,
            [
                format!("8: {number_key}"),
                format!("9: {arglist}"),
                format!("10: {number_key}"),
                format!("14: {number_key}"),
                format!("15: {arglist}"),
                format!("16: {arglist}"),
            ]
        );
    }

    #[test]
    fn nothing_derives_from_a_list() {
        let prelude = fixture!("programs/list_and_alist.dm");
        let source = fixture!("programs/nothing_derives_from_a_list.dm");
        let (_, errors) = analyze_files(&[prelude, source]);
        let errors = errors
            .iter()
            .map(|error| format!("{}: {}", error.location.begin.line, error.kind))
            .collect::<Vec<_>>();

        assert_eq!(
            errors,
            [
                "1: foo: list derived types are not supported",
                "2: a: list derived types are not supported",
                "4: b: list derived types are not supported",
                "7: len: list derived types are not supported",
                "9: bar: list derived types are not supported",
                "11: Add: list derived types are not supported",
                "13: foo: alist derived types are not supported",
                "15: New: alist derived types are not supported",
                "18: illegal parent_type /list",
                "21: illegal parent_type /alist",
            ]
        );
    }

    #[test]
    fn undeclared_overrides_are_reported() {
        let source = fixture!("programs/undeclared_overrides_are_reported.dm");
        let (tree, errors) = analyze_source(source);
        assert!(errors.is_empty(), "{errors:?}");

        let errors = check_undeclared_overrides(&tree);
        assert!(
            matches!(
                errors.as_slice(),
                [SemaError {
                    kind: SemaErrorKind::UndeclaredVar(name),
                    ..
                }] if name.as_str() == "nonexistent"
            ),
            "{errors:?}"
        );
    }

    #[test]
    fn intrinsic_markers_reject_malformed_unknown_and_duplicate_names() {
        let (_, malformed) = analyze_source(fixture!(
            "programs/intrinsic_markers_reject_malformed_unknown_and_duplicate_names.dm"
        ));
        assert!(matches!(
            malformed.as_slice(),
            [SemaError {
                kind: SemaErrorKind::InvalidIntrinsic,
                ..
            }]
        ));

        let (_, wrong_mode) = analyze_source(fixture!(
            "programs/intrinsic_markers_reject_malformed_unknown_and_duplicate_names-2.dm"
        ));
        assert!(matches!(
            wrong_mode.as_slice(),
            [SemaError {
                kind: SemaErrorKind::InvalidIntrinsic,
                ..
            }]
        ));

        let (_, unknown) = analyze_source(fixture!(
            "programs/intrinsic_markers_reject_malformed_unknown_and_duplicate_names-3.dm"
        ));
        assert!(matches!(
            unknown.as_slice(),
            [SemaError {
                kind: SemaErrorKind::UnknownIntrinsic(name),
                ..
            }] if name == "Bogus"
        ));

        let (_, duplicate) = analyze_source(fixture!(
            "programs/intrinsic_markers_reject_malformed_unknown_and_duplicate_names-4.dm"
        ));
        assert!(matches!(
            duplicate.as_slice(),
            [SemaError {
                kind: SemaErrorKind::DuplicateIntrinsic,
                ..
            }]
        ));
    }

    #[test]
    fn intrinsic_types_are_found_by_their_marker() {
        let (tree, errors) = analyze_source(fixture!("programs/intrinsic_types_are_found_by_their_marker.dm"));
        let renamed = tree.id_of(&TreePath::parse("/datum/renamed")).expect("renamed type");

        assert_eq!(tree.intrinsic_type(IntrinsicType::Matrix), Some(renamed));
        assert_eq!(tree.intrinsic_type(IntrinsicType::List), None);
        assert!(tree.get(renamed).expect("renamed declaration").vars.is_empty());
        assert!(
            matches!(
                errors.as_slice(),
                [
                    SemaError {
                        kind: SemaErrorKind::UnknownIntrinsic(name),
                        ..
                    },
                    SemaError {
                        kind: SemaErrorKind::InvalidIntrinsic,
                        ..
                    }
                ] if name == "Bogus"
            ),
            "{errors:?}"
        );
    }

    #[test]
    fn sealed_types_cannot_be_extended() {
        let prelude = fixture!("programs/types_outside_datum.dm");
        let source = fixture!("programs/sealed_types_cannot_be_extended.dm");
        let (_, errors) = analyze_files(&[prelude, source]);
        let errors = errors
            .iter()
            .map(|error| format!("{}: {}", error.location.begin.line, error.kind))
            .collect::<Vec<_>>();

        assert_eq!(
            errors,
            [
                "1: foo: savefile derived types are not supported",
                "3: x: vector derived types are not supported",
                "5: New: pixloc derived types are not supported",
                "7: a: callee derived types are not supported",
                "9: foo: world derived types are not supported",
                "12: illegal parent_type /savefile",
                "15: illegal parent_type /world",
                "18: illegal parent_type /client/foo",
                "21: illegal parent_type null",
                "23: byond_version: savefile derived types are not supported",
                "25: eof: savefile derived types are not supported",
            ]
        );
    }

    #[test]
    fn overrides_inherit_declarations_through_parent_types() {
        let (tree, errors) = analyze_source(fixture!(
            "programs/overrides_inherit_declarations_through_parent_types.dm"
        ));
        assert!(errors.is_empty(), "{errors:?}");
        let brood = tree.id_of(&TreePath::parse("/mob/living/brood")).unwrap();

        assert!(tree.var(brood, &"scratch".into()).unwrap().modifiers.is_tmp);
    }

    #[test]
    fn one_argument_istype_needs_a_declared_type() {
        let (_, errors) = analyze_source(fixture!("programs/one_argument_istype_needs_a_declared_type.dm"));
        let kinds = errors.iter().map(|error| &error.kind).collect::<Vec<_>>();

        assert!(
            matches!(
                kinds.as_slice(),
                [
                    SemaErrorKind::UnknownVarType(Some(missing)),
                    SemaErrorKind::UnknownVarType(None),
                    SemaErrorKind::UnknownVarType(Some(hinted)),
                    SemaErrorKind::UnknownVarType(Some(untyped)),
                ] if missing.as_str() == "missing"
                    && hinted.as_str() == "hinted_alist"
                    && untyped.as_str() == "untyped"
            ),
            "{errors:?}"
        );
    }
}
