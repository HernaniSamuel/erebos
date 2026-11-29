//! The items being computed: how one begins and ends, and the cycles
//! between them (ADR 0028, 0032).

use crate::diag::Diagnostic;
use crate::hir::PeripheralTypeId;
use crate::layout::Composite;
use crate::span::Span;

use super::needs::Need;
use super::{Began, InProgress, Item, MAX_NESTING, Queries};

impl Queries<'_> {
    /// Marks `item` in progress, or reports a cycle if it already is.
    pub(super) fn start(&mut self, item: Item, span: Span, what: String) -> bool {
        self.start_at(item, Some(span), what)
    }

    /// `start`, for an item that may have no span.
    pub(super) fn start_at(&mut self, item: Item, span: Option<Span>, what: String) -> bool {
        self.begin(item, span, what) == Began::Started
    }

    /// Marks `item` in progress, unless it is refused for the nesting of
    /// evaluations (ADR 0141), or reports a cycle if it already is.
    ///
    /// An item that begins is the one that asks until it is `finish`ed, and
    /// what was being computed needs it, whether it begins, is refused or is
    /// in progress already. A refused item is not begun and nothing is
    /// remembered about it: whoever asked has a failed value.
    pub(super) fn begin(&mut self, item: Item, span: Option<Span>, what: String) -> Began {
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

    pub(super) fn finish(&mut self, item: Item) {
        self.leave_in_progress(item);
        self.needs.leave(Need::Item(item));
    }

    /// `finish` for the cycles alone: `item` is no longer in progress, but the
    /// computation that it began goes on asking for what it needs, until its
    /// `Need` is left.
    pub(super) fn leave_in_progress(&mut self, item: Item) {
        let done = self.in_progress.pop().expect("started");
        debug_assert_eq!(done.item, item);
    }

    /// Runs `f`, which computes `need`, a result that the queries remember
    /// without an item of its own: what it asks for is what it needs. A
    /// result that is already there is recorded by the caller before it
    /// returns (ADR 0141).
    pub(super) fn computing<T>(&mut self, need: Need, f: impl FnOnce(&mut Self) -> T) -> T {
        self.needs.enter(need, None);
        let result = f(self);
        self.needs.leave(need);
        result
    }
}
