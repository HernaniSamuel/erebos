//! The proof of loop variants (ADR 0155): for the check of each variant in a
//! body, whether no iteration can fail it. It reads only MIR, reports no
//! diagnostic, and gives a verdict for each check, which `--emit=variants`
//! prints (ADR 0156) and which later steps use to remove the checks that are
//! proved.
//!
//! The proof follows every path that two iterations in a row can take, from
//! `HEAD` with nothing known to `TEST`, where the variant `V` of the first is
//! computed, through the loop body and `HEAD` again to `TEST`, where the
//! variant `V'` of the second is. It keeps, for the locals the function never
//! takes the address of, the value each has along the path (`value`), and
//! lower and upper bounds for some of those values, from the branches the path
//! takes (`bounds`). It shows `V' < V` by the rules D1 to D6.
//!
//! The names of the blocks are those of `mir::VariantCheck`.

mod bounds;
mod value;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;

use super::bits::Bits;
use crate::mir::{
    AsmOperandKind, BasicBlock, BinOp, Body, BodyId, Const, Local, Mir, Operand, Place, PlaceElem,
    Rvalue, Statement, Terminator, Ty, UnOp, VariantCheck, variant_checks,
};
use bounds::{Bounds, decreases};
use value::{Atom, Slot, Truth, Val};

/// How many pairs of a block and what is known at its start the proof of one
/// check follows before it gives up (ADR 0155, "A limit").
const LIMIT: usize = 4096;

/// What the proof of one check found, in the order of the table of ADR 0156:
/// when more than one holds, the first of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No iteration can fail the check.
    Proved,
    /// The proof reached its limit.
    TooManyPaths,
    /// On some path, the variant of the first of two iterations is not a known
    /// value.
    ValueNotKnown,
    /// On some path, no rule shows that the variant of the second is below the
    /// one of the first.
    NotShown,
}

impl fmt::Display for Verdict {
    /// The verdict as `--emit=variants` prints it (ADR 0156).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Verdict::Proved => "proved",
            Verdict::TooManyPaths => "checked: too many paths",
            Verdict::ValueNotKnown => "checked: the variant's value is not known",
            Verdict::NotShown => "checked: not shown to decrease",
        })
    }
}

/// The verdict on the check of one loop variant.
#[derive(Clone, Copy, Debug)]
pub struct Proof {
    pub body: BodyId,
    pub check: VariantCheck,
    pub verdict: Verdict,
}

/// The verdict on every loop variant's check of every body that is not
/// `comptime`, in the order of the bodies and then of the spans of the words
/// `decreases` (ADR 0156).
pub fn variants(mir: &Mir) -> Vec<Proof> {
    let mut found = Vec::new();
    for (id, body) in mir.bodies() {
        if body.comptime || body.external {
            continue;
        }
        let checks: Vec<VariantCheck> = variant_checks(body)
            .into_iter()
            // The validator has found the check where there is a panic of a
            // variant; one it did not find is not looked at.
            .filter_map(|(_, check)| check.ok())
            .collect();
        if checks.is_empty() {
            continue;
        }
        let facts = Facts::new(body);
        for check in checks {
            found.push(Proof {
                body: id,
                check,
                verdict: facts.prove(&check),
            });
        }
    }
    found.sort_by_key(|proof| {
        let at = proof.check.at;
        (proof.body.0, at.file.index(), at.lo)
    });
    found
}

/// What the proofs of the checks of one body share.
struct Facts<'a> {
    body: &'a Body,
    /// The blocks each block jumps to, those that exist.
    succ: Vec<Vec<usize>>,
    pred: Vec<Vec<usize>>,
    /// The locals whose values the proof follows: of an unsigned integer type
    /// or `bool`, and whose address the function never takes.
    tracked: Vec<bool>,
    /// Whether the address of each local is taken.
    taken: Vec<bool>,
    /// The locals each block writes.
    writes: Vec<Vec<u32>>,
    /// For a local written in one place only, with a constant: the block, and
    /// the constant.
    single: Vec<Option<(usize, Slot)>>,
}

impl<'a> Facts<'a> {
    fn new(body: &'a Body) -> Facts<'a> {
        let blocks = body.blocks.len();
        let locals = body.locals.len();
        let succ: Vec<Vec<usize>> = body
            .blocks
            .iter()
            .map(|data| {
                data.terminator
                    .successors()
                    .into_iter()
                    .map(|next| next.0 as usize)
                    .filter(|&next| next < blocks)
                    .collect()
            })
            .collect();
        let mut pred = vec![Vec::new(); blocks];
        for (block, next) in succ.iter().enumerate() {
            for &next in next {
                pred[next].push(block);
            }
        }

        let mut taken = vec![false; locals];
        let mut writes: Vec<Vec<u32>> = vec![Vec::new(); blocks];
        let mut count = vec![0usize; locals];
        let mut last: Vec<Option<(usize, usize)>> = vec![None; locals];
        for (block, data) in body.blocks.iter().enumerate() {
            for (index, statement) in data.statements.iter().enumerate() {
                if let Statement::Assign(
                    _,
                    Rvalue::AddressOf { place, .. } | Rvalue::Ref { place, .. },
                ) = statement
                    && writes_local(place)
                    && let Some(taken) = taken.get_mut(place.local.0 as usize)
                {
                    *taken = true;
                }
                for_each_write(statement, &mut |local| {
                    let at = local.0 as usize;
                    if let (Some(count), Some(last)) = (count.get_mut(at), last.get_mut(at)) {
                        *count += 1;
                        *last = Some((block, index));
                        writes[block].push(local.0);
                    }
                });
            }
        }

        let tracked: Vec<bool> = body
            .locals
            .iter()
            .zip(&taken)
            .map(|(decl, &taken)| !taken && is_tracked(decl.ty))
            .collect();
        let single = (0..locals)
            .map(|local| {
                let (block, index) = last[local].filter(|_| count[local] == 1)?;
                match body.blocks[block].statements[index] {
                    Statement::Assign(place, Rvalue::Use(Operand::Const(value)))
                        if tracked[local] && plain(place) == Some(Local(local as u32)) =>
                    {
                        Some((block, constant(value)))
                    }
                    _ => None,
                }
            })
            .collect();
        Facts {
            body,
            succ,
            pred,
            tracked,
            taken,
            writes,
            single,
        }
    }

    fn prove(&self, check: &VariantCheck) -> Verdict {
        match Search::new(self, check) {
            Some(search) => search.run(),
            // The loop body always leaves: no second iteration starts.
            None => Verdict::Proved,
        }
    }
}

/// The local a place is, when it has no projection.
fn plain(place: Place) -> Option<Local> {
    place.projection.is_empty().then_some(place.local)
}

/// Whether writing the place writes the local, and not what it points to.
fn writes_local(place: &Place) -> bool {
    !matches!(
        place.projection.first(),
        Some(PlaceElem::Deref | PlaceElem::Offset(_))
    )
}

/// Whether the proof follows the values of a local of this type.
fn is_tracked(ty: Ty) -> bool {
    match ty {
        Ty::Int(int) => !int.is_signed(),
        Ty::Bool => true,
        _ => false,
    }
}

/// What a constant is, as a value the proof knows.
fn constant(value: Const) -> Slot {
    match value {
        Const::Int(bits, int) if !int.is_signed() => Slot::Int(Val::constant(int.bits(), bits)),
        Const::Bool(value) => Slot::Bool(Truth::Const(value)),
        _ => Slot::Unknown,
    }
}

/// Calls `f` with each local that the statement writes: the whole local or a
/// part of it, never what a pointer in it points to.
fn for_each_write(statement: &Statement, f: &mut impl FnMut(Local)) {
    fn place(place: &Place, f: &mut impl FnMut(Local)) {
        if writes_local(place) {
            f(place.local);
        }
    }
    match statement {
        Statement::Assign(to, _) | Statement::Call { dest: Some(to), .. } => place(to, f),
        Statement::InlineAsm(asm) => {
            for operand in &asm.operands {
                match &operand.kind {
                    AsmOperandKind::Out {
                        place: Some(to), ..
                    }
                    | AsmOperandKind::InOut {
                        place: Some(to), ..
                    } => place(to, f),
                    AsmOperandKind::In(_)
                    | AsmOperandKind::Out { .. }
                    | AsmOperandKind::InOut { .. }
                    | AsmOperandKind::Sym(_)
                    | AsmOperandKind::Const(..) => {}
                }
            }
        }
        Statement::CriticalEnter(local) => f(*local),
        Statement::Call { dest: None, .. }
        | Statement::CriticalExit(_)
        | Statement::New(..)
        | Statement::End(..) => {}
    }
}

/// Whether a path from `from` reaches `target` without going through
/// `avoiding`. `from` is on the path: if it is `avoiding`, none does.
fn reaches(succ: &[Vec<usize>], from: usize, avoiding: usize, target: usize) -> bool {
    let mut seen = vec![false; succ.len()];
    let mut work = vec![from];
    while let Some(block) = work.pop() {
        if block == avoiding {
            continue;
        }
        if block == target {
            return true;
        }
        if !std::mem::replace(&mut seen[block], true) {
            work.extend(&succ[block]);
        }
    }
    false
}

/// What is known at a point of a path: the values of the locals that differ
/// from what each held where the path started, and the bounds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct State {
    /// A local that is not here has its value at the start of the path. The
    /// number is the local's.
    vals: BTreeMap<u32, Slot>,
    bounds: Bounds,
    /// Nothing is known of any local that is not in `vals`: after a variant
    /// that is not known, where nothing can show a variant to decrease.
    blind: bool,
}

/// Where a path is: before `TEST` the first time, or past it, with the
/// variant of the first iteration if it is known.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Phase {
    First,
    Second(Option<Val>),
}

impl Phase {
    fn index(&self) -> usize {
        match self {
            Phase::First => 0,
            Phase::Second(_) => 1,
        }
    }

    /// The variant that bounds are kept for, once it is known.
    fn within(&self) -> Option<&Val> {
        match self {
            Phase::Second(Some(variant)) => Some(variant),
            Phase::First | Phase::Second(None) => None,
        }
    }
}

/// The proof of one check.
struct Search<'a> {
    facts: &'a Facts<'a>,
    head: usize,
    test: usize,
    store: usize,
    now: Local,
    /// The blocks of the loop (ADR 0155, "The region").
    region: Vec<bool>,
    /// For each block, the locals that become unknown where it starts: those
    /// written on a cycle with it, that does not go through `TEST`.
    havoc: Vec<Vec<u32>>,
    /// For each phase and block, the locals whose values matter at its start.
    live: [Vec<Bits>; 2],
    /// The value each local has where a path starts.
    start: Vec<Slot>,
    /// The slices whose length is known: no block of the loop writes them.
    len_known: Vec<bool>,
}

impl<'a> Search<'a> {
    /// The proof of `check`, or none when no path from `STORE` goes to `TEST`
    /// without leaving the loop.
    fn new(facts: &'a Facts<'a>, check: &VariantCheck) -> Option<Search<'a>> {
        let body = facts.body;
        let blocks = body.blocks.len();
        let block = |b: BasicBlock| b.0 as usize;
        let (enter, head, test, store) = (
            block(check.enter),
            block(check.head),
            block(check.test),
            block(check.store),
        );
        if [enter, head, test, store].iter().any(|&b| b >= blocks) {
            return None;
        }

        // The region: what a path from `STORE` to `TEST` goes through without
        // going through `ENTER`, and without passing `TEST` first.
        let mut forward = vec![false; blocks];
        forward[store] = true;
        let mut work = vec![store];
        while let Some(at) = work.pop() {
            if at == test {
                continue;
            }
            for &next in &facts.succ[at] {
                if next != enter && !std::mem::replace(&mut forward[next], true) {
                    work.push(next);
                }
            }
        }
        let mut backward = vec![false; blocks];
        backward[test] = true;
        work.push(test);
        while let Some(at) = work.pop() {
            for &before in &facts.pred[at] {
                if before != enter && !std::mem::replace(&mut backward[before], true) {
                    work.push(before);
                }
            }
        }
        let region: Vec<bool> = (0..blocks).map(|b| forward[b] && backward[b]).collect();
        if !region[test] {
            return None;
        }
        let in_region: Vec<usize> = (0..blocks).filter(|&b| region[b]).collect();

        // The blocks that can be reached again without going through `TEST`.
        let mut reach = vec![Bits::new(blocks); blocks];
        for &from in in_region.iter().filter(|&&b| b != test) {
            let mut work: Vec<usize> = facts.succ[from].clone();
            while let Some(at) = work.pop() {
                if !region[at] || reach[from].contains(at) {
                    continue;
                }
                reach[from].insert(at);
                if at != test {
                    work.extend(&facts.succ[at]);
                }
            }
        }
        let mut havoc = vec![Vec::new(); blocks];
        for &at in &in_region {
            if !reach[at].contains(at) {
                continue;
            }
            let mut written = BTreeSet::new();
            for &other in &in_region {
                if reach[at].contains(other) && reach[other].contains(at) {
                    written.extend(facts.writes[other].iter().copied());
                }
            }
            havoc[at] = written.into_iter().collect();
        }

        let mut written_in_region = vec![false; body.locals.len()];
        for &at in &in_region {
            for &local in &facts.writes[at] {
                written_in_region[local as usize] = true;
            }
        }
        let len_known = (0..body.locals.len())
            .map(|local| {
                body.locals[local].ty.slice_elem().is_some()
                    && !facts.taken[local]
                    && !written_in_region[local]
            })
            .collect();

        // Where the whole function writes a local in one place, with a
        // constant, and every path to `HEAD` goes through that place, `x₀` is
        // that constant.
        let start = (0..body.locals.len())
            .map(|local| match &facts.single[local] {
                Some((at, value)) if *at != head && !reaches(&facts.succ, 0, *at, head) => {
                    value.clone()
                }
                _ if !facts.tracked[local] => Slot::Unknown,
                _ => match body.locals[local].ty {
                    Ty::Int(int) => Slot::Int(Val::atom(int.bits(), Atom::Start(local as u32))),
                    _ => Slot::Unknown,
                },
            })
            .collect();

        let mut search = Search {
            facts,
            head,
            test,
            store,
            now: check.now,
            region,
            havoc,
            live: [Vec::new(), Vec::new()],
            start,
            len_known,
        };
        // After `TEST` in the second iteration nothing but `now` matters; in
        // the first, also what the second iteration needs from `STORE` on.
        let second = search.liveness(&Bits::new(body.locals.len()));
        let first = search.liveness(&second[store]);
        search.live = [first, second];
        Some(search)
    }

    /// For each block of the loop, the locals whose values at its start can
    /// reach `now` at `TEST`, or what an `if` or a `switch` tests, along a
    /// path of the loop; `after_test` are those that matter after `TEST`.
    fn liveness(&self, after_test: &Bits) -> Vec<Bits> {
        let body = self.facts.body;
        let locals = body.locals.len();
        let blocks = body.blocks.len();
        let mut live_in = vec![Bits::new(locals); blocks];
        loop {
            let mut changed = false;
            for block in (0..blocks).rev().filter(|&b| self.region[b]) {
                let data = &body.blocks[block];
                let mut live = Bits::new(locals);
                if block == self.test {
                    live.insert(self.now.0 as usize);
                    live.union(after_test);
                } else {
                    for &next in &self.facts.succ[block] {
                        if self.region[next] {
                            live.union(&live_in[next]);
                        }
                    }
                    let tested = match data.terminator {
                        Terminator::If { cond, .. } => Some(cond),
                        Terminator::Switch { discr, .. } => Some(discr),
                        _ => None,
                    };
                    if let Some(local) = tested
                        .and_then(Operand::place)
                        .and_then(plain)
                        .filter(|local| self.facts.tracked[local.0 as usize])
                    {
                        live.insert(local.0 as usize);
                    }
                }
                for statement in data.statements.iter().rev() {
                    self.live_before(statement, &mut live);
                }
                changed |= live_in[block].union(&live);
            }
            if !changed {
                return live_in;
            }
        }
    }

    /// `live` is what matters after `statement`: what matters before it.
    fn live_before(&self, statement: &Statement, live: &mut Bits) {
        match statement {
            Statement::Assign(place, rvalue) => {
                let Some(local) = plain(*place) else {
                    return;
                };
                if !live.contains(local.0 as usize) {
                    return;
                }
                live.remove(local.0 as usize);
                let mut read = |operand: &Operand| {
                    if let Some(local) = operand.place().and_then(plain) {
                        live.insert(local.0 as usize);
                    }
                };
                match rvalue {
                    Rvalue::Use(operand) | Rvalue::Unary(_, operand) | Rvalue::Cast(operand, _) => {
                        read(operand);
                    }
                    Rvalue::Binary(_, lhs, rhs) => {
                        read(lhs);
                        read(rhs);
                    }
                    _ => {}
                }
            }
            _ => for_each_write(statement, &mut |local| {
                live.remove(local.0 as usize);
            }),
        }
    }

    /// Follows every path, and gives the verdict.
    fn run(&self) -> Verdict {
        let mut run = Run {
            search: self,
            seen: HashSet::new(),
            work: Vec::new(),
            value_unknown: false,
            not_shown: false,
        };
        if run
            .arrive(self.head, Phase::First, State::default())
            .is_err()
        {
            return Verdict::TooManyPaths;
        }
        while let Some((block, phase, state)) = run.work.pop() {
            if run.step(block, phase, state).is_err() {
                return Verdict::TooManyPaths;
            }
        }
        if run.value_unknown {
            Verdict::ValueNotKnown
        } else if run.not_shown {
            Verdict::NotShown
        } else {
            Verdict::Proved
        }
    }

    // What the proof knows of the locals.

    /// What `local` holds in `state`.
    fn read(&self, state: &State, local: Local) -> Slot {
        let at = local.0 as usize;
        if !self.facts.tracked.get(at).copied().unwrap_or(false) {
            return Slot::Unknown;
        }
        match state.vals.get(&local.0) {
            Some(slot) => slot.clone(),
            None if state.blind => Slot::Unknown,
            None => self.start[at].clone(),
        }
    }

    /// Gives `local` the value `slot`, if the proof follows it.
    fn write(&self, state: &mut State, local: Local, slot: Slot) {
        let at = local.0 as usize;
        if state.blind || !self.facts.tracked.get(at).copied().unwrap_or(false) {
            return;
        }
        if slot == self.start[at] {
            state.vals.remove(&local.0);
        } else {
            state.vals.insert(local.0, slot);
        }
    }

    fn operand(&self, state: &State, operand: &Operand) -> Slot {
        match operand {
            Operand::Const(value) => constant(*value),
            Operand::Copy(place) | Operand::Move(place, _) => match plain(*place) {
                Some(local) => self.read(state, local),
                None => Slot::Unknown,
            },
        }
    }

    /// The type of an operand that is a constant or a whole local.
    fn operand_ty(&self, operand: &Operand) -> Option<Ty> {
        match operand {
            Operand::Const(Const::Int(_, int)) => Some(Ty::Int(*int)),
            Operand::Const(Const::Bool(_)) => Some(Ty::Bool),
            Operand::Const(_) => None,
            Operand::Copy(place) | Operand::Move(place, _) => {
                let local = plain(*place)?;
                self.facts.body.locals.get(local.0 as usize).map(|d| d.ty)
            }
        }
    }

    fn rvalue(&self, state: &State, rvalue: &Rvalue) -> Slot {
        match rvalue {
            Rvalue::Use(operand) => self.operand(state, operand),
            Rvalue::Binary(op, lhs, rhs) => {
                let (Slot::Int(a), Slot::Int(b)) =
                    (self.operand(state, lhs), self.operand(state, rhs))
                else {
                    return Slot::Unknown;
                };
                match op {
                    BinOp::Add => a.add(&b).map_or(Slot::Unknown, Slot::Int),
                    BinOp::Sub => a.sub(&b).map_or(Slot::Unknown, Slot::Int),
                    // The divisor is not 0 where the division is reached: MIR
                    // building checks it first (ADR 0007).
                    BinOp::Div => b
                        .as_constant()
                        .and_then(|k| a.div(k))
                        .map_or(Slot::Unknown, Slot::Int),
                    BinOp::Rem => a.rem(&b).map_or(Slot::Unknown, Slot::Int),
                    // `a >> k` is `a / 2^k` for a constant `k` below the width.
                    BinOp::Shr => b
                        .as_constant()
                        .filter(|&k| k < u64::from(a.bits()))
                        .and_then(|k| a.div(1 << k))
                        .map_or(Slot::Unknown, Slot::Int),
                    _ => Truth::compare(*op, a, b).map_or(Slot::Unknown, Slot::Bool),
                }
            }
            Rvalue::Unary(UnOp::Not, operand) => match self.operand(state, operand) {
                Slot::Bool(truth) => Slot::Bool(truth.not()),
                _ => Slot::Unknown,
            },
            // Between unsigned integers of one width, a cast keeps the value.
            Rvalue::Cast(operand, Ty::Int(to)) => match self.operand_ty(operand) {
                Some(Ty::Int(from))
                    if !from.is_signed() && !to.is_signed() && from.bits() == to.bits() =>
                {
                    self.operand(state, operand)
                }
                _ => Slot::Unknown,
            },
            Rvalue::SliceLen(place) => match plain(*place) {
                Some(local)
                    if self
                        .len_known
                        .get(local.0 as usize)
                        .copied()
                        .unwrap_or(false) =>
                {
                    Slot::Int(Val::atom(
                        crate::mir::IntTy::Usize.bits(),
                        Atom::Len(local.0),
                    ))
                }
                _ => Slot::Unknown,
            },
            _ => Slot::Unknown,
        }
    }

    /// What a statement does to what is known.
    fn apply(&self, state: &mut State, statement: &Statement) {
        match statement {
            Statement::Assign(place, rvalue) => {
                if let Some(local) = plain(*place) {
                    let slot = self.rvalue(state, rvalue);
                    self.write(state, local, slot);
                }
            }
            _ => for_each_write(statement, &mut |local| {
                self.write(state, local, Slot::Unknown);
            }),
        }
    }

    /// What `operand`, a `bool`, is, if the proof knows.
    fn truth(&self, state: &State, operand: &Operand) -> Option<Truth> {
        match self.operand(state, operand) {
            Slot::Bool(truth) => Some(truth),
            Slot::Int(_) | Slot::Unknown => None,
        }
    }

    /// What is forgotten at the start of `block` (ADR 0155, "Inner loops" and
    /// "A limit"): the locals written on a cycle with it become unknown, and
    /// the values of those that nothing later reads are dropped.
    fn forget(&self, block: usize, phase: &Phase, state: &mut State) {
        if state.blind {
            return;
        }
        for &local in &self.havoc[block] {
            if self.facts.tracked[local as usize] {
                state.vals.insert(local, Slot::Unknown);
            }
        }
        let live = &self.live[phase.index()][block];
        state.vals.retain(|&local, slot| {
            live.contains(local as usize) && *slot != self.start[local as usize]
        });
    }
}

/// The search of one check: the pairs followed, and what the paths ended in.
struct Run<'a, 'b> {
    search: &'b Search<'a>,
    seen: HashSet<(usize, Phase, State)>,
    work: Vec<(usize, Phase, State)>,
    /// On some path, the variant of the first iteration is not known.
    value_unknown: bool,
    /// On some path, no rule shows the variant to decrease.
    not_shown: bool,
}

/// The proof reached its limit.
struct TooMany;

impl Run<'_, '_> {
    /// A path arrives at `block`, if it is in the loop.
    fn go(&mut self, block: BasicBlock, phase: Phase, state: State) -> Result<(), TooMany> {
        let block = block.0 as usize;
        if self.search.region.get(block).copied().unwrap_or(false) {
            self.arrive(block, phase, state)
        } else {
            Ok(())
        }
    }

    /// A path arrives at `block`: the pair is followed unless it has been.
    fn arrive(&mut self, block: usize, phase: Phase, mut state: State) -> Result<(), TooMany> {
        self.search.forget(block, &phase, &mut state);
        let pair = (block, phase, state);
        if self.seen.contains(&pair) {
            return Ok(());
        }
        if self.seen.len() >= LIMIT {
            return Err(TooMany);
        }
        self.seen.insert(pair.clone());
        self.work.push(pair);
        Ok(())
    }

    /// Follows a path through `block`, whose start is what `state` knows.
    fn step(&mut self, block: usize, phase: Phase, mut state: State) -> Result<(), TooMany> {
        let search = self.search;
        let data = &search.facts.body.blocks[block];
        for statement in &data.statements {
            search.apply(&mut state, statement);
        }
        if block == search.test {
            let now = search.read(&state, search.now);
            return match phase {
                Phase::First => {
                    let variant = match now {
                        Slot::Int(variant) => Some(variant),
                        Slot::Bool(_) | Slot::Unknown => None,
                    };
                    match &variant {
                        Some(variant) => state.bounds.keep_only_of(variant),
                        None => {
                            self.value_unknown = true;
                            state = State {
                                blind: true,
                                ..State::default()
                            };
                        }
                    }
                    self.arrive(search.store, Phase::Second(variant), state)
                }
                Phase::Second(first) => {
                    let shown = matches!(
                        (&first, &now),
                        (Some(first), Slot::Int(next)) if decreases(&state.bounds, first, next)
                    );
                    self.not_shown |= !shown;
                    Ok(())
                }
            };
        }
        match data.terminator {
            Terminator::Goto(next) => self.go(next, phase, state),
            Terminator::If { cond, then, else_ } => match search.truth(&state, &cond) {
                Some(Truth::Const(true)) => self.go(then, phase, state),
                Some(Truth::Const(false)) => self.go(else_, phase, state),
                Some(Truth::Cmp(cmp, a, b)) => {
                    for (target, holds) in [(then, true), (else_, false)] {
                        let mut next = state.clone();
                        if next.bounds.assume(cmp, &a, &b, holds, phase.within()) {
                            self.go(target, phase.clone(), next)?;
                        }
                    }
                    Ok(())
                }
                None => {
                    self.go(then, phase.clone(), state.clone())?;
                    self.go(else_, phase, state)
                }
            },
            Terminator::Switch {
                discr,
                cases,
                otherwise,
            } => {
                for &(_, target) in cases {
                    self.go(target, phase.clone(), state.clone())?;
                }
                // Where no case is, the value is none of theirs.
                let mut next = state;
                let known = match search.operand(&next, &discr) {
                    Slot::Int(value) => Some(value),
                    Slot::Bool(_) | Slot::Unknown => None,
                };
                let possible = known.is_none_or(|value| {
                    cases.iter().all(|&(case, _)| {
                        let case = Val::constant(value.bits(), case);
                        next.bounds
                            .assume(value::Cmp::Ne, &value, &case, true, phase.within())
                    })
                });
                if possible {
                    self.go(otherwise, phase, next)?;
                }
                Ok(())
            }
            // A path ends where nothing follows.
            Terminator::Return
            | Terminator::Unreachable
            | Terminator::Panic(..)
            | Terminator::InlineAsm(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mir::IntTy;
    use crate::target::{RISCV32IMAC, THUMBV7M};

    /// The verdict on each check of the program that `functions` and a `main`
    /// make, in the order of the report.
    fn verdicts_on(target: &'static crate::target::Target, functions: &str) -> Vec<Verdict> {
        let text: &'static str = Box::leak(
            format!(
                "{functions}\nentry fn main() -> ! {{ loop {{}} }}\npanic fn on_panic() -> ! {{ loop {{}} }}\n"
            )
            .into_boxed_str(),
        );
        let mir =
            crate::driver::whole_mir_with_checks_of(target, text).unwrap_or_else(|e| panic!("{e}"));
        variants(&mir)
            .into_iter()
            .filter(|proof| !mir.body(proof.body).comptime)
            .map(|proof| proof.verdict)
            .collect()
    }

    fn verdicts(functions: &str) -> Vec<Verdict> {
        verdicts_on(&RISCV32IMAC, functions)
    }

    fn verdict(functions: &str) -> Verdict {
        let found = verdicts(functions);
        assert_eq!(found.len(), 1, "one loop with a variant: {functions}");
        found[0]
    }

    /// `while i < limit decreases limit - i { i += step; }` over `ty`.
    fn up_to(ty: &str, limit: u128, step: u128) -> String {
        format!(
            "fn f() {{ let mut i: {ty} = 0; while i < {limit} decreases {limit} - i {{ i += {step}; }} }}"
        )
    }

    #[test]
    fn the_verdicts_read_as_the_report_says() {
        assert_eq!(Verdict::Proved.to_string(), "proved");
        assert_eq!(Verdict::TooManyPaths.to_string(), "checked: too many paths");
        assert_eq!(
            Verdict::ValueNotKnown.to_string(),
            "checked: the variant's value is not known"
        );
        assert_eq!(
            Verdict::NotShown.to_string(),
            "checked: not shown to decrease"
        );
    }

    /// D2's second condition at its edge, at each width (ADR 0155): a step of
    /// `c` up to `2^w - c` does not wrap, since `i < 2^w - c`; up to
    /// `2^w - c + 1`, `i = 2^w - c` is below the limit and wraps to 0.
    #[test]
    fn a_step_up_to_a_limit_is_proved_up_to_the_edge_where_it_wraps() {
        for (ty, bits) in [
            ("u8", 8),
            ("u16", 16),
            ("u32", 32),
            ("u64", 64),
            ("usize", IntTy::Usize.bits()),
        ] {
            let top: u128 = 1 << bits;
            for step in [2u128, 4, 10] {
                assert_eq!(
                    verdict(&up_to(ty, top - step, step)),
                    Verdict::Proved,
                    "{ty}, step {step}, limit 2^{bits} - {step}"
                );
                assert_eq!(
                    verdict(&up_to(ty, top - step + 1, step)),
                    Verdict::NotShown,
                    "{ty}, step {step}, limit 2^{bits} - {step} + 1"
                );
            }
            // A step of 1 never wraps under `i < limit`, whatever the limit.
            assert_eq!(verdict(&up_to(ty, top - 1, 1)), Verdict::Proved, "{ty}");
        }
    }

    fn widths() -> [(&'static str, u32); 5] {
        [
            ("u8", 8),
            ("u16", 16),
            ("u32", 32),
            ("u64", 64),
            ("usize", IntTy::Usize.bits()),
        ]
    }

    /// D3 at each width: `n /= k` and `n >>= s` shrink `n` under `n > 0`, and
    /// not when the divisor is 1 or the shift 0 (ADR 0155).
    #[test]
    fn a_quotient_by_a_constant_is_proved_when_it_divides() {
        for (ty, bits) in widths() {
            let top: u128 = 1 << bits;
            for k in [2u128, 3, 10, top - 1] {
                let source =
                    format!("fn f(mut n: {ty}) {{ while n > 0 decreases n {{ n /= {k}; }} }}");
                assert_eq!(verdict(&source), Verdict::Proved, "{ty}, / {k}");
            }
            let one = format!("fn f(mut n: {ty}) {{ while n > 0 decreases n {{ n /= 1; }} }}");
            assert_eq!(verdict(&one), Verdict::NotShown, "{ty}, / 1");
            for s in [1, 2, bits - 1] {
                let source =
                    format!("fn f(mut n: {ty}) {{ while n != 0 decreases n {{ n = n >> {s}; }} }}");
                assert_eq!(verdict(&source), Verdict::Proved, "{ty}, >> {s}");
            }
            let zero = format!("fn f(mut n: {ty}) {{ while n > 0 decreases n {{ n >>= 0; }} }}");
            assert_eq!(verdict(&zero), Verdict::NotShown, "{ty}, >> 0");
            let no_test =
                format!("fn f(mut n: {ty}, c: bool) {{ while c decreases n {{ n /= 10; }} }}");
            assert_eq!(verdict(&no_test), Verdict::NotShown, "{ty}, no test");
        }
    }

    /// D3 to D5 at each width: the middle of a range keeps either half, and a
    /// sum that may wrap does not.
    #[test]
    fn a_binary_search_is_proved_whichever_half_it_keeps() {
        for (ty, _) in widths() {
            let search = |mid: &str, low: &str, high: &str| {
                format!(
                    "fn f(mut lo: {ty}, mut hi: {ty}, c: bool) {{
                         while lo < hi decreases hi - lo {{
                             let mid: {ty} = {mid};
                             if c {{ lo = {low}; }} else {{ hi = {high}; }}
                         }}
                     }}"
                )
            };
            for mid in [
                "lo + (hi - lo) / 2",
                "lo + (hi - lo) / 3",
                "lo + ((hi - lo) >> 1)",
            ] {
                assert_eq!(
                    verdict(&search(mid, "mid + 1", "mid")),
                    Verdict::Proved,
                    "{ty}, {mid}"
                );
                // `lo = mid` needs `hi - lo >= 2`, which `lo < hi` does not say.
                assert_eq!(
                    verdict(&search(mid, "mid", "mid")),
                    Verdict::NotShown,
                    "{ty}, {mid}, lo = mid"
                );
                assert_eq!(
                    verdict(&search(mid, "mid + 1", "mid + 1")),
                    Verdict::NotShown,
                    "{ty}, {mid}, hi = mid + 1"
                );
            }
            assert_eq!(
                verdict(&search("(lo + hi) / 2", "mid + 1", "mid")),
                Verdict::NotShown,
                "{ty}, a sum that may wrap"
            );
        }
    }

    /// D5 at its edge, at each width: `lo = mid` shrinks `hi - lo` when it is
    /// at least the divisor, so `hi - lo > k - 1` does and `hi - lo > k - 2`
    /// does not.
    #[test]
    fn the_upper_half_needs_a_gap_of_at_least_the_divisor() {
        for (ty, _) in widths() {
            for k in [2u32, 3, 10] {
                let search = |gap: u32| {
                    format!(
                        "fn f(mut lo: {ty}, mut hi: {ty}, c: bool) {{
                             while hi - lo > {gap} decreases hi - lo {{
                                 let mid: {ty} = lo + (hi - lo) / {k};
                                 if c {{ lo = mid; }} else {{ hi = mid; }}
                             }}
                         }}"
                    )
                };
                assert_eq!(verdict(&search(k - 1)), Verdict::Proved, "{ty}, k = {k}");
                assert_eq!(verdict(&search(k - 2)), Verdict::NotShown, "{ty}, k = {k}");
            }
        }
    }

    /// A chain of statements that feed on each other through `%` makes a value
    /// that doubles with each, if nothing caps it: 24 of them took seconds and
    /// 32 would not end. Past the cap the value is not known, so the loop is
    /// not shown to decrease, and the proof ends at once.
    #[test]
    fn a_long_chain_of_remainders_ends() {
        let chain = |statements: usize| {
            let mut body = String::new();
            for i in 0..statements {
                if i % 2 == 0 {
                    body.push_str("a = a % b; ");
                } else {
                    body.push_str("b = b % a; ");
                }
            }
            format!("fn f(mut a: u32, mut b: u32) {{ while b > 0 decreases b {{ {body} }} }}")
        };
        let start = std::time::Instant::now();
        assert_eq!(verdict(&chain(200)), Verdict::NotShown);
        assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
        // Under the cap the proof is the same as ever: a short chain that ends
        // in the remainder by the variant is proved.
        assert_eq!(
            verdict(
                "fn f(mut a: u32, mut b: u32) {
                     while b > 0 decreases b {
                         let c: u32 = b % a;
                         a = b % (c + 1);
                         b = a % b;
                     }
                 }"
            ),
            Verdict::Proved
        );
    }

    /// D6 at each width.
    #[test]
    fn a_remainder_by_the_variant_is_proved() {
        for (ty, _) in widths() {
            let gcd = |remainder: &str| {
                format!(
                    "fn f(mut a: {ty}, mut b: {ty}) {{
                         while b != 0 decreases b {{
                             let r: {ty} = {remainder};
                             a = b;
                             b = r;
                         }}
                     }}"
                )
            };
            assert_eq!(verdict(&gcd("a % b")), Verdict::Proved, "{ty}");
            assert_eq!(verdict(&gcd("b % a")), Verdict::NotShown, "{ty}, b % a");
            assert_eq!(verdict(&gcd("a % 7")), Verdict::NotShown, "{ty}, a % 7");
        }
    }

    #[test]
    fn the_verdicts_are_those_of_both_targets() {
        let source = up_to("usize", 64, 4);
        assert_eq!(verdicts_on(&RISCV32IMAC, &source), [Verdict::Proved]);
        assert_eq!(verdicts_on(&THUMBV7M, &source), [Verdict::Proved]);
    }

    #[test]
    fn a_loop_body_that_always_leaves_has_no_second_iteration() {
        // Whatever the variant is, nothing is compared.
        assert_eq!(
            verdict("fn f(n: u32, p: &u32) -> u32 { while n > 0 decreases *p { return 1; } 0 }"),
            Verdict::Proved
        );
        assert_eq!(
            verdict("fn f(n: u32) -> u32 { loop decreases n { break 1; } }"),
            Verdict::Proved
        );
    }

    #[test]
    fn a_variant_that_is_not_known_is_reported_before_one_that_is_not_shown() {
        // The variant is a call on one path and `t` on the other: where it is
        // the call, its value is not known.
        assert_eq!(
            verdict(
                "fn g(x: u32) -> u32 { x }
                 fn f(mut t: u32, c: bool) {
                     while t > 0 decreases (if c { g(t) } else { t }) { t -= 1; }
                 }"
            ),
            Verdict::ValueNotKnown
        );
        assert_eq!(
            verdict("fn f(mut t: u32) { while t > 0 decreases t { } }"),
            Verdict::NotShown
        );
    }

    #[test]
    fn too_many_paths_is_reported_before_the_others() {
        // 13 independent tests: past the limit, whatever else holds.
        let tests: String = [
            "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m",
        ]
        .iter()
        .map(|x| format!("if {x} < 1 {{ t += 1; }}"))
        .collect();
        let source = format!(
            "fn f(a: u32, b: u32, c: u32, d: u32, e: u32, f: u32, g: u32, h: u32, i: u32, j: u32, k: u32, l: u32, m: u32, mut t: u32) {{
                loop decreases a + b + c + d + e + f + g + h + i + j + k + l + m {{
                    {tests}
                    if t == 0 {{ break; }}
                }}
            }}"
        );
        assert_eq!(verdict(&source), Verdict::TooManyPaths);
    }

    #[test]
    fn checks_in_a_comptime_body_are_not_looked_at() {
        let found = verdicts(
            "const X: u32 = comptime { let mut t: u32 = 3; while t > 0 decreases t { t -= 1; } t };",
        );
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn what_a_loop_inside_the_loop_writes_is_not_known_after_it() {
        // `t` is stepped by the inner loop, which may run any number of times.
        assert_eq!(
            verdict(
                "fn r() -> bool { true }
                 fn f(mut t: u32) { while t > 0 decreases t { while r() { t -= 1; } } }"
            ),
            Verdict::NotShown
        );
        // What it does not write is followed through it.
        assert_eq!(
            verdict(
                "fn r() -> bool { true }
                 fn f(mut t: u32) {
                     while t > 0 decreases t {
                         let mut j: u32 = 0;
                         while r() { j += 1; }
                         t -= 1;
                     }
                 }"
            ),
            Verdict::Proved
        );
    }

    #[test]
    fn a_local_written_once_with_a_constant_is_that_constant_at_the_head() {
        assert_eq!(
            verdict(
                "fn f() { let n: u32 = 64; let mut i: u32 = 0; while i < n decreases n - i { i += 4; } }"
            ),
            Verdict::Proved
        );
        // Written twice, the first value is not known: `n` may be anything.
        assert_eq!(
            verdict(
                "fn f(c: bool) {
                     let mut n: u32 = 64;
                     if c { n = 4294967295; }
                     let mut i: u32 = 0;
                     while i < n decreases n - i { i += 4; }
                 }"
            ),
            Verdict::NotShown
        );
    }

    #[test]
    fn the_bounds_of_a_value_that_the_variant_lacks_do_not_matter() {
        // `c < 3` bounds `c`, which the variant `n - i` does not mention: the
        // two paths know the same afterwards.
        assert_eq!(
            verdict(
                "fn f(n: u32, c: u32) {
                     let mut i: u32 = 0;
                     while i < n decreases n - i {
                         if c < 3 { i += 1; } else { i += 1; }
                     }
                 }"
            ),
            Verdict::Proved
        );
    }
}
