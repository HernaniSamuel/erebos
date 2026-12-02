//! On-demand compilation (ADR 0028). Type checking, layouts, MIR and
//! compile-time values are computed per item when first needed, remembered,
//! and protected against cycles; the driver then asks for every item, so
//! the whole program is still compiled.

use std::collections::HashMap;
use std::rc::Rc;

use crate::diag::Diagnostics;
use crate::eval::ConstValue;
use crate::hir::{
    self, BitStructId, BuiltinEnum, Comptime, ConstId, EnumDef, EnumId, ExprId, FnId, Hir,
    PeripheralTypeId, StaticId, StructDef, StructId,
};
use crate::layout::{BitLayout, Composite, EnumLayout, PeripheralLayout, StructLayout};
use crate::mir::{
    self, ConstData, DataId, EnumRef, PeripheralRef, PeripheralTypeRef, StaticRef, StructRef,
    VectorTable,
};
use crate::span::Span;
use crate::target::Target;
use crate::ty::{self, Tables};

mod bit_struct;
mod check;
mod composite;
mod computed;
mod copy;
mod functions;
mod hardware;
mod instances;
mod layouts;
mod lower;
mod made;
mod needs;
mod nesting;
mod program;
mod progress;
mod tests;
mod values;

pub(crate) use bit_struct::{bit_count, max_value};
pub use computed::{MemberCall, NoAnswer};
use needs::Needs;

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
    /// Whether a list of `comptime` arguments meets the requirements of its
    /// function, asked in the signature with all of them (ADR 0149).
    Requirements(SignatureId),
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
        Some(Comptime::Requirement) => "this requirement".to_owned(),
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
/// never instantiated gets name resolution only. What is written in a branch
/// of an `if comptime` is in neither: it is the branch's (ADR 0143).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportScope {
    Outside,
    Within(FnId),
    /// What is written in the members of a made type (ADR 0129), which
    /// belongs to neither of the others: its instance reports it when it
    /// computes them.
    Members(hir::MadeTypeId),
    /// What is written in a part of a generic function that a signature of
    /// it computes, at this span: the type of one `comptime` parameter, which
    /// is reported when it is computed (ADR 0136), or a requirement, reported
    /// when it is checked (ADR 0149). It is in no instance.
    InSignature(Span),
    /// What is written in the branch of an `if comptime` at this span,
    /// outside the branches inside it (ADR 0143). It is reported when the
    /// branch is taken: by the check of the body that holds the `if`, or, for
    /// a branch written in the members of a made type, by the type's
    /// instance, when it computes them.
    Branch(Span),
}

/// The most instances of generic functions a program may make (ADR 0126).
const MAX_INSTANCES: usize = 10_000;

/// The most signatures of generic functions a program may make, counted apart
/// from the instances (ADR 0146).
const MAX_SIGNATURES: usize = 100_000;

/// The greatest height an evaluation may have: how many evaluations may need
/// each other, one after the other (ADR 0141).
const MAX_NESTING: usize = 256;

/// What computes the type of a `comptime` parameter of a generic function
/// from the arguments of the `comptime` parameters before it (ADR 0136, "The
/// signature as a level of a chain"), or, with all the arguments, the
/// requirements of the function (ADR 0149): the function and those arguments.
/// It is a node of the graph of calls besides the instances, and no instance:
/// it is never held, counted, compiled or dumped, so it is kept in a table
/// of its own.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Signature {
    fn_id: FnId,
    args: Vec<InstanceArg>,
}

/// What the requirements of a generic function say of a list of its
/// `comptime` arguments (ADR 0149).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Every requirement is `true`.
    Met,
    /// The requirement with this index is `false`, and those before it are
    /// `true`: each call that asks reports it.
    NotMet(usize),
    /// A requirement failed, or could not be asked: what made it fail is
    /// reported, and no call reports anything more.
    Failed,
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
    /// Whether this is a body of a type of a function of a made type that is
    /// computed in the function's signature with all its arguments, for a
    /// query (ADR 0148). The instance of the function computes the same type
    /// in a body of its own, with the same arguments, so that what each one
    /// reports and calls is its own, whichever is computed first.
    pub queried: bool,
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
    /// The verdict on the requirements of each signature with all the
    /// `comptime` arguments that was asked for one, once it has it: while it
    /// is evaluated, `Item::Requirements` is in progress (ADR 0149).
    verdicts: HashMap<SignatureId, Verdict>,
    /// The limit on signatures (ADR 0146): `MAX_SIGNATURES`, which only a
    /// test lowers.
    max_signatures: usize,
    /// Every call of a checked body that names an instance of a generic
    /// function, or the signature of a `comptime` parameter, and every call
    /// that a signature's type holds.
    edges: Vec<Edge>,
    /// The instances of generic functions made so far, in total and by
    /// function.
    made: usize,
    made_of: HashMap<FnId, usize>,
    /// The limit on instances or that on signatures was reached, and
    /// reported: no instance and no signature is made, and no instance is
    /// checked or released (ADR 0126, 0146).
    stopped: bool,
    /// Whether a call of a generic function in a checked body made no
    /// instance, which has an error reported once `check_all` has ended.
    pub no_instance: bool,
    /// The `comptime` arguments of the code being checked or built, which
    /// give the types and lengths computed at compile time that are part of
    /// a generic function their values (ADR 0126). Empty outside an instance.
    context: Vec<InstanceArg>,
    /// Whether the context is that of a type of a function of a made type
    /// that a query computes in a signature (ADR 0148): the bodies computed
    /// for it are then instances of their own (`Instance::queried`).
    queried: bool,
    /// Whether a rule on where a type may be written is broken in a type that
    /// a query computed, by the signature and the span of the type, once the
    /// rules were applied to it (ADR 0148).
    queried_parts: HashMap<(SignatureId, Span), bool>,
    /// For each generic function, the indices in `Hir::computed_uses` of the
    /// types computed from its parameters, which each instance reports.
    generic_uses: HashMap<FnId, Vec<usize>>,
    /// The span of each generic function, to tell what is written in one.
    generic_spans: Vec<(Span, FnId)>,
    /// The `unsafe` blocks of generic functions, with whether some instance
    /// uses each (ADR 0127), and the branches of an `if comptime` inside each
    /// that no instance has checked (ADR 0143).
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
    /// The arrays and slices of linear elements reported so far, each once
    /// (ADR 0101).
    pub linear_arrays: ty::LinearArrays,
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
            verdicts: HashMap::new(),
            max_signatures: MAX_SIGNATURES,
            edges: Vec::new(),
            made: 0,
            made_of: HashMap::new(),
            stopped: false,
            no_instance: false,
            context: Vec::new(),
            queried: false,
            queried_parts: HashMap::new(),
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
            linear_arrays: ty::LinearArrays::default(),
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
                    queried: false,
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
}

/// Whether `outer` holds `inner`, in one file.
fn contains(outer: Span, inner: Span) -> bool {
    outer.file == inner.file && outer.lo <= inner.lo && inner.hi <= outer.hi
}
