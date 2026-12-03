//! Works out what a component would ask of the compiler, without compiling it.
//!
//! This reads a package's code as untrusted input, so it uses the same parser and validator that
//! Wasmtime goes on to use, which means the two can't disagree about what the bytes hold.

use std::collections::HashMap;

use wasmtime::wasmparser::component_types::{
    ComponentAnyTypeId, ComponentCoreModuleTypeId, ComponentCoreTypeId, ComponentDefinedType,
    ComponentDefinedTypeId, ComponentEntityType, ComponentFuncTypeId, ComponentInstanceTypeId,
    ComponentTypeId, ComponentValType,
};
use wasmtime::wasmparser::types::TypesRef;
use wasmtime::wasmparser::{
    self, BinaryReaderError, BlockType, CanonicalFunction, ComponentExternalKind,
    ComponentInstance, ComponentTypeRef, CompositeInnerType, FuncValidatorAllocations,
    FunctionBody, Operator, Parser, Payload, TypeBounds, ValidPayload, Validator,
    ValidatorResources, WasmFeatures, WasmModuleResources,
};

/// A type that has parts of its own. See `type_parts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum TypeId {
    Value(ComponentDefinedTypeId),
    Func(ComponentFuncTypeId),
    Instance(ComponentInstanceTypeId),
    Component(ComponentTypeId),
    Module(ComponentCoreModuleTypeId),
}

/// What a type holds, or what a component puts to use: a type with parts of its own, or nothing
/// more than a single part, such as a number or a handle to a resource.
type Held = Option<TypeId>;

/// How many parts each type has, for those worked out so far.
type KnownParts = HashMap<TypeId, u64>;

/// What a component holds, as far as compiling it is concerned.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CodeShape {
    /// Components inside the component. Wasmtime works out every instance of these when it
    /// compiles, so their cost multiplies with each level.
    pub nested_components: u64,
    pub modules: u64,
    /// Instances of modules. Wasmtime records every import of every one of them.
    pub module_instances: u64,
    /// Imports of all modules.
    pub module_imports: u64,
    pub functions: u64,
    /// The size of all function bodies.
    pub code_bytes: u64,
    /// The size of the largest function body.
    pub largest_function: u64,
    /// The work that all functions together make for the compiler. See `read_function`.
    pub work: u64,
    /// The deepest that loops are nested in any function.
    pub deepest_loops: u64,
    /// The most loops in any function.
    pub most_loops: u64,
    /// The most branch points in any function.
    pub most_branch_points: u64,
    /// The most values passed through the blocks and loops of any function. Real code hardly does
    /// this, and it costs the compiler memory that grows with these values times the blocks.
    pub most_block_values: u64,
    pub memories: u64,
    /// The starting size of all tables, which Wasmtime can lay out in advance.
    pub table_entries: u64,
    /// Functions moved between the component and module layers, which each need generated code.
    pub canonical_functions: u64,
    /// The parts of the types that are put to use, such as each field of a record, each case of
    /// a variant and each function of an instance. A type counts in full every time it's used
    /// and for every place it appears in, because Wasmtime goes through all of it each time.
    pub type_parts: u64,
    /// Types, imports, exports, instances and the like, of which there can be very many.
    pub declarations: u64,
    /// The size of all of those. A single declaration can be very large, such as the type of an
    /// instance with many functions.
    pub declaration_bytes: u64,
    /// Parameters and results in function types, and in the functions that use them. Wasmtime
    /// generates code to move each of them between the host and WebAssembly.
    pub signature_values: u64,
}

impl CodeShape {
    /// Reads a whole component. The error is the parser's own, and can hold text from it.
    pub fn of(component: &[u8]) -> Result<Self, BinaryReaderError> {
        Self::read(component, |_| true)
    }

    /// Reads a component, stopping as soon as `keep_going` returns false. The shape then shows
    /// what made it stop, and what comes later in the component hasn't been read or checked.
    pub(crate) fn read(
        component: &[u8],
        mut keep_going: impl FnMut(&Self) -> bool,
    ) -> Result<Self, BinaryReaderError> {
        let mut shape = Self::default();
        let mut validator = Validator::new_with_features(WasmFeatures::all());
        let mut allocations = FuncValidatorAllocations::default();
        let mut known_parts = KnownParts::new();
        for payload in Parser::new(0).parse_all(component) {
            let payload = payload?;
            // Before anything spends time on what this part of the component holds.
            shape.count(&payload)?;
            if !keep_going(&shape) {
                return Ok(shape);
            }
            if let ValidPayload::Func(function, body) = validator.payload(&payload)? {
                let mut function = function.into_validator(allocations);
                shape.read_function(&mut function, &body)?;
                allocations = function.into_allocations();
            } else {
                // Only now that the validator has checked this part, which is what makes sure
                // that its indexes are in range.
                shape.count_types_in_use(&payload, validator.types(0), &mut known_parts)?;
            }
            if !keep_going(&shape) {
                return Ok(shape);
            }
        }
        Ok(shape)
    }

    fn count(&mut self, payload: &Payload<'_>) -> Result<(), BinaryReaderError> {
        let (declarations, range) = match payload {
            Payload::ModuleSection { .. } => {
                self.modules += 1;
                return Ok(());
            }
            Payload::ComponentSection { .. } => {
                self.nested_components += 1;
                return Ok(());
            }
            Payload::CodeSectionStart { size, .. } => {
                self.code_bytes += u64::from(*size);
                return Ok(());
            }
            Payload::CodeSectionEntry(body) => {
                let bytes = body.range().end - body.range().start;
                self.largest_function = self.largest_function.max(bytes);
                return Ok(());
            }
            Payload::InstanceSection(section) => {
                self.module_instances += u64::from(section.count());
                (section.count(), section.range())
            }
            Payload::ImportSection(section) => {
                self.module_imports += u64::from(section.count());
                (section.count(), section.range())
            }
            Payload::FunctionSection(section) => {
                self.functions += u64::from(section.count());
                (0, section.range())
            }
            Payload::MemorySection(section) => {
                self.memories += u64::from(section.count());
                (0, section.range())
            }
            Payload::TableSection(section) => {
                for table in section.clone() {
                    self.table_entries = self.table_entries.saturating_add(table?.ty.initial);
                }
                (0, section.range())
            }
            Payload::ComponentCanonicalSection(section) => {
                self.canonical_functions += u64::from(section.count());
                (0, section.range())
            }
            Payload::TypeSection(section) => {
                for group in section.clone() {
                    for ty in group?.into_types() {
                        if let CompositeInnerType::Func(ty) = &ty.composite_type.inner {
                            let values = ty.params().len() + ty.results().len();
                            self.signature_values += values as u64;
                        }
                    }
                }
                (section.count(), section.range())
            }
            Payload::GlobalSection(section) => (section.count(), section.range()),
            Payload::ExportSection(section) => (section.count(), section.range()),
            Payload::ElementSection(section) => (section.count(), section.range()),
            Payload::TagSection(section) => (section.count(), section.range()),
            Payload::CoreTypeSection(section) => (section.count(), section.range()),
            Payload::ComponentInstanceSection(section) => (section.count(), section.range()),
            Payload::ComponentAliasSection(section) => (section.count(), section.range()),
            Payload::ComponentTypeSection(section) => (section.count(), section.range()),
            Payload::ComponentImportSection(section) => (section.count(), section.range()),
            Payload::ComponentExportSection(section) => (section.count(), section.range()),
            // Data only has to be copied, which is limited by the size of the package.
            Payload::DataSection(section) => {
                self.declarations += u64::from(section.count());
                return Ok(());
            }
            _ => return Ok(()),
        };
        self.declarations += u64::from(declarations);
        self.declaration_bytes += range.end - range.start;
        Ok(())
    }

    /// Adds up the types that one part of a component puts to use. Wasmtime converts the type of
    /// every import, export, instance and canonical function to a form of its own, and goes
    /// through the whole type each time, however often it's seen that type before and however
    /// little the type took to write down.
    fn count_types_in_use(
        &mut self,
        payload: &Payload<'_>,
        types: Option<TypesRef<'_>>,
        known: &mut KnownParts,
    ) -> Result<(), BinaryReaderError> {
        match payload {
            Payload::ComponentImportSection(section) => {
                for import in section.clone() {
                    let ty = import?.ty;
                    self.add_type_in_use(types, |types| referenced_type(types, ty), known);
                }
            }
            Payload::ComponentExportSection(section) => {
                for export in section.clone() {
                    let export = export?;
                    let find = |types| item_type(types, export.kind, export.index);
                    self.add_type_in_use(types, find, known);
                }
            }
            Payload::ComponentInstanceSection(section) => {
                // The instances that this section made are the last ones the validator has.
                let made = section.count();
                for (position, instance) in section.clone().into_iter().enumerate() {
                    let from_the_end = made.saturating_sub(position as u32);
                    let instance_type = |types: TypesRef<'_>| {
                        let index = types.component_instance_count().checked_sub(from_the_end)?;
                        Some(Some(TypeId::Instance(types.component_instance_at(index))))
                    };
                    self.add_type_in_use(types, instance_type, known);
                    match instance? {
                        // Wasmtime converts the instance as a whole, and then each type that
                        // the instance holds once more.
                        ComponentInstance::FromExports(_) => {
                            self.add_type_in_use(types, instance_type, known);
                        }
                        ComponentInstance::Instantiate { args, .. } => {
                            for arg in args.iter() {
                                let find = |types| item_type(types, arg.kind, arg.index);
                                self.add_type_in_use(types, find, known);
                            }
                        }
                    }
                }
            }
            Payload::ComponentCanonicalSection(section) => {
                for function in section.clone() {
                    match function? {
                        CanonicalFunction::Lift { type_index, .. } => {
                            self.add_type_in_use(types, |types| type_at(types, type_index), known);
                        }
                        CanonicalFunction::Lower { func_index, .. } => {
                            let find =
                                |types| item_type(types, ComponentExternalKind::Func, func_index);
                            self.add_type_in_use(types, find, known);
                        }
                        // The rest either move no values, or belong to features that Wasmtime
                        // has turned off, so it refuses them.
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Counts one use of a type. The validator has accepted whatever uses it, so the type should
    /// always be found. If it isn't, there's nothing to go on, and that counts as too much.
    fn add_type_in_use<'a>(
        &mut self,
        types: Option<TypesRef<'a>>,
        find: impl FnOnce(TypesRef<'a>) -> Option<Held>,
        known: &mut KnownParts,
    ) {
        let parts = match types.and_then(|types| Some((types, find(types)?))) {
            Some((types, held)) => type_parts(types, held, known),
            None => u64::MAX,
        };
        self.type_parts = self.type_parts.saturating_add(parts);
    }

    /// Checks one function, and notes how much work it would make for the compiler.
    fn read_function(
        &mut self,
        function: &mut wasmtime::wasmparser::FuncValidator<ValidatorResources>,
        body: &FunctionBody<'_>,
    ) -> Result<(), BinaryReaderError> {
        let mut locals = body.get_locals_reader()?;
        for _ in 0..locals.get_count() {
            let offset = locals.original_position();
            let (count, ty) = locals.read()?;
            function.define_locals(offset, count, ty)?;
        }

        let mut operators = body.get_operators_reader()?;
        let mut stack_height = 0;
        let mut branch_points = 0u64;
        let mut loops = 0u64;
        let mut block_values = 0u64;
        // For each block that's open, whether it's a loop.
        let mut open_blocks = Vec::new();
        let mut open_loops = 0u64;
        let mut deepest_loops = 0;
        while !operators.eof() {
            let (operator, offset) = operators.read_with_offset()?;
            // First, as this is what makes sure that the operator's indexes are in range.
            function.op(offset, &operator)?;
            stack_height = stack_height.max(function.operand_stack_height());

            let block_type = match &operator {
                Operator::Block { blockty }
                | Operator::Loop { blockty }
                | Operator::If { blockty } => Some(*blockty),
                Operator::TryTable { try_table } => Some(try_table.ty),
                _ => None,
            };
            if let Some(block_type) = block_type {
                branch_points += 1;
                let is_loop = matches!(operator, Operator::Loop { .. });
                open_blocks.push(is_loop);
                if is_loop {
                    loops += 1;
                    open_loops += 1;
                    deepest_loops = deepest_loops.max(open_loops);
                }
                match block_type {
                    BlockType::Empty => {}
                    BlockType::Type(_) => block_values += 1,
                    BlockType::FuncType(index) => {
                        let resources = function.resources();
                        if let Some(ty) = resources.sub_type_at(index) {
                            let ty = ty.unwrap_func();
                            block_values += (ty.params().len() + ty.results().len()) as u64;
                        }
                    }
                }
            }
            match &operator {
                Operator::End => {
                    if open_blocks.pop() == Some(true) {
                        open_loops -= 1;
                    }
                }
                Operator::Else
                | Operator::BrIf { .. }
                | Operator::BrOnNull { .. }
                | Operator::BrOnNonNull { .. }
                | Operator::BrOnCast { .. }
                | Operator::BrOnCastFail { .. } => branch_points += 1,
                Operator::BrTable { targets } => branch_points += u64::from(targets.len()) + 1,
                _ => {}
            }
        }

        // The compiler tracks each value at each point where the path through a function can
        // branch or join. A function also pays for its results, which it has to hand back. The
        // time this takes grows faster than the number of those pairs, with hostile code taking
        // up to four times as long for twice as many, so it's the square of that which adds up.
        // That way, a few very complex functions can't add up to much more than one.
        let resources = function.resources();
        let signature = resources
            .type_id_of_function(function.index())
            .map(|id| resources.sub_type_at_id(id).unwrap_func());
        let params = signature.map_or(0, |ty| ty.params().len() as u64);
        let results = signature.map_or(0, |ty| ty.results().len() as u64);
        self.signature_values += params + results;
        let values = u64::from(function.len_locals()) + u64::from(stack_height) + results;
        let pairs = values.saturating_mul(branch_points + 1);
        self.work = self.work.saturating_add(pairs.saturating_mul(pairs));
        self.deepest_loops = self.deepest_loops.max(deepest_loops);
        self.most_loops = self.most_loops.max(loops);
        self.most_branch_points = self.most_branch_points.max(branch_points);
        self.most_block_values = self.most_block_values.max(block_values);
        Ok(())
    }
}

fn held_value(ty: &ComponentValType) -> Held {
    match ty {
        ComponentValType::Primitive(_) => None,
        ComponentValType::Type(id) => Some(TypeId::Value(*id)),
    }
}

fn held_type(ty: ComponentAnyTypeId) -> Held {
    match ty {
        ComponentAnyTypeId::Resource(_) => None,
        ComponentAnyTypeId::Defined(id) => Some(TypeId::Value(id)),
        ComponentAnyTypeId::Func(id) => Some(TypeId::Func(id)),
        ComponentAnyTypeId::Instance(id) => Some(TypeId::Instance(id)),
        ComponentAnyTypeId::Component(id) => Some(TypeId::Component(id)),
    }
}

fn held_entity(ty: &ComponentEntityType) -> Held {
    match ty {
        ComponentEntityType::Module(id) => Some(TypeId::Module(*id)),
        ComponentEntityType::Func(id) => Some(TypeId::Func(*id)),
        ComponentEntityType::Value(ty) => held_value(ty),
        // The one that Wasmtime converts.
        ComponentEntityType::Type { created, .. } => held_type(*created),
        ComponentEntityType::Instance(id) => Some(TypeId::Instance(*id)),
        ComponentEntityType::Component(id) => Some(TypeId::Component(*id)),
    }
}

/// The type at an index in a component's list of types, if there is one.
fn type_at(types: TypesRef<'_>, index: u32) -> Option<Held> {
    (index < types.component_type_count()).then(|| held_type(types.component_any_type_at(index)))
}

/// The type that an import refers to.
fn referenced_type(types: TypesRef<'_>, ty: ComponentTypeRef) -> Option<Held> {
    match ty {
        ComponentTypeRef::Module(index) => {
            if index >= types.core_type_count_in_component() {
                return None;
            }
            match types.core_type_at_in_component(index) {
                ComponentCoreTypeId::Module(id) => Some(Some(TypeId::Module(id))),
                ComponentCoreTypeId::Sub(_) => None,
            }
        }
        ComponentTypeRef::Func(index)
        | ComponentTypeRef::Instance(index)
        | ComponentTypeRef::Component(index)
        | ComponentTypeRef::Type(TypeBounds::Eq(index))
        | ComponentTypeRef::Value(wasmparser::ComponentValType::Type(index)) => {
            type_at(types, index)
        }
        ComponentTypeRef::Type(TypeBounds::SubResource)
        | ComponentTypeRef::Value(wasmparser::ComponentValType::Primitive(_)) => Some(None),
    }
}

/// The type of something that a component already has, such as its third function.
fn item_type(types: TypesRef<'_>, kind: ComponentExternalKind, index: u32) -> Option<Held> {
    match kind {
        ComponentExternalKind::Module => {
            (index < types.module_count()).then(|| Some(TypeId::Module(types.module_at(index))))
        }
        ComponentExternalKind::Func => (index < types.component_function_count())
            .then(|| Some(TypeId::Func(types.component_function_at(index)))),
        ComponentExternalKind::Value => {
            (index < types.value_count()).then(|| held_value(&types.value_at(index)))
        }
        ComponentExternalKind::Type => type_at(types, index),
        ComponentExternalKind::Instance => (index < types.component_instance_count())
            .then(|| Some(TypeId::Instance(types.component_instance_at(index)))),
        ComponentExternalKind::Component => (index < types.component_count())
            .then(|| Some(TypeId::Component(types.component_at(index)))),
    }
}

/// How many parts a type has, counting a type inside it once for each place it appears.
///
/// A few bytes can describe a very large type by using a smaller one many times, so this works
/// out each type once and remembers it. It also keeps its own list of what's left to do, because
/// types can be nested far deeper than the stack would allow.
fn type_parts(types: TypesRef<'_>, ty: Held, known: &mut KnownParts) -> u64 {
    let Some(whole) = ty else {
        return 1;
    };
    let mut unfinished = vec![whole];
    while let Some(&id) = unfinished.last() {
        if known.contains_key(&id) {
            unfinished.pop();
            continue;
        }
        let (mut parts, inside) = parts_of(types, id);
        let waiting_for = unfinished.len();
        for (held, times) in inside {
            let each = match held {
                None => 1,
                Some(inner) => match known.get(&inner) {
                    Some(parts) => *parts,
                    // A type can only hold ones that were made before it, so this ends.
                    None => {
                        unfinished.push(inner);
                        continue;
                    }
                },
            };
            parts = parts.saturating_add(each.saturating_mul(times));
        }
        if unfinished.len() == waiting_for {
            known.insert(id, parts);
            unfinished.pop();
        }
    }
    known.get(&whole).copied().unwrap_or(u64::MAX)
}

/// A type's own parts, which are itself and each name in it, and what it holds with how many
/// times each is there.
fn parts_of(types: TypesRef<'_>, id: TypeId) -> (u64, Vec<(Held, u64)>) {
    let value = |ty: &ComponentValType| (held_value(ty), 1);
    let entity = |ty: &ComponentEntityType| (held_entity(ty), 1);
    let with_names = |names: usize| 1 + names as u64;
    match id {
        TypeId::Value(id) => match &types[id] {
            ComponentDefinedType::Primitive(_)
            | ComponentDefinedType::Own(_)
            | ComponentDefinedType::Borrow(_) => (1, Vec::new()),
            ComponentDefinedType::Flags(names) | ComponentDefinedType::Enum(names) => {
                (with_names(names.len()), Vec::new())
            }
            ComponentDefinedType::Record(record) => (
                with_names(record.fields.len()),
                record.fields.values().map(value).collect(),
            ),
            ComponentDefinedType::Variant(variant) => {
                let payloads = variant.cases.values().filter_map(|case| case.ty.as_ref());
                (
                    with_names(variant.cases.len()),
                    payloads.map(value).collect(),
                )
            }
            ComponentDefinedType::Tuple(tuple) => (1, tuple.types.iter().map(value).collect()),
            ComponentDefinedType::List { element, .. } => (1, vec![value(element)]),
            ComponentDefinedType::FixedLengthList {
                element, length, ..
            } => (1, vec![(held_value(element), u64::from(*length))]),
            ComponentDefinedType::Map { key, value: of, .. } => (1, vec![value(key), value(of)]),
            ComponentDefinedType::Option { ty, .. } => (1, vec![value(ty)]),
            ComponentDefinedType::Result { ok, err, .. } => {
                (1, ok.iter().chain(err).map(value).collect())
            }
            ComponentDefinedType::Future { ty, .. } | ComponentDefinedType::Stream { ty, .. } => {
                (1, ty.iter().map(value).collect())
            }
        },
        TypeId::Func(id) => {
            let ty = &types[id];
            let values = ty.params.iter().map(|(_, ty)| ty).chain(&ty.result);
            (with_names(ty.params.len()), values.map(value).collect())
        }
        TypeId::Instance(id) => {
            let exports = &types[id].exports;
            let items = exports.values().map(|item| entity(&item.ty));
            (with_names(exports.len()), items.collect())
        }
        TypeId::Component(id) => {
            let ty = &types[id];
            let items = ty.imports.values().chain(ty.exports.values());
            (
                with_names(ty.imports.len() + ty.exports.len()),
                items.map(|item| entity(&item.ty)).collect(),
            )
        }
        TypeId::Module(id) => {
            let ty = &types[id];
            (with_names(ty.imports.len() + ty.exports.len()), Vec::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape_of_module(body: &str) -> CodeShape {
        let code = wat::parse_str(format!("(component (core module {body}))")).unwrap();
        CodeShape::of(&code).unwrap()
    }

    #[test]
    fn work_is_the_values_to_track_times_the_places_to_track_them() {
        let shape = shape_of_module(
            r#"(func (param i32) (result i32) (local i32 i32)
                 (block (loop
                     (br_if 0 (local.get 0))
                     (br_if 1 (local.get 1))))
                 local.get 0)"#,
        );
        // 3 locals, 1 value on the stack and 1 result, at 4 branch points and the start.
        assert_eq!(shape.work, 25 * 25);
        assert_eq!(shape.most_branch_points, 4);
    }

    #[test]
    fn work_is_counted_for_values_on_the_stack() {
        let shape = shape_of_module(
            r#"(func i32.const 0 i32.const 0 i32.const 0 drop drop drop
                 (block) (block))"#,
        );
        assert_eq!(shape.work, 9 * 9);
    }

    #[test]
    fn work_adds_up_across_functions_and_modules() {
        let code = wat::parse_str(
            r#"(component
                 (core module (func (param i32) (block)) (func (param i32 i32) (block) (block)))
                 (core module (func (result i32) (block) (block) (block) i32.const 0)))"#,
        )
        .unwrap();
        let shape = CodeShape::of(&code).unwrap();
        assert_eq!(shape.functions, 3);
        assert_eq!(shape.modules, 2);
        // 1 value times 2, 2 times 3, and 1 stack value plus 1 result times 4.
        assert_eq!(shape.work, 2 * 2 + 6 * 6 + 8 * 8);
    }

    #[test]
    fn each_kind_of_branch_point_is_counted() {
        let shape = shape_of_module(
            r#"(func (param i32)
                 (block (br_table 0 0 0 (local.get 0)))
                 (if (local.get 0) (then) (else)))"#,
        );
        // The block, a table of 2 targets and a default, the if and the else.
        assert_eq!(shape.most_branch_points, 1 + 3 + 1 + 1);
    }

    #[test]
    fn nested_loops_are_told_apart_from_loops_in_a_row() {
        let in_a_row = shape_of_module("(func (loop) (loop) (loop))");
        assert_eq!((in_a_row.most_loops, in_a_row.deepest_loops), (3, 1));

        let nested = shape_of_module("(func (loop (loop (loop))))");
        assert_eq!((nested.most_loops, nested.deepest_loops), (3, 3));

        // Blocks between them don't count, and don't confuse the count.
        let mixed = shape_of_module("(func (loop (block (loop)) (block (block))) (loop))");
        assert_eq!((mixed.most_loops, mixed.deepest_loops), (3, 2));
        let blocks = shape_of_module("(func (block (block (block))))");
        assert_eq!((blocks.most_loops, blocks.deepest_loops), (0, 0));
    }

    #[test]
    fn the_counts_for_loops_and_blocks_are_per_function() {
        let shape = shape_of_module(
            r#"(func (loop) (loop))
               (func (loop))
               (func (block))
               (func (block (result i32) i32.const 0) drop)
               (func (block (result i32) i32.const 0) drop)"#,
        );
        assert_eq!(shape.most_loops, 2);
        assert_eq!(shape.deepest_loops, 1);
        assert_eq!(shape.most_branch_points, 2);
        assert_eq!(shape.most_block_values, 1);
    }

    #[test]
    fn values_passed_through_blocks_are_counted() {
        let shape = shape_of_module(
            r#"(type $t (func (param i32 i32) (result i32 i32 i32)))
               (func
                 (block (result i32) i32.const 0)
                 drop
                 i32.const 0
                 i32.const 0
                 (block (type $t) unreachable)
                 unreachable)
               (func (block))"#,
        );
        assert_eq!(shape.most_block_values, 1 + 5);
    }

    #[test]
    fn values_in_signatures_are_counted() {
        let shape = shape_of_module(
            r#"(type (func (param i32 i32) (result i32)))
               (type (func (param i64)))
               (func (type 0) unreachable)
               (func (type 0) unreachable)
               (func (type 1))"#,
        );
        // 3 + 1 for the types, and 3 + 3 + 1 for the functions that use them.
        assert_eq!(shape.signature_values, 4 + 7);
    }

    #[test]
    fn the_size_of_declarations_is_counted() {
        let small = shape_of_module(r#"(func (export "a"))"#);
        let large = shape_of_module(r#"(func (export "aaaaaaaaaa"))"#);
        assert_eq!(large.declaration_bytes, small.declaration_bytes + 9);

        // Neither code nor data count, because they have limits of their own.
        let without = shape_of_module("(memory 1)");
        let with = shape_of_module(r#"(memory 1) (data (i32.const 0) "aaaaaaaaaa")"#);
        assert_eq!(with.declaration_bytes, without.declaration_bytes);
        let with = shape_of_module("(memory 1) (func nop nop nop nop nop nop nop nop)");
        // Only the type and the list of functions.
        assert!(with.declaration_bytes < without.declaration_bytes + 16);
    }

    #[test]
    fn the_largest_function_is_found() {
        let shape = shape_of_module("(func) (func nop nop nop) (func nop)");
        // A byte for the count of locals, each instruction, and the end.
        assert_eq!(shape.largest_function, 5);
        // Those, and a byte for each function's size.
        assert_eq!(shape.code_bytes, 3 + 2 + 5 + 3);
    }

    #[test]
    fn what_a_module_declares_is_counted() {
        let shape = shape_of_module(
            r#"(import "a" "b" (func))
               (import "a" "c" (global i32))
               (memory 1) (memory 2)
               (table 7 funcref) (table 5 funcref)
               (global i32 (i32.const 0))
               (export "m" (memory 0))
               (elem declare func 0)
               (data "x")
               (tag)"#,
        );
        assert_eq!(shape.module_imports, 2);
        assert_eq!(shape.memories, 2);
        assert_eq!(shape.table_entries, 12);
        // 2 imports, a global, an export, an element segment, a data segment, a tag and a type.
        assert_eq!(shape.declarations, 8);
    }

    #[test]
    fn what_a_component_holds_is_counted() {
        let code = wat::parse_str(
            r#"(component
                 (core module $a (global (export "e") i32 (i32.const 0)))
                 (core instance (instantiate $a))
                 (core instance (instantiate $a))
                 (component (component))
                 (type $f (func))
                 (import "f" (func $f (type $f)))
                 (core func (canon lower (func $f)))
                 (core func (canon lower (func $f)))
                 (core type (func))
                 (instance $i)
                 (alias core export 0 "e" (core global))
                 (export "g" (func $f)))"#,
        )
        .unwrap();
        let shape = CodeShape::of(&code).unwrap();
        assert_eq!(shape.nested_components, 2);
        assert_eq!(shape.modules, 1);
        assert_eq!(shape.module_instances, 2);
        assert_eq!(shape.canonical_functions, 2);
        // 2 instances of modules, a type, an import, a core type, an instance of a component, an
        // alias and an export, and the module's own global and export.
        assert_eq!(shape.declarations, 2 + 1 + 1 + 1 + 1 + 1 + 1 + 2);
    }

    fn shape_of_component(body: &str) -> CodeShape {
        let code = wat::parse_str(format!("(component {body})")).unwrap();
        CodeShape::of(&code).unwrap()
    }

    #[test]
    fn a_type_counts_in_full_each_time_it_is_used() {
        let shape = shape_of_component(
            r#"(type $pair (tuple u32 u32))
               (type $both (tuple $pair $pair))
               (type $f (func (param "a" $both) (result u32)))
               (import "f" (func $f (type $f)))
               (core func (canon lower (func $f)))"#,
        );
        // A pair is itself and 2 numbers, so both pairs together come to 7. The function is
        // itself, its parameter's name, those 7 and its result. It's imported, then lowered.
        assert_eq!(shape.type_parts, 2 * (1 + 1 + 7 + 1));
    }

    #[test]
    fn a_type_that_is_only_declared_is_not_counted() {
        let shape = shape_of_component(r#"(type (tuple u32 u32)) (type (func (param "a" 0)))"#);
        assert_eq!(shape.type_parts, 0);
    }

    #[test]
    fn every_kind_of_type_has_its_parts_counted() {
        let shape = shape_of_component(
            r#"(type $e (enum "a" "b" "c"))
               (export $e2 "e" (type $e))
               (type $r (record (field "x" u32) (field "y" $e2)))
               (export $r2 "r" (type $r))
               (type $v (variant (case "n") (case "s" string) (case "r" $r2)))
               (export "v" (type $v))
               (type $f (flags "a" "b"))
               (export "f" (type $f))
               (type $o (option (list (result u32 (error string)))))
               (export "o" (type $o))"#,
        );
        // The enum is itself and 3 names. The record is itself, 2 names, a number and the enum.
        // The variant is itself, 3 names, a string and the record. The flags are themselves and
        // 2 names. The last is an option, a list, a result and the 2 things in the result.
        assert_eq!(shape.type_parts, 4 + (3 + 1 + 4) + (4 + 1 + 8) + 3 + 5);
    }

    #[test]
    fn what_an_imported_instance_holds_is_counted() {
        let shape = shape_of_component(
            r#"(import "i" (instance
                 (export "f" (func (param "a" u32) (param "b" u32)))
                 (export "g" (func))))"#,
        );
        // The instance and its 2 names, a function with 2 named numbers, and a function.
        assert_eq!(shape.type_parts, (1 + 2) + (1 + 2 + 2) + 1);
    }

    #[test]
    fn an_instance_made_from_exports_is_counted_twice() {
        let shape = shape_of_component(
            r#"(type $t (tuple u32 u32 u32))
               (instance (export "t" (type $t)))"#,
        );
        // The instance, its name and a tuple of 3. Wasmtime converts the instance, and then each
        // type in it once more, which this allows for by counting all of it again.
        assert_eq!(shape.type_parts, 2 * (1 + 1 + 4));
    }

    #[test]
    fn a_type_that_doubles_with_each_level_is_counted_in_full() {
        // 18 levels take 18 lines to write down, and hold 2^18 numbers.
        let mut body = String::from("(type (tuple u32 u32))");
        for level in 0..17 {
            body.push_str(&format!("(type (tuple {level} {level}))"));
        }
        body.push_str(r#"(type $f (func (param "a" 17))) (import "f" (func (type $f)))"#);
        let shape = shape_of_component(&body);
        // Those numbers, the 2^18 - 1 tuples that hold them, the function and a name.
        assert_eq!(shape.type_parts, (1 << 19) - 1 + 2);
    }

    #[test]
    fn invalid_code_is_an_error() {
        let code = wat::parse_str("(component (core module (func)))").unwrap();
        let mut broken = code.clone();
        broken.truncate(code.len() - 1);
        assert!(CodeShape::of(&broken).is_err());
        assert!(CodeShape::of(&[0, 1, 2, 3]).is_err());
        assert!(CodeShape::of(&[]).is_err());
    }

    #[test]
    fn invalid_function_bodies_are_an_error() {
        // Fine for the wat parser, but this tries to use a value that isn't there.
        let code = wat::parse_str("(component (core module (func i32.add drop)))").unwrap();
        assert!(CodeShape::of(&code).is_err());
    }

    #[test]
    fn reading_stops_as_soon_as_it_is_asked_to() {
        let code = wat::parse_str(
            r#"(component
                 (core module (func nop))
                 (core module (func nop))
                 (core module (func nop)))"#,
        )
        .unwrap();
        let shape = CodeShape::read(&code, |shape| shape.modules < 2).unwrap();
        assert_eq!(shape.modules, 2);
        assert_eq!(shape.functions, 1);
    }

    #[test]
    fn nothing_after_the_point_of_stopping_is_looked_at() {
        let code = wat::parse_str("(component (core module (func)))").unwrap();
        let mut broken = code.clone();
        broken.truncate(code.len() - 1);
        let shape = CodeShape::read(&broken, |_| false);
        assert!(shape.is_ok(), "{shape:?}");
    }
}
