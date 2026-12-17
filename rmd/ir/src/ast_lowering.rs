use base::{
    location::{Location, SourceLine},
    path::{PathFlags, TreePath},
    types::{Identifier, InputType, ListEntry, ProcKind, Value, VarModifiers, VarSpec},
};
use std::hash::BuildHasher;

use ast::{AST, AccessKind, ContextMacro, Expression, ExpressionId, ForLoop, Literal, Statement, constant::fold};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use crate::*;

#[derive(Debug, Clone)]
pub(crate) struct UnresolvedType {
    pub owner: TreePath,
    pub name: Identifier,
    pub node: IrNodeId,
}

pub struct IrModuleBuilder<'a> {
    ast: &'a AST,
    /// sometimes we compile without stddef, list_type indicates if /list is actually defined
    list_type: Option<TreePath>,
    pub module: Module,
    unresolved_types: Vec<UnresolvedType>,
    constants: FxHashMap<ConstantKey, IrNodeId>,
    external_functions: FxHashMap<Identifier, IrNodeId>,
    named_variables: FxHashMap<Identifier, IrNodeId>,
    scopes: Vec<FxHashMap<Identifier, BindingId>>,
    vars: Vec<VarSpec<IrNodeId>>,
    parameters: Vec<BindingId>,
    current_def: FxHashMap<(BindingId, IrNodeId), IrNodeId>,
    stored_bindings: FxHashMap<BindingId, IrNodeId>,
    incomplete_phis: FxHashMap<IrNodeId, FxHashMap<BindingId, IrNodeId>>,
    phi_block: FxHashMap<IrNodeId, IrNodeId>,
    preds: FxHashMap<IrNodeId, Vec<IrNodeId>>,
    sealed: FxHashSet<IrNodeId>,
    blocks: Vec<IrNodeId>,
    named_blocks: FxHashMap<Identifier, IrNodeId>,
    defined_named_blocks: FxHashSet<IrNodeId>,
    controls: Vec<ControlTarget>,
    /// the try and catch bodies being lowered, innermost last
    regions: Vec<RegionId>,
    next_region: RegionId,
    label_regions: FxHashMap<IrNodeId, Vec<RegionId>>,
    pending_gotos: Vec<PendingGoto>,
    try_regions: Vec<TryRegion>,
    try_slots: FxHashMap<BindingId, IrNodeId>,
    spawn_return: Option<BindingId>,
    current_block: Option<IrNodeId>,
    entry: IrNodeId,
    current_owner: TreePath,
    current_proc: Option<TreePath>,
    depth: usize,
    line: Option<SourceLine>,
    line_hint: usize,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum ConstantKey {
    Null,
    Num(u32),
    Text(String),
    Resource(String),
    Path(TreePath),
    List(Vec<(ConstantKey, Option<ConstantKey>)>),
    Unevaluated,
}

impl From<&Value> for ConstantKey {
    fn from(value: &Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Num(value) => Self::Num(value.to_bits()),
            Value::Text(value) => Self::Text(value.clone()),
            Value::Resource(value) => Self::Resource(value.clone()),
            Value::Path(value) => Self::Path(value.clone()),
            Value::List(entries) => Self::List(entries.iter().map(constant_list_entry).collect()),
            Value::Unevaluated => Self::Unevaluated,
        }
    }
}

fn constant_list_entry(entry: &ListEntry) -> (ConstantKey, Option<ConstantKey>) {
    (
        ConstantKey::from(&entry.key),
        entry.value.as_ref().map(ConstantKey::from),
    )
}

impl<'a> IrModuleBuilder<'a> {
    pub fn new(ast: &'a AST) -> Self {
        Self {
            ast,
            list_type: None,
            module: Module::default(),
            unresolved_types: Vec::new(),
            constants: FxHashMap::default(),
            external_functions: FxHashMap::default(),
            named_variables: FxHashMap::default(),
            scopes: Vec::new(),
            vars: Vec::new(),
            parameters: Vec::new(),
            current_def: FxHashMap::default(),
            stored_bindings: FxHashMap::default(),
            incomplete_phis: FxHashMap::default(),
            phi_block: FxHashMap::default(),
            preds: FxHashMap::default(),
            sealed: FxHashSet::default(),
            blocks: Vec::new(),
            named_blocks: FxHashMap::default(),
            defined_named_blocks: FxHashSet::default(),
            controls: Vec::new(),
            regions: Vec::new(),
            next_region: RegionId(0),
            label_regions: FxHashMap::default(),
            pending_gotos: Vec::new(),
            try_regions: Vec::new(),
            try_slots: FxHashMap::default(),
            spawn_return: None,
            current_block: None,
            entry: IrNodeId(0),
            current_owner: TreePath::default(),
            current_proc: None,
            depth: 0,
            line: None,
            line_hint: 0,
        }
    }

    /// what `var/v[3]` builds
    pub(crate) fn with_list_type(mut self, list_type: Option<TreePath>) -> Self {
        self.list_type = list_type;

        self
    }

    pub fn lower_var_default(
        &mut self, owner: TreePath, name: Identifier, ty: Option<TreePath>, initializer: Option<ExpressionId>,
        dimensions: &[Option<ExpressionId>], location: Location,
    ) -> Option<ProcId> {
        match initializer {
            Some(initializer) if fold(self.ast, initializer).is_constant() => None,
            Some(initializer) => Some(self.lower_default_expr(owner, name, ty, initializer, location)),
            None if dimensions.is_empty() => None,
            None => Some(self.lower_default_list(owner, name, dimensions, location)),
        }
    }

    fn lower_default_expr(
        &mut self, owner: TreePath, name: Identifier, ty: Option<TreePath>, expression: ExpressionId,
        location: Location,
    ) -> ProcId {
        // "Why the fuck are you lowering all runtime initializers into hidden functions???" you may ask.
        // You need to understand the main purpose of this compiler first. We are not running the entire game, we are
        // only running whatever we need. We don't need to initialize everything like the game does, if we did, we would
        // have to spend huge amounts of time for unrelated default variable initializations. I've came up with this
        // idea: "Hidden initializer procs". We encapsulate initializer into a hidden proc, we only call it when we
        // need. This would be terrible idea for a game, but for an editor, it actually makes perfect sense once
        // you think about it.
        let func_id = self.lower_function(owner, name, &[], false, None, location, |this| {
            this.lower_statements(&[Statement::Return(Some(expression))])
        });

        if let Some(ty) = ty
            && let Some(body) = self.module.proc(func_id).map(|proc| proc.body)
            && let Some(instructions) = self.module.block(body).map(<[IrNodeId]>::to_vec)
            && let Some(IrNode::Return(Some(value))) = instructions.last().and_then(|id| self.module.node(*id))
        {
            let value = *value;

            if matches!(self.module.node(value), Some(IrNode::New { ty: None, .. })) {
                let ty_node = self.intern_constant(Value::Path(ty));

                if let Some(IrNode::New { ty, .. }) = self.module.nodes.get_mut(value.0 as usize) {
                    *ty = Some(ty_node);
                }
            }
        }

        func_id
    }

    /// `var/cache[8]` builds a fresh list for every instance even without an initializer.
    fn lower_default_list(
        &mut self, owner: TreePath, name: Identifier, dimensions: &[Option<ExpressionId>], location: Location,
    ) -> ProcId {
        self.lower_function(owner, name, &[], false, None, location, |this| {
            let dimensions = dimensions
                .iter()
                .map(|dimension| dimension.map(|expression| this.lower_expr(expression)))
                .collect::<Vec<_>>();
            let list = this.declared_array(&dimensions);
            this.terminate_current_block(IrNode::Return(Some(list)));
        })
    }

    pub fn finish(self) -> Module {
        self.finish_with_optimizations(true).0
    }

    pub fn finish_with_optimizations(mut self, enabled: bool) -> (Module, opt::OptimizationTimings) {
        self.link_global_function_calls();
        self.tag_embedded_icons();
        // nodes the optimizer adds have no source
        let end = IrNodeId(self.module.nodes.len() as u32);
        self.module.node_lines.push(end, None);
        // raw lowering can leave instructions after a terminating operation
        opt::canonicalize_terminators(&mut self.module);
        // blocks made unreachable by terminator canonicalization can still refer to instructions
        // that were removed above
        // this is required IR cleanup, not an optional optimization
        opt::eliminate_unreachable_blocks(&mut self.module);
        let timings = opt::run_optimizations(&mut self.module, enabled);

        #[cfg(debug_assertions)]
        if let Err(error) = verify(&self.module) {
            panic!("lowering produced invalid IR: {error}");
        }

        (self.module, timings)
    }

    pub(crate) fn unresolved_types(&self) -> &[UnresolvedType] {
        &self.unresolved_types
    }

    pub(crate) fn resolve_type(&mut self, node: IrNodeId, ty: TreePath) {
        self.set_implied_type(node, Some(ty));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn lower_proc(
        &mut self, owner: TreePath, name: Identifier, params: &[ast::ProcParam], variadic: bool, body: &[Statement],
        location: Location,
    ) -> ProcId {
        self.lower_proc_with_intrinsic(owner, name, ProcKind::Proc, params, variadic, body, None, location)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn lower_proc_with_intrinsic(
        &mut self, owner: TreePath, name: Identifier, kind: ProcKind, params: &[ast::ProcParam], variadic: bool,
        body: &[Statement], intrinsic: Option<Intrinsic>, location: Location,
    ) -> ProcId {
        let proc = match kind {
            ProcKind::Verb => owner.concat(&TreePath::parse(&format!("verb/{name}"))),
            ProcKind::Override => {
                let mut proc = owner.concat(&TreePath::new(vec![name.clone()], false));
                proc.flags |= PathFlags::IS_PROC;
                proc
            },
            ProcKind::Proc | ProcKind::Operator => owner.concat(&TreePath::parse(&format!("proc/{name}"))),
        };

        self.lower_function(owner, name, params, variadic, intrinsic, location, |this| {
            this.current_proc = Some(proc);
            this.lower_statements(body)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_function(
        &mut self, owner: TreePath, name: Identifier, params: &[ast::ProcParam], variadic: bool,
        intrinsic: Option<Intrinsic>, location: Location, body: impl FnOnce(&mut Self),
    ) -> ProcId {
        self.reset_proc();
        self.current_owner = owner.clone();

        let id = ProcId(self.module.procs.len() as u32);
        let function = self.make_node(IrNode::Function(id));
        let parameters = params
            .iter()
            .enumerate()
            .map(|(index, _)| self.make_node(IrNode::FunctionParameter(index as u32)))
            .collect::<Vec<_>>();
        let entry = self.make_block();
        self.entry = entry;
        self.seal_block(entry);
        self.set_current_block(entry);

        let mut lowered = Vec::new();
        for (param, value) in params.iter().zip(parameters.iter().copied()) {
            let spec = self.spec(&param.spec);
            let var = self.declare_var(spec.clone());
            self.parameters.push(var);
            self.write_variable(var, entry, value);
            if let Some(default) = param.default {
                let default = self.lower_expr(default);
                self.emit_instr(IrNode::DefaultParameter {
                    parameter: value,
                    value: default,
                });
            }

            lowered.push(ParamDecl {
                spec,
                in_list: param.in_list.map(|id| self.lower_expr(id)),
            });
        }

        body(self);
        self.terminate_current_block(IrNode::Return(None));

        let named_blocks = self
            .named_blocks
            .values()
            .copied()
            .chain(self.defined_named_blocks.iter().copied())
            .collect::<FxHashSet<_>>();
        for block in named_blocks {
            self.seal_block(block);
        }

        self.terminate_open_blocks();

        let vars = std::mem::take(&mut self.vars);
        self.module.procs.push(Procedure {
            function,
            parameters,
            previous: None,
            owner,
            name,
            params: lowered,
            variadic,
            vars,
            slot_count: self.try_slots.len() as u32,
            body: entry,
            intrinsic,
            location,
        });

        id
    }

    fn reset_proc(&mut self) {
        self.scopes.clear();
        self.scopes.push(FxHashMap::default());
        self.named_variables.clear();
        self.vars.clear();
        self.parameters.clear();
        self.current_def.clear();
        self.stored_bindings.clear();
        self.incomplete_phis.clear();
        self.phi_block.clear();
        self.preds.clear();
        self.sealed.clear();
        self.blocks.clear();
        self.named_blocks.clear();
        self.defined_named_blocks.clear();
        self.controls.clear();
        self.regions.clear();
        self.label_regions.clear();
        self.pending_gotos.clear();
        self.try_regions.clear();
        self.try_slots.clear();
        self.spawn_return = None;
        self.current_block = None;
        self.depth = 0;
        self.current_proc = None;
    }

    fn make_node(&mut self, node: IrNode) -> IrNodeId {
        let id = IrNodeId(self.module.nodes.len() as u32);
        self.module.nodes.push(node);
        self.module.node_lines.push(id, self.line);

        id
    }

    fn make_block(&mut self) -> IrNodeId {
        let block = self.make_node(IrNode::Label(Vec::new()));
        self.blocks.push(block);

        block
    }

    fn intern_constant(&mut self, value: Value) -> IrNodeId {
        let key = ConstantKey::from(&value);
        if let Some(id) = self.constants.get(&key) {
            return *id;
        }

        let id = self.make_node(IrNode::Constant(Box::new(value)));
        self.constants.insert(key, id);
        self.module.constants.push(id);

        id
    }

    fn intern_external_function(&mut self, name: Identifier) -> IrNodeId {
        if let Some(id) = self.external_functions.get(&name) {
            return *id;
        }

        let id = self.make_node(IrNode::ExternalFunction(name.clone()));
        self.external_functions.insert(name, id);
        self.module.external_functions.push(id);

        id
    }

    fn named_variable(&mut self, name: &Identifier) -> IrNodeId {
        if let Some(id) = self.named_variables.get(name) {
            return *id;
        }

        let declaration_index = self.named_variables.len();
        let id = self.make_node(IrNode::Variable(name.clone()));
        self.named_variables.insert(name.clone(), id);
        if let Some(IrNode::Label(instructions)) = self.module.nodes.get_mut(self.entry.0 as usize) {
            instructions.insert(declaration_index, id);
        }

        id
    }

    fn link_global_function_calls(&mut self) {
        let globals = self
            .module
            .procs
            .iter()
            .filter(|proc| proc.owner == TreePath::default())
            .map(|proc| (proc.name.clone(), proc.function))
            .collect::<FxHashMap<_, _>>();
        let shadowed = self
            .module
            .procs
            .iter()
            .filter(|proc| proc.owner != TreePath::default())
            .map(|proc| proc.name.clone())
            .collect::<FxHashSet<_>>();
        let mut direct_calls = Vec::new();

        for (index, proc) in self.module.procs.iter().enumerate() {
            let from_global = proc.owner == TreePath::default();
            let start = proc.function.0 as usize + 1;
            let end = self
                .module
                .procs
                .get(index + 1)
                .map_or(self.module.nodes.len(), |next| next.function.0 as usize);
            for (offset, node) in self.module.nodes.get(start..end).unwrap_or_default().iter().enumerate() {
                let IrNode::FunctionCall { function, args } = node else {
                    continue;
                };
                let Some(IrNode::ExternalFunction(name)) = self.module.node(*function) else {
                    continue;
                };
                let Some(internal) = globals.get(name) else {
                    continue;
                };
                if !from_global && shadowed.contains(name) {
                    continue;
                }

                direct_calls.push((IrNodeId((start + offset) as u32), *function, *internal, args.clone()));
            }
        }

        let mut is_candidate = vec![false; self.module.nodes.len()];
        for (call, external, function, args) in direct_calls {
            is_candidate[external.0 as usize] = true;
            self.module.nodes[call.0 as usize] = IrNode::FunctionCall { function, args };
        }

        let mut is_referenced = vec![false; self.module.nodes.len()];
        for node in &self.module.nodes {
            node.for_each_operand(|operand| {
                if let Some(is_referenced) = is_referenced.get_mut(operand.0 as usize) {
                    *is_referenced = true;
                }
            });
        }

        let removed = is_candidate
            .iter()
            .zip(&is_referenced)
            .enumerate()
            .filter(|(_, (is_candidate, is_referenced))| **is_candidate && !**is_referenced)
            .map(|(index, _)| IrNodeId(index as u32))
            .collect::<FxHashSet<_>>();
        self.module
            .external_functions
            .retain(|external| !removed.contains(external));
        for external in removed {
            self.module.nodes[external.0 as usize] = IrNode::Noop;
        }
    }

    fn call_target(&mut self, expression: ExpressionId) -> Option<IrNodeId> {
        let Some(Expression::Identifier(name)) = self.ast.get_expr(expression) else {
            return None;
        };

        Some(self.intern_external_function(name.clone()))
    }

    fn set_current_block(&mut self, block: IrNodeId) {
        self.current_block = Some(block);
    }

    fn emit_instr(&mut self, node: IrNode) -> IrNodeId {
        let id = self.make_node(node);

        if let Some(IrNode::Label(instructions)) = self
            .current_block
            .and_then(|block| self.module.nodes.get_mut(block.0 as usize))
        {
            instructions.push(id);
        }

        id
    }

    fn terminate_current_block(&mut self, node: IrNode) {
        let Some(block) = self.current_block else {
            return;
        };

        for target in branch_targets(&node) {
            self.preds.entry(target).or_default().push(block);
        }

        self.emit_instr(node);
        self.current_block = None;
    }

    fn fall_through(&mut self, next: IrNodeId) {
        self.terminate_current_block(IrNode::Branch(next));
        self.set_current_block(next);
    }

    fn resume(&mut self, block: IrNodeId) {
        self.current_block = self
            .preds
            .get(&block)
            .is_some_and(|predecessors| !predecessors.is_empty())
            .then_some(block);
    }

    fn terminate_open_blocks(&mut self) {
        let open = self
            .blocks
            .iter()
            .copied()
            .filter(|block| {
                matches!(
                    self.module.node(*block),
                    Some(IrNode::Label(instructions))
                    if !instructions
                        .last()
                        .and_then(|id| self.module.node(*id))
                        .is_some_and(IrNode::is_terminator)
                )
            })
            .collect::<Vec<_>>();

        for block in open {
            let terminator = self.make_node(IrNode::Return(None));
            if let Some(IrNode::Label(instructions)) = self.module.nodes.get_mut(block.0 as usize) {
                instructions.push(terminator);
            }
        }
    }

    fn named_block(&mut self, name: &Identifier) -> IrNodeId {
        if let Some(block) = self.named_blocks.get(name) {
            return *block;
        }

        let block = self.make_block();
        self.named_blocks.insert(name.clone(), block);

        block
    }

    fn define_named_block(&mut self, name: &Identifier) -> IrNodeId {
        let block = self.named_block(name);
        let block = if self.defined_named_blocks.contains(&block) {
            let block = self.make_block();
            self.named_blocks.insert(name.clone(), block);
            block
        } else {
            block
        };
        self.defined_named_blocks.insert(block);

        block
    }

    fn break_target(&self, name: &Option<Identifier>) -> Option<(IrNodeId, usize)> {
        match name {
            None => self
                .controls
                .iter()
                .rev()
                .find(|target| target.continue_block.is_some()),
            Some(name) => self
                .controls
                .iter()
                .rev()
                .find(|target| target.name.as_ref() == Some(name)),
        }
        .map(|target| (target.break_block, target.region_depth))
    }

    fn continue_target(&self, name: &Option<Identifier>) -> Option<(IrNodeId, usize)> {
        self.controls
            .iter()
            .rev()
            .find(|target| {
                target.continue_block.is_some() && name.as_ref().is_none_or(|name| target.name.as_ref() == Some(name))
            })
            .and_then(|target| Some((target.continue_block?, target.region_depth)))
    }

    fn branch_out(&mut self, target: IrNodeId, region_depth: usize) {
        let node = region_exit(&self.regions, &self.regions[..region_depth], target);
        self.terminate_current_block(node);
    }

    fn lower_region(&mut self, merge: IrNodeId, body: impl FnOnce(&mut Self)) -> IrNodeId {
        let block = self.make_block();
        let previous = self.current_block;
        if let Some(previous) = previous {
            self.preds.entry(block).or_default().push(previous);
        }

        self.seal_block(block);
        self.set_current_block(block);
        self.regions.push(self.next_region);
        self.next_region = RegionId(self.next_region.0 + 1);
        body(self);
        self.terminate_current_block(IrNode::Leave {
            regions: 1,
            target: merge,
        });
        self.regions.pop();
        self.current_block = previous;

        block
    }

    fn define_label(&mut self, name: &Identifier) -> IrNodeId {
        let label = self.define_named_block(name);
        self.label_regions.insert(label, self.regions.clone());

        let (gotos, pending) = std::mem::take(&mut self.pending_gotos)
            .into_iter()
            .partition::<Vec<_>, _>(|goto| goto.target == label);
        self.pending_gotos = pending;
        for goto in gotos {
            let node = region_exit(&goto.regions, &self.regions, label);
            if matches!(node, IrNode::Trap { .. })
                && let Some(preds) = self.preds.get_mut(&label)
                && let Some(position) = preds.iter().position(|pred| *pred == goto.block)
            {
                preds.remove(position);
            }

            self.module.nodes[goto.branch.0 as usize] = node;
        }

        label
    }

    fn enter_loop(
        &mut self, name: Option<&Identifier>, header: IrNodeId, continue_block: IrNodeId, merge_block: IrNodeId,
    ) {
        let merge = self.make_node(IrNode::LoopMerge {
            merge_block,
            continue_block,
        });

        if let Some(IrNode::Label(instructions)) = self.module.nodes.get_mut(header.0 as usize) {
            instructions.push(merge);
        }

        self.controls.push(ControlTarget {
            name: name.cloned(),
            break_block: merge_block,
            continue_block: Some(continue_block),
            region_depth: self.regions.len(),
        });
    }

    fn selection_merge(&mut self, merge_block: IrNodeId) {
        self.emit_instr(IrNode::SelectionMerge { merge_block });
    }

    fn write_variable(&mut self, var: BindingId, block: IrNodeId, value: IrNodeId) {
        if let Some(pointer) = self.stored_bindings.get(&var).copied() {
            self.emit_instr(IrNode::Store { pointer, value });

            return;
        }

        self.current_def.insert((var, block), value);

        // a throw can stop the body after any instruction, so the catch reads what the body last
        // wrote from a slot. the innermost try was entered last, so it has the newest first binding
        if self.try_regions.last().is_some_and(|region| var < region.first_binding) {
            let pointer = self.try_slot(var);
            self.emit_instr(IrNode::Store { pointer, value });
            for region in &mut self.try_regions {
                if var < region.first_binding && !region.assigned.contains(&var) {
                    region.assigned.push(var);
                }
            }
        }
    }

    fn read_variable(&mut self, var: BindingId, block: IrNodeId) -> IrNodeId {
        if let Some(pointer) = self.stored_bindings.get(&var).copied() {
            return self.emit_instr(IrNode::Load { pointer });
        }
        if let Some(value) = self.current_def.get(&(var, block)) {
            return *value;
        }

        self.read_variable_recursive(var, block)
    }

    fn read_variable_recursive(&mut self, var: BindingId, block: IrNodeId) -> IrNodeId {
        let value = if !self.sealed.contains(&block) {
            let phi = self.new_phi(block);
            self.incomplete_phis.entry(block).or_default().insert(var, phi);

            phi
        } else {
            let preds = self.preds.get(&block).cloned().unwrap_or_default();

            match preds.as_slice() {
                [] => self.undefined(),
                [single] => {
                    let single = *single;

                    self.read_variable(var, single)
                },
                _ => {
                    let phi = self.new_phi(block);
                    self.current_def.insert((var, block), phi);
                    self.add_phi_operands(var, phi);

                    phi
                },
            }
        };

        // caches the read, it is not a definition, so it must not store into a try slot
        self.current_def.insert((var, block), value);

        value
    }

    fn new_phi(&mut self, block: IrNodeId) -> IrNodeId {
        let phi = self.make_node(IrNode::Phi { operands: Vec::new() });
        self.phi_block.insert(phi, block);

        if let Some(IrNode::Label(instructions)) = self.module.nodes.get_mut(block.0 as usize) {
            instructions.insert(0, phi);
        }

        phi
    }

    fn undefined(&mut self) -> IrNodeId {
        self.intern_constant(Value::Null)
    }

    /// `issaved(A.b)` and `issaved(A.vars[name])` ask about a var, not its value, so the call gets
    /// the var's owner and its name
    fn issaved_operands(&mut self, expression: ExpressionId) -> Option<(IrNodeId, IrNodeId)> {
        match self.ast.get_expr(expression)? {
            Expression::Field { object, name, .. } => {
                let (object, name) = (*object, name.clone());
                let owner = self.lower_expr(object);

                Some((owner, self.intern_constant(Value::Text(name.to_string()))))
            },
            Expression::Index { object, index, .. } => {
                let Some(Expression::Field { object, name, .. }) = self.ast.get_expr(*object) else {
                    return None;
                };
                if name.as_str() != "vars" {
                    return None;
                }

                let (object, index) = (*object, *index);
                let owner = self.lower_expr(object);

                Some((owner, self.lower_expr(index)))
            },
            Expression::Identifier(name) if self.lookup(name).is_none() => {
                let name = name.to_string();
                let owner = self.emit_instr(IrNode::Builtin(Builtin::Src));

                Some((owner, self.intern_constant(Value::Text(name))))
            },
            _ => None,
        }
    }

    /// `text("[] of []", count, name)`
    /// similar to format!("{}", "foo") => "foo"
    fn variadic_text(&mut self, args: &[ast::Argument]) -> Option<IrNodeId> {
        let (format, rest) = args.split_first()?;
        if format.key.is_some() || rest.iter().any(|argument| argument.key.is_some()) {
            return None;
        }

        let Some(Expression::InterpString { chunks, expressions }) = self.ast.get_expr(format.value?) else {
            return None;
        };

        let mut fills = rest.iter().map(|argument| argument.value);
        let chunks = chunks.iter().map(|s| base::types::decode_string(s)).collect();
        let values = expressions
            .iter()
            .map(|expression| match expression.or_else(|| fills.next().flatten()) {
                Some(expression) => self.lower_expr(expression),
                None => self.undefined(),
            })
            .collect();

        Some(self.emit_instr(IrNode::Interpolate(Box::new(Interpolation { chunks, values }))))
    }

    fn add_phi_operands(&mut self, var: BindingId, phi: IrNodeId) {
        let Some(block) = self.phi_block.get(&phi).copied() else {
            return;
        };
        let preds = self.preds.get(&block).cloned().unwrap_or_default();

        for pred in preds {
            let value = self.read_variable(var, pred);
            self.append_phi_operand(phi, pred, value);
        }
    }

    fn append_phi_operand(&mut self, phi: IrNodeId, block: IrNodeId, value: IrNodeId) {
        if let Some(IrNode::Phi { operands, .. }) = self.module.nodes.get_mut(phi.0 as usize) {
            operands.push(PhiOperand { block, value });
        }
    }

    fn seal_block(&mut self, block: IrNodeId) {
        if self.sealed.contains(&block) {
            return;
        }

        self.sealed.insert(block);
        let pending = self.incomplete_phis.remove(&block).unwrap_or_default();

        for (var, phi) in pending {
            self.add_phi_operands(var, phi);
        }
    }

    fn declare_var(&mut self, spec: VarSpec<IrNodeId>) -> BindingId {
        let id = BindingId(self.vars.len() as u32);
        let is_static = spec.modifiers.is_static;

        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(spec.name.clone(), id);
        }
        self.vars.push(spec);
        if is_static {
            let pointer = self.make_node(IrNode::StaticSlot(StaticId(self.module.static_count)));
            self.module.static_count += 1;
            self.stored_bindings.insert(id, pointer);
        }

        id
    }

    fn try_slot(&mut self, binding: BindingId) -> IrNodeId {
        if let Some(pointer) = self.try_slots.get(&binding) {
            return *pointer;
        }

        let slot = SlotId(self.try_slots.len() as u32);
        let pointer = self.make_node(IrNode::FrameSlot(slot));
        self.try_slots.insert(binding, pointer);

        pointer
    }

    fn declare_temp(&mut self, name: &str) -> BindingId {
        BindingId({
            let id = self.vars.len() as u32;
            self.vars.push(VarSpec {
                name: Identifier::from(name),
                var_type: None,
                modifiers: VarModifiers::default(),
                dimensions: Vec::new(),
                as_type: None,
            });

            id
        })
    }

    fn lookup(&self, name: &Identifier) -> Option<BindingId> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name)).copied()
    }

    fn spec(&mut self, spec: &ast::VarSpec) -> VarSpec<IrNodeId> {
        VarSpec {
            name: spec.name.clone(),
            var_type: spec.var_type.clone(),
            modifiers: spec.modifiers,
            dimensions: spec.dimensions.iter().map(|e| e.map(|e| self.lower_expr(e))).collect(),
            as_type: spec.as_type.clone(),
        }
    }

    fn args(&mut self, args: &[ast::Argument]) -> Vec<Argument> {
        args.iter()
            .map(|a| Argument {
                key: a.key.map(|e| match self.ast.get_expr(e) {
                    Some(Expression::Identifier(name)) => self.intern_constant(Value::Text(name.to_string())),
                    _ => self.lower_expr(e),
                }),
                value: a.value.map(|e| self.lower_expr(e)),
            })
            .collect()
    }

    /// `[2][]` is `[2]`, and `[]` alone leaves the var null
    fn declared_array(&mut self, dimensions: &[Option<IrNodeId>]) -> IrNodeId {
        if dimensions.iter().all(Option::is_none) {
            return self.undefined();
        }

        let ty = self
            .list_type
            .clone()
            .map(|path| self.intern_constant(Value::Path(path)));
        let args = dimensions
            .iter()
            .flatten()
            .map(|dimension| Argument {
                key: None,
                value: Some(*dimension),
            })
            .collect();

        self.emit_instr(IrNode::New { ty, args })
    }

    fn lower_expr(&mut self, id: ExpressionId) -> IrNodeId {
        self.at_expr(id, |lowering| lowering.lower_expr_inner(id))
    }

    fn at_expr(&mut self, id: ExpressionId, lower: impl FnOnce(&mut Self) -> IrNodeId) -> IrNodeId {
        if self.depth >= 256 {
            return self.emit_instr(IrNode::Trap {
                reason: "expression nesting exceeds 256".into(),
            });
        }

        self.depth += 1;
        let outer = self.line;
        self.line = self.ast.expression_line_near(id, &mut self.line_hint).or(outer);
        let value = lower(self);
        // a statement's own nodes, like the branch on its condition, take its last expression's line
        self.line = outer.or(self.line);
        self.depth -= 1;

        value
    }

    fn lower_expr_inner(&mut self, id: ExpressionId) -> IrNodeId {
        let node = match self.ast.get_expr(id) {
            None => IrNode::Trap {
                reason: "missing AST expression".into(),
            },
            Some(Expression::Literal(literal)) => {
                return self.intern_constant(match literal {
                    Literal::Null => Value::Null,
                    Literal::Bool(b) => Value::Num(f32::from(*b)),
                    Literal::Num(n) => Value::Num(*n),
                    Literal::String(s) => Value::Text(base::types::decode_string(s)),
                    Literal::Resource(s) => Value::Resource(s.clone()),
                });
            },
            Some(Expression::ContextMacro(ContextMacro::Type)) => {
                let owner = self.current_owner.clone();
                return match owner == TreePath::default() {
                    true => self.undefined(),
                    false => self.intern_constant(Value::Path(owner)),
                };
            },
            Some(Expression::ContextMacro(ContextMacro::ImpliedType)) => {
                // TODO: Handle this someday
                return self.undefined();
            },
            Some(Expression::ContextMacro(ContextMacro::Proc)) => {
                return match self.current_proc.clone() {
                    Some(proc) => self.intern_constant(Value::Path(proc)),
                    None => self.undefined(),
                };
            },
            Some(Expression::Identifier(name)) => match (self.lookup(name), self.current_block) {
                (Some(var), Some(block)) => return self.read_variable(var, block),
                _ => {
                    let name = name.clone();
                    let pointer = self.named_variable(&name);

                    IrNode::Load { pointer }
                },
            },
            Some(Expression::Path(path)) => return self.intern_constant(Value::Path(path.clone())),
            Some(Expression::Builtin(Builtin::ThisProc)) if let Some(binding) = self.spawn_return => {
                return match self.current_block {
                    Some(block) => self.read_variable(binding, block),
                    None => self.undefined(),
                };
            },
            Some(Expression::Builtin(builtin)) => IrNode::Builtin(*builtin),
            Some(Expression::Grouped(inner)) => return self.lower_expr(*inner),
            Some(Expression::InterpString { chunks, expressions }) => {
                let chunks = chunks.iter().map(|s| base::types::decode_string(s)).collect();
                let values = expressions
                    .iter()
                    .map(|e| match e {
                        Some(e) => self.lower_expr(*e),
                        None => self.undefined(),
                    })
                    .collect();

                IrNode::Interpolate(Box::new(Interpolation { chunks, values }))
            },
            Some(Expression::Unary { op, operand }) => {
                if matches!(
                    op,
                    UnaryOp::PreIncrement | UnaryOp::PreDecrement | UnaryOp::PostIncrement | UnaryOp::PostDecrement
                ) {
                    return self.increment(*op, *operand);
                }

                let operand = self.lower_expr(*operand);

                IrNode::Unary { op: *op, operand }
            },
            Some(Expression::Binary { op, lhs_expr, rhs_expr }) => match op {
                // `locate(/obj/item) in loc` searches `loc` rather than testing membership
                BinaryOp::In
                    if let Some(Expression::Call { callee, args }) = self.ast.get_expr(*lhs_expr)
                        && matches!(self.ast.get_expr(*callee), Some(Expression::Identifier(name)) if name.as_str() == "locate")
                        && args.len() <= 1
                        && let Some(function) = self.call_target(*callee) =>
                {
                    // `locate() in loc` takes its type from the variable it is stored in
                    let mut lowered = match args.is_empty() {
                        true => vec![Argument { key: None, value: None }],
                        false => self.args(args),
                    };
                    let container = self.lower_expr(*rhs_expr);
                    lowered.push(Argument {
                        key: None,
                        value: Some(container),
                    });

                    IrNode::FunctionCall {
                        function,
                        args: lowered,
                    }
                },
                _ => return self.binary_chain(id),
            },
            Some(Expression::Assign {
                kind,
                lhs_expr,
                rhs_expr,
            }) => return self.assign(*kind, *lhs_expr, *rhs_expr),
            Some(Expression::Ternary {
                condition,
                true_expr,
                false_expr,
            }) => return self.ternary(*condition, *true_expr, *false_expr),
            Some(Expression::Field { .. } | Expression::Index { .. }) => return self.chain(id),
            Some(Expression::Call { callee, .. })
                if matches!(self.ast.get_expr(*callee), Some(Expression::Field { .. })) =>
            {
                return self.chain(id);
            },
            Some(Expression::Call { callee, args }) => {
                if matches!(self.ast.get_expr(*callee), Some(Expression::Identifier(name)) if name.as_str() == "nameof")
                    && let [argument] = args.as_slice()
                    && let Some(value) = argument.value
                    && let Some(name) = self.referenced_name(value)
                {
                    return self.intern_constant(Value::Text(name));
                }

                if matches!(self.ast.get_expr(*callee), Some(Expression::Identifier(name)) if name.as_str() == "text")
                    && let Some(format) = self.variadic_text(args)
                {
                    return format;
                }

                if matches!(self.ast.get_expr(*callee), Some(Expression::Identifier(name)) if name.as_str() == "initial")
                    && let [argument] = args.as_slice()
                    && let Some(value) = argument.value
                {
                    match self.ast.get_expr(value) {
                        Some(Expression::Field { object, name, .. }) => {
                            let object = self.lower_expr(*object);

                            return self.emit_instr(IrNode::Initial {
                                object: Some(object),
                                name: name.clone(),
                            });
                        },
                        Some(Expression::Identifier(name)) if self.lookup(name).is_none() => {
                            return self.emit_instr(IrNode::Initial {
                                object: None,
                                name: name.clone(),
                            });
                        },
                        _ => {},
                    }
                }
                match matches!(
                    self.ast.get_expr(*callee),
                    Some(Expression::Builtin(Builtin::SuperProc))
                ) {
                    true => {
                        let (args, forwards_extra_args) = if args.is_empty() {
                            let bindings = self.parameters.clone();
                            let block = self.current_block.unwrap_or(self.entry);
                            (
                                bindings
                                    .into_iter()
                                    .map(|binding| Argument {
                                        key: None,
                                        value: Some(self.read_variable(binding, block)),
                                    })
                                    .collect::<Vec<_>>(),
                                true,
                            )
                        } else {
                            (self.args(args), false)
                        };
                        IrNode::Super {
                            args,
                            forwards_extra_args,
                        }
                    },
                    false if let Some(function) = self.call_target(*callee) => {
                        if matches!(self.ast.get_expr(*callee), Some(Expression::Identifier(name)) if name.as_str() == "issaved")
                            && let [argument] = args.as_slice()
                            && let Some(value) = argument.value
                            && let Some((owner, name)) = self.issaved_operands(value)
                        {
                            return self.emit_instr(IrNode::FunctionCall {
                                function,
                                args: vec![
                                    Argument {
                                        key: None,
                                        value: Some(owner),
                                    },
                                    Argument {
                                        key: None,
                                        value: Some(name),
                                    },
                                ],
                            });
                        }

                        let mut lowered = self.args(args);
                        if matches!(self.ast.get_expr(*callee), Some(Expression::Identifier(name)) if name.as_str() == "locate")
                            && args.is_empty()
                        {
                            lowered.push(Argument { key: None, value: None });
                        }

                        IrNode::FunctionCall {
                            function,
                            args: lowered,
                        }
                    },
                    false => {
                        let callee = self.lower_expr(*callee);

                        IrNode::Call {
                            callee,
                            args: self.args(args),
                        }
                    },
                }
            },
            Some(Expression::New { type_expr, args }) => IrNode::New {
                ty: type_expr.map(|e| self.lower_expr(e)),
                args: self.args(args).into_boxed_slice(),
            },
            Some(Expression::ModifiedType { path, overrides }) => IrNode::ModifiedType {
                path: Box::new(path.clone()),
                overrides: overrides
                    .iter()
                    .map(|(n, e)| (n.clone(), self.lower_expr(*e)))
                    .collect(),
            },
            Some(Expression::List(args)) => IrNode::List(self.args(args)),
            Some(Expression::Pick(values)) => IrNode::Pick(
                values
                    .iter()
                    .map(|v| (v.weight.map(|e| self.lower_expr(e)), self.lower_expr(v.value)))
                    .collect(),
            ),
            Some(Expression::InRange {
                value,
                start,
                end,
                step,
            }) => IrNode::InRange {
                value: self.lower_expr(*value),
                start: self.lower_expr(*start),
                end: self.lower_expr(*end),
                step: step.map(|e| self.lower_expr(e)),
            },
            Some(Expression::Range { start, end, step }) => IrNode::Range {
                start: self.lower_expr(*start),
                end: self.lower_expr(*end),
                step: step.map(|e| self.lower_expr(e)),
            },
            Some(Expression::Input { .. }) => IrNode::Blocked("input"),
        };

        self.emit_instr(node)
    }

    fn increment(&mut self, op: UnaryOp, target: ExpressionId) -> IrNodeId {
        let mut chain = Chain::default();
        let place = self.place(target, &mut chain);
        let old = self.read_place(&place);
        // not `old + 1`, which appends to a list
        let new = self.emit_instr(IrNode::Unary { op, operand: old });
        self.write_place(&place, new);
        let value = match op {
            UnaryOp::PostIncrement | UnaryOp::PostDecrement => old,
            _ => new,
        };

        self.close_chain(chain, value)
    }

    /// `a + b + c + ...` nests on the left, however long it is
    fn binary_chain(&mut self, id: ExpressionId) -> IrNodeId {
        let ast = self.ast;
        let mut links = Vec::new();
        let mut first = id;
        while let Some(Expression::Binary { op, lhs_expr, rhs_expr }) = ast.get_expr(first) {
            // `locate() in a` is not a plain operator
            if first != id && *op == BinaryOp::In {
                break;
            }

            let outer = self.line;
            if first != id {
                self.line = ast.expression_line_near(first, &mut self.line_hint).or(outer);
            }

            let temp = matches!(op, BinaryOp::LogicalAnd | BinaryOp::LogicalOr).then(|| self.short_circuit_temp(*op));
            links.push((*op, temp, *rhs_expr, outer));
            first = *lhs_expr;
        }

        let mut value = self.lower_expr(first);
        while let Some((op, temp, rhs_expr, outer)) = links.pop() {
            value = match temp {
                Some(temp) => self.short_circuit(op, temp, value, |lowering| lowering.lower_expr(rhs_expr)),
                None => {
                    let rhs = self.lower_expr(rhs_expr);

                    self.emit_instr(IrNode::Binary { op, lhs: value, rhs })
                },
            };
            if !links.is_empty() {
                self.line = outer.or(self.line);
            }
        }

        value
    }

    fn short_circuit_temp(&mut self, op: BinaryOp) -> BindingId {
        self.declare_temp(match op {
            BinaryOp::LogicalAnd => "$and",
            _ => "$or",
        })
    }

    fn short_circuit(
        &mut self, op: BinaryOp, temp: BindingId, lhs: IrNodeId, rhs: impl FnOnce(&mut Self) -> IrNodeId,
    ) -> IrNodeId {
        let Some(block) = self.current_block else {
            return lhs;
        };
        self.write_variable(temp, block, lhs);

        let rest = self.make_block();
        let merge = self.make_block();
        self.selection_merge(merge);
        let (true_block, false_block) = match op {
            BinaryOp::LogicalAnd => (rest, merge),
            _ => (merge, rest),
        };
        self.terminate_current_block(IrNode::ConditionalBranch {
            condition: lhs,
            true_block,
            false_block,
        });
        self.seal_block(rest);

        self.set_current_block(rest);
        let rhs = rhs(self);
        if let Some(block) = self.current_block {
            self.write_variable(temp, block, rhs);
        }
        self.terminate_current_block(IrNode::Branch(merge));

        self.seal_block(merge);
        self.set_current_block(merge);

        self.read_variable(temp, merge)
    }

    /// `a.b[c].d()`
    fn chain(&mut self, id: ExpressionId) -> IrNodeId {
        let mut chain = Chain::default();
        let value = self.chain_link(id, true, &mut chain);

        self.close_chain(chain, value)
    }

    fn chain_link(&mut self, id: ExpressionId, is_last: bool, chain: &mut Chain) -> IrNodeId {
        let ast = self.ast;
        match ast.get_expr(id) {
            Some(Expression::Field { object, name, access }) => {
                // nothing is left to skip after the last link, so the access checks for null itself
                let is_checked = access.is_safe() && !is_last;
                let object = self.receiver(*object, is_checked, chain);

                self.emit_instr(IrNode::AccessField {
                    object,
                    name: name.clone(),
                    access: if is_checked { access.unchecked() } else { *access },
                })
            },
            Some(Expression::Index {
                object,
                index,
                conditional,
            }) => {
                let is_plain = matches!(
                    ast.get_expr(*index),
                    Some(Expression::Literal(_) | Expression::Identifier(_))
                );
                let is_checked = *conditional && !(is_last && is_plain);
                let object = self.receiver(*object, is_checked, chain);
                let index = self.lower_expr(*index);

                self.emit_instr(IrNode::Index {
                    object,
                    index,
                    conditional: *conditional && !is_checked,
                })
            },
            Some(Expression::Call { callee, args })
                if matches!(ast.get_expr(*callee), Some(Expression::Field { .. })) =>
            {
                let is_last = is_last && args.is_empty();
                let callee = self.at_expr(*callee, |lowering| lowering.chain_link(*callee, is_last, chain));
                let args = self.args(args);

                self.emit_instr(IrNode::Call { callee, args })
            },
            _ => self.lower_expr_inner(id),
        }
    }

    fn receiver(&mut self, id: ExpressionId, is_checked: bool, chain: &mut Chain) -> IrNodeId {
        if let Some((receiver, value)) = chain.receiver
            && receiver == id
        {
            return value;
        }

        let value = self.at_expr(id, |lowering| lowering.chain_link(id, false, chain));
        if is_checked {
            self.open_link(value, chain);
        }

        value
    }

    /// A null `a` in `a?.b.c` makes the whole chain null and skips the rest of it
    fn open_link(&mut self, object: IrNodeId, chain: &mut Chain) {
        let Some(block) = self.current_block else {
            return;
        };
        let value = self.declare_temp("$chain");
        let null = self.undefined();
        self.write_variable(value, block, null);

        let is_present = self.emit_instr(IrNode::Binary {
            op: BinaryOp::CompNotEq,
            lhs: object,
            rhs: null,
        });
        let rest = self.make_block();
        let merge = self.make_block();
        self.selection_merge(merge);
        self.terminate_current_block(IrNode::ConditionalBranch {
            condition: is_present,
            true_block: rest,
            false_block: merge,
        });
        self.seal_block(rest);
        self.set_current_block(rest);

        chain.links.push(SafeLink { value, merge });
    }

    fn close_chain(&mut self, chain: Chain, mut value: IrNodeId) -> IrNodeId {
        for link in chain.links.into_iter().rev() {
            if let Some(block) = self.current_block {
                self.write_variable(link.value, block, value);
            }

            self.terminate_current_block(IrNode::Branch(link.merge));

            self.seal_block(link.merge);
            self.set_current_block(link.merge);
            value = self.read_variable(link.value, link.merge);
        }

        value
    }

    fn last_safe_receiver(&self, mut id: ExpressionId) -> Option<ExpressionId> {
        loop {
            let (receiver, is_safe) = match self.ast.get_expr(id)? {
                Expression::Field { object, access, .. } => (*object, access.is_safe()),
                Expression::Index {
                    object, conditional, ..
                } => (*object, *conditional),
                Expression::Call { callee, .. } => (*callee, false),
                _ => return None,
            };
            if is_safe {
                return Some(receiver);
            }

            id = receiver;
        }
    }

    fn place(&mut self, target: ExpressionId, chain: &mut Chain) -> Place {
        let ast = self.ast;
        match ast.get_expr(target) {
            Some(Expression::Field { object, name, access }) => Place::Field {
                object: self.receiver(*object, access.is_safe(), chain),
                name: name.clone(),
                access: access.unchecked(),
            },
            Some(Expression::Index {
                object,
                index,
                conditional,
            }) => Place::Index {
                object: self.receiver(*object, *conditional, chain),
                index: self.lower_expr(*index),
            },
            // `(a.b)++`
            Some(Expression::Grouped(inner)) => self.place(*inner, chain),
            _ => Place::Variable(target),
        }
    }

    fn read_place(&mut self, place: &Place) -> IrNodeId {
        match place {
            Place::Field { object, name, access } => self.emit_instr(IrNode::AccessField {
                object: *object,
                name: name.clone(),
                access: *access,
            }),
            Place::Index { object, index } => self.emit_instr(IrNode::Index {
                object: *object,
                index: *index,
                conditional: false,
            }),
            Place::Variable(target) => self.lower_expr(*target),
        }
    }

    fn ternary(&mut self, condition: ExpressionId, true_expr: ExpressionId, false_expr: ExpressionId) -> IrNodeId {
        let temp = self.declare_temp("$ternary");
        let condition = self.lower_expr(condition);
        let yes = self.make_block();
        let no = self.make_block();
        let merge = self.make_block();

        self.selection_merge(merge);
        self.terminate_current_block(IrNode::ConditionalBranch {
            condition,
            true_block: yes,
            false_block: no,
        });
        self.seal_block(yes);
        self.seal_block(no);

        for (block, expression) in [(yes, true_expr), (no, false_expr)] {
            self.set_current_block(block);
            let value = self.lower_expr(expression);
            if let Some(block) = self.current_block {
                self.write_variable(temp, block, value);
            }
            self.terminate_current_block(IrNode::Branch(merge));
        }

        self.seal_block(merge);
        self.set_current_block(merge);

        self.read_variable(temp, merge)
    }

    fn assign(&mut self, kind: ast::AssignmentKind, lhs_expr: ExpressionId, rhs_expr: ExpressionId) -> IrNodeId {
        use ast::AssignmentKind as Kind;

        let mut chain = Chain::default();
        let short_circuit = match kind {
            Kind::LogicalAndSet => Some(BinaryOp::LogicalAnd),
            Kind::LogicalOrSet => Some(BinaryOp::LogicalOr),
            _ => None,
        };

        // `a ||= b` only evaluates and stores `b` when `a` is false
        if let Some(op) = short_circuit {
            let place = self.place(lhs_expr, &mut chain);
            let temp = self.short_circuit_temp(op);
            let old = self.read_place(&place);
            let value = self.short_circuit(op, temp, old, |lowering| {
                let value = lowering.lower_expr(rhs_expr);
                lowering.imply_type(value, lhs_expr);

                lowering.write_place(&place, value)
            });

            return self.close_chain(chain, value);
        }

        // `a?.b.c = d` checks `a`, then evaluates `d`, then reads `b`
        if let Some(receiver) = self.last_safe_receiver(lhs_expr) {
            let value = self.receiver(receiver, true, &mut chain);
            chain.receiver = Some((receiver, value));
        }

        let rhs = self.lower_expr(rhs_expr);
        let place = self.place(lhs_expr, &mut chain);
        let value = match compound(kind) {
            None => rhs,
            Some(op) => {
                let lhs = self.read_place(&place);

                self.emit_instr(IrNode::CompoundBinary { op, lhs, rhs })
            },
        };
        self.imply_type(value, lhs_expr);
        let value = self.write_place(&place, value);

        self.close_chain(chain, value)
    }

    /// `a = new` builds the type that `a` is declared with
    fn imply_type(&mut self, value: IrNodeId, target: ExpressionId) {
        let inferred = match self.ast.get_expr(target) {
            Some(Expression::Identifier(name)) => self
                .lookup(name)
                .and_then(|binding| self.vars.get(binding.0 as usize))
                .and_then(|spec| spec.var_type.clone())
                .or_else(|| self.defer_implied_type(value, name)),
            Some(Expression::Field { object, name, .. })
                if matches!(self.ast.get_expr(*object), Some(Expression::Builtin(Builtin::Src))) =>
            {
                self.defer_implied_type(value, name)
            },
            Some(Expression::Field { object, name, .. })
                if matches!(self.ast.get_expr(*object), Some(Expression::Builtin(Builtin::Global))) =>
            {
                self.defer_implied_type_in(value, name, TreePath::default())
            },
            _ => None,
        };

        self.set_implied_type(value, inferred);
    }

    fn defer_implied_type(&mut self, value: IrNodeId, name: &Identifier) -> Option<TreePath> {
        self.defer_implied_type_in(value, name, self.current_owner.clone())
    }

    fn defer_implied_type_in(&mut self, value: IrNodeId, name: &Identifier, owner: TreePath) -> Option<TreePath> {
        if self.is_implicitly_typed(value) {
            self.unresolved_types.push(UnresolvedType {
                owner,
                name: name.clone(),
                node: value,
            });
        }

        None
    }

    fn set_implied_type(&mut self, value: IrNodeId, inferred: Option<TreePath>) {
        if !self.is_implicitly_typed(value) {
            return;
        }

        let Some(inferred) = inferred else {
            return;
        };

        let ty = self.intern_constant(Value::Path(inferred));

        match self.module.nodes.get_mut(value.0 as usize) {
            Some(IrNode::New { ty: target, .. }) => *target = Some(ty),
            Some(IrNode::FunctionCall { args, .. }) => args[0].value = Some(ty),
            _ => {},
        }
    }

    fn is_implicitly_typed(&self, value: IrNodeId) -> bool {
        match self.module.node(value) {
            Some(IrNode::New { ty: None, .. }) => true,
            Some(IrNode::FunctionCall { function, args }) => {
                matches!(self.module.node(*function), Some(IrNode::ExternalFunction(name)) if name.as_str() == "locate")
                    && args
                        .first()
                        .is_some_and(|argument| argument.key.is_none() && argument.value.is_none())
            },
            _ => false,
        }
    }

    /// `/datum/foo/proc/bar` and `type::bar` and `src.bar` all name `bar`.
    fn referenced_name(&self, expression: ExpressionId) -> Option<String> {
        match self.ast.get_expr(expression)? {
            Expression::Path(path) => path.name().map(Identifier::to_string),
            Expression::Field { name, .. } | Expression::Identifier(name) => Some(name.to_string()),
            Expression::ContextMacro(ContextMacro::Proc) => {
                self.current_proc.as_ref()?.name().map(Identifier::to_string)
            },
            _ => None,
        }
    }

    fn store(&mut self, target: ExpressionId, value: IrNodeId) {
        let mut chain = Chain::default();
        let place = self.place(target, &mut chain);
        let value = self.write_place(&place, value);
        self.close_chain(chain, value);
    }

    fn write_place(&mut self, place: &Place, value: IrNodeId) -> IrNodeId {
        match place {
            Place::Field { object, name, access } => {
                self.emit_instr(IrNode::SetField {
                    object: *object,
                    name: name.clone(),
                    access: *access,
                    value,
                });
            },
            Place::Index { object, index } => {
                self.emit_instr(IrNode::SetIndex {
                    object: *object,
                    index: *index,
                    value,
                });
            },
            Place::Variable(target) => self.store_variable(*target, value),
        }

        value
    }

    fn store_variable(&mut self, target: ExpressionId, value: IrNodeId) {
        match self.ast.get_expr(target) {
            Some(Expression::Identifier(name)) => match (self.lookup(name), self.current_block) {
                (Some(var), Some(block)) => self.write_variable(var, block, value),
                _ => {
                    let name = name.clone();
                    let pointer = self.named_variable(&name);
                    self.emit_instr(IrNode::Store { pointer, value });
                },
            },
            Some(Expression::Builtin(Builtin::ThisProc)) if let Some(binding) = self.spawn_return => {
                if let Some(block) = self.current_block {
                    self.write_variable(binding, block, value);
                }
            },
            Some(Expression::Builtin(builtin)) => {
                self.emit_instr(IrNode::StoreBuiltin {
                    builtin: *builtin,
                    value,
                });
            },
            _ => {
                self.emit_instr(IrNode::Trap {
                    reason: "assignment to a non-place".into(),
                });
            },
        }
    }

    fn lower_statements(&mut self, body: &[Statement]) {
        if self.depth >= 256 {
            self.emit_instr(IrNode::Trap {
                reason: "statement nesting exceeds 256".into(),
            });

            return;
        }

        self.depth += 1;
        self.scopes.push(FxHashMap::default());
        for statement in body {
            if self.current_block.is_none() && !matches!(statement, Statement::Label { .. }) {
                continue;
            }

            self.lower_stmt(statement, None);
        }
        self.scopes.pop();
        self.depth -= 1;
    }

    fn lower_stmt(&mut self, stmt: &Statement, label: Option<&Identifier>) {
        self.line = None;
        match stmt {
            Statement::Setting { .. } | Statement::Empty => {},
            Statement::Output { target, value } => {
                let target = self.lower_output_target(*target);
                let value = self.lower_expr(*value);
                self.emit_instr(IrNode::Output { target, value });
            },
            Statement::Input { .. } => {
                self.emit_instr(IrNode::Blocked("input"));
            },
            Statement::Expression(e) => {
                self.lower_expr(*e);
            },
            Statement::Var { spec, initializer, .. } => {
                let spec = self.spec(spec);
                let inferred = spec.var_type.clone();
                let dimensions = spec.dimensions.clone();
                let var = self.declare_var(spec);
                let value = match initializer {
                    Some(e) => self.lower_expr(*e),
                    None if dimensions.is_empty() => self.undefined(),
                    None => self.declared_array(&dimensions),
                };
                self.set_implied_type(value, inferred);
                if let Some(block) = self.current_block {
                    if let Some(pointer) = self.stored_bindings.get(&var).copied() {
                        self.emit_instr(IrNode::Initialize { pointer, value });
                    } else {
                        self.write_variable(var, block, value);
                    }
                }
            },
            Statement::Return(e) => {
                let value = e.map(|e| self.lower_expr(e));
                match self.spawn_return {
                    Some(_) => self.terminate_current_block(IrNode::EndSpawn),
                    None => self.terminate_current_block(IrNode::Return(value)),
                }
            },
            Statement::If { branches, else_branch } => {
                let merge = self.make_block();

                for (condition, body) in branches {
                    let condition = self.lower_expr(*condition);
                    let taken = self.make_block();
                    let next = self.make_block();
                    self.selection_merge(merge);
                    self.terminate_current_block(IrNode::ConditionalBranch {
                        condition,
                        true_block: taken,
                        false_block: next,
                    });
                    self.seal_block(taken);
                    self.seal_block(next);

                    self.set_current_block(taken);
                    self.lower_statements(body);
                    self.terminate_current_block(IrNode::Branch(merge));

                    self.set_current_block(next);
                }

                if let Some(body) = else_branch {
                    self.lower_statements(body);
                }

                self.terminate_current_block(IrNode::Branch(merge));
                self.seal_block(merge);
                self.resume(merge);
            },
            Statement::While { condition, body } => {
                let header = self.make_block();
                let taken = self.make_block();
                let exit = self.make_block();
                self.terminate_current_block(IrNode::Branch(header));

                self.set_current_block(header);
                let condition = self.lower_expr(*condition);
                self.enter_loop(label, header, header, exit);
                self.terminate_current_block(IrNode::ConditionalBranch {
                    condition,
                    true_block: taken,
                    false_block: exit,
                });
                self.seal_block(taken);

                self.set_current_block(taken);
                self.lower_statements(body);
                self.terminate_current_block(IrNode::Branch(header));
                self.controls.pop();
                self.seal_block(header);

                self.seal_block(exit);
                self.resume(exit);
            },
            Statement::DoWhile { condition, body } => {
                let header = self.make_block();
                let taken = self.make_block();
                let latch = self.make_block();
                let exit = self.make_block();
                self.terminate_current_block(IrNode::Branch(header));

                self.set_current_block(header);
                self.enter_loop(label, header, latch, exit);
                self.terminate_current_block(IrNode::Branch(taken));
                self.seal_block(taken);

                self.set_current_block(taken);
                self.lower_statements(body);
                self.terminate_current_block(IrNode::Branch(latch));
                self.controls.pop();
                self.seal_block(latch);

                self.set_current_block(latch);
                let condition = self.lower_expr(*condition);
                self.terminate_current_block(IrNode::ConditionalBranch {
                    condition,
                    true_block: header,
                    false_block: exit,
                });
                self.seal_block(header);

                self.seal_block(exit);
                self.resume(exit);
            },
            Statement::For(header) => {
                self.scopes.push(FxHashMap::default());
                match header.as_ref() {
                    ForLoop::Standard {
                        init,
                        condition,
                        step,
                        body,
                    } => self.for_standard(label, init.as_deref(), *condition, step.as_deref(), body),
                    ForLoop::List { key, value, list, body } => self.for_list(label, key, value, *list, body),
                    ForLoop::Range {
                        variable,
                        start,
                        end,
                        step,
                        body,
                    } => self.for_range(label, variable, *start, *end, *step, body),
                }
                self.scopes.pop();
            },
            Statement::Switch { value, cases, default } => {
                let subject = self.lower_expr(*value);
                let merge = self.make_block();

                for case in cases {
                    let condition = self.case_condition(subject, &case.values);
                    let taken = self.make_block();
                    let next = self.make_block();
                    self.selection_merge(merge);
                    self.terminate_current_block(IrNode::ConditionalBranch {
                        condition,
                        true_block: taken,
                        false_block: next,
                    });
                    self.seal_block(taken);
                    self.seal_block(next);

                    self.set_current_block(taken);
                    self.lower_statements(&case.body);
                    self.terminate_current_block(IrNode::Branch(merge));

                    self.set_current_block(next);
                }

                if let Some(body) = default {
                    self.lower_statements(body);
                }

                self.terminate_current_block(IrNode::Branch(merge));
                self.seal_block(merge);
                self.resume(merge);
            },
            Statement::Spawn { delay, body } => {
                if let Some(delay) = delay {
                    let value = self.lower_expr(*delay);

                    // speecial case for spawn with immediate delays
                    // fuckass language
                    if is_immediate_spawn(self.ast, Some(*delay)) {
                        self.lower_immediate_spawn(value, body);
                    }
                }
            },
            Statement::TryCatch {
                try_body,
                catch_param,
                catch_body,
            } => {
                let merge = self.make_block();
                self.try_regions.push(TryRegion {
                    first_binding: BindingId(self.vars.len() as u32),
                    assigned: Vec::new(),
                });
                let body = self.lower_region(merge, |this| this.lower_statements(try_body));
                let assigned = self.try_regions.pop().map(|region| region.assigned).unwrap_or_default();

                // the body's stores only cover what it assigned, so the slots start from the values
                // the try was entered with
                if let Some(block) = self.current_block {
                    for var in &assigned {
                        let value = self.read_variable(*var, block);
                        let pointer = self.try_slot(*var);
                        self.emit_instr(IrNode::Store { pointer, value });
                    }
                }

                self.scopes.push(FxHashMap::default());
                let catch_binding = catch_param.as_ref().map(|s| {
                    let spec = self.spec(s);
                    self.declare_var(spec)
                });
                let catch = self.lower_region(merge, |this| {
                    let Some(catch) = this.current_block else {
                        return;
                    };

                    // an outer try's slot is this same slot, so the loaded value needs no store
                    for var in assigned {
                        let pointer = this.try_slot(var);
                        let value = this.emit_instr(IrNode::Load { pointer });
                        this.current_def.insert((var, catch), value);
                    }

                    if let Some(binding) = catch_binding {
                        let value = this.emit_instr(IrNode::CatchValue);
                        this.write_variable(binding, catch, value);
                    }

                    this.lower_statements(catch_body);
                });
                self.scopes.pop();

                self.terminate_current_block(IrNode::TryCatch { body, catch });
                self.seal_block(merge);
                self.resume(merge);
            },
            Statement::Throw(e) => {
                let value = self.lower_expr(*e);
                self.emit_instr(IrNode::Throw(value));
            },
            Statement::Del(e) => {
                let value = self.lower_expr(*e);
                self.emit_instr(IrNode::Del(value));
            },
            Statement::Break(name) => match self.break_target(name) {
                Some((block, region_depth)) => self.branch_out(block, region_depth),
                None => {
                    self.emit_instr(IrNode::Trap {
                        reason: "break outside loop".into(),
                    });
                },
            },
            Statement::Continue(name) => match self.continue_target(name) {
                Some((block, region_depth)) => self.branch_out(block, region_depth),
                None => {
                    self.emit_instr(IrNode::Trap {
                        reason: "continue outside loop".into(),
                    });
                },
            },
            Statement::Goto(name) => {
                let label = self.named_block(name);
                match self.label_regions.get(&label) {
                    Some(regions) => {
                        let node = region_exit(&self.regions, regions, label);
                        self.terminate_current_block(node);
                    },
                    None => {
                        // the label's regions are known once it is defined, which patches this branch
                        if let Some(block) = self.current_block {
                            self.terminate_current_block(IrNode::Branch(label));
                            if let Some(branch) = self.module.block(block).and_then(<[IrNodeId]>::last) {
                                self.pending_gotos.push(PendingGoto {
                                    branch: *branch,
                                    block,
                                    target: label,
                                    regions: self.regions.clone(),
                                });
                            }
                        }
                    },
                }
            },
            Statement::Label { name, body } => {
                let block = self.define_label(name);
                self.fall_through(block);

                match body.split_first() {
                    Some((only @ (Statement::While { .. } | Statement::DoWhile { .. } | Statement::For(_)), [])) => {
                        self.lower_stmt(only, Some(name));
                    },
                    _ => {
                        let exit = self.make_block();
                        self.controls.push(ControlTarget {
                            name: Some(name.clone()),
                            break_block: exit,
                            continue_block: None,
                            region_depth: self.regions.len(),
                        });
                        self.lower_statements(body);
                        self.terminate_current_block(IrNode::Branch(exit));
                        self.controls.pop();
                        self.seal_block(exit);
                        self.resume(exit);
                    },
                }
            },
        }
    }

    fn lower_immediate_spawn(&mut self, delay: IrNodeId, body: &[Statement]) {
        let taken = self.make_block();
        let merge = self.make_block();
        let zero = self.intern_constant(Value::Num(0.0));
        let condition = self.emit_instr(IrNode::Binary {
            op: BinaryOp::CompLess,
            lhs: delay,
            rhs: zero,
        });
        self.selection_merge(merge);
        self.terminate_current_block(IrNode::ConditionalBranch {
            condition,
            true_block: taken,
            false_block: merge,
        });
        self.seal_block(taken);
        self.set_current_block(taken);

        let spawn_body = self.make_block();
        self.preds.entry(spawn_body).or_default().push(taken);
        self.seal_block(spawn_body);
        self.set_current_block(spawn_body);

        // a spawn copies the proc's locals, but shares the objects and lists they reference
        //
        // shadow visible bindings instead of restoring them afterward, including when a body faults
        // note for me: this is literally `[=]() mutable { ... }();`
        let bindings = self
            .vars
            .iter()
            .enumerate()
            .filter(|(index, spec)| {
                !spec.modifiers.is_static && self.lookup(&spec.name) == Some(BindingId(*index as u32))
            })
            .map(|(index, spec)| (BindingId(index as u32), spec.clone()))
            .collect::<Vec<_>>();
        self.scopes.push(FxHashMap::default());
        let mut copies = FxHashMap::default();
        for (binding, spec) in bindings {
            let value = self.read_variable(binding, spawn_body);
            let copy = self.declare_var(spec);
            self.write_variable(copy, spawn_body, value);
            copies.insert(binding, copy);
        }

        let this = match self.spawn_return {
            Some(binding) => self.read_variable(binding, spawn_body),
            None => self.emit_instr(IrNode::Builtin(Builtin::ThisProc)),
        };
        let dot_copy = self.declare_temp("$spawn_return");
        self.write_variable(dot_copy, spawn_body, this);

        let parent_spawn_return = self.spawn_return.replace(dot_copy);
        let spawn_parameters = self
            .parameters
            .iter()
            .map(|binding| copies.get(binding).copied().unwrap_or(*binding))
            .collect();
        let parent_parameters = std::mem::replace(&mut self.parameters, spawn_parameters);
        let parent_controls = std::mem::take(&mut self.controls);
        let parent_labels = std::mem::take(&mut self.named_blocks);
        let parent_defined_labels = std::mem::take(&mut self.defined_named_blocks);
        self.lower_statements(body);
        self.terminate_current_block(IrNode::EndSpawn);
        let labels = self
            .named_blocks
            .values()
            .copied()
            .chain(self.defined_named_blocks.iter().copied())
            .collect::<FxHashSet<_>>();
        for label in labels {
            self.seal_block(label);
        }

        self.named_blocks = parent_labels;
        self.defined_named_blocks = parent_defined_labels;
        self.controls = parent_controls;
        self.parameters = parent_parameters;
        self.spawn_return = parent_spawn_return;
        self.scopes.pop();

        self.set_current_block(taken);
        self.terminate_current_block(IrNode::Spawn {
            body: spawn_body,
            merge,
        });
        self.seal_block(merge);
        self.resume(merge);
    }

    fn lower_output_target(&mut self, id: ExpressionId) -> OutputTarget {
        match self.ast.get_expr(id) {
            Some(Expression::Grouped(inner)) => self.lower_output_target(*inner),
            Some(Expression::Field { object, name, access }) => {
                let object = self.lower_expr(*object);

                OutputTarget::Field {
                    object,
                    name: name.clone(),
                    access: *access,
                }
            },
            Some(Expression::Index {
                object,
                index,
                conditional,
            }) => {
                let object = self.lower_expr(*object);
                let index = self.lower_expr(*index);

                OutputTarget::Index {
                    object,
                    index,
                    conditional: *conditional,
                }
            },
            _ => OutputTarget::Value(self.lower_expr(id)),
        }
    }

    fn case_condition(&mut self, subject: IrNodeId, values: &[ast::SwitchValue]) -> IrNodeId {
        let mut condition = None;

        for value in values {
            let test = match value {
                ast::SwitchValue::Value(e) => {
                    let rhs = self.lower_expr(*e);

                    self.emit_instr(IrNode::Binary {
                        op: BinaryOp::CompEq,
                        lhs: subject,
                        rhs,
                    })
                },
                ast::SwitchValue::Range(a, b) => {
                    let start = self.lower_expr(*a);
                    let end = self.lower_expr(*b);

                    self.emit_instr(IrNode::InRange {
                        value: subject,
                        start,
                        end,
                        step: None,
                    })
                },
            };
            condition = Some(match condition {
                None => test,
                Some(lhs) => self.emit_instr(IrNode::Binary {
                    op: BinaryOp::LogicalOr,
                    lhs,
                    rhs: test,
                }),
            });
        }

        condition.unwrap_or_else(|| self.intern_constant(Value::Num(0.0)))
    }

    fn for_standard(
        &mut self, label: Option<&Identifier>, init: Option<&Statement>, condition: Option<ExpressionId>,
        step: Option<&Statement>, body: &[Statement],
    ) {
        if let Some(init) = init {
            self.lower_stmt(init, None);
        }

        let header = self.make_block();
        let taken = self.make_block();
        let stepping = self.make_block();
        let exit = self.make_block();
        self.terminate_current_block(IrNode::Branch(header));

        self.set_current_block(header);
        match condition {
            Some(condition) => {
                let condition = self.lower_expr(condition);
                self.enter_loop(label, header, stepping, exit);
                self.terminate_current_block(IrNode::ConditionalBranch {
                    condition,
                    true_block: taken,
                    false_block: exit,
                });
            },
            None => {
                self.enter_loop(label, header, stepping, exit);
                self.terminate_current_block(IrNode::Branch(taken));
            },
        }
        self.seal_block(taken);

        self.set_current_block(taken);
        self.lower_statements(body);
        self.terminate_current_block(IrNode::Branch(stepping));
        self.controls.pop();
        self.seal_block(stepping);

        self.set_current_block(stepping);
        if let Some(step) = step {
            self.lower_stmt(step, None);
        }
        self.terminate_current_block(IrNode::Branch(header));
        self.seal_block(header);

        self.seal_block(exit);
        self.resume(exit);
    }

    fn for_list(
        &mut self, label: Option<&Identifier>, key: &Option<ast::LoopBinding>, value: &ast::LoopBinding,
        list: Option<ExpressionId>, body: &[Statement],
    ) {
        let list = match list {
            Some(list) => self.lower_expr(list),
            None => self.undefined(),
        };
        let value_var = self.binding(value);
        let key_var = key.as_ref().map(|key| self.binding(key));
        // `for(var/obj/O as anything in L)` keeps every entry, not only the objs
        let ty = match value {
            ast::LoopBinding::Declare(spec) => {
                let is_unfiltered = spec
                    .as_type
                    .as_ref()
                    .is_some_and(|as_type| as_type.flags.contains(InputType::ANYTHING));

                spec.var_type.clone().filter(|_| !is_unfiltered)
            },
            ast::LoopBinding::Assign { .. } => None,
        };
        let iterator = self.emit_instr(IrNode::IterInit {
            list,
            ty: ty.map(Box::new),
            value_is_associated: key.is_some(),
        });

        let header = self.make_block();
        let taken = self.make_block();
        let exhausted = self.make_block();
        let exit = self.make_block();
        self.terminate_current_block(IrNode::Branch(header));

        self.set_current_block(header);
        let condition = self.emit_instr(IrNode::IterNext(iterator));
        self.enter_loop(label, header, header, exit);
        self.terminate_current_block(IrNode::ConditionalBranch {
            condition,
            true_block: taken,
            false_block: exhausted,
        });
        self.seal_block(taken);
        self.seal_block(exhausted);

        // a loop that runs out leaves null in its variables, `break` keeps the entry
        self.set_current_block(exhausted);
        let null = self.undefined();
        self.write_loop_slot(value_var, exhausted, null);
        if let Some(key_var) = key_var {
            self.write_loop_slot(key_var, exhausted, null);
        }
        self.terminate_current_block(IrNode::Branch(exit));

        self.set_current_block(taken);
        let next = self.emit_instr(IrNode::IterValue(iterator));
        self.write_loop_slot(value_var, taken, next);
        if let Some(key_var) = key_var {
            let next = self.emit_instr(IrNode::IterKey(iterator));
            self.write_loop_slot(key_var, taken, next);
        }
        self.lower_statements(body);
        self.terminate_current_block(IrNode::Branch(header));
        self.controls.pop();
        self.seal_block(header);

        self.seal_block(exit);
        self.resume(exit);
    }

    fn for_range(
        &mut self, label: Option<&Identifier>, variable: &ast::LoopBinding, start: ExpressionId, end: ExpressionId,
        step: Option<ExpressionId>, body: &[Statement],
    ) {
        let var = self.binding(variable);
        // the body may write the loop variable without changing which values the loop visits
        let counter = self.declare_temp("$range_counter");
        let start = self.lower_expr(start);
        let end = self.lower_expr(end);
        let step = match step {
            Some(step) => self.lower_expr(step),
            None => self.intern_constant(Value::Num(1.0)),
        };
        if let Some(block) = self.current_block {
            self.write_variable(counter, block, start);
        }

        let header = self.make_block();
        let taken = self.make_block();
        let stepping = self.make_block();
        let exit = self.make_block();
        self.terminate_current_block(IrNode::Branch(header));

        self.set_current_block(header);
        let current = self.read_variable(counter, header);
        let condition = self.emit_instr(IrNode::RangeTest { current, end, step });
        self.enter_loop(label, header, stepping, exit);
        self.terminate_current_block(IrNode::ConditionalBranch {
            condition,
            true_block: taken,
            false_block: exit,
        });
        self.seal_block(taken);

        self.set_current_block(taken);
        self.write_loop_slot(var, taken, current);
        self.lower_statements(body);
        self.terminate_current_block(IrNode::Branch(stepping));
        self.controls.pop();
        self.seal_block(stepping);

        self.set_current_block(stepping);
        let current = self.read_variable(counter, stepping);
        let next = self.emit_instr(IrNode::Binary {
            op: BinaryOp::Add,
            lhs: current,
            rhs: step,
        });
        self.write_variable(counter, stepping, next);
        self.terminate_current_block(IrNode::Branch(header));
        self.seal_block(header);

        self.seal_block(exit);
        self.resume(exit);
    }

    fn binding(&mut self, binding: &ast::LoopBinding) -> LoopSlot {
        match binding {
            ast::LoopBinding::Declare(spec) => {
                let spec = self.spec(spec);

                LoopSlot::Local(self.declare_var(spec))
            },
            ast::LoopBinding::Assign { target, .. } => LoopSlot::Place(*target),
        }
    }

    fn write_loop_slot(&mut self, slot: LoopSlot, block: IrNodeId, value: IrNodeId) {
        match slot {
            LoopSlot::Local(var) => self.write_variable(var, block, value),
            LoopSlot::Place(target) => self.store(target, value),
        }
    }

    fn tag_embedded_icons(&mut self) {
        let embed_icon_calls = self
            .module
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(id, node)| {
                let IrNode::FunctionCall { function, args } = node else {
                    return None;
                };

                if self.module.called_intrinsic(*function) != Some(Intrinsic::DemirEmbedIcon) {
                    return None;
                }

                let base64_data = args.first()?.value?;
                let Some(IrNode::Constant(base64)) = self.module.node(base64_data) else {
                    return None;
                };

                let Value::Text(data) = &**base64 else {
                    return None;
                };

                Some((IrNodeId(id as u32), data.clone()))
            })
            .collect::<Vec<_>>();

        let replacements = embed_icon_calls
            .into_iter()
            .map(|(call, data)| {
                let name = embedded_icon_name(&data);
                let constant = self.intern_constant(Value::Resource(name.clone()));
                self.module.embedded_icons.insert(name, data);

                (call, constant)
            })
            .collect::<FxHashMap<_, _>>();

        if replacements.is_empty() {
            return;
        }

        opt::replace_all_uses(&mut self.module, &replacements);
        for node in &mut self.module.nodes {
            if let IrNode::Label(instructions) = node {
                instructions.retain(|instruction| !replacements.contains_key(instruction));
            }
        }

        for call in replacements.keys() {
            self.module.nodes[call.0 as usize] = IrNode::Noop;
        }
    }
}

fn embedded_icon_name(data: &str) -> String {
    format!("demir-embed/{:016x}.dmi", FxBuildHasher.hash_one(data))
}

#[derive(Clone, Copy)]
enum LoopSlot {
    Local(BindingId),
    Place(ExpressionId),
}

#[derive(Default)]
struct Chain {
    links: Vec<SafeLink>,
    /// evaluated before the right side of an assignment
    receiver: Option<(ExpressionId, IrNodeId)>,
}

/// An open `?.` or `?[`
struct SafeLink {
    value: BindingId,
    merge: IrNodeId,
}

/// The target of an assignment, with its receiver and index already evaluated
enum Place {
    Field {
        object: IrNodeId,
        name: Identifier,
        access: AccessKind,
    },
    Index {
        object: IrNodeId,
        index: IrNodeId,
    },
    Variable(ExpressionId),
}

struct ControlTarget {
    name: Option<Identifier>,
    break_block: IrNodeId,
    continue_block: Option<IrNodeId>,
    /// how many of `regions` enclose the statement
    region_depth: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RegionId(u32);

struct TryRegion {
    /// bindings from here on are declared inside the body, so the catch cannot see them
    first_binding: BindingId,
    assigned: Vec<BindingId>,
}

struct PendingGoto {
    branch: IrNodeId,
    block: IrNodeId,
    target: IrNodeId,
    regions: Vec<RegionId>,
}

fn region_exit(from: &[RegionId], to: &[RegionId], target: IrNodeId) -> IrNode {
    match from.strip_prefix(to) {
        Some([]) => IrNode::Branch(target),
        Some(exited) => IrNode::Leave {
            regions: exited.len() as u32,
            target,
        },
        None => IrNode::Trap {
            reason: "goto into a try or catch body".into(),
        },
    }
}

// a try or spawn body is wired to its block before it is lowered, so only the edges out count here
fn branch_targets(node: &IrNode) -> Vec<IrNodeId> {
    match node {
        IrNode::Branch(target) | IrNode::Leave { target, .. } | IrNode::Spawn { merge: target, .. } => vec![*target],
        IrNode::ConditionalBranch {
            true_block,
            false_block,
            ..
        } => vec![*true_block, *false_block],
        _ => Vec::new(),
    }
}

fn compound(kind: ast::AssignmentKind) -> Option<BinaryOp> {
    use ast::AssignmentKind as Kind;

    Some(match kind {
        Kind::Assign | Kind::AssignInto | Kind::LogicalAndSet | Kind::LogicalOrSet => return None,
        Kind::CompoundAdd => BinaryOp::Add,
        Kind::CompoundSub => BinaryOp::Sub,
        Kind::CompoundMul => BinaryOp::Mul,
        Kind::CompoundDiv => BinaryOp::Div,
        Kind::CompoundMod => BinaryOp::Mod,
        Kind::CompoundFloatMod => BinaryOp::FloatMod,
        Kind::CompoundPow => BinaryOp::Pow,
        Kind::CompoundAnd => BinaryOp::BitAnd,
        Kind::CompoundOr => BinaryOp::BitOr,
        Kind::CompoundXor => BinaryOp::BitXor,
        Kind::CompoundShl => BinaryOp::ShiftLeft,
        Kind::CompoundShr => BinaryOp::ShiftRight,
    })
}

fn is_immediate_spawn(ast: &AST, delay: Option<ExpressionId>) -> bool {
    delay.is_some_and(|delay| !matches!(fold(ast, delay), Value::Num(delay) if delay >= 0.0))
}

#[cfg(test)]
mod tests {
    macro_rules! fixture {
        ($path:literal) => {
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/", $path))
        };
    }

    use super::*;

    const SHAPES: [&str; 15] = [
        fixture!("programs/shape-simple-return.dm"),
        fixture!("programs/shape-conditional-chain.dm"),
        fixture!("programs/shape-conditional-phi.dm"),
        fixture!("programs/shape-while-loop.dm"),
        fixture!("programs/shape-do-while-loop.dm"),
        fixture!("programs/shape-list-iteration.dm"),
        fixture!("programs/shape-range-loop.dm"),
        fixture!("programs/shape-standard-loop.dm"),
        fixture!("programs/switch-shape.dm"),
        fixture!("programs/shape-labelled-break.dm"),
        fixture!("programs/shape-try-catch.dm"),
        fixture!("programs/shape-logical-expression.dm"),
        fixture!("programs/shape-goto-loop.dm"),
        fixture!("programs/gaussian-shape.dm"),
        fixture!("programs/combined-control-flow-shape.dm"),
    ];

    fn lower(source: &str) -> Module {
        lower_with_optimizations(source, true).0
    }

    fn lower_with_optimizations(source: &str, enabled: bool) -> (Module, opt::OptimizationTimings) {
        let (tokens, _) = lexer::tokenize(source);
        let ast = ast::parse(&tokens).expect("fixture should parse");
        let mut builder = IrModuleBuilder::new(&ast);

        for declaration in &ast.declarations {
            let ast::Declaration::Proc { path, params, body, .. } = declaration else {
                continue;
            };
            let name = path.name().cloned().unwrap_or_else(|| "anonymous".into());
            builder.lower_proc(
                TreePath::default(),
                name,
                params,
                false,
                body.as_deref().unwrap_or_default(),
                Location::default(),
            );
        }

        builder.finish_with_optimizations(enabled)
    }

    #[test]
    fn a_break_out_of_two_tries_leaves_both() {
        let module = lower(fixture!("programs/a_break_out_of_two_tries_leaves_both.dm"));
        verify(&module).expect("leaving IR should verify");

        let leave = module
            .nodes
            .iter()
            .find_map(|node| match node {
                IrNode::Leave { regions: 2, target } => Some(*target),
                _ => None,
            })
            .expect("the break leaves both tries");
        let outer_body = module
            .nodes
            .iter()
            .find_map(|node| match node {
                IrNode::TryCatch { body, .. } => Some(*body),
                _ => None,
            })
            .expect("try");

        assert!(!module.region_blocks(outer_body).contains(&leave));
    }

    #[test]
    fn a_goto_into_a_try_body_traps() {
        let module = lower(fixture!("programs/a_goto_into_a_try_body_traps.dm"));
        verify(&module).expect("trapped goto should verify");

        assert!(
            module
                .nodes
                .iter()
                .any(|node| matches!(node, IrNode::Trap { reason } if reason == "goto into a try or catch body"))
        );
    }

    #[test]
    fn static_locals_get_module_wide_ids() {
        let module = lower(fixture!("programs/static_locals_get_module_wide_ids.dm"));
        let ids = module
            .nodes
            .iter()
            .filter_map(|node| match node {
                IrNode::StaticSlot(id) => Some(*id),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(ids, [StaticId(0), StaticId(1)]);
        assert_eq!(module.static_count, 2);
    }

    #[test]
    fn only_locals_assigned_in_a_try_body_get_a_slot() {
        let module = lower(fixture!("programs/only_locals_assigned_in_a_try_body_get_a_slot.dm"));
        let slots = module
            .nodes
            .iter()
            .filter(|node| matches!(node, IrNode::FrameSlot(_)))
            .count();

        // `kept` is only read in the body, `assigned` is written there
        assert_eq!(slots, 1);
        assert_eq!(module.procs[0].slot_count, 1);
    }

    #[test]
    fn disabling_optimizations_keeps_only_phi_simplification() {
        let (module, timings) = lower_with_optimizations(
            fixture!("programs/disabling_optimizations_keeps_only_phi_simplification.dm"),
            false,
        );

        assert!(!module.nodes.iter().any(|node| matches!(node, IrNode::Phi { .. })));
        assert!(
            module
                .nodes
                .iter()
                .any(|node| matches!(node, IrNode::Binary { op: BinaryOp::Add, .. }))
        );
        assert_eq!(timings.samples(), 1);
        verify(&module).expect("phi-only lowering should produce valid IR");
    }

    #[test]
    fn unoptimized_lowering_removes_cfg_after_a_blocking_statement() {
        let (module, _) =
            lower_with_optimizations(fixture!("programs/unoptimized_cleanup_after_blocking_input.dm"), false);

        assert_eq!(blocks(&module).len(), 1, "{:?}", nodes(&module));
        let body = module.block(module.procs[0].body).expect("procedure body");
        assert!(matches!(
            body.last().and_then(|id| module.node(*id)),
            Some(IrNode::Blocked("input"))
        ));
        assert!(module.procs[0].vars[1].dimensions.iter().all(Option::is_none));
        verify(&module).expect("unoptimized lowering should produce valid IR");
    }

    fn blocks(module: &Module) -> Vec<(IrNodeId, Vec<IrNodeId>)> {
        module
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| match node {
                IrNode::Label(instructions) => Some((IrNodeId(index as u32), instructions.clone())),
                _ => None,
            })
            .collect()
    }

    fn predecessors(module: &Module) -> FxHashMap<IrNodeId, Vec<IrNodeId>> {
        let mut preds: FxHashMap<IrNodeId, Vec<IrNodeId>> = FxHashMap::default();

        for (block, instructions) in blocks(module) {
            for instruction in instructions {
                let Some(node) = module.node(instruction) else {
                    continue;
                };
                for target in branch_targets(node) {
                    preds.entry(target).or_default().push(block);
                }
            }
        }

        preds
    }

    fn nodes(module: &Module) -> Vec<String> {
        module.nodes.iter().map(|node| format!("{node:?}")).collect()
    }

    fn has(module: &Module, needle: &str) -> bool {
        nodes(module).iter().any(|node| node.contains(needle))
    }

    /// A block that falls off its end would let the VM run into the next one by accident, and a
    /// merge declaration is only valid immediately before the branch it describes.
    #[test]
    fn every_block_ends_in_exactly_one_terminator() {
        for source in SHAPES {
            let module = lower(source);

            for (id, instructions) in blocks(&module) {
                let terminators = instructions
                    .iter()
                    .filter(|i| module.node(**i).is_some_and(IrNode::is_terminator))
                    .count();

                assert_eq!(terminators, 1, "block {id} in `{source}` has {terminators} terminators");

                for (index, instruction) in instructions.iter().enumerate() {
                    if module.node(*instruction).is_some_and(IrNode::is_merge) {
                        assert_eq!(index + 2, instructions.len(), "merge misplaced in {id} of `{source}`");
                    }
                }
            }
        }
    }

    /// The SSA invariant: one operand per predecessor, naming exactly those predecessors.
    #[test]
    fn every_phi_has_one_operand_per_predecessor() {
        for source in SHAPES {
            let module = lower(source);
            let preds = predecessors(&module);

            for (block, instructions) in blocks(&module) {
                for instruction in instructions {
                    let Some(IrNode::Phi { operands, .. }) = module.node(instruction) else {
                        continue;
                    };
                    let mut named = operands.iter().map(|operand| operand.block).collect::<Vec<_>>();
                    let mut expected = preds.get(&block).cloned().unwrap_or_default();
                    named.sort_by_key(|id| id.0);
                    expected.sort_by_key(|id| id.0);

                    assert_eq!(named, expected, "φ {instruction} in block {block} of `{source}`");
                }
            }
        }
    }

    /// A φ is a merge, so it belongs at the head of its block, before anything that could read it.
    #[test]
    fn phis_come_first_in_their_block() {
        for source in SHAPES {
            let module = lower(source);

            for (block, instructions) in blocks(&module) {
                let last_phi = instructions
                    .iter()
                    .rposition(|i| matches!(module.node(*i), Some(IrNode::Phi { .. })));
                let first_other = instructions
                    .iter()
                    .position(|i| !matches!(module.node(*i), Some(IrNode::Phi { .. })));

                if let (Some(last), Some(first)) = (last_phi, first_other) {
                    assert!(last < first, "φ after an instruction in block {block} of `{source}`");
                }
            }
        }
    }

    /// The phi simplification pass should leave nothing that merges a single value.
    #[test]
    fn no_trivial_phi_survives() {
        for source in SHAPES {
            let module = lower(source);

            for (block, instructions) in blocks(&module) {
                for instruction in instructions {
                    let Some(IrNode::Phi { operands, .. }) = module.node(instruction) else {
                        continue;
                    };
                    let distinct = operands
                        .iter()
                        .map(|operand| operand.value)
                        .filter(|value| *value != instruction)
                        .collect::<FxHashSet<_>>();

                    assert!(distinct.len() > 1, "trivial φ {instruction} in {block} of `{source}`");
                }
            }
        }
    }

    /// Every operand names a real node, and no instruction still reads a φ that was removed.
    #[test]
    fn every_operand_is_defined() {
        for source in SHAPES {
            let module = lower(source);

            for (block, instructions) in blocks(&module) {
                for instruction in instructions {
                    let Some(node) = module.node(instruction) else {
                        continue;
                    };

                    for operand in node.operands() {
                        let target = module.node(operand);

                        assert!(target.is_some(), "{instruction} in {block} of `{source}` reads nothing");
                        assert!(
                            !matches!(target, Some(IrNode::Noop)),
                            "{instruction} {node:?} in {block} of `{source}` reads removed {operand}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn every_lowered_shape_passes_verification() {
        for source in SHAPES {
            let module = lower(source);

            verify(&module).unwrap_or_else(|error| panic!("invalid IR for `{source}`: {error}"));
        }
    }

    #[test]
    fn every_phi_only_lowered_shape_passes_verification() {
        for source in SHAPES {
            let (module, _) = lower_with_optimizations(source, false);

            verify(&module).unwrap_or_else(|error| panic!("invalid phi-only IR for `{source}`: {error}"));
        }
    }

    #[test]
    fn a_throw_removes_its_following_edge_and_phi_operand() {
        let module = lower(fixture!(
            "programs/a_throw_removes_its_following_edge_and_phi_operand.dm"
        ));
        let throwing_block = blocks(&module)
            .into_iter()
            .find(|(_, instructions)| {
                instructions
                    .iter()
                    .any(|instruction| matches!(module.node(*instruction), Some(IrNode::Throw(_))))
            })
            .expect("fixture should contain a throwing block");

        assert!(matches!(
            throwing_block
                .1
                .last()
                .and_then(|instruction| module.node(*instruction)),
            Some(IrNode::Throw(_))
        ));
        assert!(!module.nodes.iter().any(|node| matches!(node, IrNode::Phi { .. })));
        assert!(module.nodes.iter().any(|node| {
            matches!(
                node,
                IrNode::Return(Some(value))
                    if matches!(module.node(*value), Some(IrNode::Constant(value)) if matches!(**value, Value::Num(3.0)))
            )
        }));
        verify(&module).expect("canonicalized module should verify");
    }

    #[test]
    fn a_noreturn_default_drops_the_defaults_after_it() {
        let module = lower(fixture!("programs/a_noreturn_default_drops_the_defaults_after_it.dm"));
        let entry = module.block(module.procs[0].body).expect("procedure body");

        assert!(matches!(
            entry.last().and_then(|id| module.node(*id)),
            Some(IrNode::Blocked("input"))
        ));
        assert!(
            !module
                .nodes
                .iter()
                .any(|node| matches!(node, IrNode::DefaultParameter { .. }))
        );
        verify(&module).expect("removed defaults should verify");
    }

    #[test]
    fn parameter_defaults_lower_to_entry_block_instructions() {
        let module = lower(fixture!(
            "programs/parameter_defaults_lower_to_entry_block_instructions.dm"
        ));
        let entry = module.block(module.procs[0].body).expect("procedure body");
        let defaults = entry
            .iter()
            .filter_map(|id| match module.node(*id) {
                Some(IrNode::DefaultParameter { parameter, value }) => Some((*parameter, *value)),
                _ => None,
            })
            .collect::<Vec<_>>();
        let parameters = &module.procs[0].parameters;

        assert_eq!(defaults.len(), 2);
        assert_eq!(defaults[0].0, parameters[1]);
        assert!(matches!(module.node(defaults[0].1), Some(IrNode::Constant(_))));
        assert_eq!(defaults[1].0, parameters[2]);
        assert!(matches!(
            module.node(defaults[1].1),
            Some(IrNode::Binary { lhs, .. }) if *lhs == parameters[0]
        ));
        verify(&module).expect("parameter defaults should verify");
    }

    #[test]
    fn constants_are_module_scoped_and_interned_across_procedures() {
        let module = lower(fixture!(
            "programs/constants_are_module_scoped_and_interned_across_procedures.dm"
        ));

        assert_eq!(module.constants.len(), 1, "{:?}", nodes(&module));
        let constant = module.constants[0];
        assert!(matches!(module.node(constant), Some(IrNode::Constant(value)) if matches!(**value, Value::Num(1.0))));
        assert!(
            blocks(&module)
                .iter()
                .all(|(_, instructions)| !instructions.contains(&constant)),
            "constant {constant} belongs to a basic block"
        );

        let returns = module
            .nodes
            .iter()
            .filter_map(|node| match node {
                IrNode::Return(Some(value)) => Some(*value),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(returns, vec![constant, constant]);
    }

    #[test]
    fn direct_global_calls_target_function_nodes_including_forward_calls() {
        let module = lower(fixture!(
            "programs/direct_global_calls_target_function_nodes_including_forward_calls.dm"
        ));
        let callee = module.procs[1].function;
        let calls = module
            .nodes
            .iter()
            .filter_map(|node| match node {
                IrNode::FunctionCall { function, .. } => Some(*function),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(calls, vec![callee]);
        assert!(matches!(module.node(callee), Some(IrNode::Function(_))));
        assert!(
            !module
                .nodes
                .iter()
                .any(|node| matches!(node, IrNode::ExternalFunction(name) if name.as_str() == "target"))
        );
    }

    #[test]
    fn a_named_variable_is_located_at_its_first_use() {
        let module = lower(fixture!("programs/a_named_variable_is_located_at_its_first_use.dm"));
        let procedure = &module.procs[0];
        let uses = module
            .named_variables(procedure)
            .map(|(name, location)| (name.as_str(), location.begin.line))
            .collect::<Vec<_>>();

        assert_eq!(uses, [("LATER", 5)]);
    }

    #[test]
    fn nonlocal_variables_use_explicit_read_and_write_nodes() {
        let module = lower(fixture!(
            "programs/nonlocal_variables_use_explicit_read_and_write_nodes.dm"
        ));
        let variables = module
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| match node {
                IrNode::Variable(name) if name.as_str() == "external_value" => Some(IrNodeId(index as u32)),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(variables.len(), 1);
        let variable = variables[0];
        assert!(
            module
                .nodes
                .iter()
                .any(|node| matches!(node, IrNode::Load { pointer } if *pointer == variable))
        );
        assert!(
            module
                .nodes
                .iter()
                .any(|node| matches!(node, IrNode::Store { pointer, .. } if *pointer == variable))
        );
    }

    #[test]
    fn external_functions_are_module_scoped_and_interned() {
        let module = lower(fixture!(
            "programs/external_functions_are_module_scoped_and_interned.dm"
        ));

        assert_eq!(module.external_functions.len(), 1);
        let external = module.external_functions[0];
        assert!(matches!(
            module.node(external),
            Some(IrNode::ExternalFunction(name)) if name.as_str() == "third_party"
        ));
        assert!(
            blocks(&module)
                .iter()
                .all(|(_, instructions)| !instructions.contains(&external)),
            "external function {external} belongs to a basic block"
        );

        let calls = module
            .nodes
            .iter()
            .filter_map(|node| match node {
                IrNode::FunctionCall { function, .. } => Some(*function),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(calls, vec![external, external]);
    }

    /// The induction variable becomes a φ, and `end` and `step` stay plain values in the preheader.
    #[test]
    fn a_counted_loop_merges_its_induction_variable_with_a_phi() {
        let module = lower(fixture!(
            "programs/a_counted_loop_merges_its_induction_variable_with_a_phi.dm"
        ));
        let phis = module
            .nodes
            .iter()
            .filter(|node| matches!(node, IrNode::Phi { .. }))
            .collect::<Vec<_>>();

        assert_eq!(phis.len(), 1, "{:?}", nodes(&module));
        assert!(has(&module, "RangeTest"), "{:?}", nodes(&module));
    }

    #[test]
    fn a_standard_loop_carries_its_incremented_induction_variable() {
        let module = lower(fixture!(
            "programs/a_standard_loop_carries_its_incremented_induction_variable.dm"
        ));
        let phis = module
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| matches!(node, IrNode::Phi { .. }).then_some(IrNodeId(index as u32)))
            .collect::<Vec<_>>();

        assert_eq!(phis.len(), 1, "{:?}", nodes(&module));
        assert!(
            module
                .nodes
                .iter()
                .any(|node| { matches!(node, IrNode::Binary { op: BinaryOp::CompLess, lhs, .. } if *lhs == phis[0]) })
        );
        let Some(IrNode::Phi { operands }) = module.node(phis[0]) else {
            panic!("expected induction phi")
        };
        assert!(operands.iter().any(|operand| {
            matches!(
                module.node(operand.value),
                Some(IrNode::Unary {
                    op: UnaryOp::PostIncrement,
                    ..
                })
            )
        }));
    }

    /// `a && b` evaluates `b` only when it must, so it is two blocks and a φ.
    #[test]
    fn short_circuit_becomes_branches_and_a_phi() {
        let module = lower(fixture!("programs/short_circuit_becomes_branches_and_a_phi.dm"));

        assert!(has(&module, "Phi"), "{:?}", nodes(&module));
        assert_eq!(
            module
                .nodes
                .iter()
                .filter(|node| matches!(node, IrNode::ConditionalBranch { .. }))
                .count(),
            1
        );
    }

    /// A write to a local is SSA bookkeeping; a write to a field is a real memory instruction.
    #[test]
    fn field_and_index_writes_stay_instructions() {
        let module = lower(fixture!("programs/field_and_index_writes_stay_instructions.dm"));

        assert!(has(&module, "SetField"), "{:?}", nodes(&module));
        assert!(has(&module, "SetIndex"), "{:?}", nodes(&module));
    }

    #[test]
    fn statements_after_a_return_are_dropped() {
        let module = lower(fixture!("programs/statements_after_a_return_are_dropped.dm"));
        let returns = module
            .nodes
            .iter()
            .filter(|node| matches!(node, IrNode::Return(_)))
            .count();

        assert_eq!(returns, 1, "{:?}", nodes(&module));
    }

    #[test]
    fn control_flow_after_a_return_does_not_restore_reachability() {
        let module = lower(fixture!(
            "programs/control_flow_after_a_return_does_not_restore_reachability.dm"
        ));

        assert_eq!(blocks(&module).len(), 1, "{:?}", nodes(&module));
        assert!(!has(&module, "ConditionalBranch"), "{:?}", nodes(&module));
    }

    #[test]
    fn builder_resets_control_flow_state_between_procedures() {
        let module = lower(fixture!(
            "programs/builder_resets_control_flow_state_between_procedures.dm"
        ));
        let first_entry = module.procs[0].body;
        let second_entry = module.procs[1].body;
        let second_return = module
            .block(second_entry)
            .and_then(|instructions| {
                instructions.iter().find_map(|id| match module.node(*id) {
                    Some(IrNode::Return(Some(value))) => Some(*value),
                    _ => None,
                })
            })
            .and_then(|value| module.node(value));

        assert_ne!(first_entry, second_entry);
        assert!(matches!(second_return, Some(IrNode::Constant(value)) if matches!(**value, Value::Num(2.0))));
    }

    #[test]
    fn finishing_a_procedure_does_not_revisit_older_blocks() {
        let (tokens, _) = lexer::tokenize("");
        let ast = ast::parse(&tokens).expect("empty fixture should parse");
        let mut builder = IrModuleBuilder::new(&ast);
        let first = builder.lower_proc(
            TreePath::default(),
            "first".into(),
            &[],
            false,
            &[],
            Location::default(),
        );
        let first_entry = builder.module.proc(first).expect("first procedure").body;
        let Some(IrNode::Label(instructions)) = builder.module.nodes.get_mut(first_entry.0 as usize) else {
            panic!("first entry should be a block");
        };
        instructions.pop();

        builder.lower_proc(
            TreePath::default(),
            "second".into(),
            &[],
            false,
            &[],
            Location::default(),
        );

        assert!(builder.module.block(first_entry).is_some_and(<[IrNodeId]>::is_empty));
    }

    #[test]
    fn an_endless_loop_does_not_fall_through_without_a_break() {
        let module = lower(fixture!(
            "programs/an_endless_loop_does_not_fall_through_without_a_break.dm"
        ));

        assert!(!module.nodes.iter().any(|node| {
            matches!(node, IrNode::Return(Some(value)) if matches!(module.node(*value), Some(IrNode::Constant(value)) if matches!(**value, Value::Num(1.0))))
        }));
    }

    #[test]
    fn a_backward_goto_contributes_to_the_labels_phi() {
        let module = lower(fixture!("programs/a_backward_goto_contributes_to_the_labels_phi.dm"));

        assert!(
            module
                .nodes
                .iter()
                .any(|node| { matches!(node, IrNode::Phi { operands, .. } if operands.len() == 2) }),
            "{:?}",
            nodes(&module)
        );
    }

    #[test]
    fn a_range_bound_reads_the_value_from_before_loop_initialization() {
        let module = lower(fixture!(
            "programs/a_range_bound_reads_the_value_from_before_loop_initialization.dm"
        ));
        let parameter = module
            .nodes
            .iter()
            .position(|node| matches!(node, IrNode::FunctionParameter(0)))
            .map(|index| IrNodeId(index as u32));
        let end = module.nodes.iter().find_map(|node| match node {
            IrNode::RangeTest { end, .. } => Some(*end),
            _ => None,
        });

        assert_eq!(end, parameter, "{:?}", nodes(&module));
    }

    /// `break outer` leaves the outer loop, so it branches where the inner loop never does.
    #[test]
    fn a_labelled_break_targets_the_outer_loop_exit() {
        let module = lower(fixture!("programs/a_labelled_break_targets_the_outer_loop_exit.dm"));
        let merges = module
            .nodes
            .iter()
            .filter_map(|node| match node {
                IrNode::LoopMerge { merge_block, .. } => Some(*merge_block),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(merges.len(), 2);
        assert_ne!(merges[0], merges[1]);

        let outer_exit = merges[0];
        assert!(
            blocks(&module)
                .iter()
                .any(|(_, instructions)| instructions.iter().any(|i| matches!(
                    module.node(*i),
                    Some(IrNode::Branch(target)) if *target == outer_exit
                ) || matches!(
                    module.node(*i),
                    Some(IrNode::ConditionalBranch { true_block, false_block, .. })
                        if *true_block == outer_exit || *false_block == outer_exit
                ))),
            "nothing branches to the outer exit"
        );
    }

    /// Built directly rather than parsed: `ast::parse` overflows its own stack long before 256, so
    /// the guard here is only reachable from an AST that did not come through the parser.
    #[test]
    fn nesting_past_the_limit_lowers_to_trap() {
        let mut expressions = vec![Expression::Literal(Literal::Num(1.0))];
        for index in 0..300 {
            expressions.push(Expression::Grouped(ExpressionId::new(index).expect("expression id")));
        }
        let outermost = ExpressionId::new(expressions.len() - 1).expect("expression id");
        let ast = ast::AST::new(Vec::new(), expressions);

        let mut builder = IrModuleBuilder::new(&ast);
        builder.lower_default_expr(TreePath::default(), "deep".into(), None, outermost, Location::default());

        let module = builder.finish();
        assert!(has(&module, "Trap"));
        assert!(has(&module, "nesting exceeds 256"));
    }
}
