//! The layouts of structs (ADR 0022) and of enums with payloads (ADR 0039).
//!
//! A struct holds structs, which hold structs: the layout of one needs the
//! layout of the next. They are laid out from an explicit list of the types
//! being laid out, not by one call of Rust for each, so that a chain of any
//! length is laid out in the stack of one call (ADR 0129; the walks keep
//! their own list of types to visit). Each type on the list keeps where it
//! stopped: the field whose layout it waits for, and what the fields before
//! it gave. What is computed, reported and in what order is what recursion
//! gave.

use crate::diag::Diagnostic;
use crate::hir::{self, EnumDef, EnumId, StructDef, StructId};
use crate::layout::{self, Composite, EnumLayout, Layout, MAX_SIZE, StructLayout};
use crate::span::Span;

use super::needs::Need;
use super::{Item, Queries, State};

/// A struct being laid out: its fields up to `next` are done.
struct StructFrame<'h> {
    id: StructId,
    def: &'h StructDef,
    next: usize,
    /// The normalized type of field `next`, once it is: the field is looked
    /// at again after the layout it waited for, and its type is not
    /// normalized twice.
    field_ty: Option<hir::Ty>,
    /// The type whose layout field `next` waits for, when it could not be
    /// started: it is in progress, a cycle reported, so it has no layout.
    failed: Option<Composite>,
    offsets: Vec<u64>,
    end: Option<u64>,
    align: u64,
    complete: bool,
    over_aligned: bool,
}

/// An enum with payloads being laid out: its payload values up to
/// `variant`, `value` are done.
struct EnumFrame<'h> {
    id: EnumId,
    def: &'h EnumDef,
    variant: usize,
    value: usize,
    value_ty: Option<hir::Ty>,
    failed: Option<Composite>,
    /// The layouts of the payload values of the variants before `variant`,
    /// and of the values of this one before `value`.
    variants: Vec<Vec<Layout>>,
    payload: Vec<Layout>,
    complete: bool,
    /// A payload value without a layout of its own, reported.
    inner_failed_any: bool,
    over_aligned: bool,
}

enum Frame<'h> {
    Struct(StructFrame<'h>),
    Enum(EnumFrame<'h>),
}

/// What a frame needs next.
enum Step {
    /// The layout of this type, not laid out yet.
    Needs(Composite),
    /// It is laid out, or failed, and recorded.
    Finished,
}

impl<'h> Queries<'h> {
    /// The layout of a struct or an enum with payloads; `None` if it has
    /// none, reported.
    pub(super) fn composite_layout(&mut self, composite: Composite) -> Option<Layout> {
        match composite {
            Composite::Struct(id) => self.struct_layout(id).map(|s| s.layout),
            Composite::Enum(id) => self.enum_layout(id).map(|e| e.layout),
        }
    }

    /// Lays out a struct with C rules (ADR 0022), reporting structs that
    /// contain themselves, too large ones, and misused attributes. A struct
    /// whose `#[align(N)]` failed is laid out without it, and marked so.
    pub fn struct_layout(&mut self, id: StructId) -> Option<StructLayout> {
        self.needs.need(Need::Item(Item::Layout(id)));
        if let State::Done(layout) = &self.layouts[id.0 as usize] {
            return layout.clone();
        }
        self.lay_out(Composite::Struct(id));
        match &self.layouts[id.0 as usize] {
            State::Done(layout) => layout.clone(),
            // Asked for again while it is laid out: reported as a cycle.
            _ => None,
        }
    }

    /// Lays out an enum with payloads (ADR 0039), each variant as a struct
    /// of its tag and payload values, reporting payload types too large and
    /// enums that contain themselves or are too large. An `Option(T)` or
    /// `Result(T, E)` too large while its arguments have layouts is
    /// recorded instead, to be reported where it is written (ADR 0045).
    pub fn enum_layout(&mut self, id: EnumId) -> Option<EnumLayout> {
        self.needs.need(Need::Item(Item::EnumLayout(id)));
        if let State::Done(layout) = &self.enum_layouts[id.0 as usize] {
            return layout.clone();
        }
        self.lay_out(Composite::Enum(id));
        match &self.enum_layouts[id.0 as usize] {
            State::Done(layout) => layout.clone(),
            _ => None,
        }
    }

    /// Lays out `root` and, before it, the structs and enums its layout
    /// needs, each once, the last of them first. The list of frames is the
    /// stack of `start`ed items that recursion would have been.
    fn lay_out(&mut self, root: Composite) {
        let Some(first) = self.begin_layout(root) else {
            return;
        };
        let mut frames = vec![first];
        while let Some(frame) = frames.last_mut() {
            let step = match &mut *frame {
                Frame::Struct(frame) => self.struct_step(frame),
                Frame::Enum(frame) => self.enum_step(frame),
            };
            match step {
                Step::Finished => {
                    frames.pop();
                }
                Step::Needs(needed) => match self.begin_layout(needed) {
                    Some(inner) => frames.push(inner),
                    // In progress: reported as a cycle, without a layout.
                    None => match &mut *frame {
                        Frame::Struct(frame) => frame.failed = Some(needed),
                        Frame::Enum(frame) => frame.failed = Some(needed),
                    },
                },
            }
        }
    }

    /// Starts the layout of `composite`, which has none yet; `None` if it is
    /// in progress, reported by `start`.
    fn begin_layout(&mut self, composite: Composite) -> Option<Frame<'h>> {
        match composite {
            Composite::Struct(id) => {
                // The fields of a struct that a function made are computed
                // when its layout is first asked for, unless they are being
                // computed: a cycle, reported (ADR 0129).
                if !self.struct_members(id) {
                    return None;
                }
                let def = self.struct_def(id);
                let what = format!("the layout of `{}`", def.name);
                if !self.start(Item::Layout(id), def.name_span, what) {
                    return None;
                }
                self.layouts[id.0 as usize] = State::InProgress;
                Some(Frame::Struct(StructFrame {
                    id,
                    def,
                    next: 0,
                    field_ty: None,
                    failed: None,
                    offsets: Vec::with_capacity(def.fields.len()),
                    end: Some(0),
                    align: 1,
                    complete: true,
                    over_aligned: def.align.is_some(),
                }))
            }
            Composite::Enum(id) => {
                // The variants of an enum that a function made are computed
                // when its layout is first asked for (ADR 0129).
                if !self.enum_members(id) {
                    return None;
                }
                let def = self.enum_def(id);
                let what = format!("the layout of `{}`", def.name);
                if !self.start_at(Item::EnumLayout(id), def.name_span, what) {
                    return None;
                }
                self.enum_layouts[id.0 as usize] = State::InProgress;
                Some(Frame::Enum(EnumFrame {
                    id,
                    def,
                    variant: 0,
                    value: 0,
                    value_ty: None,
                    failed: None,
                    variants: Vec::with_capacity(def.variants.len()),
                    payload: Vec::new(),
                    complete: true,
                    inner_failed_any: false,
                    over_aligned: false,
                }))
            }
        }
    }

    /// What is known of the layout of `composite`: `Some` once it is laid
    /// out, with its layout or without one.
    fn laid_out(&self, composite: Composite) -> Option<Option<Layout>> {
        match composite {
            Composite::Struct(id) => match &self.layouts[id.0 as usize] {
                State::Done(layout) => Some(layout.as_ref().map(|s| s.layout)),
                _ => None,
            },
            Composite::Enum(id) => match &self.enum_layouts[id.0 as usize] {
                State::Done(layout) => Some(layout.as_ref().map(|e| e.layout)),
                _ => None,
            },
        }
    }

    /// Lays out the fields of a struct from the one it stopped at, until one
    /// needs a layout that is not known, or none is left.
    fn struct_step(&mut self, frame: &mut StructFrame<'h>) -> Step {
        let def = frame.def;
        // Fields in declaration order, each at the next offset aligned for
        // it; the size is rounded up to the alignment. `#[packed]` drops
        // the padding and the alignment.
        while let Some(field) = def.fields.get(frame.next) {
            let field_ty = match frame.field_ty {
                Some(ty) => ty,
                None => {
                    let ty = self.normalize(field.ty);
                    frame.field_ty = Some(ty);
                    ty
                }
            };
            let mut inner_failed = false;
            let mut needed = None;
            let failed = frame.failed;
            let field_layout = layout::of(field_ty, &mut |composite| {
                self.needs.need(layout_need(composite));
                let inner = if failed == Some(composite) {
                    None
                } else if let Some(known) = self.laid_out(composite) {
                    known
                } else {
                    needed = Some(composite);
                    return None;
                };
                inner_failed |= inner.is_none();
                inner
            });
            if let Some(composite) = needed {
                return Step::Needs(composite);
            }
            frame.field_ty = None;
            frame.failed = None;
            frame.next += 1;
            let Some(field_layout) = field_layout else {
                // A type inside without a layout was reported; otherwise the
                // field alone is too large.
                if !inner_failed {
                    let diag =
                        Diagnostic::error("ty::too-large", format!("`{field_ty}` is too large"))
                            .label(field.span, "this field does not fit in the address space")
                            .help(format!(
                                "objects are limited to {MAX_SIZE} bytes on this target"
                            ));
                    self.diags
                        .push(self.in_made_instance(diag, Composite::Struct(frame.id)));
                }
                frame.complete = false;
                continue;
            };
            if self.over_aligned(field_ty) {
                frame.over_aligned = true;
                if def.packed {
                    let diag = Diagnostic::error(
                        "ty::aligned-in-packed",
                        format!("a packed struct cannot contain `{}`", field.ty),
                    )
                    .label(field.span, "asks for an alignment through `#[align]`")
                    .label(def.name_span, "packed: alignment 1")
                    .help("the alignment it asks for could not be kept (ADR 0022)");
                    self.diags
                        .push(self.in_made_instance(diag, Composite::Struct(frame.id)));
                }
            }
            let field_align = if def.packed { 1 } else { field_layout.align };
            frame.align = frame.align.max(field_align);
            let offset = frame.end.and_then(|end| layout::align_up(end, field_align));
            frame.offsets.push(offset.unwrap_or(0));
            frame.end = offset.and_then(|offset| offset.checked_add(field_layout.size));
        }
        // An alignment in error, whatever the error, leaves the natural one,
        // which `#[align(N)]` could only have raised: what is computed from
        // it holds whatever `N` would have been (ADR 0048).
        let mut align = frame.align;
        let mut align_failed = false;
        if let Some((len, span)) = def.align {
            let subject = format!("`{}`", def.name);
            let before = self.diags.len();
            match self
                .struct_align_arg(frame.id, len)
                .and_then(|wanted| self.checked_align(wanted, span, align, &subject))
            {
                Some(wanted) => align = wanted,
                None => align_failed = true,
            }
            // What a made struct's alignment finds is found in its instance
            // (ADR 0126, 0129).
            if let Some(index) = self.made_index(frame.id) {
                self.annotate(before, self.made_structs[index].instance);
            }
        }
        let size = frame.end.and_then(|end| layout::align_up(end, align));

        self.finish(Item::Layout(frame.id));
        let layout = match (frame.complete, size) {
            (true, Some(size)) if size <= MAX_SIZE => Some(StructLayout {
                layout: Layout { size, align },
                offsets: std::mem::take(&mut frame.offsets),
                over_aligned: frame.over_aligned,
                align_failed,
            }),
            (true, _) => {
                let diag =
                    Diagnostic::error("ty::too-large", format!("`{}` is too large", def.name))
                        .label(def.name_span, "does not fit in the address space")
                        .help(format!(
                            "objects are limited to {MAX_SIZE} bytes on this target"
                        ));
                self.diags
                    .push(self.in_made_instance(diag, Composite::Struct(frame.id)));
                None
            }
            // A field without a layout was reported where it was found.
            (false, _) => None,
        };
        self.layouts[frame.id.0 as usize] = State::Done(layout);
        Step::Finished
    }

    /// `struct_step` for an enum with payloads: its payload values, variant
    /// by variant.
    fn enum_step(&mut self, frame: &mut EnumFrame<'h>) -> Step {
        let def = frame.def;
        while let Some(variant) = def.variants.get(frame.variant) {
            let Some(value) = variant.payload.get(frame.value) else {
                frame.variants.push(std::mem::take(&mut frame.payload));
                frame.variant += 1;
                frame.value = 0;
                continue;
            };
            let ty = match frame.value_ty {
                Some(ty) => ty,
                None => {
                    let ty = self.normalize(value.ty);
                    frame.value_ty = Some(ty);
                    ty
                }
            };
            let mut inner_failed = false;
            let mut needed = None;
            let failed = frame.failed;
            let value_layout = layout::of(ty, &mut |composite| {
                self.needs.need(layout_need(composite));
                let inner = if failed == Some(composite) {
                    None
                } else if let Some(known) = self.laid_out(composite) {
                    known
                } else {
                    needed = Some(composite);
                    return None;
                };
                inner_failed |= inner.is_none();
                inner
            });
            if let Some(composite) = needed {
                return Step::Needs(composite);
            }
            frame.value_ty = None;
            frame.failed = None;
            frame.value += 1;
            let Some(value_layout) = value_layout else {
                // A type inside without a layout was reported; otherwise
                // the payload value alone is too large.
                frame.inner_failed_any |= inner_failed;
                if !inner_failed && let Some(span) = value.span {
                    let diag = too_large_payload(ty, span);
                    self.diags
                        .push(self.in_made_instance(diag, Composite::Enum(frame.id)));
                }
                frame.complete = false;
                continue;
            };
            frame.over_aligned |= self.over_aligned(ty);
            frame.payload.push(value_layout);
        }
        let tag = Layout {
            size: def.ty.int.bytes(),
            align: def.ty.int.bytes(),
        };
        let laid_out = layout::enum_layout(tag, &frame.variants);

        self.finish(Item::EnumLayout(frame.id));
        let layout = match (frame.complete, laid_out, def.name_span) {
            (true, Some((layout, offsets)), _) => Some(EnumLayout {
                layout,
                offsets,
                over_aligned: frame.over_aligned,
            }),
            // Too large on its own: its arguments have layouts (ADR 0045).
            (_, _, None) if !frame.inner_failed_any => {
                self.too_large_instances.push(frame.id);
                None
            }
            (true, None, Some(name_span)) => {
                let diag = Diagnostic::error("ty::too-large", format!("`{}` is too large", def.name))
                    .label(name_span, "does not fit in the address space")
                    .help(format!(
                        "objects are limited to {MAX_SIZE} bytes on this target; an enum is as large as its largest variant, with its tag, rounded up to its alignment (ADR 0039)"
                    ));
                self.diags
                    .push(self.in_made_instance(diag, Composite::Enum(frame.id)));
                None
            }
            // A payload value without a layout was reported where it was
            // found.
            _ => None,
        };
        self.enum_layouts[frame.id.0 as usize] = State::Done(layout);
        Step::Finished
    }
}

/// The result that the layout of `composite` is: what is being laid out needs
/// it, whether it is laid out already or is the next to be (ADR 0141).
fn layout_need(composite: Composite) -> Need {
    Need::Item(match composite {
        Composite::Struct(id) => Item::Layout(id),
        Composite::Enum(id) => Item::EnumLayout(id),
    })
}

/// `ty::too-large` for a payload value of type `ty`, at `span`.
fn too_large_payload(ty: hir::Ty, span: Span) -> Diagnostic {
    Diagnostic::error("ty::too-large", format!("`{ty}` is too large"))
        .label(span, "this payload value does not fit in the address space")
        .help(format!(
            "objects are limited to {MAX_SIZE} bytes on this target"
        ))
}
