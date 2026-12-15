use base::{types::Identifier, vars};
use codegen::opcode::Binary;

use objtree::{ParamDecl, TypeId};

use crate::{
    Fault, FaultKind, GenericValue, Intrinsic, IntrinsicType,
    eval::Evaluator,
    heap::{Object, ObjectId},
    value::{Entry, ListData, ListId, remove_last, remove_range},
};

type Result<T> = std::result::Result<T, Fault>;

impl<'a> Evaluator<'a> {
    pub(crate) fn types_of(&mut self, args: Vec<GenericValue>, include_self: bool) -> Result<GenericValue> {
        let mut entries = Vec::new();
        for value in args {
            if let GenericValue::Path(path) = value
                && !self.tree.is_special_type(&path)
                && let Some(ty) = self.tree.id_of(&path)
            {
                let descendants = self.tree.descendants(ty);
                self.reserve(descendants.len())?;
                for id in descendants {
                    if !include_self && id == ty {
                        continue;
                    }

                    if let Some(decl) = self.tree.get(id) {
                        entries.push((GenericValue::Path(Box::new(decl.path.clone())), None));
                    }
                }
            }
        }

        self.list(entries)
    }

    pub(crate) fn is_root_type(&self, value: &GenericValue, root: Option<TypeId>) -> bool {
        value
            .object()
            .and_then(|id| self.runtime.heap.object(id))
            .is_some_and(|o| root.is_some_and(|r| self.tree.is_subtype_of(o.ty, r)))
    }

    pub(crate) fn alloc_intrinsic(&mut self, ty: IntrinsicType) -> Result<ObjectId> {
        let id = self.required_type(ty)?;

        self.allocate(id)
    }

    /// `image()` is `new /image`
    pub(crate) fn construct_intrinsic(
        &mut self, ty: IntrinsicType, args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<GenericValue> {
        let id = self.required_type(ty)?;

        self.construct_object(id, Vec::new(), args)
    }

    pub(crate) fn required_type(&self, ty: IntrinsicType) -> Result<TypeId> {
        self.tree
            .intrinsic_type(ty)
            .ok_or_else(|| self.fault(FaultKind::MissingVariable(ty.to_string())))
    }

    pub(crate) fn allocate(&mut self, ty: TypeId) -> Result<ObjectId> {
        self.reserve(1)?;

        self.runtime
            .heap
            .alloc_object(Object::new(ty))
            .map_err(|kind| self.fault(kind))
    }

    /// BYOND fills an image from its arguments first, then `New()` gets them by position
    pub(crate) fn fill_image(
        &mut self, id: ObjectId, ty: TypeId, args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<Vec<(Option<Identifier>, GenericValue)>> {
        let params = self.image_params();
        let args = self.image_arguments(params, args)?;
        let is_mutable = self.is_mutable_appearance(ty);
        // a second argument replaces the first one here, and the rest is ignored
        let fields = match is_mutable {
            true => args.get(1).or(args.first()).into_iter().cloned().collect(),
            false => args.clone(),
        };

        // what a subtype sets on its own, such as `layer = 5`, doesn't count
        let root = self.tree.intrinsic_type(IntrinsicType::MutableAppearance);
        if let Some(root) = root.filter(|root| is_mutable && *root != ty) {
            let plain = self.allocate(root)?;
            self.copy_appearance(id, GenericValue::Object(plain), &[])?;
        }

        for (param, value) in params.iter().zip(fields) {
            let field = param.name.as_str();
            let (field, value) = match (field, value) {
                (_, GenericValue::Null) => continue,
                (vars::ICON, value) if matches!(value, GenericValue::Resource(_)) || self.is_icon_datum(&value) => {
                    (field, value)
                },
                (vars::ICON, GenericValue::Text(state)) => (vars::ICON_STATE, GenericValue::Text(state)),
                (vars::ICON, value) => {
                    if let Some(source) = self.appearance_source(value)? {
                        self.copy_appearance(id, source, &[])?;
                    }

                    continue;
                },
                (vars::LOC, value) => (field, value),
                (vars::ICON_STATE, GenericValue::Text(state)) => (field, GenericValue::Text(state)),
                (vars::ICON_STATE, _) => (field, GenericValue::Null),
                (vars::LAYER, value) => (field, value.num().unwrap_or_default().into()),
                (_, value) => (field, value.num().unwrap_or_default().trunc().into()),
            };

            self.write_field(GenericValue::Object(id), field.into(), value)?;
        }

        Ok(args.into_iter().map(|value| (None, value)).collect())
    }

    /// `new /image` takes the same arguments as `image()`
    fn image_params(&self) -> &'a [ParamDecl] {
        self.tree
            .proc_inherited(TypeId::ROOT, &"image".into())
            .map(|proc| proc.params.as_slice())
            .unwrap_or_default()
    }

    fn image_arguments(
        &self, params: &[ParamDecl], args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<Vec<GenericValue>> {
        let (named, positional): (Vec<_>, Vec<_>) = args.into_iter().partition(|(name, _)| name.is_some());
        let mut values = positional.into_iter().map(|(_, value)| value).collect::<Vec<_>>();

        // `image(icon, "state")`
        if let [first, GenericValue::Text(_), ..] = values.as_slice() {
            values.insert(1, first.clone());
        }

        if !named.is_empty() && values.len() < params.len() {
            values.resize(params.len(), GenericValue::Null);
        }

        for (name, value) in named.into_iter().filter_map(|(name, value)| Some((name?, value))) {
            let index = params
                .iter()
                .position(|param| param.name == name)
                .ok_or_else(|| self.fault(FaultKind::InvalidOperation(format!("bad arg name '{name}'"))))?;
            values[index] = value;
        }

        Ok(values)
    }

    /// `image(src)` or `image(/obj/item)`
    fn appearance_source(&mut self, value: GenericValue) -> Result<Option<GenericValue>> {
        match value {
            GenericValue::Object(id) => {
                let ty = self.runtime.heap.object(id).map(|object| object.ty);

                Ok(ty
                    .filter(|ty| self.is_atom_or_image(*ty))
                    .map(|_| GenericValue::Object(id)))
            },
            GenericValue::Path(path) => match self.tree.id_of(&path).filter(|ty| self.is_atom_or_image(*ty)) {
                Some(ty) => self.allocate(ty).map(GenericValue::Object).map(Some),
                None => Ok(None),
            },
            _ => Ok(None),
        }
    }

    /// `image(icon('x.dmi'))` takes the icon, where `image(atom)` copies the atom's appearance
    pub(crate) fn is_icon_datum(&self, value: &GenericValue) -> bool {
        self.is_root_type(value, self.tree.intrinsic_type(IntrinsicType::Icon))
    }

    pub fn list_builtin(&mut self, proc: Intrinsic, id: ListId, args: Vec<GenericValue>) -> Result<GenericValue> {
        let mut entries = self
            .runtime
            .heap
            .list(id)
            .map(ListData::ordered)
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        self.charge(entries.len().max(1))?;

        let len = entries.len();
        let mut result = GenericValue::Null;
        match proc {
            Intrinsic::ListAdd | Intrinsic::ListRemove => {
                let mut removed = false;
                for arg in args {
                    let values = if matches!(arg, GenericValue::List(_) | GenericValue::ArgList(_)) {
                        self.iter_values(arg)?
                    } else {
                        vec![(arg, None)]
                    };
                    self.charge(entries.len().saturating_mul(values.len()).max(1))?;
                    for (value, assoc) in values {
                        if proc == Intrinsic::ListAdd {
                            self.reserve(1)?;
                            entries.push((value, assoc));
                        } else {
                            removed |= remove_last(&mut entries, &value);
                        }
                    }
                }
                if proc == Intrinsic::ListRemove {
                    result = removed.into();
                }
            },
            Intrinsic::ListRemoveAll => {
                let mut removed = 0usize;
                for arg in args {
                    let values = if matches!(arg, GenericValue::List(_) | GenericValue::ArgList(_)) {
                        self.iter_values(arg)?
                    } else {
                        vec![(arg, None)]
                    };
                    self.charge(entries.len().saturating_mul(values.len()).max(1))?;
                    for (value, _) in values {
                        let before = entries.len();
                        entries.retain(|(entry, _)| *entry != value);
                        removed += before - entries.len();
                    }
                }

                result = removed.into();
            },
            Intrinsic::ListSplice if args.len() > 2 => {
                let start = relative_index(position_arg(&args, 0, 1), len + 1);
                let end = relative_index(position_arg(&args, 1, 0), len + 1);
                let inserted = self.inserted_items(args.into_iter().skip(2));
                self.reserve(inserted.len())?;
                remove_range(&mut entries, start.min(end)..start.max(end));
                entries.splice(start.min(end)..start.min(end), inserted);
            },
            Intrinsic::ListFind => {
                let value = args.first().cloned().unwrap_or_default();
                let end = list_index(position_arg(&args, 2, 0), len, len).ok_or_else(|| self.out_of_bounds())?;
                // a start outside of the list finds nothing
                let start = list_index(position_arg(&args, 1, 0), 0, len).unwrap_or(end);
                return Ok(entries
                    .get(start.min(end)..end)
                    .unwrap_or_default()
                    .iter()
                    .position(|(v, _)| *v == value)
                    .map(|i| i + start + 1)
                    .unwrap_or(0)
                    .into());
            },
            Intrinsic::ListCopy | Intrinsic::ListCut | Intrinsic::ListSplice => {
                let start = list_index(position_arg(&args, 0, 0), 0, len).ok_or_else(|| self.out_of_bounds())?;
                let end = list_index(position_arg(&args, 1, 0), len, len).ok_or_else(|| self.out_of_bounds())?;
                if proc == Intrinsic::ListCopy {
                    return self.list(entries.get(start.min(end)..end).unwrap_or_default().to_vec());
                }
                remove_range(&mut entries, start.min(end)..end);
            },
            Intrinsic::ListInsert => {
                if args.len() < 2 {
                    return Err(self.fault(FaultKind::InvalidOperation("not enough arguments".into())));
                }

                // anything below 1 appends
                let position = position_arg(&args, 0, 0).max(0);
                let index = list_index(position, len, len).ok_or_else(|| self.out_of_bounds())?;
                let inserted = self.inserted_items(args.into_iter().skip(1));
                self.reserve(inserted.len())?;
                // the position after the last new item
                result = (index + inserted.len() + 1).into();
                entries.splice(index..index, inserted);
            },
            Intrinsic::ListJoin => {
                let delimiter = args.first().and_then(GenericValue::text).unwrap_or_default();
                let start = relative_index(position_arg(&args, 1, 1), len + 1);
                let end = relative_index(position_arg(&args, 2, 0), len + 1);
                let mut output = String::new();
                for (index, (v, _)) in entries.get(start.min(end)..end).unwrap_or_default().iter().enumerate() {
                    let value = self.text_of(v);
                    let extra = value.len() + if index == 0 { 0 } else { delimiter.len() };
                    if output.len().saturating_add(extra) > self.limits.text_bytes {
                        return Err(self.fault(FaultKind::Memory));
                    }
                    if index > 0 {
                        output.push_str(delimiter);
                    }
                    output.push_str(&value);
                }
                return self.text(output);
            },
            Intrinsic::ListSwap => {
                let item = |index| list_index(position_arg(&args, index, 0), len, len).filter(|index| *index < len);
                let (Some(a), Some(b)) = (item(0), item(1)) else {
                    return Err(self.out_of_bounds());
                };

                entries.swap(a, b);
            },
            _ => return Err(self.fault(FaultKind::Unsupported(format!("{proc} as a list proc")))),
        }

        self.list_mut(id)?.replace(entries);

        Ok(result)
    }

    /// `Insert` and `Splice` take a list's items without their values
    fn inserted_items(&self, args: impl Iterator<Item = GenericValue>) -> Vec<Entry> {
        args.flat_map(|arg| self.list_operand(arg))
            .map(|(item, _)| (item, None))
            .collect()
    }
}

impl Evaluator<'_> {
    /// Note: an alist has no order to work with, so anything that takes a position fails
    pub fn alist_builtin(&mut self, proc: Intrinsic, id: ListId, args: Vec<GenericValue>) -> Result<GenericValue> {
        match proc {
            Intrinsic::AlistAdd => {
                for arg in args {
                    self.compound_binary(Binary::Add, GenericValue::List(id), arg)?;
                }

                Ok(GenericValue::Null)
            },
            Intrinsic::AlistRemove | Intrinsic::AlistRemoveAll => {
                let mut result = 0;
                for arg in args {
                    let is_alist = matches!(arg, GenericValue::List(other) if self.is_alist(other));
                    let len = self.list_len(id);
                    self.compound_binary(Binary::Sub, GenericValue::List(id), arg)?;
                    let removed = len - self.list_len(id);
                    if proc == Intrinsic::AlistRemoveAll {
                        result += removed;
                    } else if removed > 0 {
                        // `A.Remove(B)` counts the keys of another alist, anything else is 1
                        result = if is_alist { removed } else { 1 };
                    }
                }

                Ok(result.into())
            },
            Intrinsic::AlistCopy => {
                self.check_whole_range(&args)?;
                let entries = self.list_operand(GenericValue::List(id));

                self.alist(entries)
            },
            Intrinsic::AlistSplice if args.len() > 2 => {
                Err(self.fault(FaultKind::InvalidOperation("special list may not be spliced".into())))
            },
            Intrinsic::AlistCut | Intrinsic::AlistSplice => {
                self.check_whole_range(&args)?;
                self.list_mut(id)?.replace(Vec::new());

                Ok(GenericValue::Null)
            },
            Intrinsic::AlistFind => {
                let is_found = args
                    .first()
                    .is_some_and(|key| self.runtime.heap.list(id).is_some_and(|list| list.contains(key)));

                Ok(is_found.into())
            },
            Intrinsic::AlistJoin => self.list_builtin(Intrinsic::ListJoin, id, args),
            Intrinsic::AlistInsert => {
                Err(self.fault(FaultKind::InvalidOperation("insert not allowed for this list".into())))
            },
            Intrinsic::AlistSwap => {
                Err(self.fault(FaultKind::InvalidOperation("swap not allowed for this list".into())))
            },
            _ => Err(self.fault(FaultKind::Unsupported(format!("{proc} as an alist proc")))),
        }
    }

    /// an alist has no order, so a range can only be all of it
    fn check_whole_range(&self, args: &[GenericValue]) -> Result<()> {
        let (start, end) = (position_arg(args, 0, 0), position_arg(args, 1, 0));
        if matches!(start, 0 | 1) && end == 0 {
            return Ok(());
        }

        Err(self.out_of_bounds())
    }
}

/// a list proc ignores a position that isn't a number, `L.Copy(null)` is `L.Copy()`
fn position_arg(args: &[GenericValue], index: usize, default: i32) -> i32 {
    match args.get(index) {
        Some(GenericValue::Num(position)) => *position as i32,
        _ => default,
    }
}

/// the index of a position from 1 to `len + 1`, where 0 stands for `default`
fn list_index(position: i32, default: usize, len: usize) -> Option<usize> {
    match usize::try_from(position).ok()? {
        0 => Some(default),
        position => (position <= len + 1).then(|| position - 1),
    }
}

/// text procs count negative positions back from `end`, and never go out of bounds
fn relative_index(position: i32, end: usize) -> usize {
    let n = if position < 0 {
        end as i64 + position as i64
    } else if position == 0 {
        end as i64
    } else {
        position as i64
    };

    (n.saturating_sub(1).max(0) as usize).min(end.saturating_sub(1))
}

pub(crate) fn index_arg(args: &[GenericValue], index: usize, default: i32, end: usize) -> usize {
    let position = args
        .get(index)
        .and_then(GenericValue::num)
        .map(|n| n as i32)
        .unwrap_or(default);

    relative_index(position, end)
}
