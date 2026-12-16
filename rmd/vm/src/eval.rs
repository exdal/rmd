use ast::{fold_number, fold_unary_number, shift_right_in_place};
use base::{
    location::SourceLine,
    path::{PathFlags, TreePath},
    types::{IMPROPER_MACRO, Identifier, PROPER_MACRO, ProcId, TEXT_MACRO, Value, strip_text_macros},
    vars::{self, NAME},
};
use std::{
    borrow::Cow,
    collections::{HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    ops::ControlFlow,
};

use rustc_hash::{FxHashMap, FxHashSet};

use codegen::{
    CodeOffset, CompiledFunction, ConstantId, FunctionId, Module, PathId, RegisterId, StringId,
    opcode::{ARGUMENT_KEY, ARGUMENT_VALUE, Access, Binary, Builtin, Op, OutputTargetKind, Unary},
};
use objtree::{ObjectTree, TypeId};

use crate::{
    Fault, FaultKind, GenericValue, Intrinsic, IntrinsicType, Limits, StackFrame,
    bake::Placement,
    heap::{Heap, Object, ObjectId, Static},
    text::{self, Unit},
    value::{
        Entry, IteratorId, ListData, ListId, ListKind, MAX_EXACT_INTEGER, ModifiedType, ProcRef, RangeValue, Src,
        forget_value, remove_last, remove_range,
    },
    world::{Position, World},
};

type Result<T, E = Fault> = std::result::Result<T, E>;
type Arguments = Vec<(Option<Identifier>, GenericValue)>;

#[derive(Debug, Default)]
pub struct Runtime {
    pub heap: Heap,
    pub world: World,
    pub icons: crate::IconStates,
    pub(crate) ui: crate::ui::Panel,
    pub(crate) groups: FxHashMap<TypeId, u32>,
    pub(crate) node_groups: Vec<crate::bake::NodeGroup>,
    pub(crate) rotations: Vec<crate::bake::Rotation>,
    pub(crate) defining_groups: bool,
    output: Vec<String>,
    pub(crate) modular_roots: Vec<TypeId>,
    pub(crate) placement: crate::bake::PlacementState,
    pub(crate) coordinate_modules: FxHashMap<Position, Placement>,
    pub(crate) pending_placements: crate::bake::PendingPlacements,
    pub(crate) global: Option<ObjectId>,
    pub(crate) world_object: Option<ObjectId>,
    pub(crate) profile: Option<ObjectId>,
}

impl Runtime {
    pub fn output(&self) -> &[String] {
        &self.output
    }

    pub fn take_output(&mut self) -> Vec<String> {
        std::mem::take(&mut self.output)
    }

    /// `seed` is the atom a hook was called about, which is what its randomness and its cacheability
    /// are measured against. It is not `src`: a hook's `src` is the profile, which has no position.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &mut self, tree: &ObjectTree, module: &Module, proc: ProcId, src: Option<ObjectId>, seed: Option<ObjectId>,
        args: Vec<GenericValue>, limits: Limits,
    ) -> Result<GenericValue> {
        self.ensure_global()?;
        self.ensure_world(tree)?;
        self.begin_journal();

        let result = {
            let mut evaluator = Evaluator::new(self, tree, module, limits, seed);
            evaluator.call(
                proc,
                src,
                args.into_iter().map(|value| (None, value)).collect::<Vec<_>>(),
            )
        };

        if result.is_ok() {
            self.commit_journal();
        } else {
            self.rollback_journal();
        }

        result
    }

    pub(crate) fn begin_journal(&mut self) {
        self.heap.begin();
        self.pending_placements.mark();
    }

    pub(crate) fn commit_journal(&mut self) {
        self.heap.commit();
    }

    pub(crate) fn rollback_journal(&mut self) {
        self.heap.rollback();
        self.pending_placements.discard();
    }

    pub fn run_world(
        &mut self, tree: &ObjectTree, module: &Module, proc: ProcId, args: Vec<GenericValue>, limits: Limits,
    ) -> Result<GenericValue> {
        let world = self.ensure_world(tree)?;

        self.run(tree, module, proc, Some(world), Some(world), args, limits)
    }

    pub fn set_var(
        &mut self, tree: &ObjectTree, module: &Module, target: GenericValue, name: Identifier, value: GenericValue,
        limits: Limits,
    ) -> Result<()> {
        self.ensure_global()?;

        let mut evaluator = Evaluator::new(self, tree, module, limits, None);
        evaluator.write_field(target, name, value)
    }

    pub(crate) fn ensure_global(&mut self) -> Result<()> {
        if self.global.is_none() {
            self.global = Some(
                self.heap
                    .alloc_object(Object::new(TypeId::ROOT))
                    .map_err(Fault::detached)?,
            );
        }

        Ok(())
    }

    fn ensure_world(&mut self, tree: &ObjectTree) -> Result<ObjectId> {
        if let Some(world) = self.world_object {
            return Ok(world);
        }

        let ty = tree.intrinsic_type(IntrinsicType::World).unwrap_or(TypeId::ROOT);
        let world = self.heap.alloc_object(Object::new(ty)).map_err(Fault::detached)?;
        self.world_object = Some(world);

        Ok(world)
    }

    /// Allocate the bake profile and run its `New()`. The id is stored before `New()` runs so that
    /// `demir_profile()` answers inside it, and no journal is opened: the profile outlives every
    /// transaction taken against it, and `Heap::rollback` truncates by id.
    pub(crate) fn create_profile(
        &mut self, tree: &ObjectTree, module: &Module, ty: TypeId, constructor: Option<ProcId>, limits: Limits,
    ) -> Result<ObjectId> {
        self.modular_roots.clear();
        self.coordinate_modules.clear();
        self.ensure_global()?;
        self.ensure_world(tree)?;

        let id = self.heap.alloc_object(Object::new(ty)).map_err(Fault::detached)?;
        self.profile = Some(id);

        self.defining_groups = true;
        let result = {
            let mut evaluator = Evaluator::new(self, tree, module, limits, None);
            match constructor {
                Some(proc) => evaluator
                    .call_function_for_proc(proc, Src::Object(id), None, Vec::new())
                    .map(|_| ()),
                None => Ok(()),
            }
        };
        self.defining_groups = false;

        result?;

        Ok(id)
    }

    pub fn constant(&mut self, value: &Value, limits: Limits) -> std::result::Result<GenericValue, FaultKind> {
        self.constant_inner(value, limits, 0)
    }

    fn constant_inner(
        &mut self, value: &Value, limits: Limits, depth: usize,
    ) -> std::result::Result<GenericValue, FaultKind> {
        if depth >= limits.constant_depth {
            return Err(FaultKind::Memory);
        }

        Ok(match value {
            Value::Null => GenericValue::Null,
            Value::Num(number) => GenericValue::Num(*number),
            Value::Text(text) => GenericValue::Text(text.as_str().into()),
            Value::Resource(path) => GenericValue::Resource(path.as_str().into()),
            Value::Path(path) => GenericValue::Path(Box::new(path.clone())),
            Value::Unevaluated => return Err(FaultKind::Unsupported("nonconstant initializer".into())),
            Value::List(entries) => {
                let arguments = entries
                    .iter()
                    .map(|entry| {
                        let key = self.constant_inner(&entry.key, limits, depth + 1)?;

                        Ok(match &entry.value {
                            Some(value) => (Some(key), self.constant_inner(value, limits, depth + 1)?),
                            None => (None, key),
                        })
                    })
                    .collect::<std::result::Result<Vec<_>, FaultKind>>()?;
                let list = ListData::literal(arguments).ok_or_else(out_of_bounds)?;

                GenericValue::List(self.heap.alloc_list(list)?)
            },
        })
    }
}

fn out_of_bounds() -> FaultKind {
    FaultKind::InvalidOperation("list index out of bounds".into())
}

/// every copy of an item counts: each one on the right pairs up with one on the left
fn list_operation(op: Binary, entries: &mut Vec<Entry>, mut right: Vec<Entry>) {
    // TODO: THE VM SHOULD NOT HANDLE THIS PLEASE MOVE IT TO THE FUCKING SEMA
    match op {
        Binary::Add => entries.extend(right),
        Binary::Sub => {
            for (item, _) in right {
                remove_last(entries, &item);
            }
        },
        Binary::BitAnd => {
            let removed = entries
                .extract_if(.., |(key, _)| !remove_last(&mut right, key))
                .collect::<Vec<_>>();
            for entry in &removed {
                forget_value(entries, entry);
            }
        },
        Binary::BitOr => {
            for (key, _) in entries.iter() {
                remove_last(&mut right, key);
            }

            entries.extend(right);
        },
        Binary::BitXor => {
            let mut added = right.clone();
            for (key, _) in entries.iter() {
                remove_last(&mut added, key);
            }

            for (key, _) in &right {
                remove_last(entries, key);
            }

            entries.extend(added);
        },
        _ => {},
    }
}

fn fault_at(module: &Module, current: Option<ProcId>, offset: Option<CodeOffset>, kind: FaultKind) -> Fault {
    let frames = current
        .map(|proc| stack_frame(module, proc, offset))
        .into_iter()
        .collect::<Vec<_>>();

    Fault {
        kind,
        location: frames.first().map(|frame| frame.location).unwrap_or_default(),
        frames,
    }
}

fn stack_frame(module: &Module, proc: ProcId, offset: Option<CodeOffset>) -> StackFrame {
    let location = offset
        .and_then(|offset| module.line_at(offset))
        .map(SourceLine::location)
        .or_else(|| module.function_for_proc(proc).map(|function| function.location))
        .unwrap_or_default();

    StackFrame { proc, offset, location }
}

#[derive(Debug, Clone)]
pub(crate) struct Frame {
    registers: Vec<GenericValue>,
    slots: Vec<GenericValue>,
    pub(crate) src: Src,
    usr: Option<ObjectId>,
    args: Option<ListId>,
    extra_args: Vec<GenericValue>,
    this: GenericValue,
    function: FunctionId,
    proc: ProcId,
    ip: usize,
    start: usize,
    end: usize,
    regions: Vec<Region>,
}

#[derive(Debug, Clone)]
struct IteratorState {
    entries: Vec<(GenericValue, Option<GenericValue>)>,
    index: usize,
    current: Option<(GenericValue, Option<GenericValue>)>,
    ty: Option<TreePath>,
    value_is_associated: bool,
}

/// A block that a proc is inside of
#[derive(Debug, Clone, Copy)]
enum Region {
    Try { catch: usize },
    Catch,
    Spawn { resume: usize },
}

pub(crate) struct Evaluator<'a> {
    pub runtime: &'a mut Runtime,
    pub tree: &'a ObjectTree,
    pub module: &'a Module,
    pub limits: Limits,
    pub instruction_budget_remaining: u64,
    pub allocations: usize,
    pub depth: usize,
    pub current: Option<ProcId>,
    pub current_receiver: Src,
    pub current_offset: Option<CodeOffset>,
    pub is_cacheable: bool, // memoization
    pub position_sensitive: bool,
    pub origin: Option<ObjectId>,
    pub appearance_reads: FxHashSet<ObjectId>,
    pub rng: u64,
    thrown: Option<GenericValue>,
    iterators: Vec<IteratorState>,
    vars_lists: FxHashMap<ObjectId, ListId>,
}

struct CallFrameGuard<'e, 'a> {
    eval: &'e mut Evaluator<'a>,
    previous_proc: Option<ProcId>,
    previous_receiver: Src,
    previous_offset: Option<CodeOffset>,
}

impl<'e, 'a> CallFrameGuard<'e, 'a> {
    fn enter(eval: &'e mut Evaluator<'a>, proc: ProcId, receiver: Src) -> Self {
        let previous_proc = eval.current.replace(proc);
        let previous_receiver = std::mem::replace(&mut eval.current_receiver, receiver);
        let previous_offset = eval.current_offset.take();
        eval.depth += 1;

        Self {
            eval,
            previous_proc,
            previous_receiver,
            previous_offset,
        }
    }
}

impl CallFrameGuard<'_, '_> {
    fn unwound(&self, mut fault: Fault) -> Fault {
        if let Some(proc) = self.previous_proc {
            fault
                .frames
                .push(stack_frame(self.eval.module, proc, self.previous_offset));
        }

        fault
    }
}

impl<'a> std::ops::Deref for CallFrameGuard<'_, 'a> {
    type Target = Evaluator<'a>;

    fn deref(&self) -> &Self::Target {
        self.eval
    }
}

impl std::ops::DerefMut for CallFrameGuard<'_, '_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.eval
    }
}

impl Drop for CallFrameGuard<'_, '_> {
    fn drop(&mut self) {
        self.eval.depth -= 1;
        self.eval.current = self.previous_proc;
        self.eval.current_receiver = self.previous_receiver;
        self.eval.current_offset = self.previous_offset;
    }
}

/// hashes exactly what `Option<String>` of the path's `Display` would, without formatting it
pub(crate) fn hash_type_path(path: Option<&TreePath>, hasher: &mut impl Hasher) {
    let Some(path) = path else {
        None::<()>.hash(hasher);
        return;
    };

    Some(()).hash(hasher);
    if path.segments.is_empty() {
        hasher.write(b"/");
    }

    for segment in &path.segments {
        hasher.write(b"/");
        hasher.write(segment.as_str().as_bytes());
    }

    hasher.write_u8(0xff);
}

impl<'a> Evaluator<'a> {
    pub(crate) fn new(
        runtime: &'a mut Runtime, tree: &'a ObjectTree, module: &'a Module, limits: Limits, src: Option<ObjectId>,
    ) -> Self {
        let mut seed = DefaultHasher::new();
        if let Some(id) = src
            && let Some(object) = runtime.heap.object(id)
        {
            hash_type_path(tree.get(object.ty).map(|declaration| &declaration.path), &mut seed);
            runtime.world.position(&runtime.heap, id).hash(&mut seed);
        }

        Self {
            runtime,
            tree,
            module,
            limits,
            instruction_budget_remaining: limits.instruction_budget,
            allocations: 0,
            depth: 0,
            current: None,
            current_receiver: Src::None,
            current_offset: None,
            is_cacheable: true,
            position_sensitive: false,
            origin: src,
            appearance_reads: FxHashSet::default(),
            rng: seed.finish().max(1),
            thrown: None,
            iterators: Vec::new(),
            vars_lists: FxHashMap::default(),
        }
    }

    /// Callers add their frames as the fault unwinds through them
    pub fn fault(&self, kind: FaultKind) -> Fault {
        fault_at(self.module, self.current, self.current_offset, kind)
    }

    fn get<'f>(&self, frame: &'f Frame, register: RegisterId) -> Result<&'f GenericValue> {
        let value = frame
            .registers
            .get(usize::from(register.0))
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;

        match value {
            GenericValue::Omitted => Ok(&GenericValue::Null),
            _ => Ok(value),
        }
    }

    fn set(&self, frame: &mut Frame, register: RegisterId, value: GenericValue) -> Result<()> {
        let slot = frame
            .registers
            .get_mut(usize::from(register.0))
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;

        *slot = value;

        Ok(())
    }

    pub fn charge(&mut self, amount: usize) -> Result<()> {
        self.instruction_budget_remaining = self
            .instruction_budget_remaining
            .checked_sub(amount as u64)
            .ok_or_else(|| self.fault(FaultKind::InstructionBudget))?;

        Ok(())
    }

    pub fn reserve(&mut self, count: usize) -> Result<()> {
        self.allocations = self
            .allocations
            .checked_add(count)
            .filter(|allocations| *allocations <= self.limits.allocations)
            .ok_or_else(|| self.fault(FaultKind::Memory))?;

        Ok(())
    }

    pub fn list(&mut self, entries: Vec<(GenericValue, Option<GenericValue>)>) -> Result<GenericValue> {
        self.reserve(entries.len().max(1))?;
        self.runtime
            .heap
            .alloc_list(ListData::new(entries))
            .map(GenericValue::List)
            .map_err(|kind| self.fault(kind))
    }

    pub fn alist(&mut self, entries: Vec<(GenericValue, Option<GenericValue>)>) -> Result<GenericValue> {
        self.reserve(entries.len().max(1))?;
        self.runtime
            .heap
            .alloc_list(ListData::alist(entries))
            .map(GenericValue::List)
            .map_err(|kind| self.fault(kind))
    }

    pub(crate) fn is_alist(&self, id: ListId) -> bool {
        self.runtime.heap.list(id).is_some_and(ListData::is_alist)
    }

    pub(crate) fn list_len(&self, id: ListId) -> usize {
        self.runtime.heap.list(id).map_or(0, |list| list.entries.len())
    }

    fn embedded_text(&mut self, value: &GenericValue, is_leading: bool) -> String {
        if let Some(vector) = self.vector(value) {
            return vector.to_string();
        }

        let ty = match value {
            GenericValue::Object(id) => self.receiver_type(Src::Object(*id)),
            GenericValue::List(id) | GenericValue::ArgList(id) => self.receiver_type(Src::List(*id)),
            _ => None,
        };
        let Some(ty) = ty else {
            return value.display();
        };

        let is_atom = self.is_root_type(value, self.tree.roots().atom);
        if !is_atom {
            return self
                .tree
                .get(ty)
                .map_or_else(|| value.display(), |decl| decl.path.spelled());
        }

        let name = match self.read_field(value.clone(), &Identifier::from(NAME)) {
            Ok(GenericValue::Text(name)) => name,
            _ => return String::new(),
        };

        let article = if is_leading { "The" } else { "the" };
        let marked = |code: char| name.strip_prefix(TEXT_MACRO).and_then(|rest| rest.strip_prefix(code));
        let text = if let Some(rest) = marked(PROPER_MACRO) {
            rest.to_string()
        } else if let Some(rest) = marked(IMPROPER_MACRO) {
            format!("{article} {rest}")
        } else if name.is_empty() || name.starts_with(|ch: char| ch.is_ascii_uppercase()) {
            name.to_string()
        } else {
            format!("{article} {name}")
        };

        strip_text_macros(&text)
    }

    pub fn text_of(&mut self, value: &GenericValue) -> String {
        self.embedded_text(value, false)
    }

    pub fn text(&mut self, text: String) -> Result<GenericValue> {
        if text.len() > self.limits.text_bytes {
            return Err(self.fault(FaultKind::Memory));
        }

        self.charge(text.len().div_ceil(32).max(1))?;

        Ok(text.into())
    }

    pub fn number(&self, value: &GenericValue) -> Result<f32> {
        value
            .num()
            .ok_or_else(|| self.fault(FaultKind::InvalidOperation("expected number".into())))
    }

    pub fn random(&mut self) -> f32 {
        self.position_sensitive = true;
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        ((self.rng >> 40) as f32) / MAX_EXACT_INTEGER
    }

    pub fn find_proc(&self, ty: TypeId, name: &Identifier) -> Option<ProcId> {
        let declaration = self
            .tree
            .ancestors(ty)
            .take_while(|declaration| ty == TypeId::ROOT || declaration.id != TypeId::ROOT)
            .find(|declaration| declaration.procs.contains_key(name))?;

        self.module.index.body(declaration.id, name)
    }

    pub fn call(
        &mut self, proc: ProcId, src: Option<ObjectId>, args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<GenericValue> {
        let module = self.module;
        let function = module
            .function_for_proc(proc)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;

        self.call_function(function, src.into(), None, args)
    }

    fn call_function(
        &mut self, function: &'a CompiledFunction, src: Src, usr: Option<ObjectId>,
        args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<GenericValue> {
        if function.external {
            return Err(self.fault(FaultKind::InvalidReference));
        }

        if self.depth >= self.limits.call_depth {
            return Err(self.fault(FaultKind::CallDepth));
        }

        if let Some(id) = function.intrinsic {
            self.charge(1)?;

            return self.intrinsic_impl(id, src, function, args);
        }

        let mut frame = self.new_frame(function, src, usr, args)?;
        let mut call = CallFrameGuard::enter(self, frame.proc, src);
        match call.execute(&mut frame) {
            Ok(()) => Ok(frame.this),
            Err(fault) => Err(call.unwound(fault)),
        }
    }

    fn new_frame(
        &mut self, function: &'a CompiledFunction, src: Src, usr: Option<ObjectId>,
        args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<Frame> {
        let mut args = self.bind_arguments(self.parameter_names(function), args)?;
        let register_count = usize::from(function.register_count);
        let slot_count = function.slot_count as usize;
        self.reserve(
            register_count
                .saturating_add(slot_count)
                .saturating_add(args.len())
                .saturating_add(1),
        )?;
        let start = function.address.0 as usize;
        let end = start
            .checked_add(function.length as usize)
            .filter(|end| *end <= self.module.code.len())
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        let proc = function.proc.ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        let parameter_count = function.parameter_count as usize;
        let extra_args = args.split_off(parameter_count.min(args.len()));
        let mut registers = vec![GenericValue::Omitted; register_count];
        for (slot, value) in registers.iter_mut().zip(args) {
            // a null argument takes the default too
            if value != GenericValue::Null {
                *slot = value;
            }
        }

        Ok(Frame {
            registers,
            slots: vec![GenericValue::Null; slot_count],
            src,
            usr,
            args: None,
            extra_args,
            this: GenericValue::Null,
            function: function.id,
            proc,
            ip: start,
            start,
            end,
            regions: Vec::new(),
        })
    }

    pub(crate) fn parameter_names(
        &self, function: &'a CompiledFunction,
    ) -> impl Iterator<Item = &'a Identifier> + Clone + use<'a> {
        let symbols = &self.module.symbols;

        function
            .parameter_names
            .iter()
            .filter_map(|id| symbols.get(id.0 as usize))
    }

    /// Puts every argument in the place of its parameter. Only the names of the called proc count, not its parent's.
    pub(crate) fn bind_arguments<'n>(
        &self, params: impl Iterator<Item = &'n Identifier> + Clone, args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<Vec<GenericValue>> {
        let count = args.len();
        let mut values = Vec::with_capacity(count);
        let mut has_names = false;
        for (name, value) in args {
            let Some(name) = name else {
                if has_names {
                    return Err(self.fault(FaultKind::InvalidOperation(
                        "positional parameters must precede all named args".into(),
                    )));
                }

                values.push(value);
                continue;
            };

            let index = params
                .clone()
                .position(|param| *param == name)
                .ok_or_else(|| self.fault(FaultKind::InvalidOperation(format!("bad arg name '{name}'"))))?;
            if !has_names {
                values.resize(count.max(params.clone().count()), GenericValue::Null);
                has_names = true;
            }

            values[index] = value;
        }

        Ok(values)
    }

    /// The procs BYOND puts on its types take no names, except on an atom, where they are ignored
    pub(crate) fn method_arguments(
        &self, function: &CompiledFunction, src: Src, args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<Vec<GenericValue>> {
        let ty = match function.intrinsic {
            Some(Intrinsic::DatumNew) => self.receiver_type(src),
            _ => self.tree.id_of(&function.owner),
        };
        let ignores_names = ty.is_some_and(|ty| self.is_atom_or_image(ty));
        if !ignores_names && args.iter().any(|(name, _)| name.is_some()) {
            return Err(self.fault(FaultKind::InvalidOperation(
                "illegal use of list2args() or named parameters".into(),
            )));
        }

        Ok(args.into_iter().map(|(_, value)| value).collect())
    }

    pub(crate) fn function_name(&self, function: &CompiledFunction) -> String {
        let proc_name = self
            .module
            .strings
            .get(function.proc_name.0 as usize)
            .map(String::as_str)
            .unwrap_or("<intrinsic>");
        function
            .owner
            .name()
            .map(|owner| format!("{owner}.{proc_name}"))
            .unwrap_or_else(|| proc_name.to_owned())
    }

    fn execute(&mut self, frame: &mut Frame) -> Result<()> {
        while let Err(fault) = self.execute_until_fault(frame) {
            self.recover(frame, fault)?;
        }

        Ok(())
    }

    /// A nested call keeps this frame on the stack, so the opcodes that can call are functions of their own
    fn execute_until_fault(&mut self, frame: &mut Frame) -> Result<()> {
        loop {
            if frame.ip >= frame.end {
                return Ok(());
            }

            self.charge(1)?;
            let instruction = frame.ip;
            self.current_offset = Some(CodeOffset(instruction as u32));
            let op = self.enum_operand::<Op>(frame, "opcode")?;
            let result = match op {
                Op::LoadVar => self.load_var(frame),
                Op::Interpolate => self.interpolate(frame),
                Op::AccessField => self.access(frame),
                Op::Index => self.index(frame),
                Op::IndexI => self.index_immediate(frame),
                Op::Call => self.call_value(frame),
                Op::FunctionCall => self.call_direct(frame),
                Op::SuperCall => self.call_super(frame),
                Op::New => self.create(frame),
                Op::Throw => self.throw_value(frame),
                Op::Output => self.output(frame),
                op => match self.step(op, frame) {
                    Ok(ControlFlow::Break(())) => return Ok(()),
                    Ok(ControlFlow::Continue(())) => Ok(()),
                    Err(fault) => Err(fault),
                },
            };
            result?;
        }
    }

    /// Continues at the innermost block that can handle the fault
    fn recover(&mut self, frame: &mut Frame, mut fault: Fault) -> Result<()> {
        while let Some(region) = frame.regions.pop() {
            match region {
                Region::Try { catch } => match self.catch(fault) {
                    Ok(()) => {
                        frame.regions.push(Region::Catch);
                        frame.ip = catch;

                        return Ok(());
                    },
                    Err(uncaught) => fault = uncaught,
                },
                Region::Catch => {},
                Region::Spawn { resume } => {
                    if fault.kind.is_catchable() || fault.kind == FaultKind::Sleep {
                        self.finish_spawn(frame, fault)?;
                        frame.ip = resume;

                        return Ok(());
                    }
                },
            }
        }

        Err(fault)
    }

    /// BYOND runs a `spawn` body in a copy of the proc. A `try` around the `spawn` catches an error in the
    /// copy, which then runs the rest of the proc too
    fn finish_spawn(&mut self, frame: &Frame, fault: Fault) -> Result<()> {
        let is_caught = frame.regions.iter().any(|region| matches!(region, Region::Try { .. }));
        if !is_caught || fault.kind == FaultKind::Sleep {
            self.thrown = None;

            return Ok(());
        }

        if self.depth >= self.limits.call_depth {
            return Err(self.fault(FaultKind::CallDepth));
        }

        let mut copy = self.copy_frame(frame)?;
        copy.regions.retain(|region| !matches!(region, Region::Spawn { .. }));
        self.depth += 1;
        let result = self.recover(&mut copy, fault).and_then(|()| self.execute(&mut copy));
        self.depth -= 1;

        match result {
            Err(fault) if !fault.kind.is_catchable() && fault.kind != FaultKind::Sleep => Err(fault),
            _ => {
                self.thrown = None;

                Ok(())
            },
        }
    }

    fn copy_frame(&mut self, frame: &Frame) -> Result<Frame> {
        self.reserve(frame.registers.len().saturating_add(frame.slots.len()))?;
        let mut copy = frame.clone();
        for register in &mut copy.registers {
            let GenericValue::Iterator(id) = register else {
                continue;
            };

            // both copies go on with the same loop
            if let Some(state) = self.iterators.get(id.0 as usize).cloned() {
                *id = IteratorId(u32::try_from(self.iterators.len()).map_err(|_| self.fault(FaultKind::Memory))?);
                self.iterators.push(state);
            }
        }

        Ok(copy)
    }

    fn leave(&mut self, frame: &mut Frame, regions: u32, target: usize) -> Result<()> {
        for _ in 0..regions {
            let reason = match frame.regions.pop() {
                Some(Region::Try { .. } | Region::Catch) => continue,
                Some(Region::Spawn { .. }) => "leave out of a spawn",
                None => "leave outside a try",
            };

            return Err(self.fault(FaultKind::InvalidOperation(reason.into())));
        }

        frame.ip = target;

        Ok(())
    }

    /// Runs an opcode that never calls a proc
    fn step(&mut self, op: Op, frame: &mut Frame) -> Result<ControlFlow<()>> {
        match op {
            Op::Nop => {},
            Op::MoveConst => {
                let destination = self.register(frame)?;
                let id = ConstantId(self.u32(frame)?);
                let value = self
                    .module
                    .constants
                    .get(id.0 as usize)
                    .cloned()
                    .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
                let value = self.constant(&value)?;
                self.set(frame, destination, value)?;
            },
            Op::MoveImm => {
                let destination = self.register(frame)?;
                let value = self.f32(frame)?;
                self.set(frame, destination, value.into())?;
            },
            Op::Move => {
                let destination = self.register(frame)?;
                let source = self.register(frame)?;
                let value = self.get(frame, source)?.clone();
                self.set(frame, destination, value)?;
            },
            Op::StoreVar => {
                let name = self.identifier(frame)?;
                let source = self.register(frame)?;
                let value = self.get(frame, source)?.clone();
                self.write_name(frame, name, value)?;
            },
            Op::InitVar => {
                let name = self.identifier(frame)?;
                let source = self.register(frame)?;
                let value = self.get(frame, source)?.clone();
                self.initialize_name(frame, name, value)?;
            },
            Op::LoadSlot => {
                let destination = self.register(frame)?;
                let slot = self.u32(frame)? as usize;
                let value = frame
                    .slots
                    .get(slot)
                    .cloned()
                    .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
                self.set(frame, destination, value)?;
            },
            Op::StoreSlot => {
                let slot = self.u32(frame)? as usize;
                let source = self.register(frame)?;
                let value = self.get(frame, source)?.clone();
                *frame
                    .slots
                    .get_mut(slot)
                    .ok_or_else(|| self.fault(FaultKind::InvalidReference))? = value;
            },
            Op::LoadStatic => {
                let destination = self.register(frame)?;
                let id = self.static_id(frame)?;
                let value = self
                    .runtime
                    .heap
                    .static_value(Static::Local(id))
                    .cloned()
                    .unwrap_or_default();
                self.set(frame, destination, value)?;
            },
            Op::StoreStatic | Op::InitStatic => {
                let id = self.static_id(frame)?;
                let source = self.register(frame)?;
                let value = self.get(frame, source)?.clone();
                // an initialized static stays untouched, so the journal does not see a write
                if op == Op::StoreStatic || self.runtime.heap.static_value(Static::Local(id)).is_none() {
                    *self.runtime.heap.static_value_mut(Static::Local(id)) = Some(value);
                }
            },
            Op::LoadBuiltin => {
                let destination = self.register(frame)?;
                let builtin = self.enum_operand::<Builtin>(frame, "builtin")?;
                let value = self.builtin_value(frame, builtin)?;
                self.set(frame, destination, value)?;
            },
            Op::StoreBuiltin => {
                let builtin = self.enum_operand::<Builtin>(frame, "builtin")?;
                let source = self.register(frame)?;
                let value = self.get(frame, source)?.clone();
                match builtin {
                    Builtin::ThisProc => frame.this = value,
                    _ => return Err(self.fault(FaultKind::InvalidOperation("builtin is not assignable".into()))),
                }
            },
            Op::Unary => {
                let destination = self.register(frame)?;
                let op = self.enum_operand::<Unary>(frame, "unary")?;
                let source = self.register(frame)?;
                let value = self.get(frame, source)?.clone();
                let value = self.unary(op, value)?;
                self.set(frame, destination, value)?;
            },
            Op::Binary => {
                let destination = self.register(frame)?;
                let op = self.enum_operand::<Binary>(frame, "binary")?;
                let left = self.register(frame)?;
                let right = self.register(frame)?;
                let left = self.get(frame, left)?.clone();
                let right = self.get(frame, right)?.clone();
                let value = self.binary(op, left, right)?;
                self.set(frame, destination, value)?;
            },
            Op::BinaryI => {
                let destination = self.register(frame)?;
                let op = self.enum_operand::<Binary>(frame, "binary")?;
                let left = self.register(frame)?;
                let right = self.f32(frame)?;
                let left = self.get(frame, left)?.clone();
                let value = self.binary(op, left, right.into())?;
                self.set(frame, destination, value)?;
            },
            Op::CompoundBinary => {
                let destination = self.register(frame)?;
                let op = self.enum_operand::<Binary>(frame, "binary")?;
                let left = self.register(frame)?;
                let right = self.register(frame)?;
                let left = self.get(frame, left)?.clone();
                let right = self.get(frame, right)?.clone();
                let value = self.compound_binary(op, left, right)?;
                self.set(frame, destination, value)?;
            },
            Op::CompoundBinaryI => {
                let destination = self.register(frame)?;
                let op = self.enum_operand::<Binary>(frame, "binary")?;
                let left = self.register(frame)?;
                let right = self.f32(frame)?;
                let left = self.get(frame, left)?.clone();
                let value = self.compound_binary(op, left, right.into())?;
                self.set(frame, destination, value)?;
            },
            Op::Initial => {
                let destination = self.register(frame)?;
                let has_object = self.boolean(frame)?;
                let name = self.identifier(frame)?;
                let object = if has_object { Some(self.register(frame)?) } else { None };
                let object = object.map(|object| self.get(frame, object).cloned()).transpose()?;
                let value = self.initial_value(frame, object, &name)?;
                self.set(frame, destination, value)?;
            },
            Op::ModifiedType => {
                let destination = self.register(frame)?;
                let path = self.path(frame)?;
                let count = self.u32(frame)? as usize;
                let overrides = (0..count)
                    .map(|_| {
                        let name = self.identifier(frame)?;
                        let register = self.register(frame)?;
                        Ok((name, self.get(frame, register)?.clone()))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let value = GenericValue::ModifiedType(Box::new(ModifiedType { path, overrides }));
                self.set(frame, destination, value)?;
            },
            Op::MakeList => {
                let destination = self.register(frame)?;
                let args = self.argument_values(frame)?;
                let value = self.make_list(args)?;
                self.set(frame, destination, value)?;
            },
            Op::MakeAlist => {
                let destination = self.register(frame)?;
                let args = self.argument_values(frame)?;
                let value = self.make_alist(args)?;
                self.set(frame, destination, value)?;
            },
            Op::Pick => {
                let destination = self.register(frame)?;
                let count = self.u32(frame)? as usize;
                let mut weighted = Vec::with_capacity(count);
                let mut operands = Vec::with_capacity(count);
                for _ in 0..count {
                    let is_weighted = self.boolean(frame)?;
                    weighted.push(is_weighted);
                    if is_weighted {
                        let weight = self.register(frame)?;
                        operands.push(self.get(frame, weight)?.clone());
                    }

                    let value = self.register(frame)?;
                    operands.push(self.get(frame, value)?.clone());
                }

                let value = self.pick(&weighted, operands)?;
                self.set(frame, destination, value)?;
            },
            Op::InRange => {
                let destination = self.register(frame)?;
                let has_step = self.boolean(frame)?;
                let value = self.register(frame)?;
                let start = self.register(frame)?;
                let end = self.register(frame)?;
                let step = if has_step { Some(self.register(frame)?) } else { None };
                let value = self.get(frame, value)?.clone();
                let start = self.get(frame, start)?.clone();
                let end = self.get(frame, end)?.clone();
                let step = match step {
                    Some(step) => self.get(frame, step)?.clone(),
                    None => 1.into(),
                };
                let value = self.in_range(value, start, end, step)?;
                self.set(frame, destination, value)?;
            },
            Op::Range => {
                let destination = self.register(frame)?;
                let has_step = self.boolean(frame)?;
                let start = self.register(frame)?;
                let end = self.register(frame)?;
                let step = if has_step { Some(self.register(frame)?) } else { None };
                let start = self.number(self.get(frame, start)?)?;
                let end = self.number(self.get(frame, end)?)?;
                let step = match step {
                    Some(step) => self.number(self.get(frame, step)?)?,
                    None => 1.0,
                };
                self.set(frame, destination, GenericValue::Range(RangeValue { start, end, step }))?;
            },
            Op::IterInit => {
                let destination = self.register(frame)?;
                let ty = if self.boolean(frame)? {
                    Some(self.path(frame)?)
                } else {
                    None
                };

                let value_is_associated = self.boolean(frame)?;
                let list = self.register(frame)?;
                let value = self.get(frame, list)?.clone();
                let iterator = self.iterator(value, ty, value_is_associated)?;
                self.set(frame, destination, GenericValue::Iterator(iterator))?;
            },
            Op::IterNext => {
                let destination = self.register(frame)?;
                let iterator = self.register(frame)?;
                let iterator = self.iterator_id(self.get(frame, iterator)?.clone())?;
                let value = self.iterator_next(iterator)?;
                self.set(frame, destination, value.into())?;
            },
            Op::IterValue => {
                let destination = self.register(frame)?;
                let iterator = self.register(frame)?;
                let iterator = self.iterator_id(self.get(frame, iterator)?.clone())?;
                let value = self.iterator_value(iterator)?;
                self.set(frame, destination, value)?;
            },
            Op::IterKey => {
                let destination = self.register(frame)?;
                let iterator = self.register(frame)?;
                let iterator = self.iterator_id(self.get(frame, iterator)?.clone())?;
                let value = self.iterator_key(iterator)?;
                self.set(frame, destination, value)?;
            },
            Op::RangeTest => {
                let destination = self.register(frame)?;
                let current = self.register(frame)?;
                let end = self.register(frame)?;
                let step = self.register(frame)?;
                let current = self.number(self.get(frame, current)?)?;
                let end = self.number(self.get(frame, end)?)?;
                let step = self.number(self.get(frame, step)?)?;
                let value = match step.partial_cmp(&0.0) {
                    Some(std::cmp::Ordering::Greater) => current <= end,
                    Some(std::cmp::Ordering::Less) => current >= end,
                    _ => return Err(self.fault(FaultKind::InvalidOperation("range step must be nonzero".into()))),
                };
                self.set(frame, destination, value.into())?;
            },
            Op::SetField => {
                let name = self.identifier(frame)?;
                let access = self.enum_operand::<Access>(frame, "access")?;
                let object = self.register(frame)?;
                let value = self.register(frame)?;
                let object = self.get(frame, object)?.clone();
                let value = self.get(frame, value)?.clone();
                if !(object == GenericValue::Null && matches!(access, Access::SafeDot | Access::SafeColon)) {
                    self.write_field(object, name, value)?;
                }
            },
            Op::SetIndex => {
                let conditional = self.boolean(frame)?;
                let object = self.register(frame)?;
                let key = self.register(frame)?;
                let value = self.register(frame)?;
                let object = self.get(frame, object)?.clone();
                let key = self.get(frame, key)?.clone();
                let value = self.get(frame, value)?.clone();

                if conditional && object == GenericValue::Null {
                    return Ok(ControlFlow::Continue(()));
                }

                self.set_index(object.clone(), key.clone(), value.clone())?;

                if matches!(object, GenericValue::ArgList(id) | GenericValue::List(id) if Some(id) == frame.args)
                    && let GenericValue::Num(index) = key
                {
                    let index = (index as usize).wrapping_sub(1);
                    if index < self.function(frame.function)?.parameter_count as usize
                        && let Some(slot) = frame.registers.get_mut(index)
                    {
                        *slot = value;
                    }
                }
            },
            Op::Jump => {
                frame.ip = self.jump_target(frame)?;
            },
            Op::JumpIfFalse => {
                let target = self.jump_target(frame)?;
                let condition = self.register(frame)?;
                if !self.get(frame, condition)?.truthy() {
                    frame.ip = target;
                }
            },
            Op::Leave => {
                let regions = self.u32(frame)?;
                let target = self.jump_target(frame)?;
                self.leave(frame, regions, target)?;
            },
            Op::Return => return Ok(ControlFlow::Break(())),
            Op::ReturnValue => {
                let source = self.register(frame)?;
                frame.this = self.get(frame, source)?.clone();
                return Ok(ControlFlow::Break(()));
            },
            Op::ReturnValueI => {
                frame.this = self.f32(frame)?.into();
                return Ok(ControlFlow::Break(()));
            },
            Op::ReturnNull => {
                frame.this = GenericValue::Null;
                return Ok(ControlFlow::Break(()));
            },
            Op::Del => {
                let source = self.register(frame)?;
                let value = self.get(frame, source)?.clone();
                self.delete(value)?;
            },
            Op::TryCatch => {
                let body = self.jump_target(frame)?;
                let catch = self.jump_target(frame)?;
                frame.regions.push(Region::Try { catch });
                frame.ip = body;
            },
            Op::Spawn => {
                let body = self.jump_target(frame)?;
                frame.regions.push(Region::Spawn { resume: frame.ip });
                frame.ip = body;
            },
            Op::EndSpawn => loop {
                match frame.regions.pop() {
                    Some(Region::Spawn { resume }) => {
                        frame.ip = resume;
                        break;
                    },
                    Some(Region::Try { .. } | Region::Catch) => {},
                    None => return Ok(ControlFlow::Break(())),
                }
            },
            Op::CatchValue => {
                let destination = self.register(frame)?;
                let value = self.thrown.take().unwrap_or_default();
                self.set(frame, destination, value)?;
            },
            Op::Blocked => {
                let reason = self.string(frame)?.to_owned();
                return Err(self.fault(FaultKind::Blocked(reason)));
            },
            Op::Trap => {
                let reason = self.string(frame)?.to_owned();
                return Err(self.fault(FaultKind::Trap(reason)));
            },
            Op::DefaultParameter => {
                let parameter = self.register(frame)?;
                let source = self.register(frame)?;
                let value = self.get(frame, source)?.clone();
                let slot = frame
                    .registers
                    .get_mut(usize::from(parameter.0))
                    .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
                if *slot == GenericValue::Omitted {
                    *slot = value;
                }
            },
            Op::LoadVar
            | Op::Interpolate
            | Op::AccessField
            | Op::Index
            | Op::IndexI
            | Op::Call
            | Op::FunctionCall
            | Op::SuperCall
            | Op::New
            | Op::Throw
            | Op::Output => {
                unreachable!("execute() runs {op:?}")
            },
        }

        Ok(ControlFlow::Continue(()))
    }

    fn load_var(&mut self, frame: &mut Frame) -> Result<()> {
        let destination = self.register(frame)?;
        let name = self.identifier(frame)?;
        let value = self.read_name(frame, &name)?;

        self.set(frame, destination, value)
    }

    fn interpolate(&mut self, frame: &mut Frame) -> Result<()> {
        let destination = self.register(frame)?;
        let value_count = self.u32(frame)? as usize;
        let chunk_count = self.u32(frame)? as usize;
        let chunks = (0..chunk_count)
            .map(|_| self.string(frame).map(ToOwned::to_owned))
            .collect::<Result<Vec<_>>>()?;
        let registers = (0..value_count)
            .map(|_| self.register(frame))
            .collect::<Result<Vec<_>>>()?;
        let mut output = String::new();
        for (index, chunk) in chunks.iter().enumerate() {
            output.push_str(chunk);
            if let Some(value) = registers.get(index) {
                let value = self.get(frame, *value)?.clone();
                if matches!(value, GenericValue::Object(_) | GenericValue::Proc(_)) {
                    self.is_cacheable = false;
                }

                let is_leading = output.is_empty();
                output.push_str(&self.embedded_text(&value, is_leading));
            }

            if output.len() > self.limits.text_bytes {
                return Err(self.fault(FaultKind::Memory));
            }
        }

        let value = self.text(output)?;

        self.set(frame, destination, value)
    }

    fn access(&mut self, frame: &mut Frame) -> Result<()> {
        let destination = self.register(frame)?;
        let name = self.identifier(frame)?;
        let access = self.enum_operand::<Access>(frame, "access")?;
        let method = self.boolean(frame)?;
        let object = self.register(frame)?;
        let object = self.get(frame, object)?.clone();
        let value = self.access_field(object, name, access, method)?;

        self.set(frame, destination, value)
    }

    fn index(&mut self, frame: &mut Frame) -> Result<()> {
        let destination = self.register(frame)?;
        let conditional = self.boolean(frame)?;
        let object = self.register(frame)?;
        let key = self.register(frame)?;
        let object = self.get(frame, object)?.clone();
        let key = self.get(frame, key)?.clone();
        let value = if conditional && object == GenericValue::Null {
            GenericValue::Null
        } else {
            self.get_index(object, key)?
        };

        self.set(frame, destination, value)
    }

    fn index_immediate(&mut self, frame: &mut Frame) -> Result<()> {
        let destination = self.register(frame)?;
        let conditional = self.boolean(frame)?;
        let object = self.register(frame)?;
        let key = self.f32(frame)?;
        let object = self.get(frame, object)?.clone();
        let value = if conditional && object == GenericValue::Null {
            GenericValue::Null
        } else {
            self.get_index(object, key.into())?
        };

        self.set(frame, destination, value)
    }

    fn call_value(&mut self, frame: &mut Frame) -> Result<()> {
        let destination = self.register(frame)?;
        let conditional = self.boolean(frame)?;
        let callee = self.register(frame)?;
        let args = self.arguments(frame)?;
        let callee = self.get(frame, callee)?.clone();
        let value = if conditional && callee == GenericValue::Null {
            GenericValue::Null
        } else {
            self.invoke(callee, args, frame)?
        };

        self.set(frame, destination, value)
    }

    fn call_direct(&mut self, frame: &mut Frame) -> Result<()> {
        let destination = self.register(frame)?;
        let function = FunctionId(self.u32(frame)?);
        let args = self.arguments(frame)?;
        let value = self.invoke_function(function, args, frame)?;

        self.set(frame, destination, value)
    }

    fn call_super(&mut self, frame: &mut Frame) -> Result<()> {
        let destination = self.register(frame)?;
        let forwards_extra_args = self.boolean(frame)?;
        let mut args = self.arguments(frame)?;
        if forwards_extra_args {
            args.extend(frame.extra_args.iter().cloned().map(|value| (None, value)));
        }

        let value = self.invoke_super(args, frame)?;

        self.set(frame, destination, value)
    }

    fn create(&mut self, frame: &mut Frame) -> Result<()> {
        let destination = self.register(frame)?;
        let has_type = self.boolean(frame)?;
        let ty = if has_type {
            let ty = self.register(frame)?;
            self.get(frame, ty)?.clone()
        } else {
            GenericValue::Null
        };
        let value = if self.is_alist_type(&ty) {
            let args = self.written_arguments(frame)?;
            self.new_alist(args)?
        } else {
            let args = self.arguments(frame)?;
            self.new_object(ty, args)?
        };

        self.set(frame, destination, value)
    }

    fn throw_value(&mut self, frame: &mut Frame) -> Result<()> {
        let source = self.register(frame)?;
        let value = self.get(frame, source)?.clone();

        Err(self.throw(value))
    }

    fn output(&mut self, frame: &mut Frame) -> Result<()> {
        match self.enum_operand::<OutputTargetKind>(frame, "output target")? {
            OutputTargetKind::Value | OutputTargetKind::Index => {
                return Err(self.fault(FaultKind::Blocked("output".into())));
            },
            OutputTargetKind::Field => {
                let name = self.identifier(frame)?;
                let _access = self.enum_operand::<Access>(frame, "access")?;
                let object = self.register(frame)?;
                let value = self.register(frame)?;
                if *self.get(frame, object)? != GenericValue::World || name.as_str() != vars::LOG {
                    return Err(self.fault(FaultKind::Blocked("output".into())));
                }

                let value = self.get(frame, value)?.clone();
                let text = strip_text_macros(&self.text_of(&value));
                self.runtime.output.push(text);
            },
        }

        Ok(())
    }

    fn bytes<const N: usize>(&self, frame: &mut Frame) -> Result<[u8; N]> {
        let end = frame
            .ip
            .checked_add(N)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        let bytes = self
            .module
            .code
            .get(frame.ip..end)
            .filter(|_| end <= frame.end)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        frame.ip = end;

        Ok(bytes.try_into().expect("slice of length N"))
    }

    fn u8(&self, frame: &mut Frame) -> Result<u8> {
        let [value] = self.bytes::<1>(frame)?;

        Ok(value)
    }

    fn u32(&self, frame: &mut Frame) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes::<4>(frame)?))
    }

    fn f32(&self, frame: &mut Frame) -> Result<f32> {
        Ok(f32::from_le_bytes(self.bytes::<4>(frame)?))
    }

    fn register(&self, frame: &mut Frame) -> Result<RegisterId> {
        Ok(RegisterId(u16::from_le_bytes(self.bytes::<2>(frame)?)))
    }

    fn enum_operand<T>(&self, frame: &mut Frame, kind: &str) -> Result<T>
    where
        T: TryFrom<u8, Error = u8>,
    {
        let value = self.u8(frame)?;
        T::try_from(value).map_err(|value| {
            self.fault(FaultKind::InvalidOperation(format!(
                "invalid {kind} operand 0x{value:02x}"
            )))
        })
    }

    fn boolean(&self, frame: &mut Frame) -> Result<bool> {
        match self.u8(frame)? {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(self.fault(FaultKind::InvalidOperation(format!("invalid boolean operand {value}")))),
        }
    }

    fn string<'b>(&self, frame: &mut Frame) -> Result<&'b str>
    where
        'a: 'b,
    {
        let id = StringId(self.u32(frame)?);
        self.module
            .strings
            .get(id.0 as usize)
            .map(String::as_str)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))
    }

    fn identifier(&self, frame: &mut Frame) -> Result<Identifier> {
        let id = StringId(self.u32(frame)?);
        self.module
            .symbols
            .get(id.0 as usize)
            .cloned()
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))
    }

    fn path(&self, frame: &mut Frame) -> Result<TreePath> {
        let id = PathId(self.u32(frame)?);
        self.module
            .paths
            .get(id.0 as usize)
            .cloned()
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))
    }

    fn function(&self, id: FunctionId) -> Result<&CompiledFunction> {
        self.module
            .function(id)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))
    }

    fn jump_target(&self, frame: &mut Frame) -> Result<usize> {
        let target = self.u32(frame)? as usize;
        if target < frame.start || target >= frame.end {
            return Err(self.fault(FaultKind::InvalidOperation("jump outside function".into())));
        }
        Ok(target)
    }
}

impl Evaluator<'_> {
    pub(crate) fn constant(&mut self, value: &Value) -> Result<GenericValue> {
        let mut pending = vec![value];
        while let Some(value) = pending.pop() {
            match value {
                Value::Text(text) | Value::Resource(text) if text.len() > self.limits.text_bytes => {
                    return Err(self.fault(FaultKind::Memory));
                },
                Value::List(entries) => {
                    self.reserve(entries.len().saturating_mul(2).saturating_add(1))?;
                    for entry in entries {
                        pending.push(&entry.key);
                        if let Some(value) = &entry.value {
                            pending.push(value);
                        }
                    }
                },
                _ => {},
            }
        }

        self.runtime
            .constant(value, self.limits)
            .map_err(|kind| self.fault(kind))
    }

    pub(crate) fn object_mut(&mut self, id: ObjectId) -> Result<&mut Object> {
        let (module, current, offset) = (self.module, self.current, self.current_offset);
        self.runtime
            .heap
            .object_mut(id)
            .map_err(|kind| fault_at(module, current, offset, kind))
    }

    pub(crate) fn list_mut(&mut self, id: ListId) -> Result<&mut ListData> {
        let (module, current, offset) = (self.module, self.current, self.current_offset);
        self.runtime
            .heap
            .list_mut(id)
            .map_err(|kind| fault_at(module, current, offset, kind))
    }

    fn name_target(&self, frame: &Frame, name: &Identifier) -> GenericValue {
        if let Some(id) = frame.src.list()
            && name.as_str() == vars::LEN
        {
            return GenericValue::List(id);
        }

        if let Some(src) = frame.src.object()
            && let Some(object) = self.runtime.heap.object(src)
            && (object.vars.contains_key(name)
                || self
                    .tree
                    .var_declaration(object.ty, name)
                    .is_some_and(|(owner, _)| owner.id != TypeId::ROOT)
                || matches!(
                    name.as_str(),
                    vars::LOC
                        | vars::CONTENTS
                        | vars::X
                        | vars::Y
                        | vars::Z
                        | vars::TYPE
                        | vars::PARENT_TYPE
                        | vars::OVERLAYS
                        | vars::UNDERLAYS
                        | vars::APPEARANCE
                ))
        {
            return GenericValue::Object(src);
        }

        GenericValue::Global
    }

    pub(crate) fn receiver_type(&self, receiver: Src) -> Option<TypeId> {
        match receiver {
            Src::None => None,
            Src::Object(id) => self.runtime.heap.object(id).map(|object| object.ty),
            Src::List(id) => match self.runtime.heap.list(id)?.kind {
                ListKind::List | ListKind::Vars(_) => self.tree.intrinsic_type(IntrinsicType::List),
                ListKind::Alist => self.tree.intrinsic_type(IntrinsicType::Alist),
            },
        }
    }

    fn static_id(&self, frame: &mut Frame) -> Result<u32> {
        let id = self.u32(frame)?;
        if id >= self.module.static_count {
            return Err(self.fault(FaultKind::InvalidReference));
        }

        Ok(id)
    }

    fn read_name(&mut self, frame: &Frame, name: &Identifier) -> Result<GenericValue> {
        self.read_field(self.name_target(frame, name), name)
    }

    fn write_name(&mut self, frame: &mut Frame, name: Identifier, value: GenericValue) -> Result<()> {
        self.write_field(self.name_target(frame, &name), name, value)
    }

    fn initialize_name(&mut self, frame: &mut Frame, name: Identifier, value: GenericValue) -> Result<()> {
        let target = self.name_target(frame, &name);
        let storage = match target {
            GenericValue::Object(id) => id,
            GenericValue::Global => self
                .runtime
                .global
                .ok_or_else(|| self.fault(FaultKind::InvalidReference))?,
            _ => return Err(self.fault(FaultKind::InvalidReference)),
        };

        if !self
            .runtime
            .heap
            .object(storage)
            .is_some_and(|object| object.vars.contains_key(&name))
        {
            self.object_mut(storage)?.vars.insert(name, value);
        }

        Ok(())
    }

    fn builtin_value(&mut self, frame: &mut Frame, builtin: Builtin) -> Result<GenericValue> {
        Ok(match builtin {
            Builtin::Src => frame.src.value(),
            Builtin::Usr => frame.usr.map(GenericValue::Object).unwrap_or_default(),
            Builtin::World => GenericValue::World,
            Builtin::Global => GenericValue::Global,
            Builtin::Args => {
                if let Some(args) = frame.args {
                    GenericValue::List(args)
                } else {
                    let entries = self
                        .frame_args(frame)
                        .into_iter()
                        .map(|value| (value, None))
                        .collect::<Vec<_>>();
                    let value = self.list(entries)?;
                    let GenericValue::List(id) = value else {
                        return Err(self.fault(FaultKind::InvalidReference));
                    };
                    frame.args = Some(id);
                    GenericValue::List(id)
                }
            },
            Builtin::Callee => GenericValue::Proc(ProcRef {
                src: frame.src,
                proc: frame.proc,
            }),
            Builtin::Caller => return Err(self.fault(FaultKind::Unsupported("caller".into()))),
            Builtin::ThisProc => frame.this.clone(),
            Builtin::SuperProc => return Err(self.fault(FaultKind::Unsupported("super proc value".into()))),
        })
    }

    fn frame_args(&self, frame: &Frame) -> Vec<GenericValue> {
        if let Some(list) = frame.args.and_then(|id| self.runtime.heap.list(id)) {
            return list.entries.iter().map(|(value, _)| value.clone()).collect::<Vec<_>>();
        }

        let count = self
            .module
            .function(frame.function)
            .map_or(0, |function| function.parameter_count as usize);
        frame
            .registers
            .iter()
            .take(count)
            .map(|value| {
                if *value == GenericValue::Omitted {
                    GenericValue::Null
                } else {
                    value.clone()
                }
            })
            .chain(frame.extra_args.iter().cloned())
            .collect::<Vec<_>>()
    }

    fn arguments(&mut self, frame: &mut Frame) -> Result<Vec<(Option<Identifier>, GenericValue)>> {
        Ok(self
            .argument_values(frame)?
            .into_iter()
            .map(|(key, value)| match key {
                Some(GenericValue::Text(name)) => (Some(name.as_ref().into()), value),
                Some(key) => (None, key),
                None => (None, value),
            })
            .collect::<Vec<_>>())
    }

    fn argument_values(&mut self, frame: &mut Frame) -> Result<Vec<(Option<GenericValue>, GenericValue)>> {
        let written = self.written_arguments(frame)?;
        if !written
            .iter()
            .any(|(_, value)| matches!(value, GenericValue::ArgList(_)))
        {
            return Ok(written);
        }

        let mut args = Vec::with_capacity(written.len());
        for (key, value) in written {
            let GenericValue::ArgList(id) = value else {
                args.push((key, value));
                continue;
            };

            let entries = self
                .runtime
                .heap
                .list(id)
                .map(ListData::ordered)
                .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
            self.charge(entries.len())?;
            args.extend(
                entries
                    .into_iter()
                    .map(|(entry, association)| match (entry, association) {
                        (name, Some(value)) => (Some(name), value),
                        (value, _) => (None, value),
                    }),
            );
        }

        Ok(args)
    }

    /// the arguments with an `arglist()` still in one piece
    fn written_arguments(&mut self, frame: &mut Frame) -> Result<Vec<(Option<GenericValue>, GenericValue)>> {
        let count = self.u32(frame)? as usize;
        let mut args = Vec::with_capacity(count);
        for _ in 0..count {
            let shape = self.u8(frame)?;
            if shape & !(ARGUMENT_KEY | ARGUMENT_VALUE) != 0 {
                return Err(self.fault(FaultKind::InvalidOperation(format!(
                    "invalid argument shape 0x{shape:02x}"
                ))));
            }

            let key = if shape & ARGUMENT_KEY != 0 {
                let key = self.register(frame)?;
                Some(self.get(frame, key)?.clone())
            } else {
                None
            };

            let value = if shape & ARGUMENT_VALUE != 0 {
                let value = self.register(frame)?;
                self.get(frame, value)?.clone()
            } else {
                GenericValue::Omitted
            };

            args.push((key, value));
        }

        Ok(args)
    }

    fn invoke_function(
        &mut self, id: FunctionId, args: Vec<(Option<Identifier>, GenericValue)>, frame: &mut Frame,
    ) -> Result<GenericValue> {
        let module = self.module;
        let function = module
            .function(id)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        if !function.external {
            return self.call_function(function, Src::None, frame.usr, args);
        }

        let identifier = module
            .symbols
            .get(function.name.0 as usize)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;

        // `initial(local)` is lowered as an external call because it has no declaration to
        // inspect
        if identifier.as_str() == "initial" {
            return Ok(args.first().map(|(_, value)| value.clone()).unwrap_or_default());
        }

        let src_type = self.receiver_type(frame.src);

        if let Some(proc) = src_type.and_then(|ty| self.find_proc(ty, identifier)) {
            return self.call_function_for_proc(proc, frame.src, frame.usr, args);
        }

        if let Some(proc) = self.find_proc(TypeId::ROOT, identifier) {
            return self.call_function_for_proc(proc, Src::None, frame.usr, args);
        }

        Err(self.fault(FaultKind::MissingProc(identifier.as_str().to_owned())))
    }

    fn call_function_for_proc(
        &mut self, proc: ProcId, src: Src, usr: Option<ObjectId>, args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<GenericValue> {
        let module = self.module;
        let function = module
            .function_for_proc(proc)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;

        self.call_function(function, src, usr, args)
    }

    fn invoke(
        &mut self, callee: GenericValue, args: Vec<(Option<Identifier>, GenericValue)>, frame: &mut Frame,
    ) -> Result<GenericValue> {
        match callee {
            GenericValue::Proc(reference) => {
                self.call_function_for_proc(reference.proc, reference.src, frame.usr, args)
            },
            GenericValue::External(function) => self.call_external(&function, &args),
            GenericValue::Path(path) if path.flags.intersects(PathFlags::IS_PROC | PathFlags::IS_VERB) => {
                let name = path
                    .name()
                    .cloned()
                    .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
                let owner = TreePath::new(path.declaration_owner().to_vec(), true);
                let proc = self
                    .tree
                    .id_of(&owner)
                    .and_then(|ty| self.find_proc(ty, &name))
                    .ok_or_else(|| self.fault(FaultKind::MissingProc(path.to_string())))?;
                self.call_function_for_proc(proc, frame.src, frame.usr, args)
            },
            _ => Err(self.fault(FaultKind::Blocked("dynamic call".into()))),
        }
    }

    fn invoke_super(&mut self, args: Vec<(Option<Identifier>, GenericValue)>, frame: &Frame) -> Result<GenericValue> {
        let module = self.module;
        let function = module
            .function(frame.function)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        let parent = self
            .tree
            .id_of(&function.owner)
            .and_then(|id| self.tree.get(id))
            .and_then(|declaration| declaration.parent);
        let name = module
            .symbols
            .get(function.proc_name.0 as usize)
            .cloned()
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        let proc = function
            .previous
            .or_else(|| parent.and_then(|parent| self.find_proc(parent, &name)));

        match proc {
            Some(proc) => self.call_function_for_proc(proc, frame.src, frame.usr, args),
            None => Ok(GenericValue::Null),
        }
    }

    /// `obj.foo()` finds the proc `foo`, and `obj.foo` finds the var when the type has one of each
    fn access_field(
        &mut self, object: GenericValue, name: Identifier, access: Access, method: bool,
    ) -> Result<GenericValue> {
        if object == GenericValue::Null && matches!(access, Access::SafeDot | Access::SafeColon) {
            return Ok(GenericValue::Null);
        }

        match object {
            GenericValue::Object(id) => {
                let has_var = !method
                    && self.runtime.heap.object(id).is_some_and(|object| {
                        object.vars.contains_key(&name) || self.tree.var_declaration(object.ty, &name).is_some()
                    });
                if !has_var
                    && let Some(proc) = self
                        .runtime
                        .heap
                        .object(id)
                        .and_then(|object| self.find_proc(object.ty, &name))
                {
                    Ok(GenericValue::Proc(ProcRef {
                        src: Src::Object(id),
                        proc,
                    }))
                } else {
                    self.read_field(GenericValue::Object(id), &name)
                }
            },
            GenericValue::List(id) | GenericValue::ArgList(id) if name.as_str() == vars::LEN => {
                self.read_field(GenericValue::List(id), &name)
            },
            GenericValue::List(id) | GenericValue::ArgList(id) => {
                let receiver = Src::List(id);

                match self.receiver_type(receiver).and_then(|ty| self.find_proc(ty, &name)) {
                    Some(proc) => Ok(GenericValue::Proc(ProcRef { src: receiver, proc })),
                    None if method => Err(self.fault(FaultKind::MissingProc(format!("list.{name}")))),
                    None => self.read_field(GenericValue::List(id), &name),
                }
            },
            GenericValue::Global => {
                let has_var = !method && self.tree.var_declaration(TypeId::ROOT, &name).is_some();
                if !has_var && let Some(proc) = self.find_proc(TypeId::ROOT, &name) {
                    Ok(GenericValue::Proc(ProcRef { src: Src::None, proc }))
                } else {
                    self.read_field(GenericValue::Global, &name)
                }
            },
            GenericValue::World => match self.world_type().and_then(|ty| self.find_proc(ty, &name)) {
                Some(proc) => Ok(GenericValue::Proc(ProcRef {
                    src: self.runtime.world_object.into(),
                    proc,
                })),
                None => self.read_field(GenericValue::World, &name),
            },
            value => self.read_field(value, &name),
        }
    }

    fn initial_value(
        &mut self, frame: &Frame, object: Option<GenericValue>, name: &Identifier,
    ) -> Result<GenericValue> {
        let object = object.unwrap_or_else(|| self.name_target(frame, name));
        let ty = match object {
            GenericValue::Object(id) => self.runtime.heap.object(id).map(|object| object.ty),
            GenericValue::Global => Some(TypeId::ROOT),
            GenericValue::Path(path) => self.tree.id_of(&path),
            _ => None,
        };
        if let Some(ty) = ty {
            match name.as_str() {
                vars::TYPE => return Ok(self.type_path(Some(ty))),
                vars::PARENT_TYPE => return Ok(self.parent_path(ty)),
                _ => {},
            }
        }
        let value = ty
            .and_then(|ty| self.tree.var_inherited(ty, name))
            .map(|variable| variable.value.clone())
            .unwrap_or(Value::Null);

        self.constant(&value)
    }
}

impl Evaluator<'_> {
    fn read_vars(&mut self, id: ObjectId) -> Result<GenericValue> {
        let cached = self.vars_lists.get(&id).copied();
        let object = self
            .runtime
            .heap
            .object(id)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        let ty = object.ty;

        let mut names = object.vars.keys().cloned().collect::<HashSet<_>>();
        let builtins = self.tree.builtins();
        names.extend([&builtins.r#type, &builtins.parent_type, &builtins.vars, &builtins.tag].map(Clone::clone));
        // instance vars only: no globals, which live on the root, and no static vars
        for declaration in self
            .tree
            .ancestors(ty)
            .filter(|declaration| declaration.id != TypeId::ROOT)
        {
            names.extend(
                declaration
                    .vars
                    .iter()
                    .filter(|(_, variable)| !variable.modifiers.is_shared())
                    .map(|(name, _)| name.clone()),
            );
        }

        let mut names = names.into_iter().collect::<Vec<_>>();
        names.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        if cached.is_none() {
            self.reserve(names.len())?;
        }

        let mut entries = Vec::with_capacity(names.len());
        for name in names {
            let value = match name.as_str() {
                vars::VARS => GenericValue::Null,
                _ => self.read_field(GenericValue::Object(id), &name)?,
            };
            entries.push((GenericValue::Text(name.as_str().into()), Some(value)));
        }

        // one list per object, refreshed on every read so writes made since show up and edits to it don't stick
        if let Some(list) = cached {
            self.list_mut(list)?.replace(entries);

            return Ok(GenericValue::List(list));
        }

        let list = self.list(entries)?;
        if let GenericValue::List(list_id) = list {
            self.list_mut(list_id)?.kind = ListKind::Vars(id);
            self.vars_lists.insert(id, list_id);
        }

        Ok(list)
    }

    pub fn read_field(&mut self, object: GenericValue, name: &Identifier) -> Result<GenericValue> {
        let key = name.as_str();
        match object {
            GenericValue::World => self.read_world_field(name),
            GenericValue::Global => {
                let global = self.runtime.global.map(GenericValue::Object).unwrap_or_default();
                self.read_field(global, name)
            },
            GenericValue::List(id) | GenericValue::ArgList(id) => match key {
                vars::LEN => Ok(self.list_len(id).into()),
                vars::TYPE => Ok(self.type_path(self.receiver_type(Src::List(id)))),
                vars::PARENT_TYPE | vars::TAG => Ok(GenericValue::Null),
                _ => Err(self.fault(FaultKind::MissingVariable(format!("list.{key}")))),
            },
            GenericValue::Path(path) => self.read_type_field(path, name),
            GenericValue::Object(id) => {
                let value = match self.read_builtin_field(id, name)? {
                    Some(value) => value,
                    None => self.read_stored_field(id, name)?,
                };

                if self.is_transform(id, key) {
                    self.copy_transform(&value)
                } else {
                    Ok(value)
                }
            },
            GenericValue::Null => Err(self.fault(FaultKind::Null(format!("read null.{key}")))),
            _ => Err(self.fault(FaultKind::InvalidReference)),
        }
    }

    fn read_world_field(&mut self, name: &Identifier) -> Result<GenericValue> {
        let key = name.as_str();

        Ok(match key {
            "time" | "timeofday" | "tick_usage" => 0.0.into(),
            "tick_lag" => 1.0.into(),
            "maxx" => (self.runtime.world.size[0] as f32).into(),
            "maxy" => (self.runtime.world.size[1] as f32).into(),
            "maxz" => (self.runtime.world.size[2] as f32).into(),
            vars::LOG => GenericValue::Null,
            vars::CONTENTS => {
                self.is_cacheable = false;
                let values = self
                    .runtime
                    .heap
                    .objects()
                    .filter(|(_, object)| object.instance.is_some())
                    .map(|(id, _)| (GenericValue::Object(id), None))
                    .collect::<Vec<_>>();
                self.list(values)?
            },
            vars::TYPE => self.type_path(self.world_type()),
            _ => {
                let world = self
                    .runtime
                    .world_object
                    .ok_or_else(|| self.fault(FaultKind::MissingVariable(format!("world.{key}"))))?;

                return self.read_field(GenericValue::Object(world), name);
            },
        })
    }

    fn read_type_field(&mut self, path: Box<TreePath>, name: &Identifier) -> Result<GenericValue> {
        let key = name.as_str();
        let ty = self
            .tree
            .id_of(&path)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;

        match key {
            vars::TYPE => {
                return Ok(GenericValue::Path(path));
            },
            vars::PARENT_TYPE => {
                return Ok(self.parent_path(ty));
            },
            _ => {},
        }

        if let Some(initializer) = self.module.index.inherited_initializer(self.tree, ty, name) {
            self.reserve(1)?;
            let dummy = self
                .runtime
                .heap
                .alloc_object(Object::new(ty))
                .map_err(|kind| self.fault(kind))?;
            return self.call(initializer, Some(dummy), Vec::new());
        }

        let value = self
            .tree
            .var_inherited(ty, name)
            .map(|variable| variable.value.clone())
            .ok_or_else(|| self.fault(FaultKind::MissingVariable(key.into())))?;

        self.constant(&value)
    }

    /// `x`, `loc`, `contents`
    fn read_builtin_field(&mut self, id: ObjectId, name: &Identifier) -> Result<Option<GenericValue>> {
        let key = name.as_str();
        if key == vars::SIZE
            && let Some(vector) = self.vector(&GenericValue::Object(id))
        {
            return Ok(Some(vector.size().into()));
        }

        if matches!(key, vars::OVERLAYS | vars::UNDERLAYS) {
            self.appearance_reads.insert(id);
        }

        if key == vars::VARS {
            return self.read_vars(id).map(Some);
        }

        if let Some(origin) = self.origin
            && let Some(object) = self.runtime.heap.object(id)
            && object.instance.is_some()
        {
            let origin_position = self.runtime.world.position(&self.runtime.heap, origin);
            let object_position = self.runtime.world.position(&self.runtime.heap, id);
            if let (Some(origin), Some(object)) = (origin_position, object_position) {
                if origin.z != object.z || origin.x.abs_diff(object.x) > 1 || origin.y.abs_diff(object.y) > 1 {
                    self.is_cacheable = false;
                }
            } else if !self
                .tree
                .roots()
                .area
                .is_some_and(|area| self.tree.is_subtype_of(object.ty, area))
            {
                self.is_cacheable = false;
            }
        }

        let object = self
            .runtime
            .heap
            .object(id)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;

        match key {
            vars::APPEARANCE => {
                let vars = object.vars.clone();
                // the appearance of a `/mutable_appearance` is a plain one
                let ty = match self.is_mutable_appearance(object.ty) {
                    true => self.required_type(IntrinsicType::Image)?,
                    false => object.ty,
                };
                self.reserve(vars.len() + 1)?;
                let mut copy = Object::new(ty);
                copy.vars = vars;
                return self
                    .runtime
                    .heap
                    .alloc_object(copy)
                    .map(|copy| Some(GenericValue::Object(copy)))
                    .map_err(|kind| self.fault(kind));
            },
            vars::TYPE => return Ok(Some(self.type_path(Some(object.ty)))),
            vars::PARENT_TYPE => return Ok(Some(self.parent_path(object.ty))),
            vars::LOC => return Ok(Some(object.loc.map(GenericValue::Object).unwrap_or_default())),
            vars::X | vars::Y | vars::Z if self.is_atom_or_image(object.ty) => {
                self.position_sensitive = true;
                let position = self.runtime.world.position(&self.runtime.heap, id);
                let axis = position
                    .map(|position| match key {
                        vars::X => position.x,
                        vars::Y => position.y,
                        _ => position.z,
                    })
                    .unwrap_or(0);

                return Ok(Some(axis.into()));
            },
            vars::CONTENTS => {
                if self
                    .tree
                    .roots()
                    .area
                    .is_some_and(|area| self.tree.is_subtype_of(object.ty, area))
                {
                    self.is_cacheable = false;
                }
                let entries = object
                    .contents
                    .iter()
                    .copied()
                    .map(|id| (GenericValue::Object(id), None))
                    .collect::<Vec<_>>();
                return self.list(entries).map(Some);
            },
            _ => {},
        }

        Ok(None)
    }

    /// The initializer of a var can read another var, so this stays on the stack and has to be small
    fn read_stored_field(&mut self, id: ObjectId, name: &Identifier) -> Result<GenericValue> {
        let key = name.as_str();
        let object = self
            .runtime
            .heap
            .object(id)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        if let Some(value) = object.vars.get(name) {
            return Ok(value.clone());
        }

        let object_type = object.ty;
        let declaration = self.tree.var_declaration(object_type, name);
        let shared = declaration.and_then(|(_, variable)| variable.shared).map(Static::Var);

        if let Some(shared) = shared
            && let Some(value) = self.runtime.heap.static_value(shared)
        {
            return Ok(value.clone());
        }

        let initializer = declaration.and_then(|(owner, _)| self.module.index.initializer(owner.id, name));
        let declaration = declaration.map(|(_, variable)| variable);
        if let Some(initializer) = initializer {
            let value = self.call(initializer, Some(id), Vec::new())?;
            self.store_var(id, name.clone(), shared, value.clone())?;
            return Ok(value);
        }

        let value = declaration.map(|variable| variable.value.clone());
        let value = match value {
            // `var/list/overlays = null` in the prelude, which BYOND never leaves null
            None | Some(Value::Null) if matches!(key, vars::OVERLAYS | vars::UNDERLAYS | vars::VIS_CONTENTS) => {
                self.list(Vec::new())?
            },
            Some(Value::Unevaluated) => {
                return Err(self.fault(FaultKind::Unsupported(format!(
                    "the initializer of {key} was not compiled"
                ))));
            },
            Some(value) => self.constant(&value)?,
            None if key == vars::TAG => GenericValue::Null,
            None => return Err(self.fault(FaultKind::MissingVariable(key.into()))),
        };

        if matches!(value, GenericValue::List(_)) || shared.is_some() {
            self.store_var(id, name.clone(), shared, value.clone())?;
        }

        Ok(value)
    }

    fn type_path(&self, ty: Option<TypeId>) -> GenericValue {
        ty.and_then(|ty| self.tree.get(ty))
            .map(|declaration| GenericValue::Path(Box::new(declaration.path.clone())))
            .unwrap_or_default()
    }

    fn parent_path(&self, ty: TypeId) -> GenericValue {
        let parent = self.tree.get(ty).and_then(|declaration| declaration.parent);

        self.type_path(parent.filter(|parent| *parent != TypeId::ROOT))
    }

    fn world_type(&self) -> Option<TypeId> {
        self.tree.intrinsic_type(IntrinsicType::World)
    }

    fn store_var(&mut self, id: ObjectId, name: Identifier, shared: Option<Static>, value: GenericValue) -> Result<()> {
        match shared {
            Some(shared) => *self.runtime.heap.static_value_mut(shared) = Some(value),
            None => {
                self.object_mut(id)?.vars.insert(name, value);
            },
        }

        Ok(())
    }

    /// `/datum/light` declares its own `x`, which only atoms and images derive from their location
    pub(crate) fn is_atom_or_image(&self, ty: TypeId) -> bool {
        self.is_image(ty)
            || self
                .tree
                .roots()
                .atom
                .is_some_and(|root| self.tree.is_subtype_of(ty, root))
    }

    /// Copies everything that makes up the look of `source` onto `id`, except the `kept` vars
    pub(crate) fn copy_appearance(&mut self, id: ObjectId, value: GenericValue, kept: &[&str]) -> Result<()> {
        let source = value
            .object()
            .and_then(|source| self.runtime.heap.object(source))
            .cloned()
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        // an appearance has what these two declare, a codebase's own vars stay behind
        let appearances = [IntrinsicType::Image, IntrinsicType::MutableAppearance]
            .map(|ty| self.tree.intrinsic_type(ty).and_then(|ty| self.tree.get(ty)));
        let is_copied = |name: &Identifier| {
            !kept.contains(&name.as_str())
                && appearances
                    .iter()
                    .flatten()
                    .any(|declaration| declaration.vars.contains_key(name))
        };

        let mut vars = source.vars;
        vars.retain(|name, _| is_copied(name));
        for declaration in self.tree.ancestors(source.ty) {
            for (key, variable) in &declaration.vars {
                if is_copied(key) && !vars.contains_key(key) && variable.value.is_constant() {
                    let value = self
                        .runtime
                        .constant(&variable.value, self.limits)
                        .map_err(|kind| self.fault(kind))?;
                    vars.insert(key.clone(), value);
                }
            }
        }
        self.object_mut(id)?.vars.extend(vars);

        Ok(())
    }

    pub(crate) fn is_mutable_appearance(&self, ty: TypeId) -> bool {
        self.tree
            .intrinsic_type(IntrinsicType::MutableAppearance)
            .is_some_and(|root| self.tree.is_subtype_of(ty, root))
    }

    fn is_image(&self, ty: TypeId) -> bool {
        self.tree
            .intrinsic_type(IntrinsicType::Image)
            .is_some_and(|root| self.tree.is_subtype_of(ty, root))
    }

    fn has_appearance(&self, id: ObjectId) -> bool {
        self.runtime
            .heap
            .object(id)
            .is_some_and(|object| self.is_atom_or_image(object.ty))
    }

    fn is_transform(&self, id: ObjectId, key: &str) -> bool {
        key == vars::TRANSFORM && self.has_appearance(id)
    }

    pub fn write_field(&mut self, object: GenericValue, name: Identifier, value: GenericValue) -> Result<()> {
        let key = name.as_str();
        let value = match object {
            GenericValue::Object(id) if self.is_transform(id, key) => self.copy_transform(&value)?,
            // BYOND only keeps text here
            GenericValue::Object(id)
                if key == vars::ICON_STATE && !matches!(value, GenericValue::Text(_)) && self.has_appearance(id) =>
            {
                GenericValue::Null
            },
            _ => value,
        };

        match object {
            GenericValue::Global => {
                let global = self.runtime.global.map(GenericValue::Object).unwrap_or_default();
                self.write_field(global, name, value)
            },
            GenericValue::World if key == vars::LOG => Ok(()),
            GenericValue::World => match self.runtime.world_object {
                Some(world) => self.write_field(GenericValue::Object(world), name, value),
                None => Ok(()),
            },
            GenericValue::List(id) | GenericValue::ArgList(id) if key == vars::LEN => {
                // a negative length is 0
                let length = value.num().unwrap_or_default() as usize;
                if length != 0 && self.is_alist(id) {
                    return Err(self.fault(FaultKind::InvalidOperation(
                        "length of strict associative list can only be set to 0".into(),
                    )));
                }

                self.reserve(length)?;
                let list = self.list_mut(id)?;
                if length < list.entries.len() {
                    let end = list.entries.len();
                    remove_range(&mut list.entries, length..end);
                } else {
                    list.entries.resize(length, (GenericValue::Null, None));
                }

                list.reindex();

                Ok(())
            },
            GenericValue::Object(id)
                if matches!(key, vars::X | vars::Y | vars::Z | vars::LEN | vars::SIZE)
                    && self.vector(&object).is_some() =>
            {
                self.write_vector_field(id, key, &value)
            },
            GenericValue::Object(id) if key == vars::APPEARANCE => {
                let sides = [Some(id), value.object()].map(|side| {
                    side.and_then(|side| self.runtime.heap.object(side))
                        .map(|object| object.ty)
                });
                let is_mutable = sides.into_iter().flatten().any(|ty| self.is_mutable_appearance(ty));
                let is_image = sides[0].is_some_and(|ty| self.is_image(ty));
                // these stay as they are unless a `/mutable_appearance` is involved
                let kept: &[&str] = match (is_mutable, is_image) {
                    (true, _) => &[],
                    (false, true) => &[vars::DIR, vars::DENSITY],
                    (false, false) => &[vars::DIR, vars::DENSITY, vars::SCREEN_LOC],
                };

                self.copy_appearance(id, value, kept)
            },
            // BYOND keeps these as the atom's own lists: null empties one and a list is copied in
            GenericValue::Object(id) if matches!(key, vars::OVERLAYS | vars::UNDERLAYS | vars::VIS_CONTENTS) => {
                let entries = match value {
                    GenericValue::Null => Vec::new(),
                    GenericValue::List(list) | GenericValue::ArgList(list) => self
                        .runtime
                        .heap
                        .list(list)
                        .ok_or_else(|| self.fault(FaultKind::InvalidReference))?
                        .entries
                        .clone(),
                    value => vec![(value, None)],
                };
                let list = self.list(entries)?;
                self.object_mut(id)?.vars.insert(name, list);
                Ok(())
            },
            // an image sits at its loc without being in the contents
            GenericValue::Object(id)
                if key == vars::LOC
                    && self
                        .runtime
                        .heap
                        .object(id)
                        .is_some_and(|object| self.is_image(object.ty)) =>
            {
                self.object_mut(id)?.loc = value.object();

                Ok(())
            },
            GenericValue::Object(id) if key == vars::LOC => self
                .runtime
                .heap
                .relocate(id, value.object())
                .map_err(|kind| self.fault(kind)),
            GenericValue::Object(id)
                if !(matches!(key, vars::TYPE | vars::PARENT_TYPE | vars::CONTENTS)
                    || matches!(key, vars::X | vars::Y | vars::Z)
                        && self
                            .runtime
                            .heap
                            .object(id)
                            .is_none_or(|object| self.is_atom_or_image(object.ty))) =>
            {
                let shared = self
                    .runtime
                    .heap
                    .object(id)
                    .and_then(|object| self.tree.var_declaration(object.ty, &name))
                    .and_then(|(_, variable)| variable.shared)
                    .map(Static::Var);
                self.store_var(id, name, shared, value)
            },
            GenericValue::Null => Err(self.fault(FaultKind::Null(format!("modify null.{key}")))),
            _ => Err(self.fault(FaultKind::InvalidOperation(format!("cannot write {key}")))),
        }
    }

    pub fn set_index(&mut self, object: GenericValue, key: GenericValue, value: GenericValue) -> Result<()> {
        let id = match object {
            GenericValue::List(id) | GenericValue::ArgList(id) => id,
            _ => return Err(self.fault(FaultKind::InvalidReference)),
        };

        if let Some(owner) = self.vars_owner(id)
            && let GenericValue::Text(name) = &key
        {
            self.write_field(GenericValue::Object(owner), Identifier::from(&**name), value.clone())?;
            self.list_mut(id)?.associate(&key, Some(value));

            return Ok(());
        }

        if let GenericValue::Num(number) = key
            && !self.is_alist(id)
        {
            let index = (number as usize).wrapping_sub(1);

            return self
                .list_mut(id)?
                .set_item(index, value)
                .ok_or_else(|| self.out_of_bounds());
        }

        self.reserve(1)?;
        self.list_mut(id)?.set(key, value);

        Ok(())
    }

    pub(crate) fn out_of_bounds(&self) -> Fault {
        self.fault(out_of_bounds())
    }

    fn vars_owner(&self, list: ListId) -> Option<ObjectId> {
        match self.runtime.heap.list(list)?.kind {
            ListKind::Vars(owner) => Some(owner),
            _ => None,
        }
    }

    pub fn get_index(&mut self, object: GenericValue, key: GenericValue) -> Result<GenericValue> {
        if let GenericValue::List(id) = object
            && let Some(owner) = self.vars_owner(id)
            && let GenericValue::Text(name) = &key
        {
            return self.read_field(GenericValue::Object(owner), &Identifier::from(&**name));
        }

        match object {
            GenericValue::List(id) | GenericValue::ArgList(id) => {
                let list = self
                    .runtime
                    .heap
                    .list(id)
                    .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;

                match key {
                    GenericValue::Num(number) if !list.is_alist() => list
                        .entries
                        .get((number as usize).wrapping_sub(1))
                        .map(|(item, _)| item.clone())
                        .ok_or_else(|| self.out_of_bounds()),
                    key => Ok(list.get(&key)),
                }
            },
            GenericValue::Object(_)
                if let Some(vector) = self.vector(&object)
                    && let GenericValue::Num(number) = key =>
            {
                vector
                    .components()
                    .get((number as usize).wrapping_sub(1))
                    .map(|component| (*component).into())
                    .ok_or_else(|| self.out_of_bounds())
            },
            GenericValue::Text(text) => {
                let index = self.number(&key)? as usize;
                Ok(text::char_at(&text, index.wrapping_sub(1), Unit::Bytes)
                    .map(|character| character.to_string().into())
                    .unwrap_or_default())
            },
            _ => {
                let reason = match key {
                    GenericValue::Num(_) => "cannot read from list",
                    _ => "bad index",
                };

                Err(self.fault(FaultKind::InvalidOperation(reason.into())))
            },
        }
    }
}

impl Evaluator<'_> {
    fn unary(&mut self, op: Unary, value: GenericValue) -> Result<GenericValue> {
        if op == Unary::BitNot
            && let Some(matrix) = self.matrix(&value)
        {
            let inverted = matrix
                .invert()
                .ok_or_else(|| self.fault(FaultKind::InvalidOperation("singular matrix".into())))?;

            return self.store_matrix(None, inverted);
        }

        if op == Unary::Neg
            && let Some(vector) = self.vector(&value)
        {
            return self.store_vector(None, vector.map(|component| -component));
        }

        if op == Unary::Not {
            return Ok((!value.truthy()).into());
        }

        // BYOND reads anything that isn't a number as 0
        let number = value.num().unwrap_or_default();

        fold_unary_number(op.into(), number)
            .map(Into::into)
            .ok_or_else(|| self.fault(FaultKind::Unsupported(format!("{op:?}"))))
    }

    pub fn binary(&mut self, op: Binary, left: GenericValue, right: GenericValue) -> Result<GenericValue> {
        use Binary::*;
        match op {
            CompEq => return Ok((left == right).into()),
            CompNotEq => return Ok((left != right).into()),
            CompEquiv => return Ok(self.equivalent(&left, &right).into()),
            CompNotEquiv => return Ok((!self.equivalent(&left, &right)).into()),
            LogicalAnd => return Ok(if left.truthy() { right } else { left }),
            LogicalOr => return Ok(if left.truthy() { left } else { right }),
            CompLess | CompLessEq | CompGreater | CompGreaterEq | CompThreeWay => {
                return self.ordering(op, left, right);
            },
            // `null + L` is that same list, not a copy
            Add | BitOr | BitXor if left == GenericValue::Null => return Ok(right),
            BitAnd | Div if left == GenericValue::Null => return Ok(0.0.into()),
            // `5.7 | null` keeps the fraction
            BitOr | BitXor if right == GenericValue::Null && matches!(left, GenericValue::Num(_)) => return Ok(left),
            In => {
                let entries = self.iter_values(right)?;
                return Ok(entries.iter().any(|(value, _)| *value == left).into());
            },
            Add if matches!(left, GenericValue::Text(_)) && matches!(right, GenericValue::Text(_)) => {
                let left = left.display();
                let right = right.display();
                if left.len().saturating_add(right.len()) > self.limits.text_bytes {
                    return Err(self.fault(FaultKind::Memory));
                }
                return self.text(left + &right);
            },
            _ => {},
        }

        if let Some(value) = self.vector_binary(op, &left, &right, false)? {
            return Ok(value);
        }

        if let Some(value) = self.matrix_binary(op, &left, &right, false)? {
            return Ok(value);
        }

        if matches!(left, GenericValue::Text(_)) && right == GenericValue::Null && op == Add {
            return Ok(left);
        }

        if let GenericValue::List(id) = left
            && matches!(op, Add | Sub | BitOr | BitAnd | BitXor)
        {
            let mut entries = self
                .runtime
                .heap
                .list(id)
                .map(ListData::ordered)
                .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;

            self.combine(op, id, &mut entries, right);

            // `alist + x` is another alist, `D.vars + x` is a plain list
            return if self.is_alist(id) {
                self.alist(entries)
            } else {
                self.list(entries)
            };
        }

        let left = self.number(&left)?;
        let right = match op {
            // `2 * V` and `2 * L` are 0
            Mul | Pow | ShiftLeft | ShiftRight => right.num().unwrap_or_default(),
            _ => self.number(&right)?,
        };

        self.arithmetic(op, left, right)
    }

    fn arithmetic(&self, op: Binary, left: f32, right: f32) -> Result<GenericValue> {
        fold_number(op.into(), left, right)
            .map(Into::into)
            .ok_or_else(|| self.fault(FaultKind::InvalidOperation("Division by zero".into())))
    }

    /// `A < B` gives back `A` when `B` is neither a number nor a text
    fn ordering(&self, op: Binary, left: GenericValue, right: GenericValue) -> Result<GenericValue> {
        let texts = match (&left, &right) {
            (GenericValue::Text(left), GenericValue::Text(right)) => Some((left.as_ref(), right.as_ref())),
            (GenericValue::Null, GenericValue::Text(right)) => Some(("", right.as_ref())),
            (_, GenericValue::Null | GenericValue::Num(_) | GenericValue::Text(_)) => None,
            _ => return Ok(left),
        };
        let (left, right) = match texts {
            Some((left, right)) => (f32::from(left.cmp(right) as i8), 0.0),
            None => (self.number(&left)?, self.number(&right)?),
        };

        self.arithmetic(op, left, right)
    }

    /// `L += x` changes `L` itself, so every alias of it sees the change
    pub(crate) fn compound_binary(
        &mut self, op: Binary, left: GenericValue, right: GenericValue,
    ) -> Result<GenericValue> {
        let GenericValue::List(id) = left else {
            // unlike `null | L`, `x |= L` needs `x` to be a list
            let left = match op {
                Binary::BitOr | Binary::BitXor | Binary::Div if left == GenericValue::Null => 0.0.into(),
                _ => left,
            };

            if let Some(value) = self.vector_binary(op, &left, &right, true)? {
                return Ok(value);
            }

            if let Some(value) = self.matrix_binary(op, &left, &right, true)? {
                return Ok(value);
            }

            if op == Binary::ShiftRight
                && let (Some(value), Some(count)) = (left.num(), right.num())
            {
                return Ok(shift_right_in_place(value, count).into());
            }

            return self.binary(op, left, right);
        };

        // TODO: Same complaint about before, I don't like handling lists like this,
        // they should be either handled during semantic analysis or IR lowering

        if !matches!(
            op,
            Binary::Add | Binary::Sub | Binary::BitOr | Binary::BitAnd | Binary::BitXor
        ) {
            return self.binary(op, left, right);
        }

        if op == Binary::Add && self.list_operator(op, id, &right) == op {
            let right = self.list_operand(right);
            self.reserve(right.len())?;
            let list = self.list_mut(id)?;
            for (key, value) in right {
                list.push(key, value);
            }

            return Ok(GenericValue::List(id));
        }

        let mut entries = self.list_operand(GenericValue::List(id));
        self.combine(op, id, &mut entries, right);
        self.list_mut(id)?.replace(entries);

        Ok(GenericValue::List(id))
    }

    /// `entries OP right`, for the entries of the list `left`
    fn combine(&self, op: Binary, left: ListId, entries: &mut Vec<Entry>, right: GenericValue) {
        // `L ^ "a"` removes the first "a" where `L ^ list("a")` removes the last
        if op == Binary::BitXor
            && !matches!(right, GenericValue::List(_) | GenericValue::ArgList(_))
            && let Some(index) = entries.iter().position(|(key, _)| self.is_found(key, &right))
        {
            remove_range(entries, index..index + 1);
        } else {
            let op = self.list_operator(op, left, &right);
            list_operation(op, entries, self.list_operand(right));
        }
    }

    /// `alist + alist` keeps the left value of a key they share, where `alist + list` takes the right one
    fn list_operator(&self, op: Binary, left: ListId, right: &GenericValue) -> Binary {
        match right {
            GenericValue::List(right) if op == Binary::Add && self.is_alist(left) && self.is_alist(*right) => {
                Binary::BitOr
            },
            _ => op,
        }
    }

    /// The entries `list OP value` combines with: a list's own, or the value alone
    pub(crate) fn list_operand(&self, value: GenericValue) -> Vec<(GenericValue, Option<GenericValue>)> {
        match value {
            GenericValue::List(id) | GenericValue::ArgList(id) => {
                self.runtime.heap.list(id).map(ListData::ordered).unwrap_or_default()
            },
            value => vec![(value, None)],
        }
    }

    fn equivalent(&self, left: &GenericValue, right: &GenericValue) -> bool {
        if left == right {
            return true;
        }

        if let (Some(left), Some(right)) = (self.vector(left), self.vector(right)) {
            return left == right;
        }

        if let (GenericValue::List(left), GenericValue::List(right)) = (left, right)
            && let (Some(left), Some(right)) = (self.runtime.heap.list(*left), self.runtime.heap.list(*right))
            && left.is_alist()
            && right.is_alist()
        {
            return left.entries.len() == right.entries.len()
                && left
                    .entries
                    .iter()
                    .all(|(key, value)| right.contains(key) && Some(right.get(key)) == *value);
        }

        let (Some(left), Some(right)) = (self.equivalence_entries(left), self.equivalence_entries(right)) else {
            return false;
        };

        left.len() == right.len()
            && left
                .iter()
                .zip(right.iter())
                .all(|((left_key, left_value), (right_key, right_value))| {
                    left_key == right_key
                        && left_value.as_ref().unwrap_or(&GenericValue::Null)
                            == right_value.as_ref().unwrap_or(&GenericValue::Null)
                })
    }

    /// `Find()` takes an equal vector or matrix where `in` needs the same one
    pub(crate) fn is_found(&self, item: &GenericValue, value: &GenericValue) -> bool {
        item == value || item.object().is_some() && self.equivalent(item, value)
    }

    fn equivalence_entries(&self, value: &GenericValue) -> Option<Cow<'_, [Entry]>> {
        match value {
            GenericValue::List(id) | GenericValue::ArgList(id) => self
                .runtime
                .heap
                .list(*id)
                .map(|list| Cow::Borrowed(list.entries.as_slice())),
            value => self
                .matrix(value)
                .map(|matrix| Cow::Owned(matrix.0.map(|component| (component.into(), None)).to_vec())),
        }
    }

    pub fn iter_values(&mut self, value: GenericValue) -> Result<Vec<(GenericValue, Option<GenericValue>)>> {
        let entries = match value {
            GenericValue::Null => Vec::new(),
            GenericValue::List(id) | GenericValue::ArgList(id) => self
                .runtime
                .heap
                .list(id)
                .map(ListData::ordered)
                .ok_or_else(|| self.fault(FaultKind::InvalidReference))?,
            GenericValue::Object(id) => self
                .runtime
                .heap
                .object(id)
                .map(|object| {
                    object
                        .contents
                        .iter()
                        .map(|id| (GenericValue::Object(*id), None))
                        .collect::<Vec<_>>()
                })
                .ok_or_else(|| self.fault(FaultKind::InvalidReference))?,
            GenericValue::World => {
                self.is_cacheable = false;
                self.runtime
                    .heap
                    .objects()
                    .filter(|(_, object)| object.instance.is_some())
                    .map(|(id, _)| (GenericValue::Object(id), None))
                    .collect::<Vec<_>>()
            },
            GenericValue::Range(range) => {
                if !range.start.is_finite() || !range.end.is_finite() || !range.step.is_finite() || range.step == 0.0 {
                    return Err(self.fault(FaultKind::InvalidOperation("invalid range".into())));
                }

                let mut current = range.start;
                let mut entries = Vec::new();

                while if range.step > 0.0 {
                    current <= range.end
                } else {
                    current >= range.end
                } {
                    self.reserve(1)?;
                    entries.push((GenericValue::Num(current), None));
                    let next = current + range.step;
                    if next == current || entries.len() > self.limits.allocations {
                        return Err(self.fault(FaultKind::Memory));
                    }

                    current = next;
                }

                entries
            },
            _ => return Err(self.fault(FaultKind::InvalidOperation("not iterable".into()))),
        };

        Ok(entries)
    }

    pub(crate) fn resolve_type(&self, value: &GenericValue) -> Option<TypeId> {
        match value {
            GenericValue::Path(path) => self.tree.id_of(path),
            GenericValue::Object(id) => self.runtime.heap.object(*id).map(|object| object.ty),
            _ => None,
        }
    }

    pub(crate) fn matches_type(&self, value: &GenericValue, path: &TreePath) -> bool {
        self.tree
            .id_of(path)
            .is_some_and(|ancestor| self.matches_type_id(value, ancestor))
    }

    pub(crate) fn matches_type_id(&self, value: &GenericValue, ancestor: TypeId) -> bool {
        if let GenericValue::List(id) | GenericValue::ArgList(id) = value {
            return self.receiver_type(Src::List(*id)) == Some(ancestor);
        }

        value
            .object()
            .and_then(|id| self.runtime.heap.object(id))
            .is_some_and(|object| self.tree.is_subtype_of(object.ty, ancestor))
    }

    fn iterator(&mut self, value: GenericValue, ty: Option<TreePath>, value_is_associated: bool) -> Result<IteratorId> {
        let entries = self.iter_values(value)?;
        self.reserve(entries.len().max(1))?;
        let id = IteratorId(u32::try_from(self.iterators.len()).map_err(|_| self.fault(FaultKind::Memory))?);
        self.iterators.push(IteratorState {
            entries,
            index: 0,
            current: None,
            ty,
            value_is_associated,
        });

        Ok(id)
    }

    fn iterator_id(&self, value: GenericValue) -> Result<IteratorId> {
        match value {
            GenericValue::Iterator(id) => Ok(id),
            _ => Err(self.fault(FaultKind::InvalidReference)),
        }
    }

    fn iterator_next(&mut self, id: IteratorId) -> Result<bool> {
        loop {
            let (entry, ty, associated) = {
                let state = self
                    .iterators
                    .get(id.0 as usize)
                    .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
                let Some(entry) = state.entries.get(state.index).cloned() else {
                    if let Some(state) = self.iterators.get_mut(id.0 as usize) {
                        state.current = None;
                    }
                    return Ok(false);
                };
                (entry, state.ty.clone(), state.value_is_associated)
            };

            let value = if associated {
                entry.1.as_ref().unwrap_or(&GenericValue::Null)
            } else {
                &entry.0
            };

            let matches = ty.as_ref().is_none_or(|path| self.matches_type(value, path));
            let Some(state) = self.iterators.get_mut(id.0 as usize) else {
                return Err(self.fault(FaultKind::InvalidReference));
            };

            state.index += 1;

            if matches {
                state.current = Some(entry);
                return Ok(true);
            }
        }
    }

    fn iterator_value(&self, id: IteratorId) -> Result<GenericValue> {
        let state = self
            .iterators
            .get(id.0 as usize)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        let (entry, association) = state
            .current
            .as_ref()
            .ok_or_else(|| self.fault(FaultKind::InvalidOperation("iterator has no current value".into())))?;

        Ok(if state.value_is_associated {
            association.clone().unwrap_or_default()
        } else {
            entry.clone()
        })
    }

    fn iterator_key(&self, id: IteratorId) -> Result<GenericValue> {
        self.iterators
            .get(id.0 as usize)
            .and_then(|state| state.current.as_ref())
            .map(|(entry, _)| entry.clone())
            .ok_or_else(|| self.fault(FaultKind::InvalidOperation("iterator has no current key".into())))
    }

    fn make_list(&mut self, args: Vec<(Option<GenericValue>, GenericValue)>) -> Result<GenericValue> {
        self.reserve(args.len().max(1))?;
        let list = ListData::literal(args).ok_or_else(|| self.out_of_bounds())?;

        self.runtime
            .heap
            .alloc_list(list)
            .map(GenericValue::List)
            .map_err(|kind| self.fault(kind))
    }

    /// `new /list(2, 3)` is a list of two lists of three
    fn new_list(&mut self, sizes: &[GenericValue]) -> Result<GenericValue> {
        let Some((size, inner)) = sizes.split_first() else {
            return self.list(Vec::new());
        };

        let root = self.blank_list(size)?;
        let mut lists = vec![root];
        for size in inner {
            let mut items = Vec::new();
            for list in lists {
                for index in 0..self.list_len(list) {
                    let item = self.blank_list(size)?;
                    self.list_mut(list)?.entries[index].0 = GenericValue::List(item);
                    items.push(item);
                }
            }

            lists = items;
        }

        Ok(GenericValue::List(root))
    }

    fn blank_list(&mut self, size: &GenericValue) -> Result<ListId> {
        let size = size.num().unwrap_or_default() as usize;
        self.reserve(size)?;
        let entries = vec![(GenericValue::Null, None); size];
        let GenericValue::List(list) = self.list(entries)? else {
            return Err(self.fault(FaultKind::InvalidReference));
        };

        Ok(list)
    }

    fn is_alist_type(&self, ty: &GenericValue) -> bool {
        let GenericValue::Path(path) = ty else {
            return false;
        };

        self.tree
            .intrinsic_type(IntrinsicType::Alist)
            .is_some_and(|alist| self.tree.id_of(path) == Some(alist))
    }

    /// `new /alist` takes its items from an arglist, or from named arguments
    fn new_alist(&mut self, args: Vec<(Option<GenericValue>, GenericValue)>) -> Result<GenericValue> {
        let reason = match args.first() {
            // anything after the arglist is ignored
            Some((None, GenericValue::ArgList(id))) if !self.is_alist(*id) => {
                let entries = self.list_operand(GenericValue::ArgList(*id));

                return self.alist(entries);
            },
            Some((None, GenericValue::ArgList(_))) => "cannot read from list",
            Some((None, _)) => "arglist required in new /alist()",
            _ => return self.make_alist(args),
        };

        Err(self.fault(FaultKind::InvalidOperation(reason.into())))
    }

    /// `alist("a" = 1, "a")` ends with a null `a`
    fn make_alist(&mut self, args: Vec<(Option<GenericValue>, GenericValue)>) -> Result<GenericValue> {
        let entries = args
            .into_iter()
            .map(|(key, value)| match key {
                Some(key) => (key, Some(value)),
                None => (value, Some(GenericValue::Null)),
            })
            .collect();

        self.alist(entries)
    }

    fn pick(&mut self, weighted: &[bool], operands: Vec<GenericValue>) -> Result<GenericValue> {
        let mut operands = operands.into_iter();
        let mut choices = Vec::with_capacity(weighted.len());
        let mut total = 0.0;
        for weighted in weighted {
            let weight = if *weighted {
                let weight = operands.next().ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
                self.number(&weight)?.max(0.0)
            } else {
                100.0
            };
            let value = operands.next().ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
            total += weight;
            choices.push((total, value));
        }

        if choices.len() == 1
            && !weighted[0]
            && let GenericValue::List(id) = &choices[0].1
        {
            let length = self.list_len(*id);
            let index = (self.random() * length as f32) as usize;

            return Ok(self
                .runtime
                .heap
                .list(*id)
                .and_then(|list| list.entries.get(index))
                .map(|(value, _)| value.clone())
                .unwrap_or_default());
        }

        let choice = self.random() * total;

        Ok(choices
            .into_iter()
            .find(|(limit, _)| choice < *limit)
            .map(|(_, value)| value)
            .unwrap_or_default())
    }

    fn in_range(
        &self, value: GenericValue, start: GenericValue, end: GenericValue, step: GenericValue,
    ) -> Result<GenericValue> {
        let value = self.number(&value)?;
        let start = self.number(&start)?;
        let end = self.number(&end)?;
        let step = self.number(&step)?;

        if step == 0.0 || !step.is_finite() {
            return Ok(false.into());
        }

        let within = if step > 0.0 {
            value >= start && value <= end
        } else {
            value <= start && value >= end
        };

        Ok((within && (value - start) % step == 0.0).into())
    }

    fn delete(&mut self, value: GenericValue) -> Result<()> {
        if let Some(id) = value.object() {
            self.runtime.heap.relocate(id, None).map_err(|kind| self.fault(kind))?;
            self.object_mut(id)?.deleted = true;
        }

        Ok(())
    }
}

impl Evaluator<'_> {
    // what an uncaught throw reports: an /exception's name, or the value itself
    pub(crate) fn throw(&mut self, value: GenericValue) -> Fault {
        let name = match &value {
            GenericValue::Object(_) => self
                .read_field(value.clone(), &self.tree.builtins().name)
                .ok()
                .and_then(|name| name.text().map(ToOwned::to_owned)),
            _ => None,
        };
        let description = name.unwrap_or_else(|| value.display());
        self.thrown = Some(value);

        self.fault(FaultKind::Thrown(description))
    }

    /// Leaves the caught value for `CatchValue`, or returns a fault that `catch` can't handle
    fn catch(&mut self, fault: Fault) -> Result<()> {
        let caught = match fault.kind.exception_name() {
            Some(name) => self.throw_exception(name),
            None => fault,
        };

        match caught.kind {
            FaultKind::Thrown(_) => Ok(()),
            _ => Err(caught),
        }
    }

    /// BYOND does not call `/exception/New()` for errors that it raises itself
    pub(crate) fn throw_exception(&mut self, message: String) -> Fault {
        let exception = self.alloc_intrinsic(IntrinsicType::Exception).and_then(|id| {
            let exception = GenericValue::Object(id);
            let name = self.text(message)?;
            self.write_field(exception.clone(), self.tree.builtins().name.clone(), name)?;

            Ok(exception)
        });

        match exception {
            Ok(exception) => self.throw(exception),
            Err(fault) => fault,
        }
    }

    pub fn new_object(
        &mut self, ty: GenericValue, args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<GenericValue> {
        let (path, overrides) = match ty {
            GenericValue::Path(path) => (*path, Vec::new()),
            GenericValue::ModifiedType(modified) => {
                let ModifiedType { path, overrides } = *modified;

                (path, overrides)
            },
            _ => return Err(self.fault(FaultKind::InvalidOperation("new requires type".into()))),
        };

        let ty = self
            .tree
            .id_of(&path)
            .ok_or_else(|| self.fault(FaultKind::InvalidOperation(format!("unknown type {path}"))))?;
        if self.tree.intrinsic_type(IntrinsicType::List) == Some(ty) {
            let sizes = args.into_iter().map(|(_, size)| size).collect::<Vec<_>>();

            return self.new_list(&sizes);
        }

        self.construct_object(ty, overrides, args)
    }

    pub(crate) fn construct_object(
        &mut self, ty: TypeId, overrides: Vec<(Identifier, GenericValue)>,
        args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<GenericValue> {
        let (id, args) = self.place_object(ty, overrides, args)?;
        if let Some(proc) = self.find_proc(ty, &"New".into()) {
            self.call_function_for_proc(proc, Src::Object(id), None, args)?;
        }

        Ok(GenericValue::Object(id))
    }

    /// Everything that happens before `New()`
    fn place_object(
        &mut self, ty: TypeId, overrides: Vec<(Identifier, GenericValue)>,
        mut args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<(ObjectId, Arguments)> {
        let is_turf = self
            .tree
            .roots()
            .turf
            .is_some_and(|turf| self.tree.is_subtype_of(ty, turf));
        // where it is made, whatever `New()` calls its first argument
        let location = match args.first() {
            Some((None, value)) => Some(value),
            _ => args
                .iter()
                .find(|(name, _)| name.as_ref().is_some_and(|name| name.as_str() == vars::LOC))
                .map(|(_, value)| value),
        }
        .and_then(GenericValue::object);
        let replaced = location.filter(|_| is_turf).filter(|old| {
            self.runtime
                .heap
                .object(*old)
                .is_some_and(|object| object.position.is_some())
        });

        // BYOND replaces a turf where it stands, so refs to it see the new type after the old one's Del()
        let id = match replaced {
            Some(old) => {
                let old_type = self.runtime.heap.object(old).map(|object| object.ty);
                if let Some(proc) = old_type.and_then(|old_type| self.find_proc(old_type, &"Del".into())) {
                    self.call_function_for_proc(proc, Src::Object(old), None, Vec::new())?;
                }

                self.runtime
                    .heap
                    .replace_turf(old, ty)
                    .map_err(|kind| self.fault(kind))?;

                old
            },
            None => self.allocate(ty)?,
        };

        if self.is_image(ty) {
            args = self.fill_image(id, ty, args)?;
        }

        for (name, value) in overrides {
            self.write_field(GenericValue::Object(id), name, value)?;
        }

        let is_movable = self
            .tree
            .roots()
            .movable
            .is_some_and(|movable| self.tree.is_subtype_of(ty, movable));
        if is_movable && location.is_some() {
            self.runtime
                .heap
                .relocate(id, location)
                .map_err(|kind| self.fault(kind))?;
        }

        Ok((id, args))
    }
}
