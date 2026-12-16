use std::fmt;

use ast::fold_number;
use base::{number, vars};
use codegen::opcode::Binary;

use crate::{
    FaultKind, GenericValue, Intrinsic, IntrinsicType,
    eval::Evaluator,
    heap::ObjectId,
    matrix::Matrix,
    value::{ListData, number_text},
};

type Result<T> = std::result::Result<T, crate::Fault>;

/// BYOND's `/vector`, with `z` at 0 while there are only two components
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Vector {
    xyz: [f32; 3],
    len: usize,
}

impl Vector {
    pub(crate) fn new(components: &[f32]) -> Option<Self> {
        if !matches!(components.len(), 2 | 3) {
            return None;
        }

        let mut xyz = [0.0; 3];
        xyz[..components.len()].copy_from_slice(components);

        Some(Self {
            xyz,
            len: components.len(),
        })
    }

    /// `"1,2"` or `"1x2x3"`
    fn parse(text: &str) -> Option<Vec<f32>> {
        let mut parts = text.split([',', 'x', 'X']).map(str::trim).collect::<Vec<_>>();
        parts.pop_if(|last| last.is_empty());

        parts.into_iter().map(|part| part.parse().ok()).collect()
    }

    pub(crate) fn components(&self) -> &[f32] {
        &self.xyz[..self.len]
    }

    pub(crate) fn len(self) -> usize {
        self.len
    }

    pub(crate) fn size(self) -> f32 {
        self.sum_of_products(self.xyz).sqrt()
    }

    pub(crate) fn map(mut self, op: impl Fn(f32) -> f32) -> Self {
        for component in &mut self.xyz[..self.len] {
            *component = op(*component);
        }

        self
    }

    /// The shorter vector counts as having a 0 there
    pub(crate) fn zip(self, other: Self, op: impl Fn(f32, f32) -> f32) -> Self {
        let mut longest = if other.len > self.len { other } else { self };
        for index in 0..longest.len {
            longest.xyz[index] = op(self.xyz[index], other.xyz[index]);
        }

        longest
    }

    fn resize(&mut self, size: f32) {
        let current = self.size();
        if current != 0.0 {
            *self = self.map(|component| component * (size / current));
        }
    }

    fn sum_of_products(self, other: [f32; 3]) -> f32 {
        let [x, y, z] = self.xyz;
        let [other_x, other_y, other_z] = other;

        x * other_x + y * other_y + z * other_z
    }

    /// BYOND only rounds the final sum here
    fn dot(self, other: Self) -> f32 {
        let products = self.xyz.into_iter().zip(other.xyz);

        products
            .map(|(left, right)| f64::from(left) * f64::from(right))
            .sum::<f64>() as f32
    }

    fn cross(self, other: Self) -> Self {
        let [x, y, z] = self.xyz;
        let [other_x, other_y, other_z] = other.xyz;

        Self {
            xyz: [
                y * other_z - z * other_y,
                z * other_x - x * other_z,
                x * other_y - y * other_x,
            ],
            len: 3,
        }
    }

    pub(crate) fn interpolate(self, other: Self, t: f32) -> Self {
        self.zip(other, |from, to| if t == 1.0 { to } else { from + (to - from) * t })
    }

    /// Clockwise
    fn turn(self, degrees: f32) -> Self {
        let (sin, cos) = number::sin_cos(degrees);
        let [x, y, z] = self.xyz;

        Self {
            xyz: [x * cos + y * sin, y * cos - x * sin, z],
            len: self.len,
        }
    }

    /// Turns by the length of `axis` in degrees, counterclockwise when `axis` points at the viewer
    fn turn_around(self, axis: Self) -> Self {
        let angle = axis.size();
        if angle == 0.0 {
            return self;
        }

        let [x, y, z] = axis.map(|component| component / angle).xyz;
        let (sin, cos) = number::sin_cos(angle);
        let rest = 1.0 - cos;
        let rows = [
            [rest * x * x + cos, rest * x * y - sin * z, rest * x * z + sin * y],
            [rest * x * y + sin * z, rest * y * y + cos, rest * y * z - sin * x],
            [rest * x * z - sin * y, rest * y * z + sin * x, rest * z * z + cos],
        ];

        Self {
            xyz: rows.map(|row| self.sum_of_products(row)),
            len: 3,
        }
    }

    fn transform(self, matrix: Matrix) -> Self {
        let [a, b, c, d, e, f] = matrix.0;
        let [x, y, z] = self.xyz;

        Self {
            xyz: [a * x + b * y + c, d * x + e * y + f, z],
            len: self.len,
        }
    }

    fn arithmetic(self, op: Binary, other: Self) -> Option<Self> {
        let len = match op {
            Binary::Mod | Binary::FloatMod => self.len,
            _ => self.len.max(other.len),
        };
        let mut xyz = [0.0; 3];
        for (index, slot) in xyz[..len].iter_mut().enumerate() {
            *slot = match fold_number(op.into(), self.xyz[index], other.xyz[index]) {
                Some(value) => value,
                // BYOND only looks for a 0 as far as the left side goes
                None if index >= self.len => -f32::NAN,
                None => return None,
            };
        }

        Some(Self { xyz, len })
    }
}

impl fmt::Display for Vector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let components = self.components().iter().copied().map(number_text).collect::<Vec<_>>();

        write!(formatter, "vector({})", components.join(","))
    }
}

impl Evaluator<'_> {
    pub(crate) fn vector(&self, value: &GenericValue) -> Option<Vector> {
        let object = value.object().and_then(|id| self.runtime.heap.object(id))?;
        if Some(object.ty) != self.tree.intrinsic_type(IntrinsicType::Vector) {
            return None;
        }

        let [x, y, z, len] = self
            .tree
            .builtins()
            .vector
            .each_ref()
            .map(|name| object.vars.get(name).and_then(GenericValue::num).unwrap_or_default());

        Some(Vector {
            xyz: [x, y, z],
            len: (len as usize).clamp(2, 3),
        })
    }

    pub(crate) fn store_vector(&mut self, target: Option<ObjectId>, vector: Vector) -> Result<GenericValue> {
        let id = match target {
            Some(id) => id,
            None => self.alloc_intrinsic(IntrinsicType::Vector)?,
        };

        let names = &self.tree.builtins().vector;
        let [x, y, z] = vector.xyz;
        let values = [x, y, z, vector.len as f32].map(GenericValue::Num);
        self.object_mut(id)?.vars.extend(names.iter().cloned().zip(values));

        Ok(GenericValue::Object(id))
    }

    pub(crate) fn write_vector_field(&mut self, id: ObjectId, key: &str, value: &GenericValue) -> Result<()> {
        let mut vector = self
            .vector(&GenericValue::Object(id))
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        let number = value.num().unwrap_or_default();
        match key {
            vars::X => vector.xyz[0] = number,
            vars::Y => vector.xyz[1] = number,
            vars::Z if vector.len == 3 => vector.xyz[2] = number,
            vars::SIZE => vector.resize(number),
            vars::LEN if matches!(number, 2.0 | 3.0) => {
                vector.len = number as usize;
                vector.xyz[vector.len..].fill(0.0);
            },
            vars::LEN => return Err(self.vector_fault("bad vector size")),
            _ => return Err(self.vector_fault(&format!("cannot write to vector/var/{key}"))),
        }

        self.store_vector(Some(id), vector)?;

        Ok(())
    }

    pub(crate) fn vector_call(&mut self, target: Option<ObjectId>, args: &[GenericValue]) -> Result<GenericValue> {
        let vector = match args {
            [value] => self.vector_from(value)?,
            args => self.vector_of(args.iter())?,
        };

        self.store_vector(target, vector)
    }

    fn vector_from(&self, value: &GenericValue) -> Result<Vector> {
        if let Some(vector) = self.vector(value) {
            return Ok(vector);
        }

        match value {
            GenericValue::Text(text) => {
                let components = Vector::parse(text).ok_or_else(|| self.vector_fault("bad vector string"))?;

                Vector::new(&components).ok_or_else(|| self.vector_fault("bad vector size"))
            },
            GenericValue::List(id) | GenericValue::ArgList(id) if !self.is_alist(*id) => {
                let entries = self.runtime.heap.list(*id).map(ListData::ordered).unwrap_or_default();

                self.vector_of(entries.iter().map(|(value, _)| value))
            },
            _ => Err(self.vector_fault("bad vector size")),
        }
    }

    fn vector_of<'v>(&self, values: impl Iterator<Item = &'v GenericValue>) -> Result<Vector> {
        let mut components = Vec::new();
        for (index, value) in values.enumerate() {
            let component = value.num().ok_or_else(|| {
                let position = index + 1;

                self.vector_fault(&format!("argument {position} in vector() is non-numeric"))
            })?;
            components.push(component);
        }

        Vector::new(&components).ok_or_else(|| self.vector_fault("bad vector size"))
    }

    pub(crate) fn vector_proc(
        &mut self, proc: Intrinsic, src: Option<ObjectId>, args: &[GenericValue],
    ) -> Result<GenericValue> {
        let vector = src
            .and_then(|id| self.vector(&GenericValue::Object(id)))
            .ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
        let other = |this: &Self| {
            args.first()
                .and_then(|other| this.vector(other))
                .ok_or_else(|| this.vector_fault("bad vector"))
        };

        match (proc, args) {
            (Intrinsic::VectorNormalize, []) => {
                let mut vector = vector;
                vector.resize(1.0);

                self.store_vector(src, vector)
            },
            (Intrinsic::VectorDot, [_]) => Ok(vector.dot(other(self)?).into()),
            (Intrinsic::VectorCross, [_]) => {
                let product = vector.cross(other(self)?);

                self.store_vector(None, product)
            },
            (Intrinsic::VectorInterpolate, [_, factor]) => {
                let result = vector.interpolate(other(self)?, factor.num().unwrap_or_default());

                self.store_vector(None, result)
            },
            (Intrinsic::VectorTurn, [angle]) => {
                if self.vector(angle).is_some_and(|axis| axis.len != vector.len) {
                    return Err(self.vector_fault("bad vector"));
                }

                // the opposite way of `turn()`
                let turned = self.turned_vector(vector, angle, -1.0)?;

                self.store_vector(src, turned)
            },
            _ => Err(self.vector_fault("wrong number of arguments")),
        }
    }

    pub(crate) fn turned_vector(&self, vector: Vector, angle: &GenericValue, direction: f32) -> Result<Vector> {
        match (vector.len, self.vector(angle), angle) {
            (3, Some(axis), _) => Ok(vector.turn_around(axis.map(|component| component * direction))),
            (3, None, _) => Err(self.vector_fault("3D rotation must be around a vector")),
            (_, _, GenericValue::Num(degrees)) => Ok(vector.turn(degrees * direction)),
            _ => Err(self.vector_fault("bad angle")),
        }
    }

    /// `min()` and `max()` compare each component on its own
    pub(crate) fn vector_min_max(
        &mut self, intrinsic: Intrinsic, left: &GenericValue, right: &GenericValue,
    ) -> Result<Option<GenericValue>> {
        let pick = match intrinsic {
            Intrinsic::Min => f32::min,
            _ => f32::max,
        };

        match (self.vector(left), self.vector(right)) {
            (None, None) => Ok(None),
            (Some(left), Some(right)) => self.store_vector(None, left.zip(right, pick)).map(Some),
            _ if [left, right].contains(&&GenericValue::Null) => Ok(Some(GenericValue::Null)),
            _ => Err(self.vector_fault("type mismatch: cannot compare a vector to anything else")),
        }
    }

    pub(crate) fn vector_clamp(&mut self, args: [&GenericValue; 3]) -> Result<Option<GenericValue>> {
        let [value, low, high] = match args.map(|arg| self.vector(arg)) {
            [None, None, None] => return Ok(None),
            _ if args.contains(&&GenericValue::Null) => return Ok(Some(GenericValue::Null)),
            [Some(value), Some(low), Some(high)] => [value, low, high],
            _ => return Err(self.vector_fault("type mismatch: cannot compare a vector to anything else")),
        };
        let clamped = value
            .zip(low.zip(high, f32::min), f32::max)
            .zip(low.zip(high, f32::max), f32::min);

        self.store_vector(None, clamped).map(Some)
    }

    pub(crate) fn vector_round(&mut self, vector: Vector, step: &GenericValue) -> Result<GenericValue> {
        let number = step.num().unwrap_or_default();
        let step = match self.vector(step) {
            Some(step) if step.len >= vector.len => step.xyz,
            None if number != 0.0 => [number; 3],
            _ => return Err(self.vector_fault("Division by zero")),
        };

        let mut rounded = vector;
        for (component, step) in rounded.xyz[..vector.len].iter_mut().zip(step) {
            *component = number::f32((*component / step + 0.5).floor() * step, &[*component, step]);
        }

        self.store_vector(None, rounded)
    }

    /// `A += B` and the like change the vector itself, so every alias of it sees the change
    pub(crate) fn vector_binary(
        &mut self, op: Binary, left: &GenericValue, right: &GenericValue, is_compound: bool,
    ) -> Result<Option<GenericValue>> {
        use Binary::*;

        let (vector, other) = match (self.vector(left), self.vector(right)) {
            (Some(vector), other) => (vector, other),
            (None, Some(_)) => return self.vector_on_the_right(op, left, right),
            (None, None) => return Ok(None),
        };
        // BYOND doesn't compare these, it gives back the left side
        if matches!(op, CompLess | CompLessEq | CompGreater | CompGreaterEq | CompThreeWay)
            && right.num().is_none()
            && right.text().is_none()
        {
            return Ok(Some(left.clone()));
        }

        let (op, other) = match right {
            GenericValue::List(id) if !self.is_alist(*id) => {
                // BYOND multiplies by a list even when dividing
                let op = if matches!(op, Div | Mod | FloatMod) { Mul } else { op };

                (op, Some(self.vector_from(right)?))
            },
            GenericValue::Null | GenericValue::Num(_) if matches!(op, Mul | Div | Mod | FloatMod) => {
                let xyz = [right.num().unwrap_or_default(); 3];

                (op, Some(Vector { xyz, len: vector.len }))
            },
            _ => (op, other),
        };

        let result = match (op, other, self.matrix(right)) {
            (Add | Sub | Mul | Div | Mod | FloatMod, Some(other), _) => vector
                .arithmetic(op, other)
                .ok_or_else(|| self.vector_fault("Division by zero"))?,
            (Mul, None, Some(matrix)) => vector.transform(matrix),
            (Div, None, Some(matrix)) => vector.transform(matrix.invert().unwrap_or(matrix)),
            _ => return Err(self.vector_fault("type mismatch in a vector operator")),
        };
        let target = if is_compound { left.object() } else { None };

        self.store_vector(target, result).map(Some)
    }

    /// Next to a number a vector on the right counts as 0
    fn vector_on_the_right(
        &mut self, op: Binary, left: &GenericValue, right: &GenericValue,
    ) -> Result<Option<GenericValue>> {
        use Binary::*;

        let is_number = matches!(left, GenericValue::Null | GenericValue::Num(_));
        match op {
            CompLess | CompLessEq | CompGreater | CompGreaterEq | CompThreeWay => Ok(Some(left.clone())),
            BitOr | BitXor if *left == GenericValue::Null => Ok(Some(right.clone())),
            BitAnd | Div if *left == GenericValue::Null => Ok(Some(0.0.into())),
            Mul | Mod | FloatMod | Pow | ShiftLeft | ShiftRight if is_number => {
                self.binary(op, left.clone(), 0.0.into()).map(Some)
            },
            _ => Ok(None),
        }
    }

    fn vector_fault(&self, message: &str) -> crate::Fault {
        self.fault(FaultKind::InvalidOperation(message.into()))
    }
}
