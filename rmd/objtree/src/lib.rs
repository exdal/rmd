use base::{
    interner::SymbolMap,
    location::Location,
    path::TreePath,
    types::{Identifier, ProcKind, TypeSpec, Value, VarModifiers},
    vars,
};
use prelude::{Intrinsic, IntrinsicType};
use std::collections::{HashMap, HashSet};

/// nothing can be added to or derived from these
pub const SEALED_TYPES: [IntrinsicType; 6] = [
    IntrinsicType::List,
    IntrinsicType::Alist,
    IntrinsicType::Savefile,
    IntrinsicType::Vector,
    IntrinsicType::Pixloc,
    IntrinsicType::Callee,
];

pub struct ObjectTree {
    types: Vec<TypeDecl>,
    /// Keyed by path segments
    by_path: HashMap<Vec<Identifier>, TypeId>,
    roots: Roots,
    intrinsic_types: [Option<TypeId>; IntrinsicType::COUNT],
    builtins: Builtins,
}

/// Names of the `stddef.dm` and `stddef_ext.dm` vars the runtime reads on its own
pub struct Builtins {
    pub name: Identifier,
    pub tag: Identifier,
    pub r#type: Identifier,
    pub parent_type: Identifier,
    pub vars: Identifier,
    pub appearance: Identifier,
    pub icon: Identifier,
    pub icon_state: Identifier,
    pub dir: Identifier,
    pub layer: Identifier,
    pub plane: Identifier,
    pub transform: Identifier,
    pub overlays: Identifier,
    pub underlays: Identifier,
    pub opacity: Identifier,
    pub invisibility: Identifier,
    pub pixel_x: Identifier,
    pub pixel_y: Identifier,
    pub pixel_w: Identifier,
    pub pixel_z: Identifier,
    pub step_x: Identifier,
    pub step_y: Identifier,
    pub icon_size: Identifier,
    pub matrix: [Identifier; 6],
    pub vector: [Identifier; 4],
    /// `/regex`
    pub flags: Identifier,
}

impl Default for Builtins {
    fn default() -> Self {
        Self {
            name: Identifier::from(vars::NAME),
            tag: Identifier::from(vars::TAG),
            r#type: Identifier::from(vars::TYPE),
            parent_type: Identifier::from(vars::PARENT_TYPE),
            vars: Identifier::from(vars::VARS),
            appearance: Identifier::from(vars::APPEARANCE),
            icon: Identifier::from(vars::ICON),
            icon_state: Identifier::from(vars::ICON_STATE),
            dir: Identifier::from(vars::DIR),
            layer: Identifier::from(vars::LAYER),
            plane: Identifier::from(vars::PLANE),
            transform: Identifier::from(vars::TRANSFORM),
            overlays: Identifier::from(vars::OVERLAYS),
            underlays: Identifier::from(vars::UNDERLAYS),
            opacity: Identifier::from(vars::OPACITY),
            invisibility: Identifier::from(vars::INVISIBILITY),
            pixel_x: Identifier::from(vars::PIXEL_X),
            pixel_y: Identifier::from(vars::PIXEL_Y),
            pixel_w: Identifier::from(vars::PIXEL_W),
            pixel_z: Identifier::from(vars::PIXEL_Z),
            step_x: Identifier::from(vars::STEP_X),
            step_y: Identifier::from(vars::STEP_Y),
            icon_size: Identifier::from(vars::ICON_SIZE),
            matrix: ["a", "b", "c", "d", "e", "f"].map(Identifier::from),
            vector: [vars::X, vars::Y, vars::Z, vars::LEN].map(Identifier::from),
            flags: Identifier::from(vars::FLAGS),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedVarType {
    pub kinds: Vec<VarTypeKind>,
    pub nullable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VarTypeKind {
    Number,
    Bool,
    Text,
    Resource,
    Path,
    List,
    Object(TypeId),
}

impl ResolvedVarType {
    pub fn single(&self) -> Option<VarTypeKind> {
        match self.kinds.as_slice() {
            [kind] => Some(*kind),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Roots {
    pub datum: Option<TypeId>,
    pub atom: Option<TypeId>,
    /// `/atom/movable`
    pub movable: Option<TypeId>,
    pub obj: Option<TypeId>,
    pub mob: Option<TypeId>,
    pub turf: Option<TypeId>,
    pub area: Option<TypeId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TypeId(pub u32);

impl TypeId {
    pub const ROOT: Self = Self(0);
}

#[derive(Debug, Clone)]
pub struct TypeDecl {
    pub id: TypeId,
    pub path: TreePath,
    pub parent: Option<TypeId>,
    /// `parent_type = /some/path`
    pub parent_type: Option<TreePath>,
    pub children: Vec<TypeId>,
    pub vars: SymbolMap<VarDecl>,
    pub procs: SymbolMap<ProcDecl>,
    pub location: TypeLocation,
}

#[derive(Debug, Clone, Copy)]
pub enum TypeLocation {
    /// `/obj/machinery/door/proc/open()`
    Implied(Location),
    /// `/obj/machinery`
    Defined(Location),
}

impl TypeLocation {
    pub fn get(self) -> Location {
        match self {
            Self::Implied(location) | Self::Defined(location) => location,
        }
    }
}

#[derive(Debug, Clone)]
pub struct VarDecl {
    pub name: Identifier,
    /// `var/mob/living/target`
    pub declared_type: Option<TreePath>,
    pub modifiers: VarModifiers,
    pub value: Value,
    pub declared: bool,
    pub location: Location,
    pub resolved_type: Option<ResolvedVarType>,
    /// set for `var/static` and `var/global` on a type, which every instance shares
    pub shared: Option<SharedVarId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SharedVarId(pub u32);

#[derive(Debug, Clone)]
pub struct ProcDecl {
    pub name: Identifier,
    pub params: Vec<ParamDecl>,
    pub kind: ProcKind,
    pub variadic: bool,
    pub return_type: Option<TypeSpec>,
    pub intrinsic: Option<Intrinsic>,
    pub location: Location,
}

#[derive(Debug, Clone)]
pub struct ParamDecl {
    pub name: Identifier,
    pub var_type: Option<TreePath>,
    pub as_type: Option<TypeSpec>,
}

impl Default for ObjectTree {
    fn default() -> Self {
        Self::new()
    }
}

impl ObjectTree {
    pub fn new() -> Self {
        let root = TypeDecl {
            id: TypeId::ROOT,
            path: TreePath::default(),
            parent: None,
            parent_type: None,
            children: Vec::new(),
            vars: SymbolMap::default(),
            procs: SymbolMap::default(),
            location: TypeLocation::Implied(Location::default()),
        };

        Self {
            by_path: HashMap::from([(Vec::new(), TypeId::ROOT)]),
            types: vec![root],
            roots: Roots::default(),
            intrinsic_types: [None; IntrinsicType::COUNT],
            builtins: Builtins::default(),
        }
    }

    pub fn roots(&self) -> Roots {
        self.roots
    }

    /// a type that the prelude marks with `__demir_intrin`
    pub fn intrinsic_type(&self, ty: IntrinsicType) -> Option<TypeId> {
        self.intrinsic_types[ty as usize]
    }

    pub fn set_intrinsic_type(&mut self, ty: IntrinsicType, id: TypeId) {
        self.intrinsic_types[ty as usize] = Some(id);
    }

    /// the `/list` in `/list/mob`
    pub fn leading_type(&self, path: &TreePath, ty: IntrinsicType) -> Option<&TypeDecl> {
        self.get(self.intrinsic_type(ty)?)
            .filter(|decl| path.starts_with(&decl.path))
    }

    /// `/list`, `/world` or `/client/foo`, which BYOND keeps apart from `/datum`
    pub fn is_special_type(&self, path: &TreePath) -> bool {
        SEALED_TYPES
            .into_iter()
            .chain([IntrinsicType::World, IntrinsicType::Client])
            .any(|ty| self.leading_type(path, ty).is_some())
    }

    pub fn builtins(&self) -> &Builtins {
        &self.builtins
    }

    /// a `var/global` on the root is an ordinary global and keeps its name
    pub fn number_shared_vars(&mut self) {
        let mut next = 0;
        for decl in self.types.iter_mut().filter(|decl| decl.id != TypeId::ROOT) {
            for var in decl.vars.values_mut() {
                if var.modifiers.is_shared() {
                    var.shared = Some(SharedVarId(next));
                    next += 1;
                }
            }
        }
    }

    pub fn get(&self, id: TypeId) -> Option<&TypeDecl> {
        self.types.get(id.0 as usize)
    }

    pub fn get_mut(&mut self, id: TypeId) -> Option<&mut TypeDecl> {
        self.types.get_mut(id.0 as usize)
    }

    pub fn get_by_path(&self, path: &TreePath) -> Option<&TypeDecl> {
        self.by_path.get(&path.segments).and_then(|id| self.get(*id))
    }

    pub fn id_of(&self, path: &TreePath) -> Option<TypeId> {
        self.by_path.get(&path.segments).copied()
    }

    pub fn len(&self) -> usize {
        self.types.len()
    }

    pub fn is_empty(&self) -> bool {
        self.types.len() <= 1
    }

    pub fn iter(&self) -> impl Iterator<Item = &TypeDecl> {
        self.types.iter()
    }

    /// `/obj/item/weapon/sword`
    pub fn register(&mut self, path: &TreePath, location: Location) -> TypeId {
        if let Some(id) = self.by_path.get(&path.segments) {
            return *id;
        }

        let mut parent = TypeId::ROOT;
        let mut current = TreePath::default();

        for segment in &path.segments {
            current = current.join(segment.clone());
            parent = match self.by_path.get(&current.segments) {
                Some(id) => *id,
                None => {
                    let id = TypeId(self.types.len() as u32);
                    self.types.push(TypeDecl {
                        id,
                        path: current.clone(),
                        parent: Some(parent),
                        parent_type: None,
                        children: Vec::new(),
                        vars: SymbolMap::default(),
                        procs: SymbolMap::default(),
                        location: TypeLocation::Implied(location),
                    });

                    if let Some(decl) = self.get_mut(parent) {
                        decl.children.push(id);
                    }
                    self.by_path.insert(current.segments.clone(), id);
                    self.note_root(id, &current.segments);

                    id
                },
            };
        }

        parent
    }

    pub fn define(&mut self, path: &TreePath, location: Location) -> TypeId {
        let id = self.register(path, location);
        if let Some(decl) = self.get_mut(id)
            && let TypeLocation::Implied(_) = decl.location
        {
            decl.location = TypeLocation::Defined(location);
        }

        id
    }

    fn note_root(&mut self, id: TypeId, segments: &[Identifier]) {
        let slot = match segments {
            [datum] if datum.as_str() == "datum" => &mut self.roots.datum,
            [atom] if atom.as_str() == "atom" => &mut self.roots.atom,
            [obj] if obj.as_str() == "obj" => &mut self.roots.obj,
            [mob] if mob.as_str() == "mob" => &mut self.roots.mob,
            [turf] if turf.as_str() == "turf" => &mut self.roots.turf,
            [area] if area.as_str() == "area" => &mut self.roots.area,
            [atom, movable] if atom.as_str() == "atom" && movable.as_str() == "movable" => &mut self.roots.movable,
            _ => return,
        };

        *slot = Some(id);
    }

    /// top level types are a `/datum` unless they set `parent_type = /some/path`
    pub fn resolve_parent_types(&mut self) {
        let defaults = self
            .types
            .iter()
            .filter(|decl| decl.parent == Some(TypeId::ROOT) && !self.is_special_type(&decl.path))
            .filter_map(|decl| Some((decl.id, self.roots.datum?)));
        let overrides = self
            .types
            .iter()
            .filter_map(|decl| Some((decl.id, self.id_of(decl.parent_type.as_ref()?)?)));
        let parents = defaults.chain(overrides).collect::<Vec<_>>();

        for (id, new_parent) in parents {
            // a `parent_type` that points back into the subtree would close a cycle
            if self.is_subtype_of(new_parent, id) {
                continue;
            }

            if let Some(old_parent) = self.get(id).and_then(|decl| decl.parent)
                && let Some(parent) = self.get_mut(old_parent)
            {
                parent.children.retain(|child| *child != id);
            }

            if let Some(decl) = self.get_mut(id) {
                decl.parent = Some(new_parent);
            }

            if let Some(parent) = self.get_mut(new_parent) {
                parent.children.push(id);
            }
        }
    }

    pub fn ancestors(&self, id: TypeId) -> impl Iterator<Item = &TypeDecl> {
        let mut next = Some(id);
        let mut remaining = self.types.len();

        std::iter::from_fn(move || {
            remaining = remaining.checked_sub(1)?;
            let decl = self.get(next?)?;
            next = decl.parent;

            Some(decl)
        })
    }

    pub fn var(&self, id: TypeId, name: &Identifier) -> Option<&VarDecl> {
        self.get(id)?.vars.get(name)
    }

    pub fn var_declaration(&self, id: TypeId, name: &Identifier) -> Option<(&TypeDecl, &VarDecl)> {
        self.ancestors(id).find_map(|decl| Some((decl, decl.vars.get(name)?)))
    }

    pub fn var_inherited(&self, id: TypeId, name: &Identifier) -> Option<&VarDecl> {
        self.var_declaration(id, name).map(|(_, variable)| variable)
    }

    pub fn resolved_var_type(&self, id: TypeId, name: &Identifier) -> Option<&ResolvedVarType> {
        self.var_inherited(id, name).and_then(|var| var.resolved_type.as_ref())
    }

    pub fn proc_inherited(&self, id: TypeId, name: &Identifier) -> Option<&ProcDecl> {
        self.ancestors(id).find_map(|decl| decl.procs.get(name))
    }

    pub fn is_subtype_of(&self, id: TypeId, ancestor: TypeId) -> bool {
        self.ancestors(id).any(|decl| decl.id == ancestor)
    }

    pub fn descendants(&self, id: TypeId) -> Vec<TypeId> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        let mut seen = HashSet::new();

        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }

            out.push(current);

            if let Some(decl) = self.get(current) {
                stack.extend(decl.children.iter().rev().copied());
            }
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use base::{location::Location, path::TreePath};

    use crate::{IntrinsicType, ObjectTree, Roots, TypeId};

    #[test]
    fn registers_intermediate_types() {
        let mut tree = ObjectTree::new();
        let id = tree.register(&TreePath::parse("/obj/item/sword"), Location::default());

        assert!(tree.get_by_path(&TreePath::parse("/obj")).is_some());
        assert!(tree.get_by_path(&TreePath::parse("/obj/item")).is_some());
        assert_eq!(tree.ancestors(id).count(), 4);
    }

    #[test]
    fn notes_builtin_roots_as_they_appear() {
        let mut tree = ObjectTree::new();
        assert_eq!(tree.roots(), Roots::default());

        let station = tree.register(&TreePath::parse("/area/station/hallway"), Location::default());
        let sword = tree.register(&TreePath::parse("/obj/item/sword"), Location::default());
        tree.register(&TreePath::parse("/atom/movable"), Location::default());

        let roots = tree.roots();
        assert_eq!(roots.area, tree.id_of(&TreePath::parse("/area")));
        assert_eq!(roots.obj, tree.id_of(&TreePath::parse("/obj")));
        assert_eq!(roots.movable, tree.id_of(&TreePath::parse("/atom/movable")));
        assert_eq!(roots.mob, None);

        assert!(roots.area.is_some_and(|area| tree.is_subtype_of(station, area)));
        assert!(roots.area.is_some_and(|area| !tree.is_subtype_of(sword, area)));
    }

    /// `/obj/fake_area { parent_type = /area }`
    #[test]
    fn a_reparented_type_is_still_seen_as_its_new_root() {
        let mut tree = ObjectTree::new();
        tree.register(&TreePath::parse("/area"), Location::default());

        let fake = tree.register(&TreePath::parse("/obj/fake_area"), Location::default());
        if let Some(decl) = tree.get_mut(fake) {
            decl.parent_type = Some(TreePath::parse("/area"));
        }

        tree.resolve_parent_types();

        let roots = tree.roots();
        assert!(roots.area.is_some_and(|area| tree.is_subtype_of(fake, area)));
        assert!(roots.obj.is_some_and(|obj| !tree.is_subtype_of(fake, obj)));
    }

    #[test]
    fn top_level_types_are_datums_by_default() {
        let mut tree = ObjectTree::new();
        let [datum, foo, bar, list, client] = ["/datum", "/foo", "/foo/bar", "/list", "/client"]
            .map(|path| tree.register(&TreePath::parse(path), Location::default()));
        tree.set_intrinsic_type(IntrinsicType::List, list);
        tree.set_intrinsic_type(IntrinsicType::Client, client);

        // a type that is below `/datum` can't become its parent
        for (id, parent) in [(datum, "/foo"), (client, "/datum")] {
            if let Some(decl) = tree.get_mut(id) {
                decl.parent_type = Some(TreePath::parse(parent));
            }
        }

        tree.resolve_parent_types();

        assert_eq!(tree.descendants(datum), vec![datum, foo, bar, client]);
        assert_eq!(tree.get(datum).and_then(|decl| decl.parent), Some(TypeId::ROOT));
        assert_eq!(tree.get(list).and_then(|decl| decl.parent), Some(TypeId::ROOT));
    }

    /// `/obj/item { parent_type = /obj/item/sword }` would make `/obj/item` its own descendant.
    #[test]
    fn a_parent_type_that_closes_a_cycle_is_refused() {
        let mut tree = ObjectTree::new();
        let item = tree.register(&TreePath::parse("/obj/item"), Location::default());
        let sword = tree.register(&TreePath::parse("/obj/item/sword"), Location::default());

        if let Some(decl) = tree.get_mut(item) {
            decl.parent_type = Some(TreePath::parse("/obj/item/sword"));
        }

        tree.resolve_parent_types();

        assert!(tree.is_subtype_of(sword, item));
        assert!(!tree.is_subtype_of(item, sword));
        assert_eq!(tree.ancestors(item).count(), 3);
        assert_eq!(tree.descendants(item), vec![item, sword]);
    }

    /// A cycle reached any other way still terminates rather than hanging the editor.
    #[test]
    fn a_hand_built_parent_cycle_terminates() {
        let mut tree = ObjectTree::new();
        let item = tree.register(&TreePath::parse("/obj/item"), Location::default());
        let sword = tree.register(&TreePath::parse("/obj/item/sword"), Location::default());

        if let Some(decl) = tree.get_mut(item) {
            decl.parent = Some(sword);
        }
        if let Some(decl) = tree.get_mut(sword) {
            decl.children.push(item);
        }

        assert!(tree.ancestors(item).count() <= tree.descendants(TypeId::ROOT).len());
        assert_eq!(tree.descendants(item).len(), 2);
    }
}
