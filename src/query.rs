//! On-demand compilation (ADR 0028). Type checking, layouts, MIR and
//! compile-time values are computed per item when first needed, remembered,
//! and protected against cycles; the driver then asks for every item, so
//! the whole program is still compiled.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::OnceLock;

use crate::analysis;
use crate::diag::{Chain, Chains, Diagnostic, Diagnostics, cmp_sites};
use crate::eval::{self, ConstValue, Origin};
use crate::hir::{
    self, ArrayLen, BitStructId, BuiltinEnum, Comptime, ConstId, EnumDef, EnumId, ExprId, ExprKind,
    FnId, Hir, PatternKind, PeripheralId, PeripheralTypeId, StaticId, StructDef, StructId,
    VariantValue,
};
use crate::layout::{
    self, BitLayout, Composite, EnumLayout, Layout, MAX_ALIGN, MAX_SIZE, PeripheralLayout,
    StructLayout,
};
use crate::mir::{
    self, BodyId, ConstData, DataId, DefaultHandler, EnumRef, Field, LeftOut, Mir, PanicCause,
    PanicInfoAt, PanicSite, PeripheralRef, PeripheralTypeRef, Ptr, StaticRef, StructRef,
    VectorTable, VectorWord,
};
use crate::span::Span;
use crate::target::{self, Arch, Target};
use crate::ty::{self, Tables};

mod bit_struct;
mod composite;
mod hardware;
mod needs;

pub(crate) use bit_struct::{bit_count, max_value};
use needs::{Need, Needs};

/// Where a piece of constant data comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DataSource {
    Const(ConstId),
    /// The value of a `comptime` expression in an instance (ADR 0126): the
    /// same expression has a value of its own in each.
    Comptime(InstanceId, ExprId),
}

/// What the `core::PanicInfo` of a check holds, but its message: the
/// fields known at compile time (ADR 0053).
#[derive(Clone, Copy, Debug)]
pub struct PanicFields {
    /// The byte string naming the file, which `file` points to.
    pub file: StaticRef,
    pub line: u32,
    pub column: u32,
    /// The bits of the `core::PanicReason` variant, of type `reason_ty`.
    pub reason: u64,
    pub reason_ty: hir::IntTy,
}

impl PanicFields {
    /// The length of the file's name, in bytes.
    pub fn name_len(&self) -> usize {
        let name = self.file.def().byte_string.as_ref();
        name.expect("a file name is a byte string").len()
    }
}

/// An item being computed; one requested again while in progress depends
/// on itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Item {
    /// Type checking a body, which may need values computed at compile
    /// time, such as the length of an array type.
    Check(InstanceId),
    Body(InstanceId),
    Const(ConstId),
    Static(StaticId),
    Comptime(InstanceId, ExprId),
    /// A `usize` computed at compile time, such as an array length, or an
    /// end of a bit field's bits, a `u32` (ADR 0059), or a type; in the
    /// instance of the generic function that has it (ADR 0126).
    Value(InstanceId),
    /// The value of a variant (ADR 0035).
    Discriminant(EnumId, u32),
    /// The condition of the `#[copy]` of a struct or an enum (ADR 0131).
    Copy(Composite),
    /// The members of a struct or an enum that a function made (ADR 0129).
    Members(Made),
    Layout(StructId),
    /// The layout of an enum with payloads (ADR 0039).
    EnumLayout(EnumId),
    /// The layout of a peripheral type (ADR 0058).
    PeripheralLayout(PeripheralTypeId),
    /// The bits of the fields of a bit-field struct (ADR 0059).
    BitLayout(BitStructId),
    /// The default of a field, by index, of a bit-field struct (ADR 0059).
    BitDefault(BitStructId, u32),
    /// A `comptime { ... }` item, which nothing asks for: what it needs is
    /// recorded, and it counts as an evaluation (ADR 0141).
    Block(FnId),
}

/// Which peripheral types `lacks_layout` counts as in error (ADR 0058).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PeripheralFailures {
    /// Every one that reaches a failed value, as ADR 0048's predicates
    /// need.
    All,
    /// Those whose failure is explained (`explain_peripherals`): an error
    /// reported whatever points to them, which silences
    /// `ty::register-type`.
    Explained,
    /// None: whether a type is in error without a peripheral type.
    Ignored,
}

/// A type `lacks_layout` still has to look at.
#[derive(Clone, Copy)]
enum LayoutVisit {
    /// A type as the walk began at it, or as a normalized one is.
    Whole(hir::Ty),
    /// A pointee, a referent, an element, a field or a payload value: a
    /// reference there is no layout (ADR 0105, 0107, rule R1).
    Part(hir::Ty),
    /// An array or a slice, once its element was looked at: its length, and
    /// whether its elements are linear.
    Elements(hir::Ty),
}

/// The bytes of a value of type `type` in the evaluator (ADR 0125).
pub const TYPE_BYTES: usize = 4;

/// How diagnostics name a body.
fn describe(q: &Queries, f: &hir::Fn) -> String {
    let hir = q.hir;
    match f.comptime {
        Some(Comptime::Const(id)) => format!("the constant `{}`", hir.const_(id).path),
        Some(Comptime::Static(id)) => format!("the static `{}`", hir.static_(id).path),
        Some(Comptime::Block) => "this `comptime` block".to_owned(),
        Some(Comptime::Value) => "this value".to_owned(),
        Some(Comptime::Type) => "this type".to_owned(),
        Some(Comptime::Copy) => "the condition of `#[copy]`".to_owned(),
        Some(Comptime::Discriminant(id, index)) => variant_name(q.enum_def(id), index),
        Some(Comptime::Bits(id, index)) => {
            let def = hir.bit_struct(id);
            let field = &def.fields[index as usize].name;
            format!("the bits of the field `{}::{field}`", def.path)
        }
        Some(Comptime::Default(id, index)) => {
            let def = hir.bit_struct(id);
            let field = &def.fields[index as usize].name;
            format!("the default of the field `{}::{field}`", def.path)
        }
        None => format!("the function `{}`", f.path),
    }
}

/// How diagnostics name a variant whose value is computed: "the variant
/// `Mode::Run`".
fn variant_name(def: &EnumDef, index: u32) -> String {
    format!("the variant `{}`", def.variant_path(index as usize))
}

/// What came of asking to begin an item (`Queries::begin`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Began {
    Started,
    /// It is in progress already: a cycle, reported once.
    Cycle,
    /// An evaluation too deep inside others (ADR 0141).
    Refused,
}

/// An item being computed, as cycles report it.
struct InProgress {
    item: Item,
    /// `None` for the layout of an `Option(T)` or `Result(T, E)`, declared
    /// nowhere (ADR 0045).
    span: Option<Span>,
    what: String,
    /// A cycle through it was reported already: while it is computed, it
    /// may be asked for again, by the body of a constant a pattern uses
    /// and by that body's MIR, and the cycle is one failure (ADR 0032).
    cycle_reported: bool,
}

/// A struct that a function made (ADR 0129): the instance that made it and
/// its definition, which is complete but for its fields, set when its members
/// are computed.
struct MadeStruct {
    made: hir::MadeTypeId,
    instance: InstanceId,
    def: &'static StructDef,
    members: State<()>,
}

/// An enum that a function made (ADR 0129), as a struct is: its definition is
/// complete but for its variants, set when its members are computed.
struct MadeEnum {
    made: hir::MadeTypeId,
    maker: EnumMaker,
    id: EnumId,
    def: &'static EnumDef,
    members: State<()>,
}

/// What made an enum.
enum EnumMaker {
    /// An instance of a function of the program (ADR 0129).
    Instance(InstanceId),
    /// `core::Option` or `core::Result` with these normalized type arguments
    /// (ADR 0139): no instance is interned, so the type is no level of a chain
    /// and is not counted, and its members are there when it is made.
    Core(BuiltinEnum, Vec<hir::Ty>),
}

/// A struct or an enum that a function made, by its index among the made
/// structs or among the made enums.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Made {
    Struct(usize),
    Enum(usize),
}

/// An enum that is no declared one, numbered after the declared enums: one
/// that a function made (ADR 0129), `Option(T)` and `Result(T, E)` included
/// (ADR 0139).
struct EnumInstance {
    /// Its index in `made_enums`.
    made: usize,
    def: &'static EnumDef,
}

/// The progress of one item through a query.
#[derive(Clone, Copy)]
enum State<T> {
    NotStarted,
    InProgress,
    Done(T),
}

/// The value of a `comptime` argument of an instance (ADR 0126): what the
/// instance is compared by. Types are compared as types, integers and `bool`
/// by value, enum values by variant.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum InstanceArg {
    /// A type, by its number (`Queries::type_value`).
    Type(u64),
    /// An integer, by its mathematical value, whatever its type.
    Int(i128),
    Bool(bool),
    /// A variant of an enum without payloads, by index.
    Enum(EnumId, u32),
}

/// The deepest an instance may be from a non-generic item, in calls
/// (ADR 0028, 0126).
const MAX_INSTANCE_DEPTH: u32 = 64;

/// Which of the reports that lowering records over written types a pass makes
/// (ADR 0126): those outside generic functions, once, or those inside one
/// generic function, in each instance of it, since a generic function that is
/// never instantiated gets name resolution only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportScope {
    Outside,
    Within(FnId),
    /// What is written in the members of a made type (ADR 0129), which
    /// belongs to neither of the others: its instance reports it when it
    /// computes them.
    Members(hir::MadeTypeId),
    /// What is written in the type of one `comptime` parameter of a generic
    /// function, at this span, which its signature reports when it computes
    /// the type (ADR 0136).
    Parameter(Span),
}

/// The most instances of generic functions a program may make (ADR 0126).
const MAX_INSTANCES: usize = 10_000;

/// The greatest height an evaluation may have: how many evaluations may need
/// each other, one after the other (ADR 0141).
const MAX_NESTING: usize = 256;

/// What computes the type of a `comptime` parameter of a generic function
/// from the arguments of the `comptime` parameters before it (ADR 0136, "The
/// signature as a level of a chain"): the function and those arguments. It
/// is a node of the graph of calls besides the instances, and no instance:
/// it is never held, counted, compiled or dumped, so it is kept in a table
/// of its own.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Signature {
    fn_id: FnId,
    args: Vec<InstanceArg>,
}

/// A [`Signature`], interned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SignatureId(u32);

/// A node of the graph of calls (ADR 0126, 0136): an instance of a generic
/// function or a signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Node {
    Instance(InstanceId),
    Signature(SignatureId),
}

/// A value kept for each node, by instances and by signatures.
struct PerNode<T> {
    instances: Vec<T>,
    signatures: Vec<T>,
}

impl<T> std::ops::Index<Node> for PerNode<T> {
    type Output = T;

    fn index(&self, node: Node) -> &T {
        match node {
            Node::Instance(id) => &self.instances[id.0 as usize],
            Node::Signature(id) => &self.signatures[id.0 as usize],
        }
    }
}

impl<T> std::ops::IndexMut<Node> for PerNode<T> {
    fn index_mut(&mut self, node: Node) -> &mut T {
        match node {
            Node::Instance(id) => &mut self.instances[id.0 as usize],
            Node::Signature(id) => &mut self.signatures[id.0 as usize],
        }
    }
}

/// A call edge (ADR 0126, "Depth, and the chain of an instance"): a call in a
/// checked body that names an instance, or the signature of a `comptime`
/// parameter whose argument it checks (ADR 0136), or a call in a type that a
/// signature computes.
#[derive(Clone, Copy, Debug)]
struct Edge {
    /// The instance or signature whose code holds the call, or `None` for a
    /// non-generic item's code.
    from: Option<Node>,
    /// The node the call names.
    to: Node,
    /// The call.
    at: Span,
}

/// The shortest path to a node from a non-generic item: its last edge, and
/// the call sites of the whole path, outermost first.
struct Path {
    from: Option<Node>,
    at: Span,
    sites: Vec<Span>,
}

/// A function and the values of its `comptime` arguments, in order: what is
/// type checked and built into MIR (ADR 0126, "Instances"). A function
/// without `comptime` parameters is its one instance, with no arguments.
/// Not to be confused with the `Option(T)` and `Result(T, E)` that `Queries`
/// calls instances of a built-in enum (ADR 0045).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Instance {
    pub fn_id: FnId,
    pub args: Vec<InstanceArg>,
}

/// An [`Instance`], interned: two equal instances have one id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstanceId(pub u32);

/// A value kept for each instance made, indexed by its [`InstanceId`].
pub struct PerInstance<T>(Vec<T>);

impl<T> PerInstance<T> {
    fn push(&mut self, value: T) {
        self.0.push(value);
    }
}

impl<T> std::ops::Index<InstanceId> for PerInstance<T> {
    type Output = T;

    fn index(&self, id: InstanceId) -> &T {
        &self.0[id.0 as usize]
    }
}

impl<T> std::ops::IndexMut<InstanceId> for PerInstance<T> {
    fn index_mut(&mut self, id: InstanceId) -> &mut T {
        &mut self.0[id.0 as usize]
    }
}

pub struct Queries<'h> {
    pub hir: &'h Hir,
    /// The target being built for: the memory map is checked against its
    /// alignments (ADR 0073).
    target: &'static Target,
    pub diags: Diagnostics,
    /// Every instance made so far, by id, and the id of each. The instance
    /// of each function without arguments is made first, in the order of the
    /// functions, so that the instance of a function is found by its id.
    fn_instances: Vec<Instance>,
    fn_instance_ids: HashMap<Instance, InstanceId>,
    /// The instance of each function itself, without arguments; none for a
    /// generic function, nor for a body computed at compile time that is part
    /// of one, which have instances with arguments only (ADR 0126).
    own_instances: Vec<InstanceId>,
    /// The number of calls from a non-generic item of the first path met to
    /// each instance of a generic function: never less than its depth, and a
    /// length that depends on the schedule (ADR 0126); 0 for the others.
    provisional: PerInstance<u32>,
    /// Whether each instance is held: its provisional depth is over the
    /// limit, so its body is not checked until the depths computed from all
    /// the edges release it (ADR 0126).
    held: PerInstance<bool>,
    /// The instances that the loop of `check_all` checked, in order: what the
    /// tests read to see that a held instance, and the parts of one, are not
    /// checked by it, and are once released.
    #[cfg(test)]
    loop_checks: Vec<InstanceId>,
    /// The signatures made so far, by id, and the id of each (ADR 0136), and
    /// the provisional depth of each, as for an instance.
    signatures: Vec<Signature>,
    signature_ids: HashMap<Signature, SignatureId>,
    signature_provisional: Vec<u32>,
    /// Whether the rules on the positions of a type reported something of the
    /// type that each signature computes, so that its parameter is not also
    /// `ty::comptime-parameter-type` (ADR 0136).
    signature_reported: Vec<bool>,
    /// Every call of a checked body that names an instance of a generic
    /// function, or the signature of a `comptime` parameter, and every call
    /// that a signature's type holds.
    edges: Vec<Edge>,
    /// The instances of generic functions made so far, in total and by
    /// function.
    made: usize,
    made_of: HashMap<FnId, usize>,
    /// The limit on instances was reached: nothing more is made, checked or
    /// released.
    stopped: bool,
    /// The `comptime` arguments of the code being checked or built, which
    /// give the types and lengths computed at compile time that are part of
    /// a generic function their values (ADR 0126). Empty outside an instance.
    context: Vec<InstanceArg>,
    /// For each generic function, the indices in `Hir::computed_uses` of the
    /// types computed from its parameters, which each instance reports.
    generic_uses: HashMap<FnId, Vec<usize>>,
    /// The span of each generic function, to tell what is written in one.
    generic_spans: Vec<(Span, FnId)>,
    /// The `unsafe` blocks of generic functions, with whether some instance
    /// uses each (ADR 0127).
    pub unsafe_blocks: ty::UnsafeBlocks,
    /// What type checking found out about the expressions of each instance.
    pub tables: PerInstance<Tables>,
    /// Type checking of each instance: whether it found no errors.
    checked: PerInstance<State<bool>>,
    /// The layout of each struct; `None` when it contains itself or is too
    /// large, both reported.
    layouts: Vec<State<Option<StructLayout>>>,
    /// The layout of each enum with payloads, likewise (ADR 0039).
    enum_layouts: Vec<State<Option<EnumLayout>>>,
    /// The layout of each peripheral type; `None` when it reaches a failed
    /// value, an offset or a register type in error, all reported
    /// (ADR 0058).
    peripheral_layouts: Vec<State<Option<PeripheralLayout>>>,
    /// Whether each peripheral type's failure is explained by an error
    /// reported elsewhere (`explain_peripherals`); computed for all of
    /// them at once, when first needed.
    peripherals_explained: Option<Vec<bool>>,
    /// The bits of the fields of each bit-field struct (ADR 0059).
    bit_layouts: Vec<State<Rc<BitLayout>>>,
    /// The default of each field of each bit-field struct, as the bits of
    /// its type; `None` without one, or if it failed or does not fit in its
    /// field (reported).
    bit_defaults: Vec<Vec<State<Option<u64>>>>,
    /// Each enum that a function made so far, `Option(T)` and `Result(T, E)`
    /// included (ADR 0129, 0139), numbered after the declared enums.
    instances: Vec<EnumInstance>,
    /// Those of `core`'s two too large for the target while their arguments
    /// have layouts: they point nowhere, so they are reported where they are
    /// written (ADR 0045, 0139).
    too_large_instances: Vec<EnumId>,
    /// Each struct that a function made so far, numbered after the declared
    /// ones, in the order they were made, which no output shows (ADR 0129).
    made_structs: Vec<MadeStruct>,
    /// Each enum that a function made so far, numbered after the declared
    /// ones (ADR 0129).
    made_enums: Vec<MadeEnum>,
    /// The type made by each instance of a function that makes one.
    made_by_instance: HashMap<InstanceId, Made>,
    /// The structs and enums made so far, in the order they were made: what
    /// the loop over instances goes through to compute their members.
    made_order: Vec<Made>,
    /// The positions that `eval::nesting-depth` was reported at, each once
    /// (ADR 0141).
    nesting_reported: Vec<Span>,
    /// How many of the refusals of `needs` were concluded already, and whether
    /// the one report of an evaluation over the limit was made.
    nesting_concluded: usize,
    nesting_height_reported: bool,

    /// The MIR type of each struct.
    mir_structs: Vec<Option<StructRef>>,
    /// The MIR type of each enum with payloads.
    mir_enums: Vec<Option<EnumRef>>,
    /// The MIR type of each peripheral type, and the MIR view of each
    /// peripheral (ADR 0058).
    mir_peripheral_types: Vec<Option<PeripheralTypeRef>>,
    mir_peripherals: Vec<Option<PeripheralRef>>,
    /// The MIR of each instance; `None` if it cannot be built. Calls in it
    /// name their callee by `BodyId(instance.0)` until `into_mir` numbers the
    /// bodies in their final order.
    bodies: PerInstance<State<Option<Rc<mir::Body>>>>,
    /// The value of each constant; `None` if it failed, which was reported.
    consts: Vec<State<Option<ConstValue>>>,
    /// The initial value of each static; `None` if it failed (reported).
    statics: Vec<State<Option<ConstValue>>>,
    /// The value of each variant of each enum, as the bits of its integer
    /// type; `None` if it failed (reported).
    discriminants: Vec<Vec<State<Option<u64>>>>,
    /// Whether each enum, once checked, has every value computed and no
    /// two alike (ADR 0035).
    enums_ok: Vec<Option<bool>>,
    /// Whether each struct is copy, by its condition (`copy_value`, ADR
    /// 0131); `None` inside if the condition failed (reported). Indexed as
    /// `layouts`.
    struct_copies: Vec<State<Option<bool>>>,
    /// Whether each enum with payloads that is no `Option` or `Result` is
    /// copy, as the structs are; indexed as `enums_ok`.
    enum_copies: Vec<State<Option<bool>>>,
    /// The alignment of each static; `None` if its type has no layout
    /// (reported).
    static_aligns: Vec<Option<Option<u64>>>,
    /// The `#[align(N)]` of each function, once computed; `None` inside if
    /// it has none or is invalid (reported).
    fn_aligns: Vec<Option<Option<u64>>>,
    /// The MIR view of each static.
    mir_statics: Vec<Option<StaticRef>>,
    /// Each byte string used, as a static numbered after the statics, in
    /// the order MIR building meets them (ADR 0031), after the names of the
    /// files, if any.
    byte_strings: Vec<StaticRef>,
    /// Whether each byte string is `core`'s (ADR 0052).
    byte_strings_in_core: Vec<bool>,
    /// When the panic function takes a `&core::PanicInfo`, the name of
    /// each source file, by id, as a byte string its checks point to
    /// (ADR 0053); the first byte strings, made before any body is built,
    /// so that their numbers do not depend on the order bodies are built.
    file_names: Vec<StaticRef>,
    /// The index in `byte_strings` of the byte string at each expression.
    byte_string_ids: HashMap<ExprId, usize>,
    /// The value of each `comptime` expression, in each instance.
    comptime: HashMap<(InstanceId, ExprId), State<Option<ConstValue>>>,
    /// The value of each array length, repeat count and `#[align]`
    /// argument computed at compile time, and of each end of a bit field's
    /// bits (ADR 0059), by the instance of its body.
    values: HashMap<InstanceId, Option<u64>>,
    /// The type each type computed at compile time denotes, normalized;
    /// `{error}` if it failed (reported); by the instance of its body.
    computed_types: HashMap<InstanceId, hir::Ty>,
    /// Where each type computed at compile time is written (ADR 0125): what
    /// its value may be there, and whether a reference may (ADR 0132).
    computed_positions: HashMap<FnId, hir::ComputedUse>,
    /// The types that values of type `type` name, normalized: the number of
    /// a type is its index (ADR 0125). A type is there once.
    type_values: Vec<hir::Ty>,
    /// The depth of each type of `type_values`, at the same index: the
    /// constructors on its longest path (ADR 0128).
    type_depths: Vec<u32>,
    /// The size of each type of `type_values`, at the same index: the names
    /// in it written out in full (ADR 0133).
    type_sizes: Vec<u32>,
    /// Read-only data computed at compile time, and what it came from.
    data: Vec<ConstData>,
    data_ids: HashMap<DataSource, DataId>,
    /// The vector table of the target, with the information of its default
    /// handlers in `data` and their names among the byte strings: made once
    /// every body is lowered, before `core_parts` marks what dumps leave out.
    vector_table: Option<VectorTable>,
    /// The arrays and slices of linear elements reported so far, normalized:
    /// those written, then those an expression made (ADR 0101). Each is
    /// reported once.
    pub linear_arrays: Vec<hir::Ty>,
    /// Items being computed, outermost first.
    in_progress: Vec<InProgress>,
    /// What each result needs, and the results being computed (ADR 0141).
    needs: Needs,
}

impl<'h> Queries<'h> {
    /// The target being built for (ADR 0073).
    pub fn target(&self) -> &'static Target {
        self.target
    }

    pub fn new(hir: &'h Hir, target: &'static Target) -> Queries<'h> {
        let mut q = Queries {
            hir,
            target,
            diags: Diagnostics::default(),
            fn_instances: Vec::new(),
            fn_instance_ids: HashMap::new(),
            own_instances: Vec::new(),
            provisional: PerInstance(Vec::new()),
            held: PerInstance(Vec::new()),
            #[cfg(test)]
            loop_checks: Vec::new(),
            signatures: Vec::new(),
            signature_ids: HashMap::new(),
            signature_provisional: Vec::new(),
            signature_reported: Vec::new(),
            edges: Vec::new(),
            made: 0,
            made_of: HashMap::new(),
            stopped: false,
            context: Vec::new(),
            generic_uses: HashMap::new(),
            generic_spans: Vec::new(),
            unsafe_blocks: ty::UnsafeBlocks::default(),
            tables: PerInstance(Vec::new()),
            checked: PerInstance(Vec::new()),
            // The declared structs; a made one pushes its own state, as
            // `instance` does for the enums it makes (ADR 0129).
            layouts: hir.structs.iter().map(|_| State::NotStarted).collect(),
            enum_layouts: hir.enums.iter().map(|_| State::NotStarted).collect(),
            peripheral_layouts: (hir.peripheral_types.iter())
                .map(|_| State::NotStarted)
                .collect(),
            peripherals_explained: None,
            bit_layouts: (hir.bit_structs.iter())
                .map(|_| State::NotStarted)
                .collect(),
            bit_defaults: (hir.bit_structs.iter())
                .map(|s| s.fields.iter().map(|_| State::NotStarted).collect())
                .collect(),
            instances: Vec::new(),
            too_large_instances: Vec::new(),
            made_structs: Vec::new(),
            made_enums: Vec::new(),
            made_by_instance: HashMap::new(),
            made_order: Vec::new(),
            nesting_reported: Vec::new(),
            nesting_concluded: 0,
            nesting_height_reported: false,

            mir_structs: vec![None; hir.structs.len()], // the declared ones, as `layouts`
            mir_enums: vec![None; hir.enums.len()],
            mir_peripheral_types: vec![None; hir.peripheral_types.len()],
            mir_peripherals: vec![None; hir.peripherals.len()],
            bodies: PerInstance(Vec::new()),
            consts: hir.consts.iter().map(|_| State::NotStarted).collect(),
            statics: hir.statics.iter().map(|_| State::NotStarted).collect(),
            discriminants: hir
                .enums
                .iter()
                .map(|e| e.variants.iter().map(|_| State::NotStarted).collect())
                .collect(),
            enums_ok: vec![None; hir.enums.len()],
            struct_copies: vec![State::NotStarted; hir.structs.len()],
            enum_copies: vec![State::NotStarted; hir.enums.len()],
            static_aligns: vec![None; hir.statics.len()],
            fn_aligns: vec![None; hir.fns.len()],
            mir_statics: vec![None; hir.statics.len()],
            byte_strings: Vec::new(),
            byte_strings_in_core: Vec::new(),
            file_names: Vec::new(),
            byte_string_ids: HashMap::new(),
            comptime: HashMap::new(),
            values: HashMap::new(),
            computed_types: HashMap::new(),
            computed_positions: hir
                .computed_uses
                .iter()
                .filter_map(|found| match found.ty {
                    hir::Ty::Computed(id) => Some((id, *found)),
                    _ => None,
                })
                .collect(),
            type_values: Vec::new(),
            type_depths: Vec::new(),
            type_sizes: Vec::new(),
            data: Vec::new(),
            data_ids: HashMap::new(),
            vector_table: None,
            linear_arrays: Vec::new(),
            in_progress: Vec::new(),
            needs: Needs::default(),
        };
        for (id, f) in hir.fns() {
            // A generic function, and what is computed inside one, exist only
            // as instances with arguments (ADR 0126).
            let own = if f.has_instances() {
                InstanceId(u32::MAX)
            } else {
                q.intern_instance(Instance {
                    fn_id: id,
                    args: Vec::new(),
                })
            };
            q.own_instances.push(own);
        }
        q.generic_spans = (hir.fns())
            .filter(|(_, f)| f.is_generic())
            .map(|(id, f)| (f.span, id))
            .collect();
        for (i, found) in hir.computed_uses.iter().enumerate() {
            if let hir::Ty::Computed(id) = found.ty
                && let Some(generic) = hir.fn_(id).generic_of
            {
                q.generic_uses.entry(generic).or_default().push(i);
            }
        }
        // Every file, whether or not it holds a check: that is only known
        // while building MIR (ADR 0032, 0053).
        if q.takes_panic_info() {
            for (i, file) in hir.files.iter().enumerate() {
                let s = q.new_byte_string(file.name.as_bytes(), i >= hir.core.file);
                q.file_names.push(s);
            }
        }
        q
    }

    /// The id of `instance`, made if it is new: asking twice for the same
    /// function and arguments gives one id (ADR 0126).
    pub fn intern_instance(&mut self, instance: Instance) -> InstanceId {
        if let Some(&id) = self.fn_instance_ids.get(&instance) {
            return id;
        }
        let id = InstanceId(self.fn_instances.len() as u32);
        self.fn_instances.push(instance.clone());
        self.fn_instance_ids.insert(instance, id);
        self.tables.push(Tables::default());
        self.provisional.push(0);
        self.held.push(false);
        self.checked.push(State::NotStarted);
        self.bodies.push(State::NotStarted);
        id
    }

    /// The instance of function `id` itself, without arguments: the only
    /// instance of a function without `comptime` parameters.
    pub fn own_instance(&self, id: FnId) -> InstanceId {
        self.own_instances[id.0 as usize]
    }

    /// The instance `id` is of.
    pub fn instance_def(&self, id: InstanceId) -> &Instance {
        &self.fn_instances[id.0 as usize]
    }

    /// The function `id` is an instance of.
    pub fn instance_fn(&self, id: InstanceId) -> FnId {
        self.instance_def(id).fn_id
    }

    /// The number that calls name the body of instance `id` by while bodies
    /// are built, and evaluated: its own. `into_mir` renumbers them in the
    /// canonical order.
    pub fn body_id(&self, id: InstanceId) -> BodyId {
        BodyId(id.0)
    }

    /// `body_id` of a function's own instance.
    pub fn fn_body_id(&self, id: FnId) -> BodyId {
        self.body_id(self.own_instance(id))
    }

    /// The instance whose body `id` names, before `into_mir` renumbers.
    pub fn body_instance(&self, id: BodyId) -> InstanceId {
        InstanceId(id.0)
    }

    /// Every instance made so far, in the order their bodies are numbered
    /// (ADR 0126, "Dumps and the order of bodies"): the functions in the
    /// order of HIR, and after each its instances with arguments, sorted by
    /// symbol. A generic function has no instance without arguments, so its
    /// instances take its place.
    fn canonical_order(&self) -> Vec<InstanceId> {
        let mut with_args: Vec<Vec<(String, InstanceId)>> = vec![Vec::new(); self.hir.fns.len()];
        for (index, instance) in self.fn_instances.iter().enumerate() {
            let id = InstanceId(index as u32);
            if self.is_generic_instance(id) {
                with_args[instance.fn_id.0 as usize].push((self.instance_symbol(id), id));
            }
        }
        let mut order = Vec::with_capacity(self.fn_instances.len());
        for (index, mut instances) in with_args.into_iter().enumerate() {
            let own = self.own_instances[index];
            if own.0 != u32::MAX {
                order.push(own);
            }
            instances.sort();
            order.extend(instances.into_iter().map(|(_, id)| id));
        }
        order
    }

    /// Whether a report that lowering recorded at `span` is made in the
    /// circumstances `reach` says (ADR 0126).
    pub fn reaches(&self, span: Span, reach: ReportScope) -> bool {
        // A type written in a parameter's type belongs to that parameter alone.
        if let ReportScope::Parameter(ty) = reach {
            return contains(ty, span);
        }
        // What a function of a made type writes in its attributes is outside
        // every instance, as for any function (ADR 0130).
        if self.in_made_fn_attributes(span) {
            return matches!(reach, ReportScope::Outside);
        }
        // The innermost: a function written in a made type is inside the
        // function that makes it (ADR 0130).
        let inside = self
            .generic_spans
            .iter()
            .filter(|(within, _)| {
                within.file == span.file && within.lo <= span.lo && span.hi <= within.hi
            })
            .min_by_key(|(within, _)| within.hi - within.lo)
            .map(|&(_, id)| id);
        let members = self.made_members_at(span);
        match reach {
            ReportScope::Outside => inside.is_none() && members.is_none(),
            ReportScope::Within(generic) => inside == Some(generic) && members.is_none(),
            ReportScope::Members(made) => members == Some(made),
            ReportScope::Parameter(ty) => contains(ty, span),
        }
    }

    /// The made type whose members are written at `span`, if any (ADR 0129):
    /// what is written in its expression, but for its functions and their
    /// attributes, which are functions' and not members (ADR 0130).
    pub fn made_members_at(&self, span: Span) -> Option<hir::MadeTypeId> {
        (self.hir.made_types.iter().enumerate())
            .find(|(_, made)| {
                contains(made.span, span) && !made.fn_spans.iter().any(|&f| contains(f, span))
            })
            .map(|(index, _)| hir::MadeTypeId(index as u32))
    }

    /// Whether `span` is written in the attributes of a function of a made
    /// type: evaluated once for the function, whatever the instances of the
    /// type, as those of any function are (ADR 0126, 0130).
    fn in_made_fn_attributes(&self, span: Span) -> bool {
        (self.hir.made_types.iter()).any(|made| {
            (made.fns.iter().zip(&made.fn_spans)).any(|(&f, &region)| {
                contains(region, span) && !contains(self.hir.fn_(f).span, span)
            })
        })
    }

    /// The indices in `Hir::computed_uses` of the types that the generic
    /// function `id` computes from its parameters.
    pub fn generic_computed_uses(&self, id: FnId) -> &[usize] {
        self.generic_uses.get(&id).map_or(&[], Vec::as_slice)
    }

    /// The instances of function `id` that are of a generic function, sorted by
    /// symbol (ADR 0126): the function has no instance of its own.
    pub fn instances_with_args(&self, id: FnId) -> Vec<InstanceId> {
        let mut found: Vec<(String, InstanceId)> = (self.fn_instances.iter().enumerate())
            .filter(|(_, instance)| instance.fn_id == id)
            .map(|(index, _)| InstanceId(index as u32))
            .filter(|&instance| self.is_generic_instance(instance))
            .map(|instance| (self.instance_symbol(instance), instance))
            .collect();
        found.sort();
        found.into_iter().map(|(_, instance)| instance).collect()
    }

    /// Whether `id` is an instance of a generic function, or of a body that is
    /// part of one (ADR 0126): the instances that have no own instance. They
    /// have arguments, but for those of a function of a made type whose
    /// maker has no parameters and that has none of its own (ADR 0130).
    fn is_generic_instance(&self, id: InstanceId) -> bool {
        self.hir.fn_(self.instance_def(id).fn_id).has_instances()
    }

    /// The symbol of instance `id` (ADR 0126, "Symbols"): its function's,
    /// then its `comptime` arguments in parentheses, separated by commas with
    /// no space. A function without arguments has its own.
    pub fn instance_symbol(&self, id: InstanceId) -> String {
        let instance = self.instance_def(id);
        self.symbol_of(instance.fn_id, &instance.args)
    }

    /// `instance_symbol` of `f` with the arguments `args`. A function of a
    /// made type has the symbol of the function that makes the type, with the
    /// type's arguments in parentheses (empty ones too), a dot, its name, and
    /// its own arguments if it has any: `ring.Ring(u8,64).get(3)`, and
    /// `Point3().new` (ADR 0130).
    fn symbol_of(&self, f: FnId, args: &[InstanceArg]) -> String {
        let function = self.hir.fn_(f);
        let spelled = |args: &[InstanceArg]| -> String {
            let args: Vec<String> = (args.iter())
                .map(|arg| self.spell_arg(arg).replace("; ", ";").replace(", ", ","))
                .collect();
            args.join(",")
        };
        let (name, args) = match function.made_type() {
            Some(made) => {
                let maker = self.hir.made_types[made.0 as usize].maker;
                let (type_args, own) =
                    args.split_at(self.hir.made_prefix(function).min(args.len()));
                let ty = self.symbol_of(maker, type_args);
                // `Point3()`: a type made by a function without parameters.
                let ty = if type_args.is_empty() {
                    format!("{ty}()")
                } else {
                    ty
                };
                (format!("{ty}.{}", function.name), own)
            }
            None => (
                function
                    .symbol
                    .clone()
                    .unwrap_or_else(|| function.path.clone()),
                args,
            ),
        };
        if args.is_empty() {
            return name;
        }
        format!("{name}({})", spelled(args))
    }

    /// `instance_symbol` as diagnostics show it, with the path of the
    /// function and a space after each comma and semicolon: `fill(u8, 16)`
    /// (ADR 0126).
    pub fn instance_name(&self, id: InstanceId) -> String {
        let instance = self.instance_def(id);
        self.name_of(instance.fn_id, &instance.args)
    }

    /// `instance_name` of `f` with the arguments `args`. A function of a made
    /// type is shown as its type, `::` and its name, with its own arguments
    /// after it: `ring::Ring(u8, 64)::get(3)` (ADR 0130).
    fn name_of(&self, f: FnId, args: &[InstanceArg]) -> String {
        let function = self.hir.fn_(f);
        let spelled = |args: &[InstanceArg]| -> String {
            let args: Vec<String> = args.iter().map(|arg| self.spell_arg(arg)).collect();
            args.join(", ")
        };
        let (name, args) = match function.made_type() {
            Some(made) => {
                let maker = self.hir.made_types[made.0 as usize].maker;
                let (type_args, own) =
                    args.split_at(self.hir.made_prefix(function).min(args.len()));
                let ty = self.type_name_of(maker, type_args);
                (format!("{ty}::{}", function.name), own)
            }
            None => (function.path.clone(), args),
        };
        if args.is_empty() {
            return name;
        }
        format!("{name}({})", spelled(args))
    }

    /// How the type that the function `maker` makes with `args` is shown: the
    /// function as it is shown, then its arguments in parentheses, empty ones
    /// too, so that `Point3()` reads as made (ADR 0129).
    fn type_name_of(&self, maker: FnId, args: &[InstanceArg]) -> String {
        let name = self.name_of(maker, args);
        if args.is_empty() {
            format!("{name}()")
        } else {
            name
        }
    }

    /// A `comptime` argument as ADR 0126 spells it: a type as it is shown, an
    /// integer in decimal, an enum value as the path of its variant.
    fn spell_arg(&self, arg: &InstanceArg) -> String {
        match arg {
            InstanceArg::Type(number) => self.type_of_value(*number).to_string(),
            InstanceArg::Int(value) => value.to_string(),
            InstanceArg::Bool(value) => value.to_string(),
            InstanceArg::Enum(id, variant) => self.enum_def(*id).variant_path(*variant as usize),
        }
    }

    /// Runs `f` with the `comptime` arguments `args` as the context of the
    /// types and values computed at compile time that are part of a generic
    /// function, and puts the context back (ADR 0126).
    pub fn with_args<T>(&mut self, args: Vec<InstanceArg>, f: impl FnOnce(&mut Self) -> T) -> T {
        let saved = std::mem::replace(&mut self.context, args);
        let result = f(self);
        self.context = saved;
        result
    }

    /// [`Queries::with_args`] for the arguments of instance `id`, whose code
    /// `f` checks or builds.
    pub fn in_instance<T>(&mut self, id: InstanceId, f: impl FnOnce(&mut Self) -> T) -> T {
        let args = self.instance_def(id).args.clone();
        self.with_args(args, f)
    }

    /// The `comptime` argument number `index` of the context.
    pub fn context_arg(&self, index: u32) -> Option<&InstanceArg> {
        self.context.get(index as usize)
    }

    /// The instance of the body `f`, a function or a body computed at
    /// compile time, in the context: its own, or with the context's
    /// arguments if it is part of a generic function. `None` outside one
    /// (ADR 0126).
    fn body_key(&mut self, f: FnId) -> Option<InstanceId> {
        let args = self.body_args(f)?;
        match args {
            None => Some(self.own_instance(f)),
            Some(args) => Some(self.intern_instance(Instance { fn_id: f, args })),
        }
    }

    /// [`Queries::body_key`] if the instance exists already.
    fn known_body_key(&self, f: FnId) -> Option<InstanceId> {
        match self.body_args(f)? {
            None => Some(self.own_instance(f)),
            Some(args) => {
                let instance = Instance { fn_id: f, args };
                self.fn_instance_ids.get(&instance).copied()
            }
        }
    }

    /// The arguments of the instance of the body `f` in the context, or
    /// `Some(None)` for a body that is no part of a generic function, which
    /// has the one instance it has, and `None` where there is no instance.
    ///
    /// A body that computes the type of a `comptime` parameter depends on
    /// the arguments before that parameter, as many as it is marked with, and
    /// is keyed by those: the context has them first, whether it is that of a
    /// call being checked, of an instance or of a function written in a made
    /// type (ADR 0136). Any other body has the context's arguments, which
    /// are all of its function's, or the first ones while a call is being
    /// checked.
    fn body_args(&self, f: FnId) -> Option<Option<Vec<InstanceArg>>> {
        let function = self.hir.fn_(f);
        let Some(generic) = function.generic_of else {
            return Some(None);
        };
        if let Some(count) = function.signature_args {
            return Some(Some(self.context.get(..count)?.to_vec()));
        }
        // A function of a made type whose maker has no parameters, and that
        // has none of its own, has instances without arguments (ADR 0130).
        let generic = self.hir.fn_(generic);
        if self.context.is_empty() && !generic.comptime_params.is_empty() {
            return None;
        }
        debug_assert!(
            generic.comptime_params.len() >= self.context.len(),
            "the context belongs to the generic function the body is part of"
        );
        Some(Some(self.context.clone()))
    }

    /// The instance of the generic function that code in instance `id`
    /// belongs to: `id` itself for a function, the instance of the function
    /// it is part of for a body computed at compile time. `None` for a body
    /// computed in a context of the first arguments only.
    fn generic_instance(&self, id: InstanceId) -> Option<InstanceId> {
        let instance = self.instance_def(id);
        match self.hir.fn_(instance.fn_id).generic_of {
            None => Some(id),
            Some(generic) => {
                let whole = Instance {
                    fn_id: generic,
                    args: instance.args.clone(),
                };
                self.fn_instance_ids.get(&whole).copied()
            }
        }
    }

    /// The node of the graph of calls whose code instance `id` is, or is part
    /// of: the instance of a generic function, or the signature that a body
    /// computing the type of a `comptime` parameter belongs to (ADR 0136);
    /// `None` for the code of a non-generic item, and for a signature that
    /// no call made, which nothing asks for.
    fn chain_node(&self, id: InstanceId) -> Option<Node> {
        let instance = self.instance_def(id);
        let function = self.hir.fn_(instance.fn_id);
        if function.signature_args.is_some() {
            let signature = Signature {
                fn_id: function.generic_of?,
                args: instance.args.clone(),
            };
            return (self.signature_ids.get(&signature)).map(|&id| Node::Signature(id));
        }
        self.generic_instance(id)
            .filter(|&whole| self.is_generic_instance(whole))
            .map(Node::Instance)
    }

    /// The symbol of the node of a chain, which is what diagnostics found
    /// there are tagged with and chains are found by (ADR 0126). That of a
    /// signature is its function's with its arguments and a suffix that no
    /// instance has.
    fn node_symbol(&self, node: Node) -> String {
        match node {
            Node::Instance(id) => self.instance_symbol(id),
            Node::Signature(id) => {
                let signature = &self.signatures[id.0 as usize];
                format!(
                    "{}#signature",
                    self.symbol_of(signature.fn_id, &signature.args)
                )
            }
        }
    }

    /// How the note of a level of a chain names the node: an instance as it
    /// is shown, a signature as its function, without arguments (ADR 0136).
    fn node_name(&self, node: Node) -> String {
        match node {
            Node::Instance(id) => self.instance_name(id),
            Node::Signature(id) => self
                .hir
                .fn_(self.signatures[id.0 as usize].fn_id)
                .path
                .clone(),
        }
    }

    /// The provisional depth of a node (`Queries::provisional`).
    fn node_provisional(&self, node: Node) -> u32 {
        match node {
            Node::Instance(id) => self.provisional[id],
            Node::Signature(id) => self.signature_provisional[id.0 as usize],
        }
    }

    /// The symbol of the node of the chain whose code instance `id` is, or
    /// is part of: what a diagnostic found there is tagged with (ADR 0126,
    /// 0136). `None` for the code of a non-generic item.
    pub fn generic_symbol(&self, id: InstanceId) -> Option<String> {
        self.chain_node(id).map(|node| self.node_symbol(node))
    }

    /// `symbol` if it is the symbol of an instance of a generic function: a
    /// symbol is never shared (ADR 0126). What the evaluator tags the
    /// diagnostics of a body by.
    pub fn generic_symbol_named(&self, symbol: &str) -> Option<String> {
        let found = (self.fn_instances.iter().enumerate()).any(|(index, instance)| {
            let id = InstanceId(index as u32);
            self.is_generic_instance(id)
                && self.hir.fn_(instance.fn_id).generic_of.is_none()
                && self.instance_symbol(id) == symbol
        });
        found.then(|| symbol.to_owned())
    }

    /// The instance of `callee` with the arguments `args`, made if it is new,
    /// by a call at `at` in the code of instance `caller` (ADR 0126). The
    /// call is an edge of the graph that depths and chains come from. `None`
    /// when the limit on instances is reached, which is reported.
    pub fn call_instance(
        &mut self,
        caller: InstanceId,
        callee: FnId,
        args: Vec<InstanceArg>,
        at: Span,
    ) -> Option<InstanceId> {
        let from = self.chain_node(caller);
        let instance = Instance {
            fn_id: callee,
            args,
        };
        let id = match self.fn_instance_ids.get(&instance) {
            Some(&id) => id,
            None => {
                if self.stopped {
                    return None;
                }
                if self.made >= MAX_INSTANCES {
                    self.report_too_many_instances();
                    return None;
                }
                let depth = from.map_or(0, |from| self.node_provisional(from)) + 1;
                let id = self.intern_instance(instance);
                self.provisional[id] = depth;
                self.held[id] = depth > MAX_INSTANCE_DEPTH;
                self.made += 1;
                *self.made_of.entry(callee).or_default() += 1;
                id
            }
        };
        self.edges.push(Edge {
            from,
            to: Node::Instance(id),
            at,
        });
        Some(id)
    }

    /// Runs `f`, which computes the type of the `comptime` parameter of
    /// `callee` that follows the arguments `args`, as the signature of
    /// `callee` with them (ADR 0136), for a call at `at` in the code of
    /// instance `caller`: the signature is made if it is new, the call is an
    /// edge to it, `args` are the context of `f`, and what `f` reports is
    /// found in the signature, as what an instance reports is found in it.
    /// Not limited as instances are: a signature is made by a call whose
    /// arguments were checked, and holds nothing that is compiled.
    ///
    /// `ty` is the span of the type as written. When the signature is new, the
    /// rules on where a type may be written are applied to that type, after
    /// `f` has computed it (ADR 0136). The result says whether they reported
    /// something, now or when the signature was made.
    pub fn in_signature<T>(
        &mut self,
        caller: InstanceId,
        callee: FnId,
        args: Vec<InstanceArg>,
        ty: Option<Span>,
        at: Span,
        f: impl FnOnce(&mut Self) -> T,
    ) -> (T, bool) {
        let from = self.chain_node(caller);
        let signature = Signature {
            fn_id: callee,
            args: args.clone(),
        };
        let (id, new) = match self.signature_ids.get(&signature) {
            Some(&id) => (id, false),
            None => {
                let depth = from.map_or(0, |from| self.node_provisional(from)) + 1;
                let id = SignatureId(self.signatures.len() as u32);
                self.signatures.push(signature.clone());
                self.signature_ids.insert(signature, id);
                self.signature_provisional.push(depth);
                self.signature_reported.push(false);
                (id, true)
            }
        };
        self.edges.push(Edge {
            from,
            to: Node::Signature(id),
            at,
        });
        let before = self.diags.len();
        // What computing the type asks for is what the signature needs, and
        // what asks for the signature needs it (ADR 0141).
        self.needs.need(Need::Signature(id));
        let result = self.computing(Need::Signature(id), |q| {
            q.with_args(args, |q| {
                let result = f(q);
                if let (true, Some(ty)) = (new, ty) {
                    let found = q.diags.len();
                    ty::report_signature_types(q, callee, ty);
                    q.signature_reported[id.0 as usize] = q.diags.len() > found;
                }
                result
            })
        });
        self.annotate_node(before, Node::Signature(id), callee);
        (result, self.signature_reported[id.0 as usize])
    }

    /// `ty::too-many-instances`, once: a program that makes more than
    /// `MAX_INSTANCES` instances. It names the generic function with the most
    /// (the first of them in the program, if several), and stops the making,
    /// the checking and the release of instances (ADR 0126).
    fn report_too_many_instances(&mut self) {
        self.stopped = true;
        let most = (self.made_of.iter())
            .max_by_key(|&(f, count)| (*count, std::cmp::Reverse(f.0)))
            .map(|(&f, &count)| (f, count));
        let named = most.map_or(String::new(), |(f, count)| {
            format!("; `{}` has the most, {count}", self.hir.fn_(f).path)
        });
        self.diags.push(
            Diagnostic::error(
                "ty::too-many-instances",
                format!("the program makes more than {MAX_INSTANCES} instances of generic functions{named}"),
            )
            .help("a generic function that calls itself with new arguments in two places makes a tree of instances whose size doubles with the depth, as `fn f(comptime N: u64) { f(N * 2); f(N * 2 + 1); }` does; the number of instances is limited so that compiling ends (ADR 0126)"),
        );
    }

    /// The shortest path to each instance of a generic function from a
    /// non-generic item, found breadth first from all the call edges known
    /// (ADR 0126). Among the edges into an instance from the level before,
    /// the path takes the one whose call site comes first, then the one whose
    /// source has the path that comes first, so that no tie depends on the
    /// order the edges were met in. `None` for an instance no edge reaches.
    fn shortest_paths(&self) -> PerNode<Option<Path>> {
        let mut paths = PerNode {
            instances: self.fn_instances.iter().map(|_| None).collect::<Vec<_>>(),
            signatures: self.signatures.iter().map(|_| None).collect::<Vec<_>>(),
        };
        let mut leaving = PerNode {
            instances: vec![Vec::new(); self.fn_instances.len()],
            signatures: vec![Vec::new(); self.signatures.len()],
        };
        let mut level: Vec<usize> = Vec::new();
        for (index, edge) in self.edges.iter().enumerate() {
            match edge.from {
                Some(from) => leaving[from].push(index),
                None => level.push(index),
            }
        }
        while !level.is_empty() {
            let mut best: HashMap<Node, usize> = HashMap::new();
            for &index in &level {
                let to = self.edges[index].to;
                if paths[to].is_some() {
                    continue;
                }
                let better = best
                    .get(&to)
                    .is_none_or(|&other| self.edge_precedes(&paths, index, other));
                if better {
                    best.insert(to, index);
                }
            }
            let mut reached = Vec::new();
            for (to, index) in best {
                let edge = self.edges[index];
                let mut sites = edge
                    .from
                    .and_then(|from| paths[from].as_ref())
                    .map_or_else(Vec::new, |path| path.sites.clone());
                sites.push(edge.at);
                paths[to] = Some(Path {
                    from: edge.from,
                    at: edge.at,
                    sites,
                });
                reached.push(to);
            }
            level = (reached.iter())
                .flat_map(|&to| leaving[to].iter().copied())
                .collect();
        }
        paths
    }

    /// Whether edge `a` is a better last edge of a shortest path than `b`,
    /// both into the same node from the same level.
    fn edge_precedes(&self, paths: &PerNode<Option<Path>>, a: usize, b: usize) -> bool {
        let (a, b) = (self.edges[a], self.edges[b]);
        let sites = |edge: Edge| -> &[Span] {
            (edge.from)
                .and_then(|from| paths[from].as_ref())
                .map_or(&[], |path| path.sites.as_slice())
        };
        (a.at.file, a.at.lo)
            .cmp(&(b.at.file, b.at.lo))
            .then_with(|| cmp_sites(sites(a), sites(b)))
            .is_lt()
    }

    /// Releases the held instances whose depth, from all the edges known, is
    /// within the limit: they are checked from now on. Their provisional depth
    /// becomes their depth, the length of a real path (ADR 0126).
    fn release_held(&mut self) -> Vec<InstanceId> {
        let paths = self.shortest_paths();
        let mut released = Vec::new();
        for (index, path) in paths.instances.iter().enumerate() {
            let id = InstanceId(index as u32);
            let Some(path) = path else { continue };
            if self.held[id] && path.sites.len() as u32 <= MAX_INSTANCE_DEPTH {
                self.held[id] = false;
                self.provisional[id] = path.sites.len() as u32;
                released.push(id);
            }
        }
        released
    }

    /// The instances still held that a call reaches and that no instance
    /// before them on their chain is: the ones that are reported as
    /// `ty::instantiation-depth` (ADR 0142). The chain of an instance is the
    /// path `paths` gives it, through instances and signatures; a signature
    /// is never reported and never ends the walk.
    fn first_held(&self, paths: &PerNode<Option<Path>>) -> HashSet<InstanceId> {
        let mut first = HashSet::new();
        for (index, path) in paths.instances.iter().enumerate() {
            let id = InstanceId(index as u32);
            if path.is_none() || !self.held[id] {
                continue;
            }
            let mut before = path.as_ref().and_then(|path| path.from);
            let mut held_before = false;
            while let Some(node) = before {
                if let Node::Instance(instance) = node
                    && self.held[instance]
                {
                    held_before = true;
                    break;
                }
                before = paths[node].as_ref().and_then(|path| path.from);
            }
            if !held_before {
                first.insert(id);
            }
        }
        first
    }

    /// What is left to do when nothing is left to check (ADR 0126, 0142): the
    /// instances still held, the first on each chain, are
    /// `ty::instantiation-depth`; those never
    /// checked, held or cut off by the limit, count as having failed; and the
    /// chains of the instances and signatures are given to the diagnostics,
    /// whose final pass adds them and orders the diagnostics of instances.
    fn conclude_instances(&mut self) {
        let paths = self.shortest_paths();
        let too_deep = self.first_held(&paths);
        for (index, path) in paths.instances.iter().enumerate() {
            let id = InstanceId(index as u32);
            let Some(path) = path else { continue };
            if !too_deep.contains(&id) {
                continue;
            }
            let name = self.instance_name(id);
            let mut diag = Diagnostic::error(
                "ty::instantiation-depth",
                format!("`{name}` is more than {MAX_INSTANCE_DEPTH} instances deep"),
            )
            .label(path.at, format!("this call makes `{name}`"))
            .help("instances may call others only to a fixed depth, which catches a function that instantiates itself with ever new arguments, as `fn f(comptime N: usize) { f(N + 1); }` does (ADR 0028, 0126)");
            if let Some(from) = path.from {
                diag = diag.in_instance(self.node_symbol(from));
            }
            self.diags.push(diag);
        }
        for index in 0..self.fn_instances.len() {
            let id = InstanceId(index as u32);
            if !self.is_generic_instance(id) {
                continue;
            }
            if let State::NotStarted = self.checked[id] {
                self.checked[id] = State::Done(false);
                self.bodies[id] = State::Done(None);
            }
        }
        // One note for each node of a chain, made once.
        let note = |node: Node, path: &Option<Path>| -> Option<Arc<str>> {
            let path = path.as_ref()?;
            Some(Arc::from(self.call_note(&self.node_name(node), path.at)))
        };
        let levels = PerNode {
            instances: (paths.instances.iter().enumerate())
                .map(|(index, path)| note(Node::Instance(InstanceId(index as u32)), path))
                .collect::<Vec<_>>(),
            signatures: (paths.signatures.iter().enumerate())
                .map(|(index, path)| note(Node::Signature(SignatureId(index as u32)), path))
                .collect::<Vec<_>>(),
        };
        let nodes = (0..self.fn_instances.len())
            .map(|index| Node::Instance(InstanceId(index as u32)))
            .chain(
                (0..self.signatures.len()).map(|index| Node::Signature(SignatureId(index as u32))),
            );
        let mut chains = Chains::default();
        for node in nodes {
            let Some(path) = &paths[node] else { continue };
            let mut notes = Vec::new();
            let mut at = Some(node);
            while let Some(level) = at {
                let Some(own) = &paths[level] else {
                    break;
                };
                notes.extend(levels[level].clone());
                at = own.from;
            }
            chains.insert(
                self.node_symbol(node),
                Chain::new(notes, path.sites.clone()),
            );
        }
        self.diags.set_chains(chains);
        self.conclude_nesting(&too_deep);
    }

    /// Whether an evaluation was refused for the nesting of evaluations, which
    /// is reported when nothing is left to check (ADR 0141): what a failed
    /// value that has no diagnostic yet may come from.
    pub fn nesting_refused(&self) -> bool {
        !self.needs.refusals().is_empty()
    }

    /// The instances that `conclude_instances` reports as too deep.
    fn instances_too_deep(&self) -> HashSet<InstanceId> {
        self.first_held(&self.shortest_paths())
    }

    /// The instance that `need` is computed in, or made by, if it is of a
    /// generic function: what tells whether an evaluation is in one that is
    /// reported as too deep.
    fn need_instance(&self, need: Need) -> Option<InstanceId> {
        let Need::Item(item) = need else {
            return None;
        };
        match item {
            Item::Check(id) | Item::Body(id) | Item::Comptime(id, _) | Item::Value(id) => {
                match self.chain_node(id)? {
                    Node::Instance(instance) => Some(instance),
                    Node::Signature(_) => None,
                }
            }
            Item::Members(made) => self.made_instance(made),
            Item::Copy(composite) => self
                .made_of(composite)
                .and_then(|made| self.made_instance(made)),
            Item::Layout(id) => self
                .made_index(id)
                .map(|index| self.made_structs[index].instance),
            Item::EnumLayout(id) | Item::Discriminant(id, _) => self
                .made_enum_index(id)
                .and_then(|index| self.made_instance(Made::Enum(index))),
            _ => None,
        }
    }

    /// `eval::nesting-depth` (ADR 0141, "The diagnostic"), for what was
    /// recorded so far that was not concluded yet; `too_deep` are the
    /// instances reported as `ty::instantiation-depth`, whose chains it leaves
    /// out.
    ///
    /// After a refusal, at the evaluations that were in progress; without one,
    /// at an evaluation whose height is over the limit, from the heights that
    /// the records give. Called when nothing is left to check, and again when
    /// every body is built, which may need values that checking did not.
    fn conclude_nesting(&mut self, too_deep: &HashSet<InstanceId>) {
        let refusals: Vec<Vec<u32>> = self.needs.refusals()[self.nesting_concluded..].to_vec();
        self.nesting_concluded += refusals.len();
        for chain in refusals {
            // The positions that occur more than once are those that a chain
            // that does not end repeats: the first of them is where it is
            // told, and the outermost evaluation if none repeats.
            let positions: Vec<(u32, Span)> = (chain.iter())
                .filter_map(|&node| self.needs.span(node).map(|span| (node, span)))
                .collect();
            let repeated = positions
                .iter()
                .filter(|(_, span)| positions.iter().filter(|(_, other)| other == span).count() > 1)
                .min_by_key(|(_, span)| (span.file, span.lo, span.hi));
            let Some(&(node, span)) = repeated.or(positions.first()) else {
                continue;
            };
            if self.nesting_reported.contains(&span) || self.is_left_out(node, too_deep) {
                continue;
            }
            self.nesting_reported.push(span);
            self.report_nesting(span);
        }
        // Heights are the verdict when nothing was refused: a chain that was
        // computed from its far end is as long as one computed from its head.
        if !self.needs.refusals().is_empty() || self.nesting_height_reported {
            return;
        }
        let heights = self.needs.heights();
        let over: Vec<u32> = (0..heights.len() as u32)
            .filter(|&node| {
                self.needs.nodes()[node as usize].is_evaluation()
                    && heights[node as usize] as usize > MAX_NESTING
                    && self.needs.span(node).is_some()
            })
            .collect();
        let Some(least) = over.iter().map(|&node| heights[node as usize]).min() else {
            return;
        };
        let candidate = over
            .into_iter()
            .filter(|&node| heights[node as usize] == least)
            .filter_map(|node| {
                let span = self.needs.span(node)?;
                let symbol = self
                    .need_instance(self.needs.nodes()[node as usize])
                    .map(|instance| self.instance_symbol(instance));
                Some(((span.file, span.lo, span.hi, symbol), node, span))
            })
            .min_by(|a, b| a.0.cmp(&b.0));
        let Some((_, node, span)) = candidate else {
            return;
        };
        if self.is_left_out(node, too_deep) {
            return;
        }
        self.nesting_height_reported = true;
        self.nesting_reported.push(span);
        self.report_nesting(span);
    }

    /// Whether the evaluation `node`, or what it needs, directly or not, is in
    /// an instance that is `ty::instantiation-depth`: the chain is reported
    /// with the name of its instance and its notes, which say more (ADR 0141).
    fn is_left_out(&self, node: u32, too_deep: &HashSet<InstanceId>) -> bool {
        self.needs.reaches(node, |need| {
            self.need_instance(need)
                .is_some_and(|instance| too_deep.contains(&instance))
        })
    }

    /// `eval::nesting-depth` at `at`. It names no instance and has no chain,
    /// since the evaluations it is about have no instance in common.
    fn report_nesting(&mut self, at: Span) {
        self.diags.push(
            Diagnostic::error(
                "eval::nesting-depth",
                format!("compile-time evaluations nested more than {MAX_NESTING} deep"),
            )
            .label(
                at,
                format!("this needs others, which need others, more than {MAX_NESTING} deep"),
            )
            .help("evaluating something at compile time may need other values, which need others, to a fixed height, so that compiling ends; a chain that never ends is the usual cause (ADR 0141)")
            .unchained(),
        );
    }

    /// The note for a level of a chain: ``in `max(bool)`, called at
    /// main.ers:12:18``.
    pub fn call_note(&self, name: &str, at: Span) -> String {
        let file = &self.hir.files[at.file.index()];
        let (line, column) = file.line_column(at.lo);
        format!("in `{name}`, called at {}:{line}:{column}", file.name)
    }

    /// Says that the diagnostics pushed since `before` that are located in
    /// the code of the generic function instance `id` is, or is part of, were
    /// found in that instance (ADR 0126). A diagnostic of another instance,
    /// already tagged, is left alone.
    ///
    /// Code that computes the type of a `comptime` parameter is part of its
    /// signature, which is found in it instead (ADR 0136).
    pub fn annotate(&mut self, before: usize, id: InstanceId) {
        if self.diags.len() == before {
            return;
        }
        let Some(node) = self.chain_node(id) else {
            return;
        };
        self.annotate_node(before, node, self.generic_function(id));
    }

    /// [`Queries::annotate`] for `node`, a node of the function `generic`.
    fn annotate_node(&mut self, before: usize, node: Node, generic: FnId) {
        if self.diags.len() == before {
            return;
        }
        let symbol = self.node_symbol(node);
        let span = self.hir.fn_(generic).span;
        self.diags.tag(before, span, &symbol);
    }

    /// The generic function that instance `id` is of, or is part of.
    pub fn generic_function(&self, id: InstanceId) -> FnId {
        let fn_id = self.instance_fn(id);
        self.hir.fn_(fn_id).generic_of.unwrap_or(fn_id)
    }

    /// Whether the panic function takes a parameter, through which the
    /// compiler's checks pass a `&core::PanicInfo` (ADR 0053); one of
    /// another type was reported.
    pub fn takes_panic_info(&self) -> bool {
        self.hir.fn_(self.hir.panic).param_count == 1
    }

    /// Checks every item, in source order, whether or not something else
    /// needed it.
    pub fn check_all(&mut self) {
        let hir = self.hir;
        // Every type computed at compile time first, so that what looks at a
        // type without computing anything finds each one computed
        // (`computed_type_if_known`; ADR 0125).
        for (id, f) in hir.fns() {
            if f.comptime == Some(Comptime::Type) && f.generic_of.is_none() {
                self.computed_type(id);
            }
        }
        ty::report_never_in_memory(self, ReportScope::Outside);
        ty::report_types_in_memory(self, ReportScope::Outside);
        ty::report_computed_uses(self);
        ty::report_unsized_types(self, ReportScope::Outside);
        ty::report_peripherals_by_value(self, ReportScope::Outside);
        ty::report_volatile_peripherals(self, ReportScope::Outside);
        ty::report_copy_fields(self);
        ty::report_linear_arrays(self, ReportScope::Outside);
        ty::report_reference_types(self, ReportScope::Outside);
        ty::report_linear_statics(self);
        for id in 0..self.struct_count() {
            self.struct_layout(StructId(id as u32));
        }
        for (id, def) in hir.enums.iter().enumerate() {
            if def.ty.payloads {
                self.enum_layout(EnumId(id as u32));
            }
        }
        self.report_too_large_applications(ReportScope::Outside);
        // A generic function is checked in its instances only (ADR 0028, 0126).
        for (id, f) in hir.fns() {
            if !f.has_instances() {
                self.typeck_fn(id);
            }
        }
        // Every constant and check is evaluated, used or not (ADR 0029).
        for id in 0..hir.consts.len() {
            self.const_value(ConstId(id as u32));
        }
        // So is every variant's value (ADR 0035).
        for id in 0..hir.enums.len() {
            self.enum_ok(EnumId(id as u32));
        }
        // So is every static (ADR 0030).
        for id in 0..hir.statics.len() {
            self.static_align(StaticId(id as u32));
            self.static_value(StaticId(id as u32));
        }
        // And every `#[align(N)]` of a function (ADR 0087).
        for id in 0..hir.fns.len() {
            self.fn_align(FnId(id as u32));
        }
        // And every `#[stack(N)]` (ADR 0122).
        for id in 0..hir.fns.len() {
            self.fn_stack(FnId(id as u32));
        }
        for &block in &hir.comptime_blocks {
            self.comptime_block(block);
        }
        // The value of a variant of a made enum, and the argument of the
        // `#[align(N)]` of a made struct, are computed with the type, when a
        // function makes it, whatever their type (ADR 0129).
        let mut made_values: HashSet<FnId> = HashSet::new();
        for made in &hir.made_types {
            match &made.kind {
                hir::MadeTypeKind::Enum { variants, .. } => {
                    for variant in variants {
                        if let VariantValue::Comptime(body) = variant.value {
                            made_values.insert(body);
                        }
                    }
                }
                hir::MadeTypeKind::Struct { align, .. } => {
                    if let Some((ArrayLen::Comptime(body), _)) = align {
                        made_values.insert(*body);
                    }
                }
            }
        }
        for (id, f) in hir.fns() {
            // A `usize`, the type of what is asked for: a length, a count.
            if f.comptime == Some(Comptime::Value)
                && f.generic_of.is_none()
                && f.ret == hir::Ty::Int(hir::IntTy::Usize)
                && !made_values.contains(&id)
            {
                self.array_len(ArrayLen::Comptime(id));
            }
        }
        self.check_memory_map();
        self.check_chip_interrupts();
        self.check_peripherals();
        self.check_bit_structs();
        for (id, f) in hir.fns() {
            if !f.has_instances() {
                self.check_comptime_exprs(self.own_instance(id));
            }
        }
        // Every instance made, and those that checking them makes in turn,
        // is checked and compiled as a function is, used or not (ADR 0126).
        // An instance whose provisional depth is over the limit is held. When
        // nothing is left to check, the depths computed from all the edges
        // release the held instances that are within the limit, which are
        // checked in turn; the rounds repeat until none is released. The types
        // that instances made have their members computed as well, those of
        // the instances not held (ADR 0129); computing them makes instances.
        // Holding only delays (ADR 0142): what asks for a type's members or
        // its copy condition gets them whether its instance is held or not.
        let mut next = 0;
        let mut next_made = 0;
        let mut released: Vec<InstanceId> = Vec::new();
        // The parts of a held instance (the bodies of its lengths, types and
        // `comptime` expressions) are not checked while it is held: they would
        // ask for the members of the types it makes, and so start the chains
        // that holding it stops again (ADR 0142). They are checked once, when
        // it is released.
        let mut parts_of_held: Vec<InstanceId> = Vec::new();
        loop {
            while !self.stopped {
                let id = match released.pop() {
                    Some(id) => id,
                    None if next < self.fn_instances.len() => {
                        next += 1;
                        InstanceId(next as u32 - 1)
                    }
                    None => {
                        if self.compute_pending_members(&mut next_made) {
                            continue;
                        }
                        break;
                    }
                };
                if !self.is_generic_instance(id) || self.held[id] {
                    continue;
                }
                if self.is_part_of_held(id) {
                    parts_of_held.push(id);
                } else {
                    #[cfg(test)]
                    self.loop_checks.push(id);
                    self.check_comptime_exprs(id);
                }
            }
            if self.stopped {
                break;
            }
            released = self.release_held();
            if released.is_empty() {
                break;
            }
            let (ready, waiting): (Vec<InstanceId>, Vec<InstanceId>) = parts_of_held
                .into_iter()
                .partition(|&part| !self.is_part_of_held(part));
            parts_of_held = waiting;
            // They are popped after the instances released with them.
            released.splice(0..0, ready);
            // A type whose instance was held when the cursor passed it is
            // met again.
            next_made = 0;
        }
        self.report_unused_unsafe();
        self.conclude_instances();
    }

    /// Whether `id` is a part of a held instance: the body of a length, a
    /// type or a `comptime` expression written in the code of a generic
    /// function, whose instance is held (ADR 0142). A part of a signature is
    /// never held back, and nor is any other instance.
    fn is_part_of_held(&self, id: InstanceId) -> bool {
        self.hir.fn_(self.instance_fn(id)).generic_of.is_some()
            && self
                .generic_instance(id)
                .is_some_and(|whole| whole != id && self.held[whole])
    }

    /// Computes the members of the first made type from number `*from` on
    /// that has none and whose instance is not held, and moves `*from` past
    /// it; `false` if there is none (ADR 0129: the loop over instances
    /// computes the members of every type its instances made, used or not).
    fn compute_pending_members(&mut self, from: &mut usize) -> bool {
        while *from < self.made_order.len() {
            let made = self.made_order[*from];
            *from += 1;
            if matches!(self.made_members(made), State::NotStarted)
                && !self
                    .made_instance(made)
                    .is_some_and(|instance| self.held[instance])
            {
                self.compute_members(made);
                return true;
            }
        }
        false
    }

    /// `ty::unused-unsafe` for the blocks of generic functions that no
    /// instance uses, now that every instance has been checked (ADR 0127). An
    /// instance that was never checked has unknown uses, and a block it would
    /// use would be reported on a guess: an instance held for good is
    /// reported as `ty::instantiation-depth`, and the blocks of its function
    /// are left out. When the limit was reached (`ty::too-many-instances`),
    /// instances were not made either, so no function's uses are known and
    /// nothing is said of any block.
    fn report_unused_unsafe(&mut self) {
        if self.stopped {
            return;
        }
        let unknown: HashSet<FnId> = (0..self.fn_instances.len())
            .map(|index| InstanceId(index as u32))
            .filter(|&id| {
                self.is_generic_instance(id) && matches!(self.checked[id], State::NotStarted)
            })
            .map(|id| self.generic_function(id))
            .collect();
        for diag in self.unsafe_blocks.unused(&unknown) {
            self.diags.push(diag);
        }
    }

    /// Checks instance `id` and evaluates the `comptime` expressions in it,
    /// whether or not something else needed them (ADR 0029).
    fn check_comptime_exprs(&mut self, id: InstanceId) {
        let hir = self.hir;
        let f = hir.fn_(self.instance_fn(id));
        let Some(body) = &f.body else {
            return;
        };
        if !self.typeck_instance(id) || self.in_instance(id, |q| q.needs_missing_layout(id)) {
            return;
        }
        let mut inner = Vec::new();
        body.walk(&mut |e| {
            if let ExprKind::Comptime(value) = &e.kind {
                inner.push(&**value);
            }
        });
        for value in inner {
            self.comptime_value(id, value);
        }
    }

    /// Type checks a function's own instance (`typeck_instance`).
    pub fn typeck_fn(&mut self, id: FnId) -> bool {
        self.typeck_instance(self.own_instance(id))
    }

    /// Type checks an instance, once; returns whether it had no errors.
    pub fn typeck_instance(&mut self, id: InstanceId) -> bool {
        self.needs.need(Need::Item(Item::Check(id)));
        if let State::Done(ok) = self.checked[id] {
            return ok;
        }
        self.in_instance(id, |q| q.check_instance(id))
    }

    /// `typeck_instance`, in the context of the instance's arguments.
    fn check_instance(&mut self, id: InstanceId) -> bool {
        let hir = self.hir;
        let f = hir.fn_(self.instance_fn(id));
        let what = self.describe_instance(id);
        if !self.start(Item::Check(id), f.name_span, what) {
            return false;
        }
        self.checked[id] = State::InProgress;
        let before = self.diags.len();
        let elsewhere = ty::check_fn(self, id, f);
        // An error found elsewhere, such as a length that failed to
        // evaluate, leaves `{error}` types here without a new diagnostic.
        let mut poisoned = [f.ret]
            .into_iter()
            .chain(f.locals.iter().map(|local| local.ty))
            .any(|ty| self.normalize(ty) == hir::Ty::Error);
        if let Some(body) = &f.body {
            body.walk(&mut |e| poisoned |= self.tables[id].expr_ty(e.id) == hir::Ty::Error);
        }
        let ok = self.diags.len() - before == elsewhere && !poisoned;
        self.annotate(before, id);
        self.finish(Item::Check(id));
        self.checked[id] = State::Done(ok);
        ok
    }

    /// How diagnostics name the body of instance `id`: `describe`, with the
    /// arguments of an instance of a generic function (ADR 0126).
    fn describe_instance(&self, id: InstanceId) -> String {
        let f = self.hir.fn_(self.instance_fn(id));
        match f.comptime {
            None if self.is_generic_instance(id) => {
                format!("the function `{}`", self.instance_name(id))
            }
            _ => describe(self, f),
        }
    }

    /// Marks `item` in progress, or reports a cycle if it already is.
    fn start(&mut self, item: Item, span: Span, what: String) -> bool {
        self.start_at(item, Some(span), what)
    }

    /// `start`, for an item that may have no span.
    fn start_at(&mut self, item: Item, span: Option<Span>, what: String) -> bool {
        self.begin(item, span, what) == Began::Started
    }

    /// Marks `item` in progress, unless it is refused for the nesting of
    /// evaluations (ADR 0141), or reports a cycle if it already is.
    ///
    /// An item that begins is the one that asks until it is `finish`ed, and
    /// what was being computed needs it, whether it begins, is refused or is
    /// in progress already. A refused item is not begun and nothing is
    /// remembered about it: whoever asked has a failed value.
    fn begin(&mut self, item: Item, span: Option<Span>, what: String) -> Began {
        self.needs.need(Need::Item(item));
        let Some(at) = self.in_progress.iter().position(|p| p.item == item) else {
            if self.needs.refuses(Need::Item(item), MAX_NESTING) {
                return Began::Refused;
            }
            self.in_progress.push(InProgress {
                item,
                span,
                what,
                cycle_reported: false,
            });
            self.needs.enter(Need::Item(item), span);
            return Began::Started;
        };
        // Peripheral types laid out inside each other, with no evaluation
        // between: containment through clusters (ADR 0064).
        let peripherals: Option<Vec<PeripheralTypeId>> = self.in_progress[at..]
            .iter()
            .map(|p| match p.item {
                Item::PeripheralLayout(id) => Some(id),
                _ => None,
            })
            .collect();
        if let Some(types) = peripherals {
            self.report_peripheral_cycle(&types);
            return Began::Cycle;
        }
        // Structs and enums with payloads laid out inside each other, with
        // no evaluation between: containment by value (ADR 0021, 0039).
        let types: Option<Vec<Composite>> = self.in_progress[at..]
            .iter()
            .map(|p| match p.item {
                Item::Layout(id) => Some(Composite::Struct(id)),
                Item::EnumLayout(id) => Some(Composite::Enum(id)),
                _ => None,
            })
            .collect();
        if let Some(types) = types {
            self.report_containment_cycle(&types);
            return Began::Cycle;
        }
        // Conditions of `#[copy]` that need each other (ADR 0131).
        if self.in_progress[at..]
            .iter()
            .any(|p| matches!(p.item, Item::Copy(_)))
        {
            self.report_copy_cycle(at);
            return Began::Cycle;
        }
        // Asked for again within the cycle reported already.
        if std::mem::replace(&mut self.in_progress[at].cycle_reported, true) {
            return Began::Cycle;
        }
        let first_what = &self.in_progress[at].what;
        let mut diag = Diagnostic::error(
            "ty::cycle",
            format!("{first_what} depends on its own value"),
        );
        // Checking a body and computing its value share a span. An item
        // without one, an `Option(T)` or `Result(T, E)`, gets no label: it
        // shows only where the message or a later label names it, and not
        // at all in `const N: usize = size_of(Option(S));` with `S`
        // holding `[u8; N]`.
        let mut seen: Vec<Span> = Vec::new();
        for (i, InProgress { span, what, .. }) in self.in_progress[at..].iter().enumerate() {
            let Some(span) = *span else {
                continue;
            };
            if seen.contains(&span) {
                continue;
            }
            seen.push(span);
            diag = if seen.len() == 1 && i == 0 {
                diag.label(span, "needed while computing itself")
            } else {
                diag.label(span, format!("through {what}"))
            };
        }
        self.diags
            .push(diag.help("break the cycle: a value cannot depend on itself (ADR 0028)"));
        Began::Cycle
    }

    /// `ty::cycle` for a cycle of items that holds conditions of `#[copy]`,
    /// the item `at` of `in_progress` asked again (ADR 0131). It names the
    /// conditions only, starting at the one that comes first in the order the
    /// compiler numbers files and offsets, and between instances of one made
    /// type that share a position, at the one whose symbol comes first, so that
    /// which body asked first changes nothing; what lies between them (a
    /// constant, a function) is no part of it.
    fn report_copy_cycle(&mut self, at: usize) {
        if std::mem::replace(&mut self.in_progress[at].cycle_reported, true) {
            return;
        }
        let mut conditions: Vec<(Composite, Span, String)> = Vec::new();
        for progress in &self.in_progress[at..] {
            if let (Item::Copy(composite), Some(span)) = (progress.item, progress.span) {
                // The condition of `Option` or `Result` is written in `core`:
                // no label points there, and the note does not name it
                // (ADR 0139). A cycle always holds one of the program, since
                // type arguments alone are finite.
                let of_core = matches!(composite, Composite::Enum(id)
                    if self.builtin_enum(id).is_some());
                if !of_core {
                    conditions.push((composite, span, progress.what.clone()));
                }
            }
        }
        if conditions.is_empty() {
            debug_assert!(false, "a cycle of conditions holds one of the program");
            return;
        }
        let symbol = |q: &Self, composite: Composite| {
            (q.made_of(composite).and_then(|made| q.made_instance(made)))
                .map(|instance| q.instance_symbol(instance))
        };
        let first = (0..conditions.len())
            .min_by_key(|&index| {
                let (composite, span, _) = &conditions[index];
                (span.file, span.lo, symbol(self, *composite))
            })
            .unwrap_or(0);
        conditions.rotate_left(first);
        let mut diag = Diagnostic::error(
            "ty::cycle",
            format!("{} depends on its own value", conditions[0].2),
        );
        let mut seen: Vec<Span> = Vec::new();
        for (index, (_, span, what)) in conditions.iter().enumerate() {
            if seen.contains(span) {
                continue;
            }
            seen.push(*span);
            diag = if index == 0 {
                diag.label(*span, "needed while computing itself")
            } else {
                diag.label(*span, format!("through {what}"))
            };
        }
        if conditions.len() > 1 {
            let names: Vec<&str> = conditions
                .iter()
                .map(|(_, _, what)| what.as_str())
                .collect();
            diag = diag.note(format!(
                "the cycle is {}, and again {}",
                names.join(", then "),
                names[0]
            ));
        }
        if let Some(symbol) = symbol(self, conditions[0].0) {
            diag = diag.in_instance(symbol);
        }
        self.diags
            .push(diag.help("break the cycle: a value cannot depend on itself (ADR 0028)"));
    }

    fn finish(&mut self, item: Item) {
        self.leave_in_progress(item);
        self.needs.leave(Need::Item(item));
    }

    /// `finish` for the cycles alone: `item` is no longer in progress, but the
    /// computation that it began goes on asking for what it needs, until its
    /// `Need` is left.
    fn leave_in_progress(&mut self, item: Item) {
        let done = self.in_progress.pop().expect("started");
        debug_assert_eq!(done.item, item);
    }

    /// Runs `f`, which computes `need`, a result that the queries remember
    /// without an item of its own: what it asks for is what it needs. A
    /// result that is already there is recorded by the caller before it
    /// returns (ADR 0141).
    fn computing<T>(&mut self, need: Need, f: impl FnOnce(&mut Self) -> T) -> T {
        self.needs.enter(need, None);
        let result = f(self);
        self.needs.leave(need);
        result
    }

    /// The value of a constant (ADR 0029), computed once.
    pub fn const_value(&mut self, id: ConstId) -> Option<ConstValue> {
        self.needs.need(Need::Item(Item::Const(id)));
        match &self.consts[id.0 as usize] {
            State::Done(value) => return value.clone(),
            State::InProgress | State::NotStarted => {}
        }
        let hir = self.hir;
        let def = hir.const_(id);
        let what = format!("the constant `{}`", def.path);
        if !self.start(Item::Const(id), def.name_span, what.clone()) {
            return None;
        }
        self.consts[id.0 as usize] = State::InProgress;
        let value = self.mir_body(def.init).and_then(|body| {
            let origin = Origin {
                what,
                span: def.name_span,
            };
            eval::evaluate(self, body, origin)
        });
        self.finish(Item::Const(id));
        self.consts[id.0 as usize] = State::Done(value.clone());
        value
    }

    /// The value of a variant (ADR 0035), computed once, as the bits of the
    /// enum's integer type.
    pub fn discriminant(&mut self, id: EnumId, index: u32) -> Option<u64> {
        // The variants of an enum that a function made are there once its
        // members are computed (ADR 0129).
        if !self.enum_members(id) {
            return None;
        }
        let def = self.enum_def(id);
        let variant = &def.variants[index as usize];
        let body = match variant.value {
            VariantValue::Known(value) => return Some(value),
            VariantValue::Comptime(body) => body,
        };
        let slot = (id.0 as usize, index as usize);
        self.needs.need(Need::Item(Item::Discriminant(id, index)));
        if let State::Done(value) = self.discriminants[slot.0][slot.1] {
            return value;
        }
        let span = variant
            .span
            .expect("a variant computed at compile time is declared");
        let what = variant_name(def, index);
        if !self.start(Item::Discriminant(id, index), span, what.clone()) {
            return None;
        }
        self.discriminants[slot.0][slot.1] = State::InProgress;
        // The body of a variant of a made enum is part of the function that
        // makes it, in the instance that made the type (ADR 0129).
        let body = match self.made_enum_index(id) {
            None => self.mir_body(body),
            Some(made) => {
                let args = match self.made_enums[made].maker {
                    EnumMaker::Instance(instance) => self.instance_def(instance).args.clone(),
                    EnumMaker::Core(..) => Vec::new(),
                };
                self.with_args(args, |q| {
                    let key = q.body_key(body)?;
                    q.mir_instance(key)
                })
            }
        };
        let value = body.and_then(|body| {
            let origin = Origin { what, span };
            eval::evaluate(self, body, origin)
        });
        self.finish(Item::Discriminant(id, index));
        let value = value.map(|value| value.int(def.ty.int.bytes() as usize));
        self.discriminants[slot.0][slot.1] = State::Done(value);
        // The MIR type of the enum stores the value once it is known
        // (ADR 0104); it may not exist yet, and then takes it when it does.
        if let (Some(value), Some(e)) = (value, self.mir_enums[id.0 as usize]) {
            e.def().set_value(index, value);
        }
        value
    }

    /// The value of a variant if it is known without evaluating anything: a
    /// literal or implicit one, or one already computed.
    fn known_discriminant(&self, id: EnumId, index: u32) -> Option<u64> {
        let variant = self.enum_def(id).variants.get(index as usize)?;
        match variant.value {
            VariantValue::Known(value) => Some(value),
            VariantValue::Comptime(_) => {
                match self.discriminants.get(id.0 as usize)?.get(index as usize)? {
                    State::Done(value) => *value,
                    State::InProgress | State::NotStarted => None,
                }
            }
        }
    }

    /// Computes the value of every variant of an enum, once, and reports
    /// two variants with one value (ADR 0035). Returns whether every value
    /// was computed and none repeats: an enum with a value that failed or
    /// repeats was reported, and uses of it report nothing more.
    pub fn enum_ok(&mut self, id: EnumId) -> bool {
        let def = self.enum_def(id);
        // Its values are known, and differ (ADR 0045).
        if def.of_core() {
            return true;
        }
        self.needs.need(Need::EnumOk(id));
        if let Some(ok) = self.enums_ok[id.0 as usize] {
            return ok;
        }
        self.computing(Need::EnumOk(id), |q| q.compute_enum_ok(id))
    }

    /// `enum_ok` of an enum that has not been computed.
    fn compute_enum_ok(&mut self, id: EnumId) -> bool {
        let def = self.enum_def(id);
        // A made enum's variants are there once its members are computed; if
        // they cannot be, nothing is said here (ADR 0129).
        if !self.enum_members(id) {
            return false;
        }
        let mut ok = true;
        let mut seen: Vec<(u64, usize)> = Vec::new();
        for (index, variant) in def.variants.iter().enumerate() {
            let Some(value) = self.discriminant(id, index as u32) else {
                ok = false;
                continue;
            };
            match seen.iter().find(|(seen, _)| *seen == value) {
                Some(&(_, first)) => {
                    ok = false;
                    let first = &def.variants[first];
                    let shown = def.ty.int.display_bits(value);
                    let declared = "a declared enum's variants have spans";
                    self.diags.push(
                        Diagnostic::error(
                            "ty::duplicate-discriminant",
                            format!(
                                "`{0}::{1}` has the same value as `{0}::{2}`",
                                def.name, variant.name, first.name
                            ),
                        )
                        .label(variant.span.expect(declared), format!("is {shown}"))
                        .label(first.span.expect(declared), format!("is {shown} too"))
                        .help("each variant names a value of its own, so that a `match` can tell them apart (ADR 0035)"),
                    );
                }
                None => seen.push((value, index)),
            }
        }
        self.enums_ok[id.0 as usize] = Some(ok);
        ok
    }

    /// Whether a variant has a value (ADR 0138): none of its payload types,
    /// normalized, is `!` itself. One whose payload has a value of type `!`
    /// has none, since no expression of that type finishes. Type checking
    /// and MIR building ask this one question.
    pub fn variant_has_value(&mut self, id: EnumId, index: u32) -> bool {
        let def = self.enum_def(id);
        def.variants[index as usize].payload.iter().all(|value| {
            // Only a type computed at compile time may normalize to `!`.
            match value.ty {
                hir::Ty::Computed(_) => self.normalize(value.ty) != hir::Ty::Never,
                ty => ty != hir::Ty::Never,
            }
        })
    }

    /// The initial value of a static (ADR 0030), computed once. An `extern
    /// static` has none, and evaluation never asks for it: it refuses to
    /// read one first.
    pub fn static_value(&mut self, id: StaticId) -> Option<ConstValue> {
        let hir = self.hir;
        if hir.static_(id).init.is_some() {
            self.needs.need(Need::Item(Item::Static(id)));
        }
        match &self.statics[id.0 as usize] {
            State::Done(value) => return value.clone(),
            State::InProgress | State::NotStarted => {}
        }
        let hir = self.hir;
        let def = hir.static_(id);
        let init = def.init?;
        let what = format!("the static `{}`", def.path);
        if !self.start(Item::Static(id), def.name_span, what.clone()) {
            return None;
        }
        self.statics[id.0 as usize] = State::InProgress;
        let value = self.mir_body(init).and_then(|body| {
            let origin = Origin {
                what,
                span: def.name_span,
            };
            eval::evaluate(self, body, origin)
        });
        self.finish(Item::Static(id));
        self.statics[id.0 as usize] = State::Done(value.clone());
        value
    }

    /// The alignment of a static: its type's, raised by `#[align(N)]`,
    /// which does not change its size (ADR 0030). `None` if its type has no
    /// layout, reported once. An `#[align(N)]` in error, reported once,
    /// leaves its type's alignment: it is part of no type, so nothing else
    /// is affected (ADR 0048).
    pub fn static_align(&mut self, id: StaticId) -> Option<u64> {
        self.needs.need(Need::StaticAlign(id));
        if let Some(align) = self.static_aligns[id.0 as usize] {
            return align;
        }
        self.computing(Need::StaticAlign(id), |q| q.compute_static_align(id))
    }

    /// `static_align` of a static whose alignment has not been computed.
    fn compute_static_align(&mut self, id: StaticId) -> Option<u64> {
        let hir = self.hir;
        let def = hir.static_(id);
        let ty = self.normalize(def.ty);
        let align = match self.layout_of(ty) {
            None if ty == hir::Ty::Error => None,
            None => {
                self.diags.push(
                    Diagnostic::error("ty::too-large", format!("`{ty}` is too large"))
                        .label(def.ty_span, "does not fit in the address space")
                        .help(format!(
                            "objects are limited to {MAX_SIZE} bytes on this target"
                        )),
                );
                None
            }
            Some(layout) => Some(match def.align {
                Some((len, span)) => self
                    .array_len(len)
                    .and_then(|wanted| {
                        self.checked_align(wanted, span, layout.align, &format!("`{ty}`"))
                    })
                    .unwrap_or(layout.align),
                None => layout.align,
            }),
        };
        self.static_aligns[id.0 as usize] = Some(align);
        align
    }

    /// The alignment a function asks for with `#[align(N)]` (ADR 0087), or
    /// `None` if it has none, or if it is invalid, reported once. A function
    /// has no natural alignment in the language, so the rule of ADR 0022
    /// asks nothing more than a power of two up to `MAX_ALIGN`.
    pub fn fn_align(&mut self, id: FnId) -> Option<u64> {
        // Without the attribute there is nothing to compute, and no result.
        let (len, span) = self.hir.fn_(id).align?;
        self.needs.need(Need::FnAlign(id));
        if let Some(align) = self.fn_aligns[id.0 as usize] {
            return align;
        }
        self.computing(Need::FnAlign(id), |q| {
            let align = q
                .array_len(len)
                .and_then(|wanted| q.checked_align(wanted, span, 1, "a function"));
            q.fn_aligns[id.0 as usize] = Some(align);
            align
        })
    }

    /// The bytes a function declares with `#[stack(N)]` (ADR 0122), or `None`
    /// if it has none or the computation failed (reported once, by
    /// `array_len`). Any value is valid.
    pub fn fn_stack(&mut self, id: FnId) -> Option<u64> {
        let (len, _) = self.hir.fn_(id).stack?;
        self.array_len(len)
    }

    /// `#[align(N)]` with `N` computed as `wanted`, for something whose
    /// natural alignment is `natural` (ADR 0022, 0030): `N` if it is a
    /// power of two, at most `MAX_ALIGN` and not below `natural`, else
    /// `None`, reported.
    fn checked_align(
        &mut self,
        wanted: u64,
        span: Span,
        natural: u64,
        subject: &str,
    ) -> Option<u64> {
        let problem = if !wanted.is_power_of_two() {
            "an alignment is a power of two".to_owned()
        } else if wanted > MAX_ALIGN {
            format!("alignments go up to {MAX_ALIGN}")
        } else if wanted < natural {
            format!("{subject} already needs alignment {natural}; `#[align]` only raises it")
        } else {
            return Some(wanted);
        };
        self.diags.push(
            Diagnostic::error("ty::invalid-align", format!("invalid alignment {wanted}"))
                .label(span, problem)
                .help(
                    "`#[align(N)]` takes a power of two not below the natural alignment (ADR 0022)",
                ),
        );
        None
    }

    /// Runs a `comptime { ... }` item.
    fn comptime_block(&mut self, id: FnId) {
        let f = self.hir.fn_(id);
        let span = f.name_span;
        let what = "this `comptime` block".to_owned();
        // Nothing asks for a block, so it is never in progress already: it
        // is an item for what it needs (ADR 0141).
        if !self.start(Item::Block(id), span, what.clone()) {
            return;
        }
        if let Some(body) = self.mir_body(id) {
            let origin = Origin { what, span };
            eval::evaluate(self, body, origin);
        }
        self.finish(Item::Block(id));
    }

    /// The value of `comptime expr` (ADR 0029), where `expr` is part of
    /// instance `instance`, which has a value of its own for it.
    pub fn comptime_value(&mut self, instance: InstanceId, expr: &hir::Expr) -> Option<ConstValue> {
        self.needs
            .need(Need::Item(Item::Comptime(instance, expr.id)));
        if let Some(State::Done(value)) = self.comptime.get(&(instance, expr.id)) {
            return value.clone();
        }
        let what = "this `comptime` expression".to_owned();
        if !self.start(Item::Comptime(instance, expr.id), expr.span, what.clone()) {
            return None;
        }
        self.comptime.insert((instance, expr.id), State::InProgress);
        let before = self.diags.len();
        // A body the analyses reject is not evaluated (ADR 0099).
        let body = self.in_instance(instance, |q| {
            mir::build_expr_body(q, instance, expr)
                .filter(|body| analysis::check_body(body, &mut q.diags))
        });
        let value = body.and_then(|body| {
            let origin = Origin {
                what,
                span: expr.span,
            };
            eval::evaluate(self, Rc::new(body), origin)
        });
        self.annotate(before, instance);
        self.finish(Item::Comptime(instance, expr.id));
        self.comptime
            .insert((instance, expr.id), State::Done(value.clone()));
        value
    }

    /// The value of the argument `expr` of a `comptime` parameter of type
    /// `declared` in instance `instance` (ADR 0126), evaluated where the call
    /// is written; `None` if it failed, which was reported, if it was refused
    /// for the nesting of evaluations (ADR 0141), reported when nothing is left
    /// to check, so that no instance is made, or if the type it gave could not
    /// have its members, which only the nesting of evaluations refuses
    /// (`force_members_in`).
    pub fn comptime_argument(
        &mut self,
        instance: InstanceId,
        expr: &hir::Expr,
        declared: hir::Ty,
    ) -> Option<InstanceArg> {
        // The body of the argument maps every local of the code around it,
        // which a type that failed (reported) cannot be.
        let locals: Vec<hir::Ty> = (self.hir.fn_(self.instance_fn(instance)).locals.iter())
            .map(|local| local.ty)
            .collect();
        let mut seen = Vec::new();
        let failed = self.in_instance(instance, |q| {
            (locals.into_iter()).any(|ty| q.lacks_layout(ty, &mut seen, PeripheralFailures::All))
        });
        if failed {
            return None;
        }
        let value = self.comptime_value(instance, expr)?;
        match declared {
            hir::Ty::Type => {
                let number = value.int(TYPE_BYTES);
                if !self.force_members_in(self.type_of_value(number)) {
                    return None;
                }
                Some(InstanceArg::Type(number))
            }
            hir::Ty::Bool => Some(InstanceArg::Bool(*value.bytes.first()? != 0)),
            hir::Ty::Int(int) => {
                let bits = value.int(int.bytes() as usize);
                let value = if int.is_signed() {
                    let shift = 64 - int.bits();
                    i128::from(((bits << shift) as i64) >> shift)
                } else {
                    i128::from(bits)
                };
                Some(InstanceArg::Int(value))
            }
            hir::Ty::Enum(e) if !e.payloads => {
                let bits = value.int(e.int.bytes() as usize);
                let variants = self.enum_def(e.id).variants.len();
                (0..variants)
                    .find(|&index| self.discriminant(e.id, index as u32) == Some(bits))
                    .map(|index| InstanceArg::Enum(e.id, index as u32))
            }
            _ => None,
        }
    }

    /// The value of an array length, repeat count, `#[align]` or `#[stack]`
    /// argument, or `None` if it failed (reported).
    pub fn array_len(&mut self, len: ArrayLen) -> Option<u64> {
        self.comptime_int(len, target::POINTER_BYTES)
    }

    /// The value of `len`, an integer of `bytes` bytes computed at compile
    /// time, or `None` if it failed (reported).
    fn comptime_int(&mut self, len: ArrayLen, bytes: u64) -> Option<u64> {
        let id = match len {
            ArrayLen::Known(len) => return Some(len),
            ArrayLen::Comptime(id) => id,
        };
        // A length that is a `usize` parameter is its argument.
        if bytes == target::POINTER_BYTES
            && let Some(value) = self.length_parameter(id)
        {
            return Some(value);
        }
        // Outside the instance of a generic function a length that is part of
        // one has no value; nothing asks for it.
        let key = self.body_key(id)?;
        self.needs.need(Need::Item(Item::Value(key)));
        if let Some(value) = self.values.get(&key) {
            return *value;
        }
        let f = self.hir.fn_(id);
        let span = f.span;
        let what = describe(self, f);
        if !self.start(Item::Value(key), span, what.clone()) {
            return None;
        }
        let value = self.mir_instance(key).and_then(|body| {
            let origin = Origin { what, span };
            eval::evaluate(self, body, origin)
        });
        self.finish(Item::Value(key));
        let value = value.map(|value| value.int(bytes as usize));
        self.values.insert(key, value);
        value
    }

    /// The parameter that the body `id` reads and nothing else, if it is
    /// part of a generic function: a type or a length that is a `comptime`
    /// parameter, the common case, needs no body of its own (ADR 0126).
    fn parameter_body(&self, id: FnId) -> Option<(hir::Ty, &InstanceArg)> {
        let (generic, index) = self.parameter_index(id)?;
        let declared = generic
            .local(*generic.comptime_params.get(index as usize)?)
            .ty;
        Some((declared, self.context_arg(index)?))
    }

    /// The generic function that the body `id` is part of, and the number of
    /// its `comptime` parameter, if the body is no more than that parameter.
    fn parameter_index(&self, id: FnId) -> Option<(&'h hir::Fn, u32)> {
        let f = self.hir.fn_(id);
        let body = f.body.as_ref()?;
        if !body.stmts.is_empty() {
            return None;
        }
        let ExprKind::ComptimeParam(index) = body.tail.as_deref()?.kind else {
            return None;
        };
        Some((self.hir.fn_(f.generic_of?), index))
    }

    /// The value of the length `id` if it is a `usize` parameter.
    fn length_parameter(&self, id: FnId) -> Option<u64> {
        match self.parameter_body(id)? {
            (hir::Ty::Int(hir::IntTy::Usize), InstanceArg::Int(value)) => {
                u64::try_from(*value).ok()
            }
            _ => None,
        }
    }

    /// The type that the body `id` computes if it is a parameter of type
    /// `type`.
    fn type_parameter(&self, id: FnId) -> Option<hir::Ty> {
        match self.parameter_body(id)? {
            (hir::Ty::Type, InstanceArg::Type(number)) => Some(self.type_of_value(*number)),
            _ => None,
        }
    }

    /// `ty` with every array length known, and every `Option(T)` and
    /// `Result(T, E)` the enum it is for its arguments, or `{error}` if a
    /// length failed (reported).
    pub fn normalize(&mut self, ty: hir::Ty) -> hir::Ty {
        if ty.is_normal() {
            return ty;
        }
        // `type` is no type of memory: a part computed to be `type` is a
        // mistake reported where it is written (ADR 0125), and the type
        // holding it is `{error}`.
        match ty {
            hir::Ty::Array(elem, len) => {
                let elem = self.normalize(*elem);
                match (self.array_len(len), elem) {
                    (_, hir::Ty::Error | hir::Ty::Type) | (None, _) => hir::Ty::Error,
                    (Some(len), elem) => hir::Ty::array(elem, len),
                }
            }
            hir::Ty::Ptr(ptr) => match self.normalize(*ptr.pointee) {
                hir::Ty::Error | hir::Ty::Type => hir::Ty::Error,
                pointee => hir::Ty::ptr(ptr.mutable, ptr.volatile, pointee),
            },
            hir::Ty::Ref(r) => match self.normalize(*r.referent) {
                hir::Ty::Error | hir::Ty::Type => hir::Ty::Error,
                referent => hir::Ty::reference(r.mutable, r.volatile, referent),
            },
            hir::Ty::Slice(elem) => match self.normalize(*elem) {
                hir::Ty::Error | hir::Ty::Type => hir::Ty::Error,
                elem => hir::Ty::slice(elem),
            },
            hir::Ty::Applied(applied) => {
                let args: Vec<hir::Ty> = applied
                    .args
                    .iter()
                    .map(|&arg| self.normalize(arg))
                    .collect();
                if args.contains(&hir::Ty::Error) || args.contains(&hir::Ty::Type) {
                    return hir::Ty::Error;
                }
                self.core_enum(applied.builtin, args)
            }
            hir::Ty::Computed(id) => self.computed_type(id),
            ty => ty,
        }
    }

    /// The type that the body `id` computes, of type `type`, normalized, or
    /// `{error}` if it failed (reported) (ADR 0125).
    pub fn computed_type(&mut self, id: FnId) -> hir::Ty {
        let ty = self.computed_type_raw(id);
        self.fits_position(id, ty)
    }

    /// `ty`, the value of the type computed by `id`, as its position takes
    /// it: `{error}` where it may not be `type`, `!` or `[T]`, which was
    /// reported where the type is written (`ty::report_computed_uses`), as
    /// these are when written out (ADR 0031, 0034, 0125).
    fn fits_position(&self, id: FnId, ty: hir::Ty) -> hir::Ty {
        use hir::{NeverPosition as N, UnsizedPosition as P};
        let found = self.computed_positions.get(&id);
        match (ty, found.map(|found| found.position)) {
            // A constant is a value, not memory (ADR 0029).
            (hir::Ty::Type, Some(P::Memory(position))) if position != N::Const => hir::Ty::Error,
            // A payload type may be `!`, written as a type argument too
            // (ADR 0138).
            (hir::Ty::Never, Some(P::Memory(position))) if !position.is_payload_type() => {
                hir::Ty::Error
            }
            // Behind a pointer or a reference it is a slice's pointee.
            (hir::Ty::Slice(_), Some(P::Memory(N::Pointee | N::Referent))) => ty,
            (hir::Ty::Slice(_), Some(_)) => hir::Ty::Error,
            // A reference where none may be (ADR 0105, 0132).
            (hir::Ty::Ref(_), _) if found.is_some_and(|found| found.reference.is_some()) => {
                hir::Ty::Error
            }
            _ => ty,
        }
    }

    /// The type that the body `id` computes, whatever its position allows.
    pub fn computed_type_raw(&mut self, id: FnId) -> hir::Ty {
        if let Some(ty) = self.type_parameter(id) {
            if !self.force_members_in(ty) {
                return hir::Ty::Error;
            }
            return ty;
        }
        // `Self` in the members of a made type is that type, which exists
        // when its members are looked at (ADR 0129): found, not evaluated.
        if let Some(made) = self.hir.fn_(id).made_self() {
            return self.self_type(made).unwrap_or(hir::Ty::Error);
        }
        let Some(key) = self.body_key(id) else {
            return hir::Ty::Error;
        };
        self.needs.need(Need::Item(Item::Value(key)));
        if let Some(&ty) = self.computed_types.get(&key) {
            // The members of the made types in it, which were forced when it
            // was computed, are needed by whatever asks for it now as well
            // (ADR 0141).
            self.note_members_in(ty);
            return ty;
        }
        let f = self.hir.fn_(id);
        let span = f.span;
        let what = describe(self, f);
        if !self.start(Item::Value(key), span, what.clone()) {
            return hir::Ty::Error;
        }
        let value = self.mir_instance(key).and_then(|body| {
            let origin = Origin { what, span };
            eval::evaluate(self, body, origin)
        });
        self.finish(Item::Value(key));
        let ty = match value {
            Some(value) => self.type_of_value(value.int(TYPE_BYTES)),
            None => hir::Ty::Error,
        };
        // The members of the made types in it, now that it is out of the
        // evaluation that may have made them (ADR 0129). One that cannot be
        // had makes the type a failed value, kept as it is: a type is never
        // handed on with a made struct that has no members.
        self.computed_types.insert(key, ty);
        if self.force_members_in(ty) {
            return ty;
        }
        self.computed_types.insert(key, hir::Ty::Error);
        hir::Ty::Error
    }

    /// The type that the body `id` computes, if it was computed already:
    /// for the checks that read types without computing any (`is_copy`,
    /// `is_linear`). `check_all` computes every one before it checks
    /// anything; those of a generic function are computed by its instances.
    pub fn computed_type_if_known(&self, id: FnId) -> Option<hir::Ty> {
        let ty = match self.type_parameter(id) {
            Some(ty) => ty,
            None => {
                let key = self.known_body_key(id)?;
                self.computed_types.get(&key).copied()?
            }
        };
        Some(self.fits_position(id, ty))
    }

    /// The number that a value of type `type` holds for `ty`, normalized
    /// first: two types that are the same type have one number (ADR 0125).
    /// `depth` is the type's depth (ADR 0128): 0 for a leaf, which is what
    /// the callers that write a type name pass; `make_type` passes the depth
    /// it computed. `size` is its size (ADR 0133): 1 for a leaf, likewise.
    /// Two ways to one type give one depth and one size, so a type that is
    /// numbered already keeps its own.
    pub fn type_value(&mut self, ty: hir::Ty, depth: u32, size: u32) -> u64 {
        let ty = self.normalize(ty);
        match self.type_values.iter().position(|&known| known == ty) {
            Some(index) => index as u64,
            None => {
                // Only a leaf has depth 0 and size 1 (ADR 0128, 0133): a type
                // made of others is numbered by `make_type`, and a made type
                // (ADR 0129) with the depth and size of its arguments, when
                // its function makes it.
                debug_assert!(
                    (depth == 0 && size == 1) == self.is_leaf_type(ty) || (depth > 0 && size > 1),
                    "`{ty}` is numbered with depth {depth} and size {size}"
                );
                self.type_values.push(ty);
                self.type_depths.push(depth);
                self.type_sizes.push(size);
                self.type_values.len() as u64 - 1
            }
        }
    }

    /// The arguments of the `Option(T)` or `Result(T, E)` that is the enum
    /// `id`, as the `comptime` arguments of `core`'s function that made it
    /// (ADR 0139): the numbers of the types, which they are numbered with if
    /// they are not yet. Empty for any other enum.
    fn core_enum_args(&mut self, id: EnumId) -> Vec<InstanceArg> {
        let args = self.core_type_args(id).unwrap_or_default();
        args.into_iter()
            .map(|ty| InstanceArg::Type(self.number_of(ty)))
            .collect()
    }

    /// The normalized type arguments of the enum `id` if it is an `Option(T)`
    /// or a `Result(T, E)`.
    fn core_type_args(&self, id: EnumId) -> Option<Vec<hir::Ty>> {
        let index = (id.0 as usize).checked_sub(self.hir.enums.len())?;
        match &self.made_enums[self.instances[index].made].maker {
            EnumMaker::Core(_, args) => Some(args.clone()),
            EnumMaker::Instance(_) => None,
        }
    }

    /// The number of the normalized type `ty`, which it gets, if it has none
    /// yet, with the depth and size that `make_type` gives a type of its form
    /// (ADR 0128, 0133): a type written out as `Option([u8; 4])` was never made
    /// by one. A type that a function made is numbered when it is made.
    fn number_of(&mut self, ty: hir::Ty) -> u64 {
        if let Some(index) = self.type_values.iter().position(|&known| known == ty) {
            return index as u64;
        }
        let parts: Vec<hir::Ty> = match ty {
            hir::Ty::Ptr(ptr) => vec![*ptr.pointee],
            hir::Ty::Ref(r) => vec![*r.referent],
            hir::Ty::Array(elem, _) | hir::Ty::Slice(elem) => vec![*elem],
            hir::Ty::Enum(e) => self.core_type_args(e.id).unwrap_or_default(),
            _ => Vec::new(),
        };
        let numbers: Vec<u64> = parts.into_iter().map(|part| self.number_of(part)).collect();
        if numbers.is_empty() {
            return self.type_value(ty, 0, 1);
        }
        let depth = 1 + numbers
            .iter()
            .map(|&n| self.type_depths[n as usize])
            .max()
            .unwrap_or(0);
        let size = numbers.iter().fold(1u32, |sum, &n| {
            sum.saturating_add(self.type_sizes[n as usize])
        });
        self.type_value(ty, depth, size)
    }

    /// Whether `ty` is a name that is no made type and holds no other: what
    /// a written type is, and the only types of depth 0 and size 1.
    fn is_leaf_type(&self, ty: hir::Ty) -> bool {
        match ty {
            hir::Ty::Ptr(_) | hir::Ty::Ref(_) | hir::Ty::Array(..) | hir::Ty::Slice(_) => false,
            hir::Ty::Struct(s) => self.made_index(s.id).is_none(),
            hir::Ty::Enum(e) => {
                self.builtin_enum(e.id).is_none() && self.made_enum_index(e.id).is_none()
            }
            _ => true,
        }
    }

    /// The type that the number `value` names, as a value of type `type`
    /// holds it. A number no type has is never made.
    pub fn type_of_value(&self, value: u64) -> hir::Ty {
        self.type_values[value as usize]
    }

    /// The number of the type that `form` makes of the types numbered
    /// `operands` (ADR 0125), the array's length being in `form`; or why it
    /// makes none: a part that no memory could hold, or one that failed
    /// (`ty::made_type_failure` says it).
    pub fn make_type(
        &mut self,
        form: mir::TypeForm,
        operands: &[u64],
    ) -> Result<u64, ty::MadeTypeFailure> {
        for &operand in operands {
            // Behind a pointer or a reference `[T]` is a slice's pointee.
            let behind = matches!(form, mir::TypeForm::Ptr { .. } | mir::TypeForm::Ref { .. });
            match self.type_of_value(operand) {
                hir::Ty::Type => return Err(ty::MadeTypeFailure::Type),
                // An `Option` or a `Result` holds payload values, whose type
                // may be `!` (ADR 0138).
                hir::Ty::Never
                    if !matches!(form, mir::TypeForm::Option | mir::TypeForm::Result) =>
                {
                    return Err(ty::MadeTypeFailure::Never);
                }
                slice @ hir::Ty::Slice(_) if !behind => {
                    return Err(ty::MadeTypeFailure::Unsized(slice));
                }
                hir::Ty::Error => return Err(ty::MadeTypeFailure::Failed),
                _ => {}
            }
        }
        // One more than the deepest operand (ADR 0128): a number's depth was
        // given with the number, so no type is walked here.
        let depth = 1 + operands
            .iter()
            .map(|&operand| self.type_depths[operand as usize])
            .max()
            .unwrap_or(0);
        if depth > ty::MAX_TYPE_DEPTH {
            return Err(ty::MadeTypeFailure::TooDeep);
        }
        // One more than the sum of the operands' sizes (ADR 0133), kept with
        // the numbers like the depths. Every number's size is at most
        // `MAX_TYPE_SIZE`, so the sum cannot overflow.
        let size = 1 + operands
            .iter()
            .map(|&operand| self.type_sizes[operand as usize])
            .sum::<u32>();
        if size > ty::MAX_TYPE_SIZE {
            return Err(ty::MadeTypeFailure::TooLarge);
        }
        let arg = |q: &Self, i: usize| q.type_of_value(operands[i]);
        let ty = match form {
            mir::TypeForm::Ptr { mutable, volatile } => {
                hir::Ty::ptr(mutable, volatile, arg(self, 0))
            }
            mir::TypeForm::Ref { mutable, volatile } => {
                hir::Ty::reference(mutable, volatile, arg(self, 0))
            }
            mir::TypeForm::Array(len) => hir::Ty::array(arg(self, 0), len),
            mir::TypeForm::Slice => hir::Ty::slice(arg(self, 0)),
            mir::TypeForm::Option => hir::Ty::applied(BuiltinEnum::Option, vec![arg(self, 0)]),
            mir::TypeForm::Result => {
                hir::Ty::applied(BuiltinEnum::Result, vec![arg(self, 0), arg(self, 1)])
            }
            // No operand: its depth and size are those of the instance's
            // arguments (ADR 0129).
            mir::TypeForm::Made { made, instance, .. } => {
                return self.make_made(hir::MadeTypeId(made), InstanceId(instance));
            }
        };
        Ok(self.type_value(ty, depth, size))
    }

    /// Reports why `form` could make no type of its operands, at `span`,
    /// unless it was reported already (`make_type`).
    pub fn report_made_type(
        &mut self,
        failure: ty::MadeTypeFailure,
        form: mir::TypeForm,
        span: Span,
    ) {
        let what = match form {
            mir::TypeForm::Ptr { .. } => "the pointee of a pointer",
            mir::TypeForm::Ref { .. } => "the referent of a reference",
            mir::TypeForm::Array(_) => "an array element",
            mir::TypeForm::Slice => "the element type of a slice",
            mir::TypeForm::Option | mir::TypeForm::Result => "a type argument",
            mir::TypeForm::Made { .. } => "a made type",
        };
        // A made type is reported at the keyword of its expression, as a
        // diagnostic of the instance that made it (ADR 0129).
        let (span, instance) = match form {
            mir::TypeForm::Made { made, instance, .. } => (
                self.hir.made_types[made as usize].keyword,
                self.generic_symbol(InstanceId(instance)),
            ),
            _ => (span, None),
        };
        if let Some(diag) = ty::made_type_failure(failure, what, span) {
            self.diags.push(match instance {
                Some(symbol) => diag.in_instance(symbol),
                None => diag,
            });
        }
    }

    /// The type `builtin` makes of the normalized type arguments `args`, made
    /// the first time they are given (ADR 0045): two are one type when their
    /// arguments are. It is an enum made from the definition that `core`
    /// writes (ADR 0139): the tag type, the variants and their order and
    /// values are those written there, and the payload types are the
    /// arguments the definition names, so its members are there as soon as the
    /// type is, with nothing evaluated. It is no instance of the function
    /// (`EnumMaker::Core`): no edge, depth or count. `{error}` if `core` has
    /// no such definition, which its unit test rules out.
    fn core_enum(&mut self, builtin: BuiltinEnum, args: Vec<hir::Ty>) -> hir::Ty {
        if let Some(found) = self.made_enums.iter().find(|found| {
            matches!(&found.maker, EnumMaker::Core(made, made_args)
                if *made == builtin && *made_args == args)
        }) {
            return hir::Ty::Enum(found.def.ty);
        }
        let hir = self.hir;
        let Some(made) = hir.builtin_made(builtin) else {
            debug_assert!(false, "`core` makes the enum `{}`", builtin.name());
            return hir::Ty::Error;
        };
        let definition = &hir.made_types[made.0 as usize];
        let hir::MadeTypeKind::Enum {
            int,
            variants,
            copy,
            ..
        } = &definition.kind
        else {
            debug_assert!(false, "`core::{}` makes an enum", builtin.name());
            return hir::Ty::Error;
        };
        let shown: Vec<String> = args.iter().map(ToString::to_string).collect();
        let name: &'static str =
            Box::leak(format!("{}({})", builtin.name(), shown.join(", ")).into_boxed_str());
        let id = EnumId((hir.enums.len() + self.instances.len()) as u32);
        let ty = hir::EnumTy {
            id,
            name,
            int: *int,
            payloads: variants.iter().any(|variant| !variant.payload.is_empty()),
        };
        let members: Vec<hir::VariantDef> = variants
            .iter()
            .enumerate()
            .map(|(index, variant)| hir::VariantDef {
                name: variant.name.clone(),
                span: None,
                payload: (variant.payload.iter())
                    .map(|value| hir::PayloadDef {
                        span: None,
                        ty: self.core_argument(value.ty, &args),
                    })
                    .collect(),
                value: hir::VariantValue::Known(self.core_value(variant.value, index)),
            })
            .collect();
        let count = members.len();
        let def: &'static EnumDef = Box::leak(Box::new(EnumDef {
            name: name.to_owned(),
            name_span: None,
            module: hir::ModuleId::ROOT,
            vis: hir::Visibility::Pub,
            reachable: Vec::new(),
            made: true,
            ty,
            variants: members.into(),
            // The condition written in `core`, evaluated with the arguments
            // when something asks (`copy_value`).
            copy: *copy,
            fns: definition.fns.clone(),
        }));
        let index = self.made_enums.len();
        self.made_enums.push(MadeEnum {
            made,
            maker: EnumMaker::Core(builtin, args),
            id,
            def,
            members: State::Done(()),
        });
        self.push_enum(index, def, count);
        hir::Ty::Enum(ty)
    }

    /// The type argument that the payload type `ty`, written in the definition
    /// of one of `core`'s two functions, names: its `comptime` parameter's
    /// (`core_enum`).
    fn core_argument(&self, ty: hir::Ty, args: &[hir::Ty]) -> hir::Ty {
        let argument = match ty {
            hir::Ty::Computed(id) => self.parameter_index(id),
            _ => None,
        }
        .and_then(|(_, index)| args.get(index as usize));
        debug_assert!(
            argument.is_some(),
            "a payload type of `core`'s definitions is a parameter"
        );
        argument.copied().unwrap_or(hir::Ty::Error)
    }

    /// The value of a variant of one of `core`'s definitions, a literal there
    /// (`core_enum`); its position if it is not.
    fn core_value(&self, value: VariantValue, index: usize) -> u64 {
        let literal = match value {
            VariantValue::Known(value) => Some(value),
            VariantValue::Comptime(body) => {
                let tail = self.hir.fn_(body).body.as_ref();
                match tail.and_then(|body| body.tail.as_deref()) {
                    Some(hir::Expr {
                        kind: ExprKind::Int(value),
                        ..
                    }) => Some(*value),
                    _ => None,
                }
            }
        };
        debug_assert!(
            literal.is_some(),
            "the values of `core`'s enums are literals"
        );
        literal.unwrap_or(index as u64)
    }

    /// Adds the enum `def`, the `made`th of the made enums, numbered after the
    /// others, with the room for its layout, its MIR type and the values of
    /// its `variants` variants.
    fn push_enum(&mut self, made: usize, def: &'static EnumDef, variants: usize) {
        self.instances.push(EnumInstance { made, def });
        self.enum_layouts.push(State::NotStarted);
        self.mir_enums.push(None);
        self.discriminants.push(vec![State::NotStarted; variants]);
        self.enums_ok.push(None);
        self.enum_copies.push(State::NotStarted);
    }

    /// The definition of the enum `id`: a declared one, or one that a
    /// function made, `Option(T)` and `Result(T, E)` included (ADR 0129, 0139).
    pub fn enum_def(&self, id: EnumId) -> &'h EnumDef {
        let hir = self.hir;
        match (id.0 as usize).checked_sub(hir.enums.len()) {
            Some(index) => self.instances[index].def,
            None => &hir.enums[id.0 as usize],
        }
    }

    /// The definition of the struct `id`. Every read of a struct's
    /// definition that can meet a type goes through here, as for enums, so
    /// that a struct made by a function (ADR 0129) is found as a declared
    /// one is. A made struct's fields are there once its members are computed
    /// (`struct_members`).
    pub fn struct_def(&self, id: StructId) -> &'h StructDef {
        match (id.0 as usize).checked_sub(self.hir.structs.len()) {
            Some(index) => self.made_structs[index].def,
            None => self.hir.struct_(id),
        }
    }

    /// Whether the struct or enum `composite` is copy (ADR 0096, 0131), as
    /// `copy_value` says; one whose condition failed, which was reported,
    /// counts as copy, so that nothing more is said of its uses
    /// (`ty::is_copy`).
    pub fn copy_of(&mut self, composite: Composite) -> bool {
        self.copy_value(composite).unwrap_or(true)
    }

    /// Whether the struct or enum `composite` is copy (ADR 0096, 0131): the
    /// value of its `#[copy]` condition and nothing else, computed once and
    /// kept; `false` without the attribute. `None` if the condition failed
    /// (reported, or its cause was) or cannot be computed: the type is then a
    /// failed value (ADR 0048). `Option(T)` and `Result(T, E)` are no special
    /// case: their condition is the one written in `core`, evaluated with their
    /// arguments (ADR 0139). It does not special-case an enum without payloads
    /// (copy whatever it says): `ty::is_copy` does, and does not ask.
    ///
    /// It takes `&mut self` for what the question needs: the members of a made
    /// type are computed first, its condition with them (ADR 0129, 0131), and
    /// the condition is evaluated. A condition asked while it is being
    /// evaluated is `ty::cycle` (`start`).
    pub fn copy_value(&mut self, composite: Composite) -> Option<bool> {
        if let Some(made) = self.made_of(composite)
            && matches!(self.made_members(made), State::NotStarted)
            && !self.try_compute_members(made)
        {
            return None;
        }
        // A condition that is written needs evaluating; one known is no
        // evaluation (ADR 0141).
        if let Some(hir::CopyAttr {
            cond: hir::CopyCond::Comptime(_),
            ..
        }) = self.copy_attr(composite)
        {
            self.needs.need(Need::Item(Item::Copy(composite)));
        }
        match self.copy_state(composite) {
            State::Done(copy) => copy,
            State::InProgress => {
                // Asked again while it is evaluated: a cycle, reported.
                if let Some(hir::CopyAttr {
                    cond: hir::CopyCond::Comptime(body),
                    ..
                }) = self.copy_attr(composite)
                {
                    let (span, what) = self.copy_item(composite, body);
                    self.start(Item::Copy(composite), span, what);
                }
                None
            }
            State::NotStarted => self.compute_copy(composite),
        }
    }

    /// The struct or enum that a function made, if `composite` is one.
    fn made_of(&self, composite: Composite) -> Option<Made> {
        match composite {
            Composite::Struct(id) => self.made_index(id).map(Made::Struct),
            Composite::Enum(id) => self.made_enum_index(id).map(Made::Enum),
        }
    }

    fn copy_state(&self, composite: Composite) -> State<Option<bool>> {
        match composite {
            Composite::Struct(id) => self.struct_copies[id.0 as usize],
            Composite::Enum(id) => self.enum_copies[id.0 as usize],
        }
    }

    fn set_copy_state(&mut self, composite: Composite, state: State<Option<bool>>) {
        match composite {
            Composite::Struct(id) => self.struct_copies[id.0 as usize] = state,
            Composite::Enum(id) => self.enum_copies[id.0 as usize] = state,
        }
    }

    /// The `#[copy]` of the struct or enum `composite`, if it has one.
    pub fn copy_attr(&self, composite: Composite) -> Option<hir::CopyAttr> {
        match composite {
            Composite::Struct(id) => self.struct_def(id).copy,
            Composite::Enum(id) => self.enum_def(id).copy,
        }
    }

    /// Where the condition `body` of `composite` is written, and how a cycle
    /// names it.
    fn copy_item(&self, composite: Composite, body: FnId) -> (Span, String) {
        let name = match composite {
            Composite::Struct(id) => &self.struct_def(id).name,
            Composite::Enum(id) => &self.enum_def(id).name,
        };
        (self.hir.fn_(body).span, format!("whether `{name}` is copy"))
    }

    /// Computes the condition of `composite`, which has not been (`copy_value`).
    fn compute_copy(&mut self, composite: Composite) -> Option<bool> {
        let value = match self.copy_attr(composite).map(|attr| attr.cond) {
            None => Some(false),
            Some(hir::CopyCond::Known(value)) => Some(value),
            // A refusal, `None` here, is no result to remember (ADR 0141).
            Some(hir::CopyCond::Comptime(body)) => self.evaluate_copy(composite, body)?,
        };
        self.set_copy_state(composite, State::Done(value));
        value
    }

    /// Evaluates the condition `body` of `composite`, in the instance that made
    /// the type if a function did (ADR 0131), held or not (ADR 0142).
    /// `Some(None)` if it failed; `None` if the evaluation was refused for the
    /// nesting of evaluations (ADR 0141), which is no result to remember.
    fn evaluate_copy(&mut self, composite: Composite, body: FnId) -> Option<Option<bool>> {
        let made = self.made_of(composite);
        let instance = made.and_then(|made| self.made_instance(made));
        let (span, what) = self.copy_item(composite, body);
        match self.begin(Item::Copy(composite), Some(span), what) {
            Began::Started => {}
            Began::Cycle => return Some(None),
            Began::Refused => return None,
        }
        self.set_copy_state(composite, State::InProgress);
        let before = self.diags.len();
        let args = match (instance, composite) {
            (Some(instance), _) => self.instance_def(instance).args.clone(),
            // `Option(T)` and `Result(T, E)`: no instance made them, and the
            // arguments of the function are the types they were made of
            // (ADR 0139).
            (None, Composite::Enum(id)) if self.builtin_enum(id).is_some() => {
                self.core_enum_args(id)
            }
            _ => Vec::new(),
        };
        let origin = Origin {
            what: "the condition of `#[copy]`".to_owned(),
            span,
        };
        let value = self.with_args(args, |q| {
            let key = q.body_key(body)?;
            let body = q.mir_instance(key)?;
            eval::evaluate(q, body, origin)
        });
        if let Some(instance) = instance {
            self.annotate(before, instance);
        }
        self.finish(Item::Copy(composite));
        Some(value.and_then(|value| value.bytes.first().map(|&byte| byte != 0)))
    }

    /// Whether the type that the number `value` names is copy, as `is_copy`
    /// answers (ADR 0131); `None` if it has no answer (`ty::type_is_copy`).
    pub fn type_is_copy(&mut self, value: u64) -> Option<bool> {
        let ty = self.type_of_value(value);
        ty::type_is_copy(self, ty)
    }

    /// How many structs exist: ids `0..struct_count()` are valid. The
    /// declared ones come first, then those that functions made.
    pub fn struct_count(&self) -> usize {
        self.hir.structs.len() + self.made_structs.len()
    }

    /// The index of `id` among the made structs, if a function made it.
    fn made_index(&self, id: StructId) -> Option<usize> {
        (id.0 as usize).checked_sub(self.hir.structs.len())
    }

    /// The structs that the function `maker` made, by how they are shown
    /// (ADR 0129): no output lists them in the order they were made.
    pub fn made_structs_of(&self, maker: FnId) -> Vec<StructId> {
        let mut found: Vec<StructId> = (self.made_structs.iter().enumerate())
            .filter(|(_, made)| self.hir.made_types[made.made.0 as usize].maker == maker)
            .map(|(index, _)| StructId((self.hir.structs.len() + index) as u32))
            .collect();
        found.sort_by(|&a, &b| self.struct_def(a).name.cmp(&self.struct_def(b).name));
        found
    }

    /// The structs the MIR lists: the declared ones, then those made that
    /// have a layout, by how they are shown (ADR 0129). A made struct that no
    /// type checked or no code used has none, and is no part of the program.
    fn mir_struct_order(&self) -> Vec<StructId> {
        let declared = self.hir.structs.len();
        let mut made: Vec<StructId> = (self.made_structs.iter().enumerate())
            .filter(|(index, _)| matches!(self.layouts[declared + index], State::Done(Some(_))))
            .map(|(index, _)| StructId((declared + index) as u32))
            .collect();
        made.sort_by(|&a, &b| self.struct_def(a).name.cmp(&self.struct_def(b).name));
        (0..declared)
            .map(|id| StructId(id as u32))
            .chain(made)
            .collect()
    }

    /// The instance of the function that makes the type of `made`, with the
    /// arguments of the context if the function is generic: the one whose
    /// evaluation makes the type, and that the type is keyed by (ADR 0129).
    /// A function without `comptime` parameters has the one instance it has.
    pub fn made_type_instance(&mut self, made: hir::MadeTypeId) -> InstanceId {
        let maker = self.hir.made_types[made.0 as usize].maker;
        let args = self.maker_args(maker);
        self.intern_instance(Instance { fn_id: maker, args })
    }

    /// The arguments of the instance of `maker`, the function that makes a
    /// type, in the context: the context's first ones, as many as `maker` has
    /// `comptime` parameters. The context is longer than that in a function
    /// written in the type, whose instance holds the type's arguments and then
    /// its own (ADR 0130). Fewer than that, in a context of the first arguments
    /// only, are all there are.
    fn maker_args(&self, maker: FnId) -> Vec<InstanceArg> {
        let function = self.hir.fn_(maker);
        if !function.has_instances() {
            return Vec::new();
        }
        let count = function.comptime_params.len().min(self.context.len());
        self.context[..count].to_vec()
    }

    /// The first `count` arguments of the context: the arguments of the type
    /// of a function written in a made type, which `Self::f(..)` repeats for
    /// the function it calls (ADR 0130). `None` if there are fewer.
    pub fn type_args_in_context(&self, count: usize) -> Option<Vec<InstanceArg>> {
        self.context.get(..count).map(<[InstanceArg]>::to_vec)
    }

    /// The made type and the arguments of the instance that made it, if a
    /// function made the struct or enum `ty` (ADR 0129): what a function of
    /// that type takes first in its instance (ADR 0130).
    pub fn made_type_args(&self, ty: hir::Ty) -> Option<Vec<InstanceArg>> {
        let made = match ty {
            hir::Ty::Struct(s) => Made::Struct(self.made_index(s.id)?),
            hir::Ty::Enum(e) => Made::Enum(self.made_enum_index(e.id)?),
            _ => return None,
        };
        Some(self.instance_def(self.made_instance(made)?).args.clone())
    }

    /// What the expression of the type `made` evaluates to, in the context.
    pub fn made_type_form(&mut self, made: hir::MadeTypeId) -> mir::TypeForm {
        let instance = self.made_type_instance(made);
        let name: &'static str = self.made_type_name(instance).leak();
        mir::TypeForm::Made {
            made: made.0,
            instance: instance.0,
            name,
        }
    }

    /// How diagnostics and dumps show the type that instance `id` makes: the
    /// function as it is shown, then its arguments in parentheses, empty
    /// ones too, so that `Point3()` reads as made (ADR 0129).
    fn made_type_name(&self, id: InstanceId) -> String {
        let instance = self.instance_def(id);
        self.type_name_of(instance.fn_id, &instance.args)
    }

    /// The type that the maker of `made` makes in the context, if its
    /// instance made it: what `Self` is in its members (ADR 0129). Evaluating
    /// the expression would make the type whether or not the function got as
    /// far as writing it, past an `assert` that failed.
    pub fn self_type(&self, made: hir::MadeTypeId) -> Option<hir::Ty> {
        let maker = self.hir.made_types[made.0 as usize].maker;
        let args = self.maker_args(maker);
        let instance = *self.fn_instance_ids.get(&Instance { fn_id: maker, args })?;
        let found = *self.made_by_instance.get(&instance)?;
        Some(self.made_ty(found))
    }

    /// The type of a struct or enum that a function made.
    fn made_ty(&self, made: Made) -> hir::Ty {
        match made {
            Made::Struct(index) => {
                let def: &'static StructDef = self.made_structs[index].def;
                hir::Ty::Struct(hir::StructTy {
                    id: StructId((self.hir.structs.len() + index) as u32),
                    name: def.name.as_str(),
                })
            }
            Made::Enum(index) => hir::Ty::Enum(self.made_enums[index].def.ty),
        }
    }

    /// The progress of the members of a type that a function made.
    fn made_members(&self, made: Made) -> State<()> {
        match made {
            Made::Struct(index) => self.made_structs[index].members,
            Made::Enum(index) => self.made_enums[index].members,
        }
    }

    fn set_made_members(&mut self, made: Made, state: State<()>) {
        match made {
            Made::Struct(index) => self.made_structs[index].members = state,
            Made::Enum(index) => self.made_enums[index].members = state,
        }
    }

    /// The instance of the function that made the type; none for an
    /// `Option(T)` or a `Result(T, E)`, which no instance made (ADR 0139).
    fn made_instance(&self, made: Made) -> Option<InstanceId> {
        match made {
            Made::Struct(index) => Some(self.made_structs[index].instance),
            Made::Enum(index) => match self.made_enums[index].maker {
                EnumMaker::Instance(instance) => Some(instance),
                EnumMaker::Core(..) => None,
            },
        }
    }

    /// The type expression that made the type.
    fn made_expr(&self, made: Made) -> hir::MadeTypeId {
        match made {
            Made::Struct(index) => self.made_structs[index].made,
            Made::Enum(index) => self.made_enums[index].made,
        }
    }

    /// How the type is shown.
    fn made_name(&self, made: Made) -> &'static str {
        match made {
            Made::Struct(index) => self.made_structs[index].def.name.as_str(),
            Made::Enum(index) => self.made_enums[index].def.name.as_str(),
        }
    }

    /// The value of the argument `len` of the `#[align(N)]` of the struct `id`
    /// (`array_len`): computed in the instance that made the struct, if a
    /// function made it, since it may name the function's `comptime`
    /// parameters (ADR 0129).
    pub fn struct_align_arg(&mut self, id: StructId, len: ArrayLen) -> Option<u64> {
        match self.made_index(id) {
            Some(index) => {
                let instance = self.made_structs[index].instance;
                self.in_instance(instance, |q| q.array_len(len))
            }
            None => self.array_len(len),
        }
    }

    /// The members of the struct `id`, computed once if a function made it
    /// (ADR 0129; see `members_of`). A declared struct has its members.
    fn struct_members(&mut self, id: StructId) -> bool {
        match self.made_index(id) {
            Some(index) => self.members_of(Made::Struct(index)),
            None => true,
        }
    }

    /// `struct_members`, for an enum.
    fn enum_members(&mut self, id: EnumId) -> bool {
        match self.made_enum_index(id) {
            Some(index) => self.members_of(Made::Enum(index)),
            None => true,
        }
    }

    /// The members of a type that a function made, computed once (ADR 0129):
    /// its field types or its payload types normalized in the instance that
    /// made it, the `comptime` parameters bound to its arguments and `Self`
    /// the type. `false` if they are being computed already, a cycle reported
    /// by `start`: a reader that needs them cannot have them.
    fn members_of(&mut self, made: Made) -> bool {
        self.need_members(made);
        match self.made_members(made) {
            State::Done(()) => true,
            State::NotStarted => self.try_compute_members(made),
            State::InProgress => {
                let span = self.hir.made_types[self.made_expr(made).0 as usize].keyword;
                let what = format!("the type `{}`", self.made_name(made));
                self.start(Item::Members(made), span, what);
                false
            }
        }
    }

    /// `members_of`, for a type that is only being handed on: those being
    /// computed are left alone, as the type may be one of their own parts
    /// (`*const Self`). `false` if the members of a type are wanted and
    /// cannot be had (`try_compute_members`). Without `compute`, none is
    /// computed: they are only recorded as needed (`note_members_in`).
    fn force_made_members(&mut self, made: Made, compute: bool) -> bool {
        self.need_members(made);
        match self.made_members(made) {
            State::NotStarted if compute => self.try_compute_members(made),
            _ => true,
        }
    }

    /// Records that what is being computed needs the members of `made`, which
    /// are computed or not yet (ADR 0141). The members of an `Option(T)` or a
    /// `Result(T, E)` are no evaluation: they are there when the type is made.
    fn need_members(&mut self, made: Made) {
        if self.made_instance(made).is_some() {
            self.needs.need(Need::Item(Item::Members(made)));
        }
    }

    /// The members of the structs and enums that `ty` is made of, computed,
    /// for a type that comes out of a computation (`computed_type_raw`,
    /// `comptime_argument`): a made type is numbered when its function
    /// evaluates the expression, never with members, and what receives the
    /// type reads them. A struct or an enum is not looked into: its own parts
    /// were computed with it. `false` if some could not be computed: the type
    /// is then a failed value, and no reader gets a type without members.
    fn force_members_in(&mut self, ty: hir::Ty) -> bool {
        self.members_in(ty, true)
    }

    /// `force_members_in` for a type whose members were forced when it was
    /// computed: they are only recorded as needed by whatever asks for the
    /// type now, and none is computed (ADR 0141).
    fn note_members_in(&mut self, ty: hir::Ty) {
        self.members_in(ty, false);
    }

    /// The walk of `force_members_in`, which computes the members that are not
    /// there if `compute`; each one it meets is needed by what asks.
    fn members_in(&mut self, ty: hir::Ty, compute: bool) -> bool {
        if self.made_order.is_empty() {
            return true;
        }
        match ty {
            hir::Ty::Struct(s) => match self.made_index(s.id) {
                Some(index) => self.force_made_members(Made::Struct(index), compute),
                None => true,
            },
            hir::Ty::Ptr(ptr) => self.members_in(*ptr.pointee, compute),
            hir::Ty::Ref(r) => self.members_in(*r.referent, compute),
            hir::Ty::Array(elem, _) | hir::Ty::Slice(elem) => self.members_in(*elem, compute),
            hir::Ty::Enum(e) => {
                if let Some(index) = self.made_enum_index(e.id) {
                    return self.force_made_members(Made::Enum(index), compute);
                }
                // An `Option(T)` or `Result(T, E)` has its members, and holds
                // its arguments.
                if self.builtin_enum(e.id).is_none() {
                    return true;
                }
                let parts: Vec<hir::Ty> = (self.enum_def(e.id).variants.iter())
                    .flat_map(|variant| &variant.payload)
                    .map(|value| value.ty)
                    .collect();
                parts.into_iter().all(|part| self.members_in(part, compute))
            }
            _ => true,
        }
    }

    /// Computes the members of the made type `made`, which has not been, if
    /// it may be now (ADR 0129). Whether the instance that made the type is
    /// held is not asked: holding only delays (ADR 0142), and what stops an
    /// endless chain of types is the nesting of evaluations. Not when the
    /// evaluation of the members would be refused for it (ADR 0141): they stay
    /// not computed, and the one that asked has a failed value.
    fn try_compute_members(&mut self, made: Made) -> bool {
        self.need_members(made);
        if self
            .needs
            .refuses(Need::Item(Item::Members(made)), MAX_NESTING)
        {
            return false;
        }
        self.compute_members(made);
        true
    }

    /// Computes the members of the made type `made`, which has not been.
    /// Evaluating a field or payload type may need other made types' members,
    /// which are computed inside this one, to the height that evaluations may
    /// have (`try_compute_members`, ADR 0141).
    fn compute_members(&mut self, made: Made) {
        // The members of an `Option(T)` or a `Result(T, E)` are set when it is
        // made (`core_enum`), so this is never asked for one.
        let Some(instance) = self.made_instance(made) else {
            debug_assert!(false, "the members of `core`'s enums are there when made");
            return;
        };
        let hir = self.hir;
        let expr = &hir.made_types[self.made_expr(made).0 as usize];
        let what = format!("the type `{}`", self.made_name(made));
        let started = self.start(Item::Members(made), expr.keyword, what);
        debug_assert!(started, "members not started are not in progress");
        self.set_made_members(made, State::InProgress);
        let args = self.instance_def(instance).args.clone();
        let before = self.diags.len();
        match (made, &expr.kind) {
            (Made::Struct(index), hir::MadeTypeKind::Struct { fields, .. }) => {
                let normalized: Vec<hir::FieldDef> = self.with_args(args.clone(), |q| {
                    fields
                        .iter()
                        .map(|field| hir::FieldDef {
                            name: field.name.clone(),
                            span: field.span,
                            vis: field.vis,
                            ty: q.normalize(field.ty),
                        })
                        .collect()
                });
                self.made_structs[index].def.fields.set(normalized);
            }
            (Made::Enum(index), hir::MadeTypeKind::Enum { variants, .. }) => {
                let normalized: Vec<hir::VariantDef> = self.with_args(args.clone(), |q| {
                    variants
                        .iter()
                        .map(|variant| hir::VariantDef {
                            name: variant.name.clone(),
                            span: variant.span,
                            payload: (variant.payload.iter())
                                .map(|value| hir::PayloadDef {
                                    span: value.span,
                                    ty: q.normalize(value.ty),
                                })
                                .collect(),
                            value: variant.value,
                        })
                        .collect()
                });
                self.made_enums[index].def.variants.set(normalized);
            }
            // `new_made` makes a struct of a struct expression and an enum of an
            // enum expression.
            _ => debug_assert!(false, "a made type has the members of its kind"),
        }
        // The node of the members is the one asking until the end of this
        // function: the condition, the alignment and the values it computes
        // are needed by it (ADR 0141).
        self.leave_in_progress(Item::Members(made));
        self.set_made_members(made, State::Done(()));
        // What is written in the members is reported here, in the instance,
        // once the type has its members: not when the function is checked,
        // which would have to evaluate the type it makes (`*const Ring(T,
        // N)`).
        let made_expr = self.made_expr(made);
        self.with_args(args.clone(), |q| ty::report_member_types(q, made_expr));
        // The condition of `#[copy]` is computed with the members, in the
        // instance, so that a failure of the expression is told used or not
        // (ADR 0131).
        let composite = match made {
            Made::Struct(index) => {
                Composite::Struct(StructId((self.hir.structs.len() + index) as u32))
            }
            Made::Enum(index) => Composite::Enum(self.made_enums[index].id),
        };
        self.copy_value(composite);
        // A `#[copy]` whose fields are not all copy, in this instance (ADR
        // 0096, 0129): what the declared types' check does for each, run for
        // the instance now that it has its members, when its condition is true.
        match composite {
            Composite::Struct(id) => ty::report_struct_copy_fields(self, id),
            Composite::Enum(id) => ty::report_enum_copy_fields(self, id),
        }
        // The argument of `#[align(N)]` is computed with the members, in the
        // instance, so that a failure of the expression is told used or not;
        // whether the alignment is valid is told when the struct is laid out,
        // which needs its natural alignment (ADR 0022, 0048, 0129).
        if let Made::Struct(index) = made
            && let Some((len, _)) = self.made_structs[index].def.align
        {
            self.with_args(args, |q| q.array_len(len));
        }
        // The values of a made enum's variants are computed with it, each in
        // the instance, and the ones that repeat are told (ADR 0035, 0129).
        if let Made::Enum(index) = made {
            let id = self.made_enums[index].id;
            let def = self.made_enums[index].def;
            for variant in 0..def.variants.len() {
                self.discriminant(id, variant as u32);
            }
            self.enum_ok(id);
        }
        self.needs.leave(Need::Item(Item::Members(made)));
        self.annotate(before, instance);
    }

    /// Adds to `diag`, found in the struct or enum `composite`, the instance
    /// that made it, if a function made it: what the chain of the diagnostic
    /// is told by (ADR 0126, 0129).
    fn in_made_instance(&self, diag: Diagnostic, composite: Composite) -> Diagnostic {
        let made = match composite {
            Composite::Struct(id) => self.made_index(id).map(Made::Struct),
            Composite::Enum(id) => self.made_enum_index(id).map(Made::Enum),
        };
        match made.and_then(|made| self.made_instance(made)) {
            Some(instance) => diag.in_instance(self.instance_symbol(instance)),
            None => diag,
        }
    }

    /// The type that the expression `made` makes in `instance`, or why it
    /// makes none: its depth and size are those of the instance's type
    /// arguments (ADR 0129, 0133), known now, before the members.
    fn make_made(
        &mut self,
        made: hir::MadeTypeId,
        instance: InstanceId,
    ) -> Result<u64, ty::MadeTypeFailure> {
        let (mut depth, mut size) = (0, 1);
        for arg in &self.instance_def(instance).args {
            if let InstanceArg::Type(number) = arg {
                depth = depth.max(self.type_depths[*number as usize]);
                size += self.type_sizes[*number as usize];
            }
        }
        // One more than the deepest argument that is a type, and one when it
        // has none (ADR 0129). Every number's size is at most `MAX_TYPE_SIZE`,
        // as for `make_type`, so the sum cannot overflow.
        let depth = 1 + depth;
        if depth > ty::MAX_TYPE_DEPTH {
            return Err(ty::MadeTypeFailure::TooDeep);
        }
        if size > ty::MAX_TYPE_SIZE {
            return Err(ty::MadeTypeFailure::TooLarge);
        }
        let found = match self.made_by_instance.get(&instance) {
            Some(&found) => found,
            None => self.new_made(made, instance),
        };
        Ok(self.type_value(self.made_ty(found), depth, size))
    }

    /// Makes the type of `made` in `instance`: its number, its definition
    /// without members, and the room for its layout and MIR type.
    fn new_made(&mut self, made: hir::MadeTypeId, instance: InstanceId) -> Made {
        let hir = self.hir;
        let definition = &hir.made_types[made.0 as usize];
        // Leaked, as the definitions of `Option(T)` and `Result(T, E)` are:
        // the name travels in every `hir::Ty` of the type.
        let name: &'static str = self.made_type_name(instance).leak();
        let vis = hir.fn_(definition.maker).vis;
        let found = match &definition.kind {
            hir::MadeTypeKind::Struct {
                packed,
                align,
                copy,
                linear,
                ..
            } => {
                let def: &'static StructDef = Box::leak(Box::new(StructDef {
                    name: name.to_owned(),
                    name_span: definition.keyword,
                    module: definition.module,
                    vis,
                    // Where its function is visible (ADR 0129).
                    reachable: definition.reachable.clone(),
                    fields: hir::FieldDefs::unset(),
                    // The attributes are those written, for every instance; an
                    // `#[align(N)]` is evaluated in the instance that made the
                    // type (`struct_align_arg`).
                    packed: *packed,
                    align: *align,
                    copy: *copy,
                    linear: *linear,
                    // Its functions are those written in the expression,
                    // whatever the instance (ADR 0130).
                    fns: definition.fns.clone(),
                }));
                let index = self.made_structs.len();
                self.made_structs.push(MadeStruct {
                    made,
                    instance,
                    def,
                    members: State::NotStarted,
                });
                self.layouts.push(State::NotStarted);
                self.struct_copies.push(State::NotStarted);
                self.mir_structs.push(None);
                Made::Struct(index)
            }
            hir::MadeTypeKind::Enum {
                int,
                variants,
                copy,
                ..
            } => {
                let id = EnumId((hir.enums.len() + self.instances.len()) as u32);
                let ty = hir::EnumTy {
                    id,
                    name,
                    int: *int,
                    payloads: variants.iter().any(|variant| !variant.payload.is_empty()),
                };
                let def: &'static EnumDef = Box::leak(Box::new(EnumDef {
                    name: name.to_owned(),
                    name_span: Some(definition.keyword),
                    module: definition.module,
                    vis,
                    reachable: definition.reachable.clone(),
                    made: true,
                    ty,
                    variants: hir::Variants::unset(),
                    copy: *copy,
                    fns: definition.fns.clone(),
                }));
                let index = self.made_enums.len();
                self.made_enums.push(MadeEnum {
                    made,
                    maker: EnumMaker::Instance(instance),
                    id,
                    def,
                    members: State::NotStarted,
                });
                self.push_enum(index, def, variants.len());
                Made::Enum(index)
            }
        };
        self.made_by_instance.insert(instance, found);
        self.made_order.push(found);
        found
    }

    /// Which of `Option` and `Result` the enum `id` is an instance of, if
    /// it is one (ADR 0045, 0139).
    pub fn builtin_enum(&self, id: EnumId) -> Option<BuiltinEnum> {
        let index = (id.0 as usize).checked_sub(self.hir.enums.len())?;
        match &self.made_enums[self.instances[index].made].maker {
            EnumMaker::Core(builtin, _) => Some(*builtin),
            EnumMaker::Instance(_) => None,
        }
    }

    /// The indices of the variant of the enum `id` whose payload `?` gives and
    /// of the one it returns, found by name in the definition of `core`'s
    /// function that made it (ADR 0046, 0139); `None` if `id` is not an
    /// `Option(T)` or a `Result(T, E)`.
    pub fn try_variants(&self, id: EnumId) -> Option<(BuiltinEnum, u32, u32)> {
        let builtin = self.builtin_enum(id)?;
        let (success, failure) = builtin.try_variants(&self.enum_def(id).variants)?;
        Some((builtin, success, failure))
    }

    /// The index among the made enums of the enum `id`, if an instance of a
    /// function of the program made it (ADR 0129): not an `Option(T)` or a
    /// `Result(T, E)`, which no instance made (ADR 0139).
    fn made_enum_index(&self, id: EnumId) -> Option<usize> {
        let index = (id.0 as usize).checked_sub(self.hir.enums.len())?;
        let made = self.instances[index].made;
        match self.made_enums[made].maker {
            EnumMaker::Instance(_) => Some(made),
            EnumMaker::Core(..) => None,
        }
    }

    /// The enums whose values a `match` on a value of type `scrutinee`
    /// with these arms needs, each once, in the order first needed
    /// (ADR 0038, 0040): the type of each position at which some
    /// alternative is a variant or a constant, whatever its own type, and
    /// the scrutinee's for a `match` without arms. The positions inside a
    /// variant pattern have the types its declaration gives, those inside
    /// a `.V` pattern the types its position's enum gives them (ADR 0044),
    /// normalized, so that an `Option(T)` there is the enum it is
    /// (ADR 0045).
    pub fn enums_needed(&mut self, scrutinee: hir::Ty, arms: &[hir::Arm]) -> Vec<EnumId> {
        fn walk(
            q: &mut Queries,
            pattern: &hir::Pattern,
            ty: Option<hir::Ty>,
            out: &mut Vec<EnumId>,
        ) {
            let need = |out: &mut Vec<EnumId>| {
                if let Some(hir::Ty::Enum(e)) = ty
                    && !out.contains(&e.id)
                {
                    out.push(e.id);
                }
            };
            match &pattern.kind {
                PatternKind::Or(alternatives) => {
                    for alternative in alternatives {
                        walk(q, alternative, ty, out);
                    }
                }
                PatternKind::Const(_) => need(out),
                PatternKind::Variant(id, index, subs) => {
                    need(out);
                    let payload = &q.enum_def(*id).variants[*index as usize].payload;
                    payload_positions(q, Some(payload), subs.as_deref(), out);
                }
                // The enum of its position, whose variant `name`, if it
                // has one, gives its payload positions their types; without
                // it they have none, and need nothing (ADR 0044).
                PatternKind::ContextVariant(_, name, _, subs) => {
                    need(out);
                    let payload = match ty {
                        Some(hir::Ty::Enum(e)) => q
                            .enum_def(e.id)
                            .variants
                            .iter()
                            .find(|variant| variant.name == *name)
                            .map(|variant| variant.payload.as_slice()),
                        _ => None,
                    };
                    payload_positions(q, payload, subs.as_deref(), out);
                }
                _ => {}
            }
        }
        /// The patterns `subs` at the positions of the values `payload`
        /// types, if any.
        fn payload_positions(
            q: &mut Queries,
            payload: Option<&[hir::PayloadDef]>,
            subs: Option<&[hir::Pattern]>,
            out: &mut Vec<EnumId>,
        ) {
            for (i, sub) in subs.unwrap_or_default().iter().enumerate() {
                let value = payload.and_then(|payload| payload.get(i));
                let sub_ty = value.map(|value| q.normalize(value.ty));
                walk(q, sub, sub_ty, out);
            }
        }
        let mut out = Vec::new();
        if arms.is_empty()
            && let hir::Ty::Enum(e) = scrutinee
        {
            out.push(e.id);
        }
        for arm in arms {
            walk(self, &arm.pattern, Some(scrutinee), &mut out);
        }
        out
    }

    /// The `Option(T)` and `Result(T, E)` made so far, by their names, as
    /// dumps list them: the order they are made in follows the schedule
    /// (ADR 0028, 0045).
    pub fn instances_by_name(&self) -> Vec<EnumId> {
        let mut instances: Vec<&EnumDef> = (self.instances.iter())
            .filter(|found| matches!(self.made_enums[found.made].maker, EnumMaker::Core(..)))
            .map(|found| found.def)
            .collect();
        instances.sort_by(|a, b| a.name.cmp(&b.name));
        instances.into_iter().map(|def| def.ty.id).collect()
    }

    /// The enums the MIR lists: the declared ones, then the `Option(T)` and
    /// `Result(T, E)` and the enums that functions made, with their members
    /// computed, by how they are shown (ADR 0045, 0129).
    fn mir_enum_order(&self) -> Vec<EnumId> {
        let mut others: Vec<&EnumDef> = (self.instances.iter())
            .filter(|found| matches!(self.made_enums[found.made].members, State::Done(())))
            .map(|found| found.def)
            .collect();
        others.sort_by(|a, b| a.name.cmp(&b.name));
        (0..self.hir.enums.len())
            .map(|id| EnumId(id as u32))
            .chain(others.into_iter().map(|def| def.ty.id))
            .collect()
    }

    /// The enums that the function `maker` made with their members computed,
    /// by how they are shown (ADR 0129): no output lists them in the order
    /// they were made.
    pub fn made_enums_of(&self, maker: FnId) -> Vec<EnumId> {
        let mut found: Vec<&EnumDef> = (self.made_enums.iter())
            .filter(|made| {
                self.hir.made_types[made.made.0 as usize].maker == maker
                    && matches!(made.maker, EnumMaker::Instance(_))
                    && matches!(made.members, State::Done(()))
            })
            .map(|made| made.def)
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        found.into_iter().map(|def| def.ty.id).collect()
    }

    /// Reports each `Option(T)` and `Result(T, E)` written that is too
    /// large for the target while its arguments have layouts, where it is
    /// written: it has no declaration (ADR 0045). One whose argument has no
    /// layout reports nothing more, that argument having been reported.
    pub fn report_too_large_applications(&mut self, reach: ReportScope) {
        let hir = self.hir;
        for &(span, ty) in &hir.applications {
            if !self.reaches(span, reach) {
                continue;
            }
            let hir::Ty::Enum(e) = self.normalize(ty) else {
                continue;
            };
            if self.enum_layout(e.id).is_none() && self.too_large_instances.contains(&e.id) {
                self.diags.push(
                    Diagnostic::error("ty::too-large", format!("`{}` is too large", e.name))
                        .label(span, "does not fit in the address space")
                        .help(format!(
                            "objects are limited to {MAX_SIZE} bytes on this target; an enum is as large as its largest variant, with its tag, rounded up to its alignment (ADR 0039, 0045)"
                        )),
                );
            }
        }
    }

    /// Read-only data for a value computed at compile time, stored once
    /// per source.
    pub fn const_data(&mut self, source: DataSource, value: &ConstValue, align: u64) -> DataId {
        if let Some(&id) = self.data_ids.get(&source) {
            return id;
        }
        let id = DataId(self.data.len() as u32);
        self.data.push(ConstData {
            bytes: value.bytes.clone(),
            align,
            relocations: value.relocations.clone(),
        });
        self.data_ids.insert(source, id);
        id
    }

    pub fn data(&self, id: DataId) -> &ConstData {
        &self.data[id.0 as usize]
    }

    /// The layout of `ty`, or `None` if it is larger than the target can
    /// hold. A struct or an enum with payloads without a layout, already
    /// reported, counts as empty.
    pub fn layout_of(&mut self, ty: hir::Ty) -> Option<Layout> {
        let ty = self.normalize(ty);
        let empty = Layout { size: 0, align: 1 };
        layout::of(ty, &mut |composite| {
            Some(self.composite_layout(composite).unwrap_or(empty))
        })
    }

    /// Whether `ty` contains a struct with `#[align(N)]`, among the structs
    /// and enums with payloads already laid out.
    fn over_aligned(&self, ty: hir::Ty) -> bool {
        match ty {
            hir::Ty::Struct(s) => matches!(
                &self.layouts[s.id.0 as usize],
                State::Done(Some(layout)) if layout.over_aligned
            ),
            hir::Ty::Enum(e) if e.payloads => matches!(
                &self.enum_layouts[e.id.0 as usize],
                State::Done(Some(layout)) if layout.over_aligned
            ),
            hir::Ty::Array(elem, _) => self.over_aligned(*elem),
            _ => false,
        }
    }

    /// Structs and enums with payloads found while laying themselves out
    /// contain each other by value; the first is the one found again. The
    /// cycle is shown from the first of them that is declared, which it is
    /// labelled at: an `Option(T)` or `Result(T, E)` is declared nowhere,
    /// and a cycle always goes through a struct or enum that is, its type
    /// arguments alone being finite (ADR 0045).
    fn report_containment_cycle(&mut self, cycle: &[Composite]) {
        let name = |composite: &Composite| match *composite {
            Composite::Struct(id) => (
                self.struct_def(id).name.as_str(),
                Some(self.struct_def(id).name_span),
            ),
            Composite::Enum(id) => {
                let def = self.enum_def(id);
                (def.name.as_str(), def.name_span)
            }
        };
        let start = cycle
            .iter()
            .position(|composite| name(composite).1.is_some())
            .expect("a cycle goes through a declared struct or enum");
        let cycle = [&cycle[start..], &cycle[..start]].concat();
        let (first, first_span) = name(&cycle[0]);
        let first_span = first_span.expect("the cycle starts at a declared type");
        let message = if cycle.len() == 1 {
            format!("`{first}` contains itself")
        } else {
            let mut path: Vec<&str> = cycle.iter().map(|c| name(c).0).collect();
            path.push(first);
            let what = if cycle.iter().all(|c| matches!(c, Composite::Struct(_))) {
                "structs"
            } else {
                "types"
            };
            format!("these {what} contain each other: {}", path.join(" -> "))
        };
        let adrs = if cycle.iter().any(|c| name(c).1.is_none()) {
            "ADR 0021, 0039, 0045"
        } else if cycle.iter().any(|c| matches!(c, Composite::Enum(_))) {
            "ADR 0021, 0039"
        } else {
            "ADR 0021"
        };
        let mut diag = Diagnostic::error("ty::infinite-size", message)
            .label(first_span, "would have infinite size")
            .help(format!(
                "contain a pointer instead, such as `*mut {first}` ({adrs})"
            ));
        for other in &cycle[1..] {
            if let Some(span) = name(other).1 {
                diag = diag.label(span, "part of the cycle");
            }
        }
        // A cycle through a struct or an enum a function made is found in the
        // instance that made it (ADR 0126, 0129).
        let made = cycle.iter().find(|c| match **c {
            Composite::Struct(id) => self.made_index(id).is_some(),
            Composite::Enum(id) => self.made_enum_index(id).is_some(),
        });
        if let Some(&composite) = made {
            diag = self.in_made_instance(diag, composite);
        }
        self.diags.push(diag);
    }

    /// The MIR type of a struct, with its layout. Its fields are set after
    /// it exists, since they may point back to it.
    pub fn mir_struct(&mut self, id: StructId) -> StructRef {
        self.needs.need(Need::MirStruct(id));
        if let Some(s) = self.mir_structs[id.0 as usize] {
            return s;
        }
        self.computing(Need::MirStruct(id), |q| q.build_mir_struct(id))
    }

    /// `mir_struct` of a struct whose MIR type does not exist yet.
    fn build_mir_struct(&mut self, id: StructId) -> StructRef {
        let def = self.struct_def(id);
        let layout = self
            .struct_layout(id)
            .expect("MIR is only built for well-typed programs");
        // The kind is what type checking reads (`ty::is_copy`, ADR 0098), and
        // whether the struct is `#[linear]` (ADR 0103).
        let copy = self.copy_of(Composite::Struct(id));
        let s = StructRef::new(
            def.name.clone(),
            layout.layout,
            def.packed,
            copy,
            def.linear.is_some(),
        );
        self.mir_structs[id.0 as usize] = Some(s);
        let fields = def
            .fields
            .iter()
            .zip(&layout.offsets)
            .map(|(field, &offset)| Field {
                name: field.name.clone(),
                ty: self.mir_ty(field.ty),
                offset,
            })
            .collect();
        s.def().set_fields(fields);
        s
    }

    /// The MIR type of an enum with payloads, with its layout (ADR 0039).
    /// The payload values of its variants are set after it exists, since
    /// they may point back to it. The type never waits for the values of its
    /// variants (ADR 0038): it stores those known when it is made, and
    /// `discriminant` stores the others when it computes them (ADR 0104).
    pub fn mir_enum(&mut self, id: EnumId) -> EnumRef {
        self.needs.need(Need::MirEnum(id));
        if let Some(e) = self.mir_enums[id.0 as usize] {
            return e;
        }
        self.computing(Need::MirEnum(id), |q| q.build_mir_enum(id))
    }

    /// `mir_enum` of an enum whose MIR type does not exist yet.
    fn build_mir_enum(&mut self, id: EnumId) -> EnumRef {
        let def = self.enum_def(id);
        let layout = self
            .enum_layout(id)
            .expect("MIR is only built for well-typed programs");
        // `Option(T)` and `Result(T, E)` are copy when their arguments are,
        // which `ty::is_copy` reads from their payload types (ADR 0098).
        let copy = ty::is_copy(self, hir::Ty::Enum(def.ty));
        let e = EnumRef::new(
            mir::EnumId(id.0),
            def.name.clone(),
            def.ty.int,
            layout.layout,
            copy,
        );
        self.mir_enums[id.0 as usize] = Some(e);
        let variants = def
            .variants
            .iter()
            .zip(&layout.offsets)
            .map(|(variant, offsets)| mir::Variant {
                name: variant.name.clone(),
                value: OnceLock::new(),
                payload: variant
                    .payload
                    .iter()
                    .zip(offsets)
                    .enumerate()
                    .map(|(index, (value, &offset))| Field {
                        name: index.to_string(),
                        ty: self.mir_ty(value.ty),
                        offset,
                    })
                    .collect(),
            })
            .collect();
        e.def().set_variants(variants);
        // The values the type does not wait for (ADR 0038, 0104): those known
        // now. The others are stored when `discriminant` computes them.
        for index in 0..def.variants.len() as u32 {
            if let Some(value) = self.known_discriminant(id, index) {
                e.def().set_value(index, value);
            }
        }
        e
    }

    /// The MIR type of a peripheral type (ADR 0058), with its registers'
    /// types. Its layout is set once it is computed, which may be after the
    /// type exists, and is never asked for here: the type may be made for a
    /// struct's field or a static's type while its layout is not computed,
    /// or is being computed, and asking would start that computation, or
    /// report a cycle, from wherever the type is first needed. Only a
    /// register's offset needs the layout, and a body reaching a register
    /// has an expression of the peripheral type, whose layout
    /// `needs_missing_layout` computes before the body is built. `into_mir`
    /// asks for every layout, so that code generation and dumps find them
    /// all.
    pub fn mir_peripheral_type(&mut self, id: PeripheralTypeId) -> PeripheralTypeRef {
        self.needs.need(Need::MirPeripheralType(id));
        if let Some(p) = self.mir_peripheral_types[id.0 as usize] {
            return p;
        }
        self.computing(Need::MirPeripheralType(id), |q| {
            q.build_mir_peripheral_type(id)
        })
    }

    /// `mir_peripheral_type` of a type whose MIR type does not exist yet.
    fn build_mir_peripheral_type(&mut self, id: PeripheralTypeId) -> PeripheralTypeRef {
        let hir = self.hir;
        let def = hir.peripheral_type(id);
        // A register type is written as `u8`, `u16` or `u32`, or as a
        // bit-field struct or an enum without payloads on one of them, which
        // MIR sees as that integer (ADR 0060). Any other was reported, and
        // leaves the layout failed; no body that is kept reaches it, so it
        // stands as `()`, without being computed. An entry that is an array
        // has the type of its element, and its length and step are in the
        // layout; a cluster's is its peripheral type (ADR 0064), except in a
        // cycle of clusters, which was reported and has no layout, where it
        // stands as `()` so that making the type ends.
        let cycle = self.in_cluster_cycle(id);
        let registers = (def.entries.iter())
            .map(|register| {
                let elem = match register.ty {
                    hir::Ty::Array(elem, _) => *elem,
                    ty => ty,
                };
                let elem = self.normalize(elem);
                mir::Register {
                    name: register.name.clone(),
                    ty: match elem {
                        hir::Ty::Int(int)
                        | hir::Ty::BitStruct(hir::BitStructTy { int, .. })
                        | hir::Ty::Enum(hir::EnumTy { int, .. })
                            if !register.is_cluster() && layout::register_width(elem).is_some() =>
                        {
                            mir::Ty::Int(int)
                        }
                        hir::Ty::Peripheral(p) if register.is_cluster() && !cycle => {
                            mir::Ty::Peripheral(self.mir_peripheral_type(p.id))
                        }
                        _ => mir::Ty::Unit,
                    },
                    group: (register.group.as_ref()).map(|(group, _)| group.clone()),
                }
            })
            .collect();
        let p = PeripheralTypeRef::new(def.path.clone(), registers);
        self.mir_peripheral_types[id.0 as usize] = Some(p);
        // Otherwise `peripheral_layout` sets it when it is computed.
        if let State::Done(Some(layout)) = &self.peripheral_layouts[id.0 as usize] {
            p.def().set_layout(layout.clone());
        }
        p
    }

    /// The MIR view of a peripheral (ADR 0058): its address, computed at
    /// compile time, and its type. MIR is built only for bodies that name
    /// no erroneous peripheral, so both exist.
    pub fn mir_peripheral(&mut self, id: PeripheralId) -> PeripheralRef {
        self.needs.need(Need::MirPeripheral(id));
        if let Some(p) = self.mir_peripherals[id.0 as usize] {
            return p;
        }
        self.computing(Need::MirPeripheral(id), |q| q.build_mir_peripheral(id))
    }

    /// `mir_peripheral` of a peripheral whose MIR view does not exist yet.
    fn build_mir_peripheral(&mut self, id: PeripheralId) -> PeripheralRef {
        let hir = self.hir;
        let def = hir.peripheral(id);
        let hir::Ty::Peripheral(ty) = def.ty else {
            unreachable!("MIR is only built for bodies naming no erroneous peripheral")
        };
        let address = self
            .array_len(def.address.0)
            .expect("MIR is only built for bodies naming no erroneous peripheral");
        let ty = self.mir_peripheral_type(ty.id);
        let p = PeripheralRef::new(def.path.clone(), address, ty);
        self.mir_peripherals[id.0 as usize] = Some(p);
        p
    }

    /// The MIR view of a static.
    pub fn mir_static(&mut self, id: StaticId) -> StaticRef {
        self.needs.need(Need::MirStatic(id));
        if let Some(s) = self.mir_statics[id.0 as usize] {
            return s;
        }
        self.computing(Need::MirStatic(id), |q| q.build_mir_static(id))
    }

    /// `mir_static` of a static whose MIR view does not exist yet. It asks for
    /// the MIR type of the static's type and for no value (ADR 0030, 0141).
    fn build_mir_static(&mut self, id: StaticId) -> StaticRef {
        let hir = self.hir;
        let def = hir.static_(id);
        let ty = self.mir_ty(def.ty);
        let s = StaticRef::new(
            mir::StaticId(id.0),
            def.symbol.clone(),
            ty,
            def.mutable,
            def.init.is_none(),
        );
        self.mir_statics[id.0 as usize] = Some(s);
        s
    }

    /// The byte string at `expr`, holding `bytes`: one object per
    /// occurrence (ADR 0031).
    pub fn mir_byte_string(&mut self, expr: ExprId, bytes: &[u8]) -> StaticRef {
        if let Some(&index) = self.byte_string_ids.get(&expr) {
            return self.byte_strings[index];
        }
        let index = self.byte_strings.len();
        let s = self.new_byte_string(bytes, expr.0 >= self.hir.core.expr);
        self.byte_string_ids.insert(expr, index);
        s
    }

    /// A new byte string holding `bytes`, of `core` or not (ADR 0052).
    fn new_byte_string(&mut self, bytes: &[u8], in_core: bool) -> StaticRef {
        let index = self.byte_strings.len();
        let id = mir::StaticId((self.hir.statics.len() + index) as u32);
        let s = StaticRef::byte_string(id, bytes.to_vec());
        self.byte_strings.push(s);
        self.byte_strings_in_core.push(in_core);
        s
    }

    /// The fields of the `core::PanicInfo` of the check that `cause` names,
    /// located at the first byte of `at`, but its message (ADR 0053).
    pub fn panic_fields(&mut self, cause: PanicCause, at: Span) -> PanicFields {
        let hir = self.hir;
        let (_, line, column) = hir.location(at);
        let (reason, reason_ty) = self.panic_reason(cause.reason());
        PanicFields {
            file: self.file_names[at.file.index()],
            line,
            column,
            reason,
            reason_ty,
        }
    }

    /// The bits of the variant `name` of `core::PanicReason`, and the
    /// integer type they have.
    fn panic_reason(&mut self, name: &str) -> (u64, hir::IntTy) {
        let hir = self.hir;
        let reason = self.enum_def(hir.panic_reason);
        let index = reason.variants.iter().position(|v| v.name == name);
        let index = index.expect("a variant of `core::PanicReason`") as u32;
        let tag = self
            .discriminant(hir.panic_reason, index)
            .expect("the variants of `core::PanicReason` have values");
        (tag, reason.ty.int)
    }

    /// Where the check that `cause` names is, located at the first byte of
    /// `at`, as the panic function learns it (ADR 0053): a `PanicInfo` in
    /// read-only data of its own, its `file` pointing to the byte string
    /// naming the file, its `message` empty, address 0 and length 0.
    pub fn panic_site(&mut self, cause: PanicCause, at: Span) -> PanicSite {
        let fields = self.panic_fields(cause, at);
        let info = self.panic_info_data(
            Some(fields.file),
            fields.line,
            fields.column,
            (fields.reason, fields.reason_ty),
            None,
        );
        PanicSite {
            info: PanicInfoAt::Data(info),
            file: fields.file,
            line: fields.line,
            column: fields.column,
        }
    }

    /// A `core::PanicInfo` in read-only data: `file` and `message` point to
    /// the byte strings given, or are empty (address 0, length 0) without
    /// one.
    fn panic_info_data(
        &mut self,
        file: Option<StaticRef>,
        line: u32,
        column: u32,
        (reason, reason_ty): (u64, hir::IntTy),
        message: Option<StaticRef>,
    ) -> DataId {
        let hir = self.hir;
        let def = self.struct_def(hir.panic_info);
        let layout = self
            .struct_layout(hir.panic_info)
            .expect("`core::PanicInfo` has a layout");
        let offset = |name: &str| {
            let index = def.fields.iter().position(|field| field.name == name);
            layout.offsets[index.expect("a field of `core::PanicInfo`")] as usize
        };
        let tag_bytes = reason_ty.bytes() as usize;

        let mut bytes = vec![0; layout.layout.size as usize];
        let mut put = |at: usize, value: &[u8]| bytes[at..at + value.len()].copy_from_slice(value);
        // A slice is its address, then its length (ADR 0031); the address
        // of a byte string is the linker's to fill in (ADR 0030).
        let mut relocations = Vec::new();
        for (name, string) in [("file", file), ("message", message)] {
            let Some(string) = string else { continue };
            let len = string.def().byte_string.as_ref().map_or(0, Vec::len);
            let len = u32::try_from(len).expect("file and vector names are short");
            put(
                offset(name) + target::POINTER_BYTES as usize,
                &len.to_le_bytes(),
            );
            relocations.push(mir::Relocation {
                offset: offset(name) as u32,
                target: string.def().id,
                addend: 0,
            });
        }
        put(offset("line"), &line.to_le_bytes());
        put(offset("column"), &column.to_le_bytes());
        put(offset("reason"), &reason.to_le_bytes()[..tag_bytes]);
        let info = DataId(self.data.len() as u32);
        self.data.push(ConstData {
            bytes,
            align: layout.layout.align,
            relocations,
        });
        info
    }

    /// The information a default handler passes for the vector `vector`
    /// (ADR 0085): the reason `UnhandledVector`, the vector's name as the
    /// message, no file and no position.
    fn unhandled_info(&mut self, vector: &str) -> DataId {
        let reason = self.panic_reason("UnhandledVector");
        // In `core`'s part of the numbering, like the file names of `core`: a
        // dump leaves it out with the table that uses it.
        let name = self.new_byte_string(vector.as_bytes(), true);
        self.panic_info_data(None, 0, 0, reason, Some(name))
    }

    /// The static numbered `id` in MIR: a static, or a byte string.
    pub fn mir_static_by_id(&mut self, id: mir::StaticId) -> StaticRef {
        let statics = self.hir.statics.len();
        match (id.0 as usize).checked_sub(statics) {
            Some(index) => self.byte_strings[index],
            None => self.mir_static(StaticId(id.0)),
        }
    }

    pub fn mir_ty(&mut self, ty: hir::Ty) -> mir::Ty {
        match ty {
            hir::Ty::Unit => mir::Ty::Unit,
            hir::Ty::Never => mir::Ty::Never,
            hir::Ty::Bool => mir::Ty::Bool,
            hir::Ty::Int(int) => mir::Ty::Int(int),
            hir::Ty::Ptr(ptr) => mir::Ty::Ptr(Ptr {
                mutable: ptr.mutable,
                volatile: ptr.volatile,
                // Leaked like HIR pointee types; see `hir::Ty::ptr`.
                pointee: Box::leak(Box::new(self.mir_ty(*ptr.pointee))),
            }),
            hir::Ty::Ref(r) => mir::Ty::Ref(mir::Ref {
                mutable: r.mutable,
                volatile: r.volatile,
                referent: Box::leak(Box::new(self.mir_ty(*r.referent))),
            }),
            hir::Ty::Array(elem, len) => {
                let len = self
                    .array_len(len)
                    .expect("MIR is only built for well-typed programs");
                mir::Ty::Array(Box::leak(Box::new(self.mir_ty(*elem))), len)
            }
            hir::Ty::Slice(elem) => mir::Ty::Slice(Box::leak(Box::new(self.mir_ty(*elem)))),
            hir::Ty::Struct(s) => mir::Ty::Struct(self.mir_struct(s.id)),
            hir::Ty::Enum(e) if e.payloads => mir::Ty::Enum(self.mir_enum(e.id)),
            // Stored as its integer type, which is all MIR sees (ADR 0035).
            hir::Ty::Enum(e) => mir::Ty::Int(e.int),
            // Stored as its integer type, which is all MIR sees: its fields
            // are shifts and masks of it (ADR 0059).
            hir::Ty::BitStruct(s) => mir::Ty::Int(s.int),
            hir::Ty::Applied(_) | hir::Ty::Computed(_) => {
                let ty = self.normalize(ty);
                self.mir_ty(ty)
            }
            hir::Ty::Type => mir::Ty::Type,
            hir::Ty::Peripheral(p) => mir::Ty::Peripheral(self.mir_peripheral_type(p.id)),
            hir::Ty::Error => unreachable!("MIR is only built for well-typed programs"),
        }
    }

    /// The MIR of a function, built from its checked HIR; `None` if it
    /// had errors, a check of ADR 0032 failed, or it needs a value that
    /// failed (all reported).
    pub fn mir_body(&mut self, id: FnId) -> Option<Rc<mir::Body>> {
        self.mir_instance(self.own_instance(id))
    }

    /// `mir_body` for an instance.
    pub fn mir_instance(&mut self, id: InstanceId) -> Option<Rc<mir::Body>> {
        // The body of a function is a result of its own, which needs what
        // checking it and building it do; that of a constant, a length or the
        // like is built for whatever evaluates it, which needs it (ADR 0141).
        if self.hir.fn_(self.instance_fn(id)).comptime.is_some() {
            return self.mir_instance_of(id);
        }
        self.needs.need(Need::Item(Item::Body(id)));
        if let State::Done(body) = &self.bodies[id] {
            return body.clone();
        }
        self.computing(Need::Item(Item::Body(id)), |q| q.mir_instance_of(id))
    }

    /// `mir_instance`, as part of what asks for it.
    fn mir_instance_of(&mut self, id: InstanceId) -> Option<Rc<mir::Body>> {
        match &self.bodies[id] {
            State::Done(body) => return body.clone(),
            State::InProgress | State::NotStarted => {}
        }
        if !self.typeck_instance(id) {
            // Asked for while its own type checking is in progress, which
            // needed a constant that calls it: a cycle, reported. Once
            // checked, it is built like any other (ADR 0032).
            if let State::InProgress = self.checked[id] {
                return None;
            }
            self.bodies[id] = State::Done(None);
            return None;
        }
        self.in_instance(id, |q| q.build_instance(id))
    }

    /// `mir_instance` of an instance that type checked, in the context of its
    /// arguments.
    fn build_instance(&mut self, id: InstanceId) -> Option<Rc<mir::Body>> {
        if self.needs_missing_layout(id) {
            self.bodies[id] = State::Done(None);
            return None;
        }
        // A function's body may need a `comptime` value that needs the
        // function itself. A constant's body is only built for the constant,
        // which catches its own cycles.
        let f = self.hir.fn_(self.instance_fn(id));
        let tracked = f.comptime.is_none();
        if tracked {
            let what = self.describe_instance(id);
            if !self.start(Item::Body(id), f.name_span, what) {
                return None;
            }
        }
        self.bodies[id] = State::InProgress;
        let before = self.diags.len();
        // A body the analyses reject is stored as one that failed to build
        // (ADR 0099).
        let body = mir::build_body(self, id)
            .filter(|body| analysis::check_body(body, &mut self.diags))
            .map(Rc::new);
        self.annotate(before, id);
        if tracked {
            self.finish(Item::Body(id));
        }
        self.bodies[id] = State::Done(body.clone());
        body
    }

    /// How many instances are of functions or bodies that are not `core`'s.
    fn program_instances(&self) -> usize {
        (self.fn_instances.iter())
            .filter(|instance| !self.hir.in_core(self.hir.fn_(instance.fn_id).module))
            .count()
    }

    /// Lowers every instance that type checks to MIR, which checks the
    /// values known at compile time (ADR 0032), whatever errors other
    /// functions have.
    pub fn lower_all(&mut self) {
        let instances = self.program_instances();
        for id in self.canonical_order() {
            self.mir_instance(id);
        }
        // Instances are made by type checking alone, which has joined the
        // uses of the `unsafe` blocks of each generic function (ADR 0127).
        // Those of `core`'s are no part of it: the first question about the
        // copy of an `Option(T)` or a `Result(T, E)` may come with MIR
        // building, which makes the instance of the body of their condition
        // (ADR 0139), a body that holds no `unsafe` block.
        debug_assert_eq!(
            instances,
            self.program_instances(),
            "lowering made an instance after type checking joined the `unsafe` blocks"
        );
        // The MIR type of each `Option(T)` and `Result(T, E)` holds whether it
        // is copy, which `into_mir` asks of those that no body used: the
        // instances of their conditions (ADR 0139) must exist before
        // `core_parts` numbers the bodies it leaves out.
        // The length is read each time: the condition of one may make another
        // `Option` or `Result`, which is asked too.
        let mut index = 0;
        while index < self.made_enums.len() {
            if matches!(self.made_enums[index].maker, EnumMaker::Core(..)) {
                self.copy_value(Composite::Enum(self.made_enums[index].id));
            }
            index += 1;
        }
        // Values that only building MIR needed are in the records now
        // (ADR 0141).
        let too_deep = self.instances_too_deep();
        self.conclude_nesting(&too_deep);
        // The table's byte strings follow every other one, and must exist
        // before `core_parts`, whose mask covers the byte strings made so far.
        if !self.diags.has_errors() {
            self.vector_table = Some(self.make_vector_table());
        }
    }

    /// Whether lowering instance `id` needs the layout of a struct that has
    /// none, or of a type that failed, both reported where they failed, or
    /// names an erroneous peripheral (ADR 0058), or a reference where none may
    /// be (ADR 0105). Like a body that does not
    /// type check, it is then left out without a new diagnostic.
    fn needs_missing_layout(&mut self, id: InstanceId) -> bool {
        let f = self.hir.fn_(self.instance_fn(id));
        let mut types = vec![f.ret];
        types.extend(f.locals.iter().map(|local| local.ty));
        // A reference held by a constant or a static, bound `mut` or asked
        // the layout of was reported at its type (ADR 0105): MIR holds none
        // (rules R1, R5). The type of a function's result is not one at its
        // top (ADR 0118); below it, `lacks_layout` finds it.
        let mut references = (f.comptime.is_some() && matches!(f.ret, hir::Ty::Ref(_)))
            || (f.locals.iter()).any(|local| local.mutable && matches!(local.ty, hir::Ty::Ref(_)));
        let mut peripherals = Vec::new();
        if let Some(body) = &f.body {
            body.walk(&mut |e| {
                types.push(self.tables[id].expr_ty(e.id));
                match &e.kind {
                    ExprKind::SizeOf(ty) | ExprKind::AlignOf(ty) | ExprKind::OffsetOf(ty, _, _) => {
                        references |= matches!(ty, hir::Ty::Ref(_));
                        types.push(*ty);
                    }
                    ExprKind::Peripheral(id) => peripherals.push(*id),
                    _ => {}
                }
            });
        }
        let mut seen = Vec::new();
        references
            || types
                .into_iter()
                .any(|ty| self.lacks_layout(ty, &mut seen, PeripheralFailures::All))
            || (peripherals.into_iter()).any(|id| self.peripheral_erroneous(id))
    }

    /// Whether `ty` needs a struct or an enum with payloads without a
    /// layout, or a type that failed, as a payload of type `!` is
    /// (ADR 0034, 0039), or reaches a peripheral type or a bit-field struct
    /// that reaches a failed value (ADR 0058, 0059): all reported, so its
    /// uses report nothing more.
    pub fn is_erroneous(&mut self, ty: hir::Ty) -> bool {
        self.lacks_layout(ty, &mut Vec::new(), PeripheralFailures::All)
    }

    /// Whether the MIR type of `ty` needs a struct or an enum with payloads
    /// without a layout, or a type that failed, or a reference below its top
    /// (a part is looked at as such); the types in `seen` were
    /// looked at already. The types of fields and payload values are not
    /// normalized, so an array length that failed is found here: `ty` is
    /// in error wherever `normalize` would make it `{error}`. So is a
    /// struct whose `#[align(N)]` failed (ADR 0048), a peripheral type
    /// that `peripherals` counts (ADR 0058), and a bit-field struct that
    /// reaches a failed value (ADR 0059).
    fn lacks_layout(
        &mut self,
        ty: hir::Ty,
        seen: &mut Vec<Composite>,
        peripherals: PeripheralFailures,
    ) -> bool {
        // The types still to look at, the next one on top: a struct holding a
        // struct holding a struct is walked from this list, not by one call
        // of Rust for each (ADR 0129). Each type's parts are pushed in
        // reverse, so that they are looked at in order, as a call for each
        // would, and the walk ends at the first that lacks a layout.
        let mut todo = vec![LayoutVisit::Whole(ty)];
        while let Some(next) = todo.pop() {
            let found = match next {
                LayoutVisit::Whole(ty) => self.lacks_layout_of(ty, seen, peripherals, &mut todo),
                // A reference there was reported where it is written or made,
                // and MIR has none (ADR 0105, 0107, rule R1).
                LayoutVisit::Part(ty) => {
                    matches!(ty, hir::Ty::Ref(_))
                        || self.lacks_layout_of(ty, seen, peripherals, &mut todo)
                }
                LayoutVisit::Elements(ty) => match ty {
                    hir::Ty::Array(_, len) => {
                        self.array_len(len).is_none() || ty::has_linear_elements(self, ty)
                    }
                    _ => ty::has_linear_elements(self, ty),
                },
            };
            if found {
                return true;
            }
        }
        false
    }

    /// `lacks_layout` for one type: whether it lacks a layout itself, and
    /// the parts it needs looked at after it, pushed on `todo`.
    fn lacks_layout_of(
        &mut self,
        ty: hir::Ty,
        seen: &mut Vec<Composite>,
        peripherals: PeripheralFailures,
        todo: &mut Vec<LayoutVisit>,
    ) -> bool {
        match ty {
            hir::Ty::Ptr(ptr) => todo.push(LayoutVisit::Part(*ptr.pointee)),
            hir::Ty::Ref(r) => todo.push(LayoutVisit::Part(*r.referent)),
            // A struct or enum lays out a field whose length failed as
            // empty, keeping its own layout (see `layout::of`), so a
            // length is checked wherever it is reached, behind pointers
            // too. The element comes first, then the length.
            hir::Ty::Array(elem, _) | hir::Ty::Slice(elem) => {
                todo.push(LayoutVisit::Elements(ty));
                todo.push(LayoutVisit::Part(*elem));
            }
            hir::Ty::Struct(s) => {
                if seen.contains(&Composite::Struct(s.id)) {
                    return false;
                }
                seen.push(Composite::Struct(s.id));
                // Its own `#[align(N)]` failed: it keeps a layout, like a
                // struct with a field whose length failed.
                match self.struct_layout(s.id) {
                    None => return true,
                    Some(layout) if layout.align_failed => return true,
                    Some(_) => {}
                }
                let def = self.struct_def(s.id);
                // A condition of `#[copy]` that failed is a failed value
                // (ADR 0048, 0131); one that `ty::copy-field-not-copy`
                // rejected would make MIR mark the type copy with a part that
                // is not.
                let fields = def.fields.iter().map(|field| field.ty).collect();
                let Some(copy) = self.copy_value(Composite::Struct(s.id)) else {
                    return true;
                };
                if ty::copy_declaration_fails(self, copy, fields) {
                    return true;
                }
                (def.fields.iter().rev()).for_each(|field| todo.push(LayoutVisit::Part(field.ty)));
            }
            hir::Ty::Enum(e) if e.payloads => {
                if seen.contains(&Composite::Enum(e.id)) {
                    return false;
                }
                seen.push(Composite::Enum(e.id));
                if self.enum_layout(e.id).is_none() {
                    return true;
                }
                let def = self.enum_def(e.id);
                let values: Vec<hir::Ty> = (def.variants.iter())
                    .flat_map(|variant| &variant.payload)
                    .map(|value| value.ty)
                    .collect();
                // As for a struct: a `#[copy]` that was rejected. The
                // condition of `Option` and `Result` reports nothing and
                // fails only when one of their arguments' failed, which the
                // walk of the payloads below finds in that argument (ADR
                // 0131, 0139); it is not evaluated for it.
                let copy = if self.builtin_enum(e.id).is_some() {
                    false
                } else {
                    let Some(copy) = self.copy_value(Composite::Enum(e.id)) else {
                        return true;
                    };
                    copy
                };
                if ty::copy_declaration_fails(self, copy, values.clone()) {
                    return true;
                }
                (values.into_iter().rev()).for_each(|value| todo.push(LayoutVisit::Part(value)));
            }
            hir::Ty::Applied(_) | hir::Ty::Computed(_) => {
                let ty = self.normalize(ty);
                todo.push(LayoutVisit::Whole(ty));
            }
            hir::Ty::Peripheral(p) => {
                return match peripherals {
                    PeripheralFailures::All => self.peripheral_type_failed(p.id),
                    PeripheralFailures::Explained => self.peripheral_explained(p.id),
                    PeripheralFailures::Ignored => false,
                };
            }
            hir::Ty::BitStruct(s) => return self.bit_struct_failed(s.id),
            // Reported, such as a field of type `!` (ADR 0034).
            hir::Ty::Error => return true,
            _ => {}
        }
        false
    }

    /// What dumps leave out of the MIR that `into_mir` makes: the bodies,
    /// structs, enums, peripheral types, peripherals, statics and byte
    /// strings of `core` (ADR 0052).
    pub fn core_parts(&self) -> LeftOut {
        let hir = self.hir;
        LeftOut {
            bodies: (self.canonical_order().into_iter())
                .map(|id| hir.in_core(hir.fn_(self.instance_fn(id)).module))
                .collect(),
            structs: (self.mir_struct_order().into_iter())
                .map(|id| hir.in_core(self.struct_def(id).module))
                .collect(),
            bit_structs: (hir.bit_structs.iter())
                .map(|s| hir.in_core(s.module))
                .collect(),
            enums: hir.enums.iter().map(|e| hir.in_core(e.module)).collect(),
            peripheral_types: (hir.peripheral_types.iter())
                .map(|p| hir.in_core(p.module))
                .collect(),
            peripherals: (hir.peripherals.iter())
                .map(|p| hir.in_core(p.module))
                .collect(),
            statics: (hir.statics.iter().map(|s| hir.in_core(s.module)))
                .chain(self.byte_strings_in_core.iter().copied())
                .collect(),
        }
    }

    /// The MIR of the whole program, in source order. The program must have
    /// been lowered without errors.
    pub fn into_mir(mut self) -> Mir {
        let structs = (self.mir_struct_order().into_iter())
            .map(|id| self.mir_struct(id))
            .collect();
        let order = self.canonical_order();
        for &id in &order {
            self.mir_instance(id);
        }
        let handlers = self.handlers();
        // The declared enums, then the `Option(T)` and `Result(T, E)` the
        // program uses and the enums that functions made, by name (ADR 0045,
        // 0129).
        let ids = self.mir_enum_order();
        let enums = ids
            .into_iter()
            .map(|id| {
                let def = self.enum_def(id);
                let mir_def = def.ty.payloads.then(|| self.mir_enum(id));
                mir::Enum {
                    name: def.name.clone(),
                    int: def.ty.int,
                    def: mir_def,
                    variants: def
                        .variants
                        .iter()
                        .enumerate()
                        .map(|(index, variant)| {
                            let value = self
                                .discriminant(id, index as u32)
                                .expect("every variant of a program without errors has a value");
                            // The list and the type agree (ADR 0104): the
                            // type stores every value of such a program.
                            if let Some(e) = mir_def {
                                debug_assert_eq!(
                                    e.def().variants()[index].value.get(),
                                    Some(&value),
                                    "the MIR type of `{}` stores the value of `{}`",
                                    def.name,
                                    variant.name
                                );
                            }
                            (variant.name.clone(), value)
                        })
                        .collect(),
                }
            })
            .collect();
        let bit_structs = (0..self.hir.bit_structs.len())
            .map(|id| {
                let id = BitStructId(id as u32);
                let layout = self
                    .bit_layout(id)
                    .expect("every bit-field struct of a program without errors has its bits");
                let hir = self.hir;
                let def = hir.bit_struct(id);
                let fields = (def.fields.iter().zip(&layout.fields))
                    .map(|(field, bits)| {
                        let (low, high) =
                            bits.expect("every field of a program without errors has its bits");
                        let ty = self.normalize(field.ty);
                        mir::BitField {
                            name: field.name.clone(),
                            ty: self.mir_ty(ty),
                            low,
                            high,
                            access: field.access.map(|(mode, _)| mode.words()),
                        }
                    })
                    .collect();
                mir::BitStruct {
                    name: def.path.clone(),
                    int: def.ty.int,
                    fields,
                }
            })
            .collect();
        let mut statics: Vec<mir::Static> = (0..self.hir.statics.len())
            .map(|id| {
                let id = StaticId(id as u32);
                // An `extern static` is only declared.
                let value = match self.hir.static_(id).init {
                    Some(_) => self
                        .static_value(id)
                        .expect("every static of a program without errors has a value"),
                    None => ConstValue {
                        bytes: Vec::new(),
                        relocations: Vec::new(),
                    },
                };
                mir::Static {
                    def: self.mir_static(id),
                    bytes: value.bytes,
                    align: self
                        .static_align(id)
                        .expect("every static of a program without errors has an alignment"),
                    relocations: value.relocations,
                }
            })
            .collect();
        // Numbered after the statics, so each is at the index of its id.
        statics.extend(self.byte_strings.iter().map(|&def| mir::Static {
            def,
            bytes: def.def().byte_string.clone().expect("a byte string"),
            align: 1,
            relocations: Vec::new(),
        }));
        let peripheral_types = (0..self.hir.peripheral_types.len())
            .map(|id| {
                let id = PeripheralTypeId(id as u32);
                self.peripheral_layout(id)
                    .expect("every peripheral type of a program without errors has a layout");
                self.mir_peripheral_type(id)
            })
            .collect();
        let peripherals = (0..self.hir.peripherals.len())
            .map(|id| self.mir_peripheral(PeripheralId(id as u32)))
            .collect();
        let memory = self.hir.memory.as_ref().map(|_| {
            self.memory_map()
                .expect("every value of a program without errors is computed")
        });
        // Until here a body is numbered as its instance is; the final numbers
        // are those of the canonical order.
        let mut numbers = vec![BodyId(u32::MAX); self.fn_instances.len()];
        for (number, id) in order.iter().enumerate() {
            numbers[id.0 as usize] = BodyId(number as u32);
        }
        let entry = self.fn_body_id(self.hir.entry);
        let panic = self.fn_body_id(self.hir.panic);
        let reset = self.fn_body_id(self.hir.reset);
        let critical_enter = self.fn_body_id(self.hir.critical_enter);
        let critical_exit = self.fn_body_id(self.hir.critical_exit);
        let bodies: Vec<mir::Body> = self
            .bodies
            .0
            .into_iter()
            .map(|body| match body {
                State::Done(Some(body)) => Rc::unwrap_or_clone(body),
                _ => unreachable!("every body of a well-typed program is built"),
            })
            .collect();
        // The `#[export]` functions of `core` (`runtime`, with a symbol that
        // is no path) but `_start` (ADR 0123).
        let inserted = (bodies.iter().enumerate())
            .filter(|(id, body)| {
                body.runtime && !body.name.contains('.') && *id != reset.0 as usize
            })
            .map(|(id, _)| BodyId(id as u32))
            .collect();
        let mut mir = Mir {
            structs,
            bit_structs,
            enums,
            peripheral_types,
            peripherals,
            data: self.data,
            statics,
            bodies,
            entry,
            panic,
            reset: Some(reset),
            critical_enter: Some(critical_enter),
            critical_exit: Some(critical_exit),
            inserted,
            handlers,
            vector_table: self.vector_table,
            memory,
        };
        mir.renumber_bodies(&numbers);
        mir::assert_valid_program(&mir);
        mir
    }

    /// The program's interrupt handlers, in the order of their bodies, each
    /// with its vector and the word of the table that holds it. The program
    /// must have been checked without errors: a handler at the chip's list on
    /// a target whose interrupts are no vectors, and a value the table cannot
    /// hold, are errors of the type checker.
    fn handlers(&mut self) -> Vec<mir::Handler> {
        let hir = self.hir;
        let target = self.target;
        let mut handlers = Vec::new();
        for &id in &hir.handlers {
            let hir::FnKind::Interrupt(vector) = hir.fn_(id).kind else {
                continue;
            };
            // The chip's interrupts are all maskable (ADR 0089).
            let word = if hir.is_core_vector(vector) {
                target
                    .vector(hir.vector_name(vector))
                    .map(|v| (v.word, v.kind))
            } else {
                let value = self.discriminant(vector.enum_id, vector.variant);
                (target.external_vectors.zip(value)).map(|(lines, value)| {
                    (
                        lines.first_word + value as u32,
                        target::VectorKind::Maskable,
                    )
                })
            };
            let Some((word, kind)) = word else {
                unreachable!(
                    "a handler of a program without errors has a word of its target's table"
                )
            };
            handlers.push(mir::Handler {
                vector: hir.vector_path(vector),
                word,
                kind,
                body: self.fn_body_id(id),
            });
        }
        handlers
    }

    /// The vector table of the target (ADR 0085): for each word, the handler
    /// of its vector, or a default handler that calls the panic function. On
    /// ARMv7-M the words 0 and 1 are the stack and the reset entry, and the
    /// words the architecture reserves are 0, and with the chip's list the
    /// table goes on with a word per line, up to the list's largest value
    /// (ADR 0090), a line the list does not name having the default handler
    /// `other`; on RISC-V every word is a cause
    /// (the exceptions, then the interrupts, then any other), and a cause
    /// `Vector` has no variant for shares the default handler `other`, whose
    /// message is `unknown`.
    fn make_vector_table(&mut self) -> VectorTable {
        let handlers = self.handlers();
        let target = self.target;
        // With a parameter, each vector has a default handler of its own,
        // passing its name; without, one serves all of them, and no
        // information is built (ADR 0053).
        let with_info = self.takes_panic_info();
        let mut defaults: Vec<DefaultHandler> = Vec::new();
        let mut words = Vec::new();
        // With the chip's list, the table runs to its largest value (ADR 0090).
        let lines = self.chip_lines().unwrap_or_default();
        let total = self.chip_table_words().unwrap_or(target.table_words);
        for word in 0..total {
            let vector = target.vectors.iter().find(|vector| vector.word == word);
            // `Some(Some(variant))` at a line the list names, `Some(None)` at
            // one it leaves out, `None` before the lines.
            let line = (target.external_vectors)
                .filter(|external| word >= external.first_word)
                .map(|external| {
                    lines
                        .iter()
                        .find(|&&(v, _)| v == word - external.first_word)
                });
            let word = match (target.arch, word, vector, line) {
                (Arch::Armv7m, 0, ..) => VectorWord::StackEnd,
                (Arch::Armv7m, 1, ..) => VectorWord::Reset,
                (Arch::Armv7m, _, None, None) => VectorWord::Reserved,
                (_, word, vector, line) => {
                    let handler = handlers.iter().find(|h| h.word == word);
                    match handler {
                        Some(handler) => VectorWord::Handler(handler.body),
                        None if with_info => {
                            // A line has a function of its own under the prefix
                            // `irq_`, which a `Vector` of that name does not have;
                            // the words with no variant share one function.
                            let (name, message) = match (vector, line) {
                                (Some(vector), _) => (vector.name.to_owned(), vector.name),
                                (None, Some(Some((_, variant)))) => {
                                    (format!("irq_{variant}"), variant.as_str())
                                }
                                _ => ("other".to_owned(), "unknown"),
                            };
                            let symbol = format!("__erebos_unhandled_{name}");
                            match defaults.iter().position(|d| d.symbol == symbol) {
                                Some(index) => VectorWord::Default(index),
                                None => {
                                    let info = self.unhandled_info(message);
                                    defaults.push(DefaultHandler {
                                        symbol,
                                        info: Some(info),
                                    });
                                    VectorWord::Default(defaults.len() - 1)
                                }
                            }
                        }
                        None => {
                            if defaults.is_empty() {
                                defaults.push(DefaultHandler {
                                    symbol: "__erebos_unhandled".to_owned(),
                                    info: None,
                                });
                            }
                            VectorWord::Default(0)
                        }
                    }
                }
            };
            words.push(word);
        }
        VectorTable { words, defaults }
    }
}

/// Whether `outer` holds `inner`, in one file.
fn contains(outer: Span, inner: Span) -> bool {
    outer.file == inner.file && outer.lo <= inner.lo && inner.hi <= outer.hi
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::DEFAULT;

    /// What every program of these tests ends with.
    const ENTRY: &str = "entry fn main() -> ! { loop {} }
panic fn on_panic() -> ! { loop {} }
";

    /// Type checks `source`, and lowers it to MIR if `lower`, and runs `f` on
    /// the queries. The program has no errors.
    fn queried<R>(source: &str, lower: bool, f: impl FnOnce(&mut Queries<'_>) -> R) -> R {
        let source: &'static str = Box::leak(
            format!(
                "{source}
{ENTRY}"
            )
            .into_boxed_str(),
        );
        let hir = crate::driver::hir_of(source).expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        queries.check_all();
        if lower {
            queries.lower_all();
        }
        let diags = std::mem::take(&mut queries.diags).into_vec();
        let codes: Vec<_> = diags.iter().map(|d| (d.code, d.message.as_str())).collect();
        assert!(codes.is_empty(), "the program has errors: {codes:?}");
        f(&mut queries)
    }

    /// The height of the greatest result that `which` picks.
    fn highest(queries: &Queries<'_>, which: impl Fn(Need) -> bool) -> u32 {
        let heights = queries.needs.heights();
        (queries.needs.nodes().iter().zip(heights))
            .filter(|&(&need, _)| which(need))
            .map(|(_, height)| height)
            .max()
            .unwrap_or(0)
    }

    /// The height of `need`, which the program asked for.
    fn height(queries: &Queries<'_>, need: Need) -> u32 {
        let found = queries.needs.nodes().iter().position(|&node| node == need);
        queries.needs.heights()[found.expect("the result was asked for")]
    }

    fn members(need: Need) -> bool {
        matches!(need, Need::Item(Item::Members(_)))
    }

    fn values(need: Need) -> bool {
        matches!(need, Need::Item(Item::Value(_)))
    }

    /// `count` items numbered from 1, the last one told so, one after the
    /// other.
    fn chain(count: u32, item: impl Fn(u32, bool) -> String) -> String {
        let items: Vec<String> = (1..=count).map(|n| item(n, n == count)).collect();
        items.join(
            "
",
        )
    }

    /// The program of a chain of `count` makers, each made by `maker` from the
    /// number of the next, and a constant that makes the first.
    fn makers(count: u32, maker: impl Fn(u32, bool) -> String) -> String {
        let makers = chain(count, maker);
        format!(
            "{makers}
const Start: type = M1();"
        )
    }

    /// Two requests for the same instance give one id, so one check and one
    /// body (ADR 0126): the instance of a function without arguments is the
    /// function's own, made once, and another function's is another.
    #[test]
    fn interning_the_same_instance_twice_gives_one_id() {
        let hir = crate::driver::hir_of(
            "fn one() -> u32 { 1 }\n\
             fn two() -> u32 { 2 }\n\
             entry fn main() -> ! { loop {} }\n\
             panic fn on_panic() -> ! { loop {} }\n",
        )
        .expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        let made = queries.fn_instances.len();
        let (one, two) = (FnId(0), FnId(1));
        let first = queries.intern_instance(Instance {
            fn_id: one,
            args: Vec::new(),
        });
        let again = queries.intern_instance(Instance {
            fn_id: one,
            args: Vec::new(),
        });
        let other = queries.intern_instance(Instance {
            fn_id: two,
            args: Vec::new(),
        });
        assert_eq!(first, again);
        assert_eq!(first, queries.own_instance(one));
        assert_ne!(first, other);
        assert_eq!(other, queries.own_instance(two));
        assert_eq!(queries.instance_fn(other), two);
        assert_eq!(queries.fn_instances.len(), made);
        // The tables, the check and the body of each are kept apart.
        assert_eq!(queries.tables.0.len(), made);
        assert_eq!(queries.checked.0.len(), made);
        assert_eq!(queries.bodies.0.len(), made);
    }

    /// `Option(T)` and `Result(T, E)` are made from the definitions in `core`
    /// (ADR 0139): the variants, their values and the tag type are those
    /// written there, the payload types are the arguments they name, equal
    /// arguments give one type, and no instance of the function is interned,
    /// so the type is no level of a chain and is not counted.
    #[test]
    fn option_and_result_are_made_from_the_definitions_in_core() {
        let hir = crate::driver::hir_of(
            "entry fn main() -> ! { loop {} }
             panic fn on_panic() -> ! { loop {} }
",
        )
        .expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        let instances = queries.fn_instances.len();
        let applied = |builtin, args: Vec<hir::Ty>| hir::Ty::applied(builtin, args);
        let (u8_ty, u32_ty) = (hir::Ty::Int(hir::IntTy::U8), hir::Ty::Int(hir::IntTy::U32));
        let option = queries.normalize(applied(BuiltinEnum::Option, vec![u8_ty]));
        let again = queries.normalize(applied(BuiltinEnum::Option, vec![u8_ty]));
        let other = queries.normalize(applied(BuiltinEnum::Option, vec![u32_ty]));
        let result = queries.normalize(applied(BuiltinEnum::Result, vec![u8_ty, u32_ty]));
        assert_eq!(option, again);
        assert_ne!(option, other);
        let (hir::Ty::Enum(option), hir::Ty::Enum(result)) = (option, result) else {
            panic!("they are enums");
        };
        let shown = |def: &EnumDef| -> Vec<(String, u64, Vec<hir::Ty>)> {
            def.variants
                .iter()
                .map(|variant| {
                    let VariantValue::Known(value) = variant.value else {
                        panic!("the values are known");
                    };
                    let payload = variant.payload.iter().map(|value| value.ty).collect();
                    (variant.name.clone(), value, payload)
                })
                .collect()
        };
        let def = queries.enum_def(option.id);
        assert_eq!(def.name, "Option(u8)");
        assert!(def.of_core() && def.ty.payloads);
        assert_eq!(def.ty.int, hir::IntTy::U8);
        assert_eq!(
            shown(def),
            [
                ("None".to_owned(), 0, vec![]),
                ("Some".to_owned(), 1, vec![u8_ty])
            ]
        );
        let def = queries.enum_def(result.id);
        assert_eq!(def.name, "Result(u8, u32)");
        assert_eq!(
            shown(def),
            [
                ("Ok".to_owned(), 0, vec![u8_ty]),
                ("Err".to_owned(), 1, vec![u32_ty])
            ]
        );
        assert_eq!(queries.builtin_enum(option.id), Some(BuiltinEnum::Option));
        assert_eq!(queries.builtin_enum(result.id), Some(BuiltinEnum::Result));
        assert_eq!(
            queries.try_variants(result.id),
            Some((BuiltinEnum::Result, 0, 1))
        );
        assert_eq!(
            queries.try_variants(option.id),
            Some((BuiltinEnum::Option, 1, 0))
        );
        // No instance of `core::Option` or `core::Result` is interned, and no
        // enum of the program is taken for one.
        assert_eq!(queries.fn_instances.len(), instances);
        assert!(queries.made_enum_index(option.id).is_none());
        assert_eq!(queries.instances_by_name().len(), 3);
    }

    /// The validator runs on every body as it is built, `comptime` ones
    /// included, through the queries and not by being called (ADR 0095,
    /// point 1), and the program once `into_mir` assembles it (point 2):
    /// valid MIR passes silently, so only the counts tell.
    #[test]
    fn every_body_built_is_validated() {
        let hir = crate::driver::hir_of(
            "const K: u32 = 21;\n\
             fn twice(x: u32) -> u32 { x * 2 }\n\
             entry fn main() -> ! { let a: u32 = comptime twice(K); loop {} }\n\
             panic fn on_panic() -> ! { loop {} }\n",
        )
        .expect("the program is well formed");
        let before = mir::bodies_checked();
        let programs = mir::programs_checked();
        let mut queries = Queries::new(&hir, DEFAULT);
        queries.check_all();
        queries.lower_all();
        assert!(!queries.diags.has_errors());
        let validated = mir::bodies_checked() - before;
        // The bodies of the program, `core` and the constants, then the
        // body of the one `comptime` expression, which is run and dropped.
        assert_eq!(mir::programs_checked(), programs);
        let mir = queries.into_mir();
        assert_eq!(validated, mir.bodies.len() + 1);
        // `into_mir` validates the program it assembles (point 2), which
        // checks each of its bodies again.
        assert_eq!(mir::programs_checked(), programs + 1);
        assert_eq!(mir::bodies_checked() - before, validated + mir.bodies.len());
    }

    // The rows of the table of ADR 0141, "Height": a chain of items that each
    // need the next, the last one needing no evaluation, is as high as the
    // number of evaluations an item counts says. Each test is one row.

    const ITEMS: u32 = 6;

    fn constants(need: Need) -> bool {
        matches!(need, Need::Item(Item::Const(_)))
    }

    fn statics(need: Need) -> bool {
        matches!(need, Need::Item(Item::Static(_)))
    }

    fn comptimes(need: Need) -> bool {
        matches!(need, Need::Item(Item::Comptime(..)))
    }

    /// A constant that names the next, directly and through a function; a
    /// static that reads a constant (and one that reads a static) has the
    /// height of the chain it names, plus its own.
    #[test]
    fn constants_and_statics_count_one_each() {
        let direct = chain(ITEMS, |n, last| match last {
            true => format!("const A{n}: usize = 1;"),
            false => format!("const A{n}: usize = A{} + 0;", n + 1),
        });
        queried(&format!("{direct}\nstatic S: usize = A1;"), false, |q| {
            assert_eq!(highest(q, constants), ITEMS);
            assert_eq!(highest(q, statics), ITEMS + 1);
        });
        let through = chain(ITEMS, |n, last| match last {
            true => format!("const A{n}: usize = 1;"),
            false => format!(
                "const A{n}: usize = g{n}();\nfn g{n}() -> usize {{ A{} }}",
                n + 1
            ),
        });
        queried(&through, false, |q| {
            assert_eq!(highest(q, constants), ITEMS)
        });
        let chained = chain(ITEMS, |n, last| match last {
            true => format!("static S{n}: usize = 1;"),
            false => format!("static S{n}: usize = S{};", n + 1),
        });
        queried(&chained, false, |q| assert_eq!(highest(q, statics), ITEMS));
    }

    /// A `comptime` expression in a function that the one before calls.
    #[test]
    fn a_comptime_expression_counts_one() {
        let source = chain(ITEMS, |n, last| match last {
            true => format!("fn f{n}() -> usize {{ comptime 1 }}"),
            false => format!("fn f{n}() -> usize {{ comptime f{}() }}", n + 1),
        });
        queried(&source, false, |q| assert_eq!(highest(q, comptimes), ITEMS));
    }

    /// An argument of a `comptime` parameter.
    #[test]
    fn an_argument_counts_one() {
        let source = chain(ITEMS, |n, last| match last {
            true => format!("fn f{n}() -> usize {{ id(1) }}"),
            false => format!("fn f{n}() -> usize {{ id(f{}()) }}", n + 1),
        });
        let source = format!("fn id(comptime N: usize) -> usize {{ N }}\n{source}");
        queried(&source, false, |q| assert_eq!(highest(q, comptimes), ITEMS));
    }

    /// An array length that calls the function the next length is in.
    #[test]
    fn a_length_counts_one() {
        let source = chain(ITEMS, |n, last| match last {
            true => format!("fn f{n}() -> usize {{ let a: [u8; 1 + 0] = [0; 1 + 0]; 0 }}"),
            false => format!(
                "fn f{n}() -> usize {{ let a: [u8; f{0}()] = [0; f{0}()]; 0 }}",
                n + 1
            ),
        });
        queried(
            &format!("{source}\nconst Start: usize = f1();"),
            false,
            |q| {
                assert_eq!(highest(q, values), ITEMS);
            },
        );
    }

    /// A type computed in a type function, which the one before calls.
    #[test]
    fn a_type_counts_one() {
        let source = chain(ITEMS, |n, last| match last {
            true => format!("fn f{n}() -> type {{ let x: Leaf() = 0; u8 }}"),
            false => format!("fn f{n}() -> type {{ let x: f{}() = 0; u8 }}", n + 1),
        });
        let source = format!("fn Leaf() -> type {{ u8 }}\n{source}\nconst Start: type = f1();");
        queried(&source, false, |q| assert_eq!(highest(q, values), ITEMS));
    }

    /// The signature of a function whose parameter's type calls the next.
    #[test]
    fn a_signature_counts_one() {
        let source = chain(ITEMS, |n, last| match (n, last) {
            (_, true) => format!("fn S{n}(comptime n: usize, comptime x: Leaf()) -> type {{ u8 }}"),
            (1, _) => format!(
                "fn S{n}(comptime n: usize, comptime x: S{}(n, 0)) {{}}",
                n + 1
            ),
            _ => format!(
                "fn S{n}(comptime n: usize, comptime x: S{}(n, 0)) -> type {{ u8 }}",
                n + 1
            ),
        });
        let source = format!("fn Leaf() -> type {{ u8 }}\n{source}\nfn root() {{ S1(1, 0); }}");
        queried(&source, false, |q| {
            let signatures = highest(q, |need| matches!(need, Need::Signature(_)));
            assert_eq!(signatures, ITEMS);
            assert_eq!(highest(q, values), ITEMS);
        });
    }

    /// A maker with a field that holds the next type, by value or behind a
    /// pointer.
    #[test]
    fn a_field_counts_one() {
        for held in ["M@()", "*const M@()"] {
            let source = makers(ITEMS, |n, last| match last {
                true => format!("fn M{n}() -> type {{ struct {{ x: u8 }} }}"),
                false => {
                    let field = held.replace('@', &(n + 1).to_string());
                    format!("fn M{n}() -> type {{ struct {{ x: {field} }} }}")
                }
            });
            queried(&source, false, |q| {
                assert_eq!(highest(q, members), ITEMS, "{held}")
            });
        }
    }

    /// A maker with a length, an `#[align(N)]`, a variant's value or a
    /// condition of `#[copy]` that needs the next type's members: 2 an item,
    /// and the last, a struct that computes nothing, 1. The last item cannot
    /// be an enum: the value of each of its variants is evaluated, a literal
    /// included.
    #[test]
    fn what_needs_the_next_members_counts_two() {
        let makers_with = |attr: &str, body: &str| {
            makers(ITEMS, |n, last| match last {
                true => format!("fn M{n}() -> type {{ struct {{ x: u8 }} }}"),
                false => {
                    let next = (n + 1).to_string();
                    let (attr, body) = (attr.replace('@', &next), body.replace('@', &next));
                    format!("fn M{n}() -> type {{ {attr} {body} }}")
                }
            })
        };
        let cases = [
            (
                "a length",
                makers_with("", "struct { x: [u8; size_of(M@())] }"),
            ),
            (
                "an alignment",
                makers_with("#[align(size_of(M@()))]", "struct { x: u8 }"),
            ),
            (
                "a copy condition",
                makers_with("#[copy(size_of(M@()) == 1)]", "struct { x: u8 }"),
            ),
            (
                "a variant",
                makers_with("", "enum: u8 { A = size_of(M@()) as u8 }"),
            ),
        ];
        for (what, source) in cases {
            queried(&source, false, |q| {
                assert_eq!(highest(q, members), 2 * ITEMS - 1, "{what}");
            });
        }
    }

    /// Made types that point to each other count one a type, whatever their
    /// fields: a ring of N has a height of N + 1, the field types being
    /// evaluations that need nothing.
    #[test]
    fn a_ring_of_made_types_counts_one_a_type() {
        for fields in 1..=2 {
            let source = makers(ITEMS, |n, _| {
                let next = n % ITEMS + 1;
                let fields: Vec<String> = (0..fields)
                    .map(|field| format!("f{field}: *const M{next}()"))
                    .collect();
                format!("fn M{n}() -> type {{ struct {{ {} }} }}", fields.join(", "))
            });
            queried(&source, false, |q| {
                assert_eq!(highest(q, members), ITEMS + 1, "{fields} fields");
            });
        }
    }

    /// A ring of statics that point to each other by address needs no value:
    /// each is an evaluation of its own, of height 1.
    #[test]
    fn statics_that_point_to_each_other_need_no_value() {
        let source = chain(ITEMS, |n, _| {
            let next = n % ITEMS + 1;
            format!("static S{n}: Node = Node {{ next: &raw const S{next}, value: {n} }};")
        });
        let source = format!("struct Node {{ next: *const Node, value: u32 }}\n{source}");
        queried(&source, true, |q| {
            let found = q.needs.nodes().iter().filter(|&&need| statics(need));
            assert_eq!(found.count(), ITEMS as usize);
            assert_eq!(highest(q, statics), 1);
        });
    }

    /// What a result needs is recorded when it is found as when it is
    /// computed: the second of two bodies that use a constant needs what the
    /// constant needs, which it did not compute.
    #[test]
    fn a_need_found_in_a_cache_is_recorded() {
        let constants = chain(ITEMS, |n, last| match last {
            true => format!("const A{n}: usize = 1;"),
            false => format!("const A{n}: usize = A{} + 0;", n + 1),
        });
        let source =
            format!("{constants}\nfn first() -> usize {{ A1 }}\nfn second() -> usize {{ A1 }}");
        queried(&source, true, |q| {
            let body = |q: &Queries<'_>, name: &str| {
                let (id, _) = (q.hir.fns())
                    .find(|(_, f)| f.path == name)
                    .expect("a function");
                Need::Item(Item::Body(q.own_instance(id)))
            };
            let (first, second) = (body(q, "first"), body(q, "second"));
            assert_eq!(height(q, first), ITEMS);
            assert_eq!(height(q, second), ITEMS);
        });
    }

    /// A chain of 70 generic makers, each with a length that is the size of
    /// the next, and a constant that makes the first, which puts the last
    /// past depth 64 (ADR 0126); with `mid`, one that makes the 35th, whose
    /// path to the last is shorter.
    fn generic_makers(mid: bool) -> String {
        let makers = chain(70, |n, last| match last {
            true => format!("fn M{n}(comptime T: type) -> type {{ struct {{ v: T }} }}"),
            false => format!(
                "fn M{n}(comptime T: type) -> type {{ struct {{ b: [u8; size_of(M{}(T))] }} }}",
                n + 1
            ),
        });
        let mid = if mid {
            "
const Mid: usize = size_of(M35(u8));"
        } else {
            ""
        };
        format!(
            "{makers}
const Far: usize = size_of(M1(u8));{mid}"
        )
    }

    /// How many times the loop checked an instance, and whether the instance
    /// it is, or is part of, is held at the end.
    type Checks = (usize, bool);

    /// How many times the loop of `check_all` checked each generic instance
    /// that is a whole (a function's) and each that is a part of one (the
    /// body of a length or a type written in it), and whether the whole is
    /// held at the end.
    fn loop_checks(q: &Queries<'_>) -> (Vec<Checks>, Vec<Checks>) {
        let (mut wholes, mut parts) = (Vec::new(), Vec::new());
        for index in 0..q.fn_instances.len() {
            let id = InstanceId(index as u32);
            if !q.is_generic_instance(id) {
                continue;
            }
            let count = q
                .loop_checks
                .iter()
                .filter(|&&checked| checked == id)
                .count();
            match q.generic_instance(id) {
                Some(whole) if whole != id => parts.push((count, q.held[whole])),
                _ => wholes.push((count, q.held[id])),
            }
        }
        (wholes, parts)
    }

    /// An instance that is released, and the parts of it that the loop passed
    /// while it was held, are each checked once by the loop (ADR 0142).
    #[test]
    fn a_released_instance_has_its_parts_checked_once() {
        queried(&generic_makers(true), false, |q| {
            let (wholes, parts) = loop_checks(q);
            assert_eq!(wholes.len(), 70);
            assert!(parts.len() >= 69, "a length for each maker but the last");
            assert!(wholes.iter().all(|&(count, held)| count == 1 && !held));
            assert!(parts.iter().all(|&(count, held)| count == 1 && !held));
            // A part is checked after the instance it is part of, released
            // or not.
            let at = |id: InstanceId| q.loop_checks.iter().position(|&c| c == id);
            for index in 0..q.fn_instances.len() {
                let id = InstanceId(index as u32);
                let whole = q.generic_instance(id).filter(|&whole| whole != id);
                if let (Some(whole), true) = (whole, q.is_generic_instance(id)) {
                    assert!(
                        at(whole) < at(id),
                        "{} before its part",
                        q.instance_name(whole)
                    );
                }
            }
        });
    }

    /// While an instance is held, neither it nor its parts are checked by the
    /// loop, and a chain whose instances stay held is checked up to the depth.
    #[test]
    fn the_parts_of_an_instance_that_stays_held_are_not_checked() {
        let source = Box::leak(
            format!(
                "{}
{ENTRY}",
                generic_makers(false)
            )
            .into_boxed_str(),
        );
        let hir = crate::driver::hir_of(source).expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        queries.check_all();
        let (wholes, parts) = loop_checks(&queries);
        let held = wholes.iter().filter(|&&(_, held)| held).count();
        assert_eq!(held, 70 - 64, "M65 to M70");
        assert!(
            wholes
                .iter()
                .all(|&(count, held)| count == usize::from(!held))
        );
        assert!(
            parts
                .iter()
                .all(|&(count, held)| count == usize::from(!held))
        );
        assert!(parts.iter().any(|&(_, held)| held));
    }
}
