//! The guard of the proof of loop variants (ADR 0155, "Consequences").
//!
//! The proof removes a check in silence, so a wrong proof is a loop that hangs
//! with nothing to say why. This test generates loops over `u8` variables,
//! asks `--emit=variants` which of them are proved, and runs each proved one
//! on a model written here, in Rust, from every starting value of two of its
//! variables and some of the third: no second iteration may start with a
//! variant that is not below the one before.
//!
//! A loop is an AST (`Loop`) that is both rendered as Erebos source and run by
//! the model, so that the two cannot drift apart in what a loop says; that the
//! model means what the language means is the test of the evaluator
//! (`the_model_agrees_with_the_evaluator`). Half of the loops are the proved
//! loops of ADR 0155 and of M7.3's tests (`Template`s), an eighth of them as
//! they are and the rest with one thing changed (the comparison, a constant,
//! an operator, the operands, the branch taken, one more or less, a statement
//! put in or taken out), since a wrong proof is likeliest next to a right one;
//! the other half are random, from the statements and expressions that the
//! proof follows. After them come the edge loops (`edge_cases`): each template
//! with each constant, operator, comparison, branch and statement changed
//! once, the same in every run.
//!
//! Not generated: a shift by a variable (the amount is a literal below the
//! width), signed variables and widths other than `u8` (the unit tests of
//! `src/analysis/variants` cover the widths), fields, calls other than
//! `ready()`, and values read from memory.
//!
//! - `EREBOS_VARIANT_LOOPS`: how many loops to generate (default
//!   `DEFAULT_LOOPS`).
//! - `EREBOS_VARIANT_SEED`: the seed of the first one (default 0). When it is
//!   set, the edge loops are left out; a seed from `EDGE_BASE` on is the edge
//!   loop of that number.

mod common;

use std::collections::HashMap;
use std::env;
use std::fs;
use std::mem;
use std::path::{Path, PathBuf};
use std::thread;

use common::board;
use common::generator::Rng;
use erebos::driver::{self, OptLevel, Stage};
use erebos::target::{self, Target};

/// How many loops `no_proved_variant_fails` generates without
/// `EREBOS_VARIANT_LOOPS`.
const DEFAULT_LOOPS: u64 = 300;

/// How many variants a run of the model evaluates: two, so that one pair of
/// iterations in a row is compared, and a third for the pair after it.
const EVALUATIONS: usize = 3;

/// The values of the third variable of a loop that mentions three, besides
/// two of its seed; the first two take every value.
const THIRD: [u8; 4] = [0, 1, 128, 255];

// -- The loops ----------------------------------------------------------------

/// The variables of a loop: the parameters `a`, `b` and `c`, and `m`, which
/// starts at a constant of the loop.
const NAMES: [&str; 4] = ["a", "b", "c", "m"];
const M: usize = 3;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shr,
    Shl,
    And,
    Or,
    Xor,
}

impl Op {
    const ALL: [Op; 10] = [
        Op::Add,
        Op::Sub,
        Op::Mul,
        Op::Div,
        Op::Rem,
        Op::Shr,
        Op::Shl,
        Op::And,
        Op::Or,
        Op::Xor,
    ];

    fn symbol(self) -> &'static str {
        match self {
            Op::Add => "+",
            Op::Sub => "-",
            Op::Mul => "*",
            Op::Div => "/",
            Op::Rem => "%",
            Op::Shr => ">>",
            Op::Shl => "<<",
            Op::And => "&",
            Op::Or => "|",
            Op::Xor => "^",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Expr {
    Var(usize),
    Lit(u8),
    Bin(Op, Box<Expr>, Box<Expr>),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Rel {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

impl Rel {
    const ALL: [Rel; 6] = [Rel::Lt, Rel::Le, Rel::Gt, Rel::Ge, Rel::Eq, Rel::Ne];

    fn symbol(self) -> &'static str {
        match self {
            Rel::Lt => "<",
            Rel::Le => "<=",
            Rel::Gt => ">",
            Rel::Ge => ">=",
            Rel::Eq => "==",
            Rel::Ne => "!=",
        }
    }

    fn holds(self, x: u8, y: u8) -> bool {
        match self {
            Rel::Lt => x < y,
            Rel::Le => x <= y,
            Rel::Gt => x > y,
            Rel::Ge => x >= y,
            Rel::Eq => x == y,
            Rel::Ne => x != y,
        }
    }
}

/// A condition. `Ready` is a call of `ready()`, which is `true`, so that the
/// model runs it as `true` and the proof sees a value it does not know.
#[derive(Clone, PartialEq, Debug)]
enum Cond {
    Cmp(Rel, Expr, Expr),
    Not(Box<Cond>),
    And(Box<Cond>, Box<Cond>),
    Or(Box<Cond>, Box<Cond>),
    Ready,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Jump {
    Break,
    Continue,
    /// `break 'l`, the label of the loop that has the variant.
    BreakOuter,
    ContinueOuter,
}

#[derive(Clone, PartialEq, Debug)]
enum Stmt {
    Assign(usize, Expr),
    If(Cond, Vec<Stmt>, Vec<Stmt>),
    Jump(Jump),
    /// `for t: usize in 0..n { .. }`, the variable not used.
    For(u8, Vec<Stmt>),
    /// `match v { 3 => { .. } .. _ => { .. } }`.
    Match(usize, Vec<(u8, Vec<Stmt>)>, Vec<Stmt>),
}

/// A loop with a variant: `'l: while cond decreases variant { body }`, or
/// `'l: loop decreases variant { body }` with no `cond`, over `a`, `b` and `c`
/// (the parameters of its function) and `m`, which starts at `m0`.
#[derive(Clone, PartialEq, Debug)]
struct Loop {
    cond: Option<Cond>,
    variant: Expr,
    body: Vec<Stmt>,
    m0: u8,
}

fn var(i: usize) -> Expr {
    Expr::Var(i)
}

fn lit(n: u8) -> Expr {
    Expr::Lit(n)
}

fn bin(op: Op, l: Expr, r: Expr) -> Expr {
    Expr::Bin(op, Box::new(l), Box::new(r))
}

fn cmp(rel: Rel, l: Expr, r: Expr) -> Cond {
    Cond::Cmp(rel, l, r)
}

fn set(i: usize, e: Expr) -> Stmt {
    Stmt::Assign(i, e)
}

fn dec(i: usize, c: u8) -> Stmt {
    set(i, bin(Op::Sub, var(i), lit(c)))
}

fn inc(i: usize, c: u8) -> Stmt {
    set(i, bin(Op::Add, var(i), lit(c)))
}

// -- Rendering ----------------------------------------------------------------

/// `left` is whether the expression stands where a literal has no type of its
/// own (the left operand of an operator, the left of a comparison, the
/// variant), so that it is cast.
fn render_expr(e: &Expr, left: bool) -> String {
    match e {
        Expr::Var(i) => NAMES[*i].to_string(),
        Expr::Lit(n) if left => format!("({n} as u8)"),
        Expr::Lit(n) => n.to_string(),
        Expr::Bin(op, l, r) => format!(
            "({} {} {})",
            render_expr(l, true),
            op.symbol(),
            render_expr(r, false)
        ),
    }
}

fn render_cond(c: &Cond) -> String {
    match c {
        Cond::Cmp(rel, l, r) => format!(
            "{} {} {}",
            render_expr(l, true),
            rel.symbol(),
            render_expr(r, false)
        ),
        Cond::Not(c) => format!("!({})", render_cond(c)),
        Cond::And(l, r) => format!("({} && {})", render_cond(l), render_cond(r)),
        Cond::Or(l, r) => format!("({} || {})", render_cond(l), render_cond(r)),
        Cond::Ready => "ready()".to_string(),
    }
}

fn render_block(stmts: &[Stmt], indent: usize, fors: usize, out: &mut String) {
    let pad = "    ".repeat(indent);
    for stmt in stmts {
        match stmt {
            Stmt::Assign(i, e) => {
                out.push_str(&format!(
                    "{pad}{} = {};\n",
                    NAMES[*i],
                    render_expr(e, false)
                ));
            }
            Stmt::If(c, then, other) => {
                out.push_str(&format!("{pad}if {} {{\n", render_cond(c)));
                render_block(then, indent + 1, fors, out);
                if other.is_empty() {
                    out.push_str(&format!("{pad}}}\n"));
                } else {
                    out.push_str(&format!("{pad}}} else {{\n"));
                    render_block(other, indent + 1, fors, out);
                    out.push_str(&format!("{pad}}}\n"));
                }
            }
            Stmt::Jump(j) => out.push_str(&format!(
                "{pad}{};\n",
                match j {
                    Jump::Break => "break",
                    Jump::Continue => "continue",
                    Jump::BreakOuter => "break 'l",
                    Jump::ContinueOuter => "continue 'l",
                }
            )),
            Stmt::For(n, body) => {
                out.push_str(&format!("{pad}for t{fors}: usize in 0..{n} {{\n"));
                render_block(body, indent + 1, fors + 1, out);
                out.push_str(&format!("{pad}}}\n"));
            }
            Stmt::Match(i, arms, default) => {
                out.push_str(&format!("{pad}match {} {{\n", NAMES[*i]));
                for (value, body) in arms {
                    out.push_str(&format!("{pad}    {value} => {{\n"));
                    render_block(body, indent + 2, fors, out);
                    out.push_str(&format!("{pad}    }}\n"));
                }
                out.push_str(&format!("{pad}    _ => {{\n"));
                render_block(default, indent + 2, fors, out);
                out.push_str(&format!("{pad}    }}\n{pad}}}\n"));
            }
        }
    }
}

/// The function `name` that runs the loop and returns what the variables hold
/// at the end, packed into a `u32`.
fn render_fn(name: &str, lp: &Loop) -> String {
    let mut out = format!(
        "fn {name}(mut a: u8, mut b: u8, mut c: u8) -> u32 {{\n    let mut m: u8 = {};\n",
        lp.m0
    );
    let variant = render_expr(&lp.variant, true);
    match &lp.cond {
        Some(c) => out.push_str(&format!(
            "    'l: while {} decreases {variant} {{\n",
            render_cond(c)
        )),
        None => out.push_str(&format!("    'l: loop decreases {variant} {{\n")),
    }
    render_block(&lp.body, 2, 0, &mut out);
    out.push_str("    }\n");
    out.push_str(
        "    ((a as u32) << 24) | ((b as u32) << 16) | ((c as u32) << 8) | (m as u32)\n}\n",
    );
    out
}

const PRELUDE: &str = "fn ready() -> bool { true }\n\n";
const EPILOGUE: &str = "\nentry fn main() -> ! { loop {} }\npanic fn on_panic() -> ! { loop {} }\n";

// -- The model ----------------------------------------------------------------

type State = [u8; 4];

/// The value of `e`, or `None` where the program would divide by zero.
fn eval(e: &Expr, s: &State) -> Option<u8> {
    Some(match e {
        Expr::Var(i) => s[*i],
        Expr::Lit(n) => *n,
        Expr::Bin(op, l, r) => {
            let (x, y) = (eval(l, s)?, eval(r, s)?);
            match op {
                Op::Add => x.wrapping_add(y),
                Op::Sub => x.wrapping_sub(y),
                Op::Mul => x.wrapping_mul(y),
                Op::Div => x.checked_div(y)?,
                Op::Rem => x.checked_rem(y)?,
                Op::Shr => x >> (y % 8),
                Op::Shl => x << (y % 8),
                Op::And => x & y,
                Op::Or => x | y,
                Op::Xor => x ^ y,
            }
        }
    })
}

/// The answers of `ready()`: the proof does not know what a call returns, so
/// the model answers by the bits of `mask`, the `n`th call by bit `n % 32`
/// (`true` for a set bit), whatever the rendered function returns.
struct Ready {
    mask: u32,
    calls: u32,
}

impl Ready {
    fn new(mask: u32) -> Self {
        Ready { mask, calls: 0 }
    }

    fn call(&mut self) -> bool {
        let answer = (self.mask >> (self.calls % 32)) & 1 == 1;
        self.calls += 1;
        answer
    }
}

/// The masks that a loop with `ready()` is run with: all `true` (what the
/// function returns), all `false`, and two patterns that alternate by one and by
/// two calls, so that a path that needs the answer to change from one
/// iteration to the next is run.
const READY_MASKS: [u32; 4] = [u32::MAX, 0, 0xAAAA_AAAA, 0xCCCC_CCCC];

fn eval_cond(c: &Cond, s: &State, r: &mut Ready) -> Option<bool> {
    Some(match c {
        Cond::Cmp(rel, l, rhs) => rel.holds(eval(l, s)?, eval(rhs, s)?),
        Cond::Not(c) => !eval_cond(c, s, r)?,
        Cond::And(l, rhs) => eval_cond(l, s, r)? && eval_cond(rhs, s, r)?,
        Cond::Or(l, rhs) => eval_cond(l, s, r)? || eval_cond(rhs, s, r)?,
        Cond::Ready => r.call(),
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Flow {
    Next,
    Break,
    Continue,
    BreakOuter,
    ContinueOuter,
    /// A division by zero: the program stops with a panic that is not the
    /// variant's.
    Abort,
}

fn exec(block: &[Stmt], s: &mut State, r: &mut Ready) -> Flow {
    for stmt in block {
        let flow = match stmt {
            Stmt::Assign(i, e) => match eval(e, s) {
                Some(v) => {
                    s[*i] = v;
                    Flow::Next
                }
                None => Flow::Abort,
            },
            Stmt::If(c, then, other) => match eval_cond(c, s, r) {
                Some(true) => exec(then, s, r),
                Some(false) => exec(other, s, r),
                None => Flow::Abort,
            },
            Stmt::Jump(Jump::Break) => Flow::Break,
            Stmt::Jump(Jump::Continue) => Flow::Continue,
            Stmt::Jump(Jump::BreakOuter) => Flow::BreakOuter,
            Stmt::Jump(Jump::ContinueOuter) => Flow::ContinueOuter,
            Stmt::For(n, body) => {
                let mut flow = Flow::Next;
                for _ in 0..*n {
                    match exec(body, s, r) {
                        Flow::Break => break,
                        Flow::Next | Flow::Continue => {}
                        other => {
                            flow = other;
                            break;
                        }
                    }
                }
                flow
            }
            Stmt::Match(i, arms, default) => {
                let body = arms
                    .iter()
                    .find(|(value, _)| *value == s[*i])
                    .map_or(default, |(_, body)| body);
                exec(body, s, r)
            }
        };
        if flow != Flow::Next {
            return flow;
        }
    }
    Flow::Next
}

#[derive(Clone, PartialEq, Debug)]
enum Outcome {
    /// The loop ended, with the variables as they were then.
    Done(State),
    /// The variant of the `evaluation`th iteration (counted from 1) was `now`,
    /// not below the `last` of the one before.
    Failed {
        evaluation: usize,
        last: u8,
        now: u8,
    },
    /// A division by zero.
    Aborted,
    /// `limit` variants were evaluated and each was below the one before.
    Stopped,
}

/// Runs the loop from `start` until it ends, fails its variant, or has
/// evaluated `limit` variants, with the calls of `ready()` answered by `mask`.
fn run(lp: &Loop, start: [u8; 3], limit: usize, mask: u32) -> Outcome {
    let mut s: State = [start[0], start[1], start[2], lp.m0];
    let mut ready = Ready::new(mask);
    let mut last: Option<u8> = None;
    for evaluation in 1..=limit {
        if let Some(c) = &lp.cond {
            match eval_cond(c, &s, &mut ready) {
                None => return Outcome::Aborted,
                Some(false) => return Outcome::Done(s),
                Some(true) => {}
            }
        }
        let Some(now) = eval(&lp.variant, &s) else {
            return Outcome::Aborted;
        };
        if let Some(last) = last
            && now >= last
        {
            return Outcome::Failed {
                evaluation,
                last,
                now,
            };
        }
        last = Some(now);
        match exec(&lp.body, &mut s, &mut ready) {
            Flow::Break | Flow::BreakOuter => return Outcome::Done(s),
            Flow::Abort => return Outcome::Aborted,
            Flow::Next | Flow::Continue | Flow::ContinueOuter => {}
        }
    }
    Outcome::Stopped
}

/// The variables among `a`, `b` and `c` that the loop reads or writes.
fn mentioned(lp: &Loop) -> [bool; 3] {
    let mut seen = [false; 3];
    let mut copy = lp.clone();
    exprs_mut(&mut copy, &mut |e| {
        if let Expr::Var(i) = e
            && *i < 3
        {
            seen[*i] = true;
        }
        false
    });
    stmts_mut(&mut copy.body, &mut |s| {
        match s {
            Stmt::Assign(i, _) | Stmt::Match(i, ..) if *i < 3 => seen[*i] = true,
            _ => {}
        }
        false
    });
    seen
}

/// What a proved loop did wrong.
#[derive(Debug)]
struct Failure {
    start: [u8; 3],
    ready: u32,
    evaluation: usize,
    last: u8,
    now: u8,
}

/// Whether the loop calls `ready()`.
fn has_ready(lp: &Loop) -> bool {
    let mut found = false;
    conds_mut(&mut lp.clone(), &mut |c| {
        found |= matches!(c, Cond::Ready);
        false
    });
    found
}

/// Looks for a start from which the variant of the loop does not decrease:
/// every value of the first two variables it mentions, `THIRD` and two
/// values of the seed for the third, and, where it calls `ready()`, each of
/// `READY_MASKS` for its answers. The variables it does not mention stay at 0.
fn find_failure(lp: &Loop, seed: u64) -> Option<Failure> {
    let seen = mentioned(lp);
    let used: Vec<usize> = (0..3).filter(|i| seen[*i]).collect();
    let (first, second) = (used.first().copied(), used.get(1).copied());
    let third = used.get(2).copied();
    let mut rng = Rng::new(seed ^ 0x7417);
    let thirds: Vec<u8> = if third.is_some() {
        let mut thirds = THIRD.to_vec();
        thirds.extend((0..2).map(|_| rng.below(256) as u8));
        thirds
    } else {
        vec![0]
    };
    let masks: &[u32] = if has_ready(lp) {
        &READY_MASKS
    } else {
        &[u32::MAX]
    };
    for &z in &thirds {
        for x in 0..=255u8 {
            for y in 0..=255u8 {
                let mut start = [0u8; 3];
                if let Some(i) = first {
                    start[i] = x;
                }
                if let Some(i) = second {
                    start[i] = y;
                }
                if let Some(i) = third {
                    start[i] = z;
                }
                for &ready in masks {
                    if let Outcome::Failed {
                        evaluation,
                        last,
                        now,
                    } = run(lp, start, EVALUATIONS, ready)
                    {
                        return Some(Failure {
                            start,
                            ready,
                            evaluation,
                            last,
                            now,
                        });
                    }
                }
                if second.is_none() {
                    break;
                }
            }
            if first.is_none() {
                break;
            }
        }
    }
    None
}

// -- Walking and changing a loop ------------------------------------------------

/// Calls `f` on `e` and, until it answers `true`, on each expression inside.
fn expr_mut(e: &mut Expr, f: &mut dyn FnMut(&mut Expr) -> bool) -> bool {
    if f(e) {
        return true;
    }
    match e {
        Expr::Bin(_, l, r) => expr_mut(l, f) || expr_mut(r, f),
        _ => false,
    }
}

fn cond_exprs_mut(c: &mut Cond, f: &mut dyn FnMut(&mut Expr) -> bool) -> bool {
    match c {
        Cond::Cmp(_, l, r) => expr_mut(l, f) || expr_mut(r, f),
        Cond::Not(c) => cond_exprs_mut(c, f),
        Cond::And(l, r) | Cond::Or(l, r) => cond_exprs_mut(l, f) || cond_exprs_mut(r, f),
        Cond::Ready => false,
    }
}

fn block_exprs_mut(b: &mut [Stmt], f: &mut dyn FnMut(&mut Expr) -> bool) -> bool {
    b.iter_mut().any(|s| match s {
        Stmt::Assign(_, e) => expr_mut(e, f),
        Stmt::If(c, t, e) => cond_exprs_mut(c, f) || block_exprs_mut(t, f) || block_exprs_mut(e, f),
        Stmt::For(_, b) => block_exprs_mut(b, f),
        Stmt::Match(_, arms, d) => {
            arms.iter_mut().any(|(_, b)| block_exprs_mut(b, f)) || block_exprs_mut(d, f)
        }
        Stmt::Jump(_) => false,
    })
}

/// Every expression of the loop, the variant and the conditions included.
fn exprs_mut(lp: &mut Loop, f: &mut dyn FnMut(&mut Expr) -> bool) -> bool {
    expr_mut(&mut lp.variant, f)
        || lp.cond.as_mut().is_some_and(|c| cond_exprs_mut(c, f))
        || block_exprs_mut(&mut lp.body, f)
}

fn cond_mut(c: &mut Cond, f: &mut dyn FnMut(&mut Cond) -> bool) -> bool {
    if f(c) {
        return true;
    }
    match c {
        Cond::Not(c) => cond_mut(c, f),
        Cond::And(l, r) | Cond::Or(l, r) => cond_mut(l, f) || cond_mut(r, f),
        Cond::Cmp(..) | Cond::Ready => false,
    }
}

fn block_conds_mut(b: &mut [Stmt], f: &mut dyn FnMut(&mut Cond) -> bool) -> bool {
    b.iter_mut().any(|s| match s {
        Stmt::If(c, t, e) => cond_mut(c, f) || block_conds_mut(t, f) || block_conds_mut(e, f),
        Stmt::For(_, b) => block_conds_mut(b, f),
        Stmt::Match(_, arms, d) => {
            arms.iter_mut().any(|(_, b)| block_conds_mut(b, f)) || block_conds_mut(d, f)
        }
        Stmt::Assign(..) | Stmt::Jump(_) => false,
    })
}

/// Every condition of the loop, the one of the `while` included.
fn conds_mut(lp: &mut Loop, f: &mut dyn FnMut(&mut Cond) -> bool) -> bool {
    lp.cond.as_mut().is_some_and(|c| cond_mut(c, f)) || block_conds_mut(&mut lp.body, f)
}

/// Every statement of `b`, and of the blocks inside.
fn stmts_mut(b: &mut [Stmt], f: &mut dyn FnMut(&mut Stmt) -> bool) -> bool {
    b.iter_mut().any(|s| {
        if f(s) {
            return true;
        }
        match s {
            Stmt::If(_, t, e) => stmts_mut(t, f) || stmts_mut(e, f),
            Stmt::For(_, b) => stmts_mut(b, f),
            Stmt::Match(_, arms, d) => {
                arms.iter_mut().any(|(_, b)| stmts_mut(b, f)) || stmts_mut(d, f)
            }
            Stmt::Assign(..) | Stmt::Jump(_) => false,
        }
    })
}

/// `b` and every block inside it.
fn blocks_mut(b: &mut Vec<Stmt>, f: &mut dyn FnMut(&mut Vec<Stmt>) -> bool) -> bool {
    if f(b) {
        return true;
    }
    b.iter_mut().any(|s| match s {
        Stmt::If(_, t, e) => blocks_mut(t, f) || blocks_mut(e, f),
        Stmt::For(_, b) => blocks_mut(b, f),
        Stmt::Match(_, arms, d) => {
            arms.iter_mut().any(|(_, b)| blocks_mut(b, f)) || blocks_mut(d, f)
        }
        Stmt::Assign(..) | Stmt::Jump(_) => false,
    })
}

/// A walk over the nodes of a loop, as `exprs_mut` and `conds_mut` are.
type Walk<T> = fn(&mut Loop, &mut dyn FnMut(&mut T) -> bool) -> bool;

/// How many nodes `walk` visits.
fn count_nodes<T>(lp: &Loop, walk: Walk<T>) -> usize {
    let mut count = 0;
    walk(&mut lp.clone(), &mut |_| {
        count += 1;
        false
    });
    count
}

/// Calls `apply` on the `at`th node that `walk` visits, and says whether it
/// changed something.
fn change_at<T>(
    lp: &mut Loop,
    walk: Walk<T>,
    mut at: usize,
    apply: &mut dyn FnMut(&mut T) -> bool,
) -> bool {
    let mut changed = false;
    walk(lp, &mut |node| {
        if at == 0 {
            changed = apply(node);
            true
        } else {
            at -= 1;
            false
        }
    });
    changed
}

/// Calls `apply` on one node picked at random among those `walk` visits, and
/// says whether it changed something.
fn change_one<T>(
    lp: &mut Loop,
    rng: &mut Rng,
    walk: Walk<T>,
    apply: &mut dyn FnMut(&mut T, &mut Rng) -> bool,
) -> bool {
    let count = count_nodes(lp, walk);
    if count == 0 {
        return false;
    }
    let at = rng.below(count);
    change_at(lp, walk, at, &mut |node| apply(node, rng))
}

fn block_walk(lp: &mut Loop, f: &mut dyn FnMut(&mut Vec<Stmt>) -> bool) -> bool {
    blocks_mut(&mut lp.body, f)
}

fn stmt_walk(lp: &mut Loop, f: &mut dyn FnMut(&mut Stmt) -> bool) -> bool {
    stmts_mut(&mut lp.body, f)
}

/// Makes the loop one the compiler accepts: a shift by a literal below the
/// width, a divisor that is no literal 0, a jump that ends its block, a `for`
/// of one to three iterations, and arms that differ.
fn normalize(lp: &mut Loop) {
    exprs_mut(lp, &mut |e| {
        if let Expr::Bin(op, _, r) = e {
            match op {
                Op::Shr | Op::Shl => {
                    let n = match **r {
                        Expr::Lit(n) => n % 8,
                        _ => 1,
                    };
                    **r = Expr::Lit(n);
                }
                Op::Div | Op::Rem if **r == Expr::Lit(0) => **r = Expr::Lit(1),
                _ => {}
            }
        }
        false
    });
    block_walk(lp, &mut |b| {
        if let Some(at) = b.iter().position(|s| matches!(s, Stmt::Jump(_))) {
            b.truncate(at + 1);
        }
        false
    });
    stmt_walk(lp, &mut |s| {
        match s {
            Stmt::For(n, _) => *n = (*n).clamp(1, 3),
            Stmt::Match(_, arms, _) => {
                let mut seen = Vec::new();
                arms.retain(|(value, _)| {
                    let new = !seen.contains(value);
                    seen.push(*value);
                    new
                });
            }
            _ => {}
        }
        false
    });
}

fn has_var(e: &Expr) -> bool {
    match e {
        Expr::Var(_) => true,
        Expr::Lit(_) => false,
        Expr::Bin(_, l, r) => has_var(l) || has_var(r),
    }
}

/// Whether the loop is one the generator may keep: its variant and each of its
/// comparisons hold a variable (else the value would be known at compile time,
/// ADR 0154), a `loop` has a `break`, and it is not far too large.
fn acceptable(lp: &Loop) -> bool {
    let mut copy = lp.clone();
    let mut nodes = 0;
    let mut cmps_have_vars = true;
    conds_mut(&mut copy, &mut |c| {
        if let Cond::Cmp(_, l, r) = c
            && !has_var(l)
            && !has_var(r)
        {
            cmps_have_vars = false;
        }
        false
    });
    exprs_mut(&mut copy, &mut |_| {
        nodes += 1;
        false
    });
    let mut breaks = false;
    stmt_walk(&mut copy, &mut |s| {
        nodes += 1;
        breaks |= matches!(s, Stmt::Jump(Jump::Break | Jump::BreakOuter));
        false
    });
    has_var(&lp.variant) && cmps_have_vars && (lp.cond.is_some() || breaks) && nodes <= 160
}

fn other_op(rng: &mut Rng, op: Op) -> Op {
    loop {
        let new = rng.pick(&Op::ALL);
        if new != op {
            return new;
        }
    }
}

fn other_rel(rng: &mut Rng, rel: Rel) -> Rel {
    loop {
        let new = rng.pick(&Rel::ALL);
        if new != rel {
            return new;
        }
    }
}

/// `lp` with one thing changed, or `None` where a few tries gave nothing the
/// generator may keep.
fn change(lp: &Loop, rng: &mut Rng) -> Option<Loop> {
    for _ in 0..12 {
        let mut next = lp.clone();
        // A constant changed by one is likelier than the others: it moves a
        // loop to the edge of a rule.
        let done = match rng.pick(&[0, 1, 1, 1, 2, 3, 4, 5, 6, 7, 8]) {
            // The comparison.
            0 => change_one(&mut next, rng, conds_mut, &mut |c: &mut Cond, rng| {
                if let Cond::Cmp(rel, ..) = c {
                    *rel = other_rel(rng, *rel);
                    true
                } else {
                    false
                }
            }),
            // A constant: by one, or any.
            1 => change_one(&mut next, rng, exprs_mut, &mut |e: &mut Expr, rng| {
                if let Expr::Lit(n) = e {
                    *n = match rng.below(4) {
                        0 => n.wrapping_add(1),
                        1 => n.wrapping_sub(1),
                        2 => rng.below(10) as u8,
                        _ => rng.below(256) as u8,
                    };
                    true
                } else {
                    false
                }
            }),
            // An operator.
            2 => change_one(&mut next, rng, exprs_mut, &mut |e: &mut Expr, rng| {
                if let Expr::Bin(op, ..) = e {
                    *op = other_op(rng, *op);
                    true
                } else {
                    false
                }
            }),
            // The operands, swapped.
            3 => change_one(&mut next, rng, exprs_mut, &mut |e: &mut Expr, _| {
                if let Expr::Bin(_, l, r) = e {
                    mem::swap(l, r);
                    true
                } else {
                    false
                }
            }),
            // A variable for another.
            4 => change_one(&mut next, rng, exprs_mut, &mut |e: &mut Expr, rng| {
                if let Expr::Var(i) = e {
                    *i = (*i + 1 + rng.below(3)) % 4;
                    true
                } else {
                    false
                }
            }),
            // The branch taken.
            5 => change_one(&mut next, rng, stmt_walk, &mut |s: &mut Stmt, rng| {
                if let Stmt::If(c, then, other) = s {
                    if rng.chance(1, 2) {
                        mem::swap(then, other);
                    } else {
                        *c = Cond::Not(Box::new(c.clone()));
                    }
                    true
                } else {
                    false
                }
            }),
            // One more or one less.
            6 => change_one(&mut next, rng, exprs_mut, &mut |e: &mut Expr, rng| {
                let op = if rng.chance(1, 2) { Op::Add } else { Op::Sub };
                let old = mem::replace(e, lit(0));
                *e = bin(op, old, lit(1));
                true
            }),
            // A statement put in: an assignment, an `if`, a `for`, a `match`.
            7 => change_one(&mut next, rng, block_walk, &mut |b: &mut Vec<Stmt>, rng| {
                let at = rng.below(b.len() + 1);
                b.insert(at, rand_stmt(rng, 2, true));
                true
            }),
            // A statement taken out.
            _ => change_one(&mut next, rng, block_walk, &mut |b: &mut Vec<Stmt>, rng| {
                if b.is_empty() {
                    false
                } else {
                    b.remove(rng.below(b.len()));
                    true
                }
            }),
        };
        normalize(&mut next);
        if done && next != *lp && acceptable(&next) {
            return Some(next);
        }
    }
    None
}

// -- Random loops ----------------------------------------------------------------

fn small(rng: &mut Rng) -> u8 {
    match rng.below(4) {
        0 => rng.below(4) as u8,
        1 => rng.below(10) as u8,
        2 => rng.below(256) as u8,
        _ => rng.pick(&[1, 2, 3, 4, 8, 16, 100, 127, 128, 255]),
    }
}

fn rand_leaf(rng: &mut Rng) -> Expr {
    if rng.chance(7, 10) {
        var(rng.below(4))
    } else {
        lit(small(rng))
    }
}

fn rand_expr(rng: &mut Rng, depth: usize) -> Expr {
    if depth == 0 || rng.chance(1, 3) {
        return rand_leaf(rng);
    }
    // Sums and differences, quotients and remainders are what the proof
    // follows; the others are values it does not know.
    let op = rng.pick(&[
        Op::Add,
        Op::Add,
        Op::Add,
        Op::Sub,
        Op::Sub,
        Op::Sub,
        Op::Sub,
        Op::Div,
        Op::Div,
        Op::Shr,
        Op::Rem,
        Op::Rem,
        Op::Mul,
        Op::And,
        Op::Or,
        Op::Xor,
        Op::Shl,
    ]);
    let l = rand_expr(rng, depth - 1);
    let r = match op {
        Op::Div | Op::Rem if rng.chance(1, 2) => var(rng.below(4)),
        Op::Div | Op::Rem => lit(1 + rng.below(255) as u8),
        Op::Shr | Op::Shl => lit(rng.below(8) as u8),
        _ => rand_expr(rng, depth - 1),
    };
    bin(op, l, r)
}

fn rand_cmp(rng: &mut Rng) -> Cond {
    let mut l = rand_expr(rng, 1);
    let r = rand_expr(rng, 1);
    if !has_var(&l) && !has_var(&r) {
        l = var(rng.below(4));
    }
    cmp(rng.pick(&Rel::ALL), l, r)
}

fn rand_cond(rng: &mut Rng, depth: usize) -> Cond {
    if depth == 0 {
        return rand_cmp(rng);
    }
    match rng.below(20) {
        0..=10 => rand_cmp(rng),
        11..=13 => Cond::Not(Box::new(rand_cond(rng, depth - 1))),
        14..=16 => Cond::And(
            Box::new(rand_cond(rng, depth - 1)),
            Box::new(rand_cond(rng, depth - 1)),
        ),
        17..=18 => Cond::Or(
            Box::new(rand_cond(rng, depth - 1)),
            Box::new(rand_cond(rng, depth - 1)),
        ),
        _ => Cond::Ready,
    }
}

fn rand_block(rng: &mut Rng, depth: usize, max: usize, jumps: bool) -> Vec<Stmt> {
    let n = 1 + rng.below(max);
    (0..n).map(|_| rand_stmt(rng, depth, jumps)).collect()
}

fn rand_stmt(rng: &mut Rng, depth: usize, jumps: bool) -> Stmt {
    let kind = if depth == 0 { 0 } else { rng.below(20) };
    match kind {
        0..=8 => Stmt::Assign(rng.below(4), rand_expr(rng, 2)),
        9..=13 => {
            let other = if rng.chance(1, 2) {
                rand_block(rng, depth - 1, 2, jumps)
            } else {
                Vec::new()
            };
            Stmt::If(
                rand_cond(rng, 1),
                rand_block(rng, depth - 1, 2, jumps),
                other,
            )
        }
        14..=15 if jumps => Stmt::Jump(rng.pick(&[
            Jump::Break,
            Jump::Break,
            Jump::Continue,
            Jump::BreakOuter,
            Jump::ContinueOuter,
        ])),
        14..=16 => Stmt::For(1 + rng.below(3) as u8, rand_block(rng, depth - 1, 2, true)),
        17..=18 => {
            let arms = (0..1 + rng.below(2))
                .map(|_| (small(rng), rand_block(rng, depth - 1, 2, jumps)))
                .collect();
            Stmt::Match(rng.below(4), arms, rand_block(rng, depth - 1, 2, jumps))
        }
        _ => Stmt::Assign(rng.below(4), rand_expr(rng, 1)),
    }
}

/// The variables a variant mentions.
fn variant_vars(e: &Expr, out: &mut Vec<usize>) {
    match e {
        Expr::Var(i) => out.push(*i),
        Expr::Lit(_) => {}
        Expr::Bin(_, l, r) => {
            variant_vars(l, out);
            variant_vars(r, out);
        }
    }
}

/// A statement that changes `x` the way a loop steps its variant.
fn rand_step(rng: &mut Rng, x: usize, y: usize) -> Stmt {
    let c = 1 + rng.below(9) as u8;
    match rng.below(12) {
        0..=2 => dec(x, c),
        3..=4 => inc(x, c),
        5 => set(x, bin(Op::Div, var(x), lit(2 + rng.below(9) as u8))),
        6 => set(x, bin(Op::Shr, var(x), lit(1 + rng.below(3) as u8))),
        7 => set(x, var(y)),
        8 => set(x, lit(rng.below(3) as u8)),
        9 => set(x, bin(Op::Rem, var(y), var(x))),
        10 => set(y, inc_expr(y, c)),
        _ => set(x, bin(Op::Add, var(x), var(y))),
    }
}

fn inc_expr(i: usize, c: u8) -> Expr {
    bin(Op::Add, var(i), lit(c))
}

fn random_loop(rng: &mut Rng) -> Loop {
    for _ in 0..40 {
        let x = rng.below(3);
        let y = (x + 1 + rng.below(2)) % 3;
        let c = small(rng);
        let k = 2 + rng.below(8) as u8;
        let (variant, derived) = match rng.below(9) {
            0..=1 => (var(x), cmp(Rel::Gt, var(x), lit(0))),
            2 => (var(x), cmp(Rel::Ne, var(x), lit(0))),
            3..=4 => (bin(Op::Sub, var(y), var(x)), cmp(Rel::Lt, var(x), var(y))),
            5 => (bin(Op::Sub, lit(c), var(x)), cmp(Rel::Lt, var(x), lit(c))),
            6 => (
                bin(Op::Div, var(x), lit(k)),
                cmp(Rel::Gt, bin(Op::Div, var(x), lit(k)), lit(0)),
            ),
            7 => (bin(Op::Rem, var(y), var(x)), cmp(Rel::Ne, var(x), lit(0))),
            _ => (rand_expr(rng, 2), rand_cmp(rng)),
        };
        let cond = match rng.below(10) {
            0..=5 => Some(derived),
            6..=7 => Some(rand_cond(rng, 1)),
            _ => None,
        };
        let mut body = if rng.chance(1, 4) {
            Vec::new()
        } else {
            rand_block(rng, 2, 3, false)
        };
        if cond.is_none() {
            body.insert(
                0,
                Stmt::If(rand_cond(rng, 1), vec![Stmt::Jump(Jump::Break)], vec![]),
            );
        }
        if rng.chance(3, 4) {
            let mut mentioned = Vec::new();
            variant_vars(&variant, &mut mentioned);
            let target = mentioned.first().copied().filter(|i| *i < 3).unwrap_or(x);
            let step = rand_step(rng, target, y);
            let step = if rng.chance(1, 5) {
                Stmt::If(rand_cond(rng, 1), vec![step.clone()], vec![step])
            } else {
                step
            };
            let at = rng.below(body.len() + 1);
            body.insert(at, step);
        }
        let mut lp = Loop {
            cond,
            variant,
            body,
            m0: rng.below(256) as u8,
        };
        normalize(&mut lp);
        if acceptable(&lp) {
            return lp;
        }
    }
    // Not reached for any seed that was tried; a loop that is always valid.
    Loop {
        cond: Some(cmp(Rel::Gt, var(0), lit(0))),
        variant: var(0),
        body: vec![dec(0, 1)],
        m0: 0,
    }
}

// -- The loops of ADR 0155, written to be proved -----------------------------------

/// A proved loop of ADR 0155 or of the tests of M7.3, over the variables
/// `x`, `y` and `z` (a permutation of `a`, `b` and `c`), and the rules it is
/// proved by.
struct Template {
    name: &'static str,
    rules: &'static [&'static str],
    build: fn(&mut Rng, [usize; 3]) -> Loop,
}

const TEMPLATES: &[Template] = &[
    Template {
        name: "countdown",
        rules: &["D2"],
        build: countdown,
    },
    Template {
        name: "up to a variable",
        rules: &["D2"],
        build: up_to_a_variable,
    },
    Template {
        name: "the break is the test",
        rules: &["D2"],
        build: break_is_the_test,
    },
    Template {
        name: "step up to a literal",
        rules: &["D2"],
        build: step_to_a_literal,
    },
    Template {
        name: "a call and a test",
        rules: &["D2"],
        build: call_and_test,
    },
    Template {
        name: "zero or one less",
        rules: &["D1", "D2"],
        build: zero_or_one_less,
    },
    Template {
        name: "quotient",
        rules: &["D3"],
        build: quotient,
    },
    Template {
        name: "search with a condition",
        rules: &["D3", "D4"],
        build: search_while,
    },
    Template {
        name: "search with a break",
        rules: &["D3", "D4"],
        build: search_loop,
    },
    Template {
        name: "search that keeps the upper half",
        rules: &["D3", "D5"],
        build: search_upper,
    },
    Template {
        name: "search that leaves at the upper end",
        rules: &["D4"],
        build: search_leaving_up,
    },
    Template {
        name: "search that leaves at the lower end",
        rules: &["D3"],
        build: search_leaving_down,
    },
    Template {
        name: "search that keeps the upper half and leaves",
        rules: &["D5"],
        build: search_upper_leaving,
    },
    Template {
        name: "greatest common divisor",
        rules: &["D6"],
        build: gcd,
    },
];

fn countdown(rng: &mut Rng, [x, ..]: [usize; 3]) -> Loop {
    let c = 1 + rng.below(9) as u8;
    let (cond, step) = match rng.below(4) {
        0 => (cmp(Rel::Gt, var(x), lit(0)), 1),
        1 => (cmp(Rel::Ne, var(x), lit(0)), 1),
        2 => (cmp(Rel::Lt, lit(0), var(x)), 1),
        _ => (cmp(Rel::Ge, var(x), lit(c)), c),
    };
    Loop {
        cond: Some(cond),
        variant: var(x),
        body: vec![dec(x, step)],
        m0: 0,
    }
}

fn up_to_a_variable(rng: &mut Rng, [i, n, z]: [usize; 3]) -> Loop {
    let cond = match rng.below(4) {
        0 => cmp(Rel::Lt, var(i), var(n)),
        1 => cmp(Rel::Gt, var(n), var(i)),
        2 => Cond::Not(Box::new(cmp(Rel::Ge, var(i), var(n)))),
        _ => cmp(Rel::Ne, var(i), var(n)),
    };
    let body = match rng.below(3) {
        0 => vec![inc(i, 1)],
        1 => vec![Stmt::If(
            cmp(Rel::Lt, var(z), lit(128)),
            vec![inc(i, 1), set(M, var(z))],
            vec![inc(i, 1)],
        )],
        _ => vec![
            inc(i, 1),
            Stmt::If(
                cmp(Rel::Eq, bin(Op::Rem, var(i), lit(2)), lit(1)),
                vec![Stmt::Jump(Jump::Continue)],
                vec![],
            ),
            set(M, bin(Op::Add, var(M), var(i))),
        ],
    };
    Loop {
        cond: Some(cond),
        variant: bin(Op::Sub, var(n), var(i)),
        body,
        m0: 0,
    }
}

fn break_is_the_test(rng: &mut Rng, [x, y, _]: [usize; 3]) -> Loop {
    if rng.chance(1, 2) {
        Loop {
            cond: None,
            variant: var(x),
            body: vec![
                Stmt::If(
                    cmp(Rel::Eq, var(x), lit(0)),
                    vec![Stmt::Jump(Jump::Break)],
                    vec![],
                ),
                dec(x, 1),
            ],
            m0: 0,
        }
    } else {
        Loop {
            cond: None,
            variant: bin(Op::Sub, var(y), var(x)),
            body: vec![
                Stmt::If(
                    cmp(Rel::Eq, var(x), var(y)),
                    vec![Stmt::Jump(Jump::Break)],
                    vec![],
                ),
                inc(x, 1),
            ],
            m0: 0,
        }
    }
}

fn step_to_a_literal(rng: &mut Rng, [i, ..]: [usize; 3]) -> Loop {
    // `limit + step` stays within the type, where the second condition of D2
    // holds (ADR 0155): 240 + 16 = 2^8.
    let limit = 1 + rng.below(240) as u8;
    let step = 1 + rng.below(16) as u8;
    Loop {
        cond: Some(cmp(Rel::Lt, var(i), lit(limit))),
        variant: bin(Op::Sub, lit(limit), var(i)),
        body: vec![inc(i, step)],
        m0: 0,
    }
}

fn call_and_test(rng: &mut Rng, [t, ..]: [usize; 3]) -> Loop {
    let test = cmp(Rel::Gt, var(t), lit(0));
    let cond = if rng.chance(1, 2) {
        Cond::And(Box::new(Cond::Ready), Box::new(test))
    } else {
        Cond::And(Box::new(test), Box::new(Cond::Ready))
    };
    Loop {
        cond: Some(cond),
        variant: var(t),
        body: vec![dec(t, 1)],
        m0: 0,
    }
}

fn zero_or_one_less(rng: &mut Rng, [n, z, _]: [usize; 3]) -> Loop {
    let floor = rng.below(100) as u8;
    let to = rng.below(usize::from(floor) + 1) as u8;
    Loop {
        cond: Some(cmp(Rel::Gt, var(n), lit(floor))),
        variant: var(n),
        body: vec![Stmt::If(
            cmp(Rel::Lt, var(z), lit(128)),
            vec![set(n, lit(to))],
            vec![dec(n, 1)],
        )],
        m0: 0,
    }
}

fn quotient(rng: &mut Rng, [n, ..]: [usize; 3]) -> Loop {
    let step = if rng.chance(1, 2) {
        bin(Op::Div, var(n), lit(2 + rng.below(30) as u8))
    } else {
        bin(Op::Shr, var(n), lit(1 + rng.below(7) as u8))
    };
    let test = if rng.chance(1, 2) { Rel::Gt } else { Rel::Ne };
    Loop {
        cond: Some(cmp(test, var(n), lit(0))),
        variant: var(n),
        body: vec![set(n, step)],
        m0: 0,
    }
}

/// `m = lo + (hi - lo) / k`, or a shift of `hi - lo`, and the `k` of it (the
/// divisor, or `2^shift`).
fn middle(rng: &mut Rng, lo: usize, hi: usize) -> (Stmt, u8) {
    let gap = bin(Op::Sub, var(hi), var(lo));
    let (part, k) = match rng.below(4) {
        0 => (bin(Op::Shr, gap, lit(1)), 2),
        1 => (bin(Op::Div, gap, lit(2)), 2),
        2 => (bin(Op::Div, gap, lit(3)), 3),
        _ => {
            let k = 2 + rng.below(9) as u8;
            (bin(Op::Div, gap, lit(k)), k)
        }
    };
    (set(M, bin(Op::Add, var(lo), part)), k)
}

fn search_while(rng: &mut Rng, [lo, hi, key]: [usize; 3]) -> Loop {
    let (mid, _) = middle(rng, lo, hi);
    Loop {
        cond: Some(cmp(Rel::Lt, var(lo), var(hi))),
        variant: bin(Op::Sub, var(hi), var(lo)),
        body: vec![
            mid,
            Stmt::If(
                cmp(Rel::Lt, var(key), var(M)),
                vec![set(lo, bin(Op::Add, var(M), lit(1)))],
                vec![set(hi, var(M))],
            ),
        ],
        m0: 0,
    }
}

fn search_loop(rng: &mut Rng, [lo, hi, key]: [usize; 3]) -> Loop {
    let (mid, _) = middle(rng, lo, hi);
    Loop {
        cond: None,
        variant: bin(Op::Sub, var(hi), var(lo)),
        body: vec![
            Stmt::If(
                cmp(Rel::Eq, var(lo), var(hi)),
                vec![Stmt::Jump(Jump::Break)],
                vec![],
            ),
            mid,
            Stmt::If(
                cmp(Rel::Lt, var(key), var(M)),
                vec![set(lo, bin(Op::Add, var(M), lit(1)))],
                vec![set(hi, var(M))],
            ),
        ],
        m0: 0,
    }
}

fn search_upper(rng: &mut Rng, [lo, hi, key]: [usize; 3]) -> Loop {
    let (mid, k) = middle(rng, lo, hi);
    let gap = bin(Op::Sub, var(hi), var(lo));
    Loop {
        // D5 wants a variant of at least `k`.
        cond: Some(cmp(Rel::Gt, gap.clone(), lit(k - 1))),
        variant: gap,
        body: vec![
            mid,
            Stmt::If(
                cmp(Rel::Lt, var(key), var(M)),
                vec![set(lo, var(M))],
                vec![set(hi, var(M))],
            ),
        ],
        m0: 0,
    }
}

/// The searches above keep one of two halves by a rule each; these keep one
/// half, and leave the loop on the other, so that the proof of the half that
/// stays is the rule alone: D4 for `lo = mid + 1`, D3 for `hi = mid` and D5
/// for `lo = mid` (the others are proved by two rules, and a rule too weak
/// that the other covers is not seen). Under `lo < hi`, `lo <= hi` or one off
/// the bound, the rule is at its edge.
fn search_leaving_up(rng: &mut Rng, [lo, hi, key]: [usize; 3]) -> Loop {
    let (mid, _) = middle(rng, lo, hi);
    Loop {
        cond: Some(cmp(Rel::Lt, var(lo), var(hi))),
        variant: bin(Op::Sub, var(hi), var(lo)),
        body: vec![
            mid,
            Stmt::If(
                cmp(Rel::Lt, var(key), var(M)),
                vec![set(lo, bin(Op::Add, var(M), lit(1)))],
                vec![Stmt::Jump(Jump::Break)],
            ),
        ],
        m0: 0,
    }
}

fn search_leaving_down(rng: &mut Rng, [lo, hi, key]: [usize; 3]) -> Loop {
    let (mid, _) = middle(rng, lo, hi);
    Loop {
        cond: Some(cmp(Rel::Lt, var(lo), var(hi))),
        variant: bin(Op::Sub, var(hi), var(lo)),
        body: vec![
            mid,
            Stmt::If(
                cmp(Rel::Lt, var(key), var(M)),
                vec![set(hi, var(M))],
                vec![Stmt::Jump(Jump::Break)],
            ),
        ],
        m0: 0,
    }
}

fn search_upper_leaving(rng: &mut Rng, [lo, hi, key]: [usize; 3]) -> Loop {
    let (mid, k) = middle(rng, lo, hi);
    let gap = bin(Op::Sub, var(hi), var(lo));
    Loop {
        cond: Some(cmp(Rel::Gt, gap.clone(), lit(k - 1))),
        variant: gap,
        body: vec![
            mid,
            Stmt::If(
                cmp(Rel::Lt, var(key), var(M)),
                vec![set(lo, var(M))],
                vec![Stmt::Jump(Jump::Break)],
            ),
        ],
        m0: 0,
    }
}

fn gcd(rng: &mut Rng, [a, b, _]: [usize; 3]) -> Loop {
    let dividend = if rng.chance(1, 2) {
        var(a)
    } else {
        bin(Op::Add, var(a), lit(1))
    };
    Loop {
        cond: Some(cmp(Rel::Ne, var(b), lit(0))),
        variant: var(b),
        body: vec![
            set(M, bin(Op::Rem, dividend, var(b))),
            set(a, var(b)),
            set(b, var(M)),
        ],
        m0: 0,
    }
}

/// A statement that writes `m` only, so that a loop with it is proved as the
/// loop without it is.
fn noise(rng: &mut Rng) -> Stmt {
    match rng.below(3) {
        0 => set(M, rand_expr(rng, 2)),
        1 => Stmt::If(
            rand_cond(rng, 1),
            vec![set(M, rand_expr(rng, 1))],
            if rng.chance(1, 2) {
                vec![set(M, rand_expr(rng, 1))]
            } else {
                vec![]
            },
        ),
        _ => Stmt::For(
            1 + rng.below(3) as u8,
            vec![set(M, bin(Op::Add, var(M), lit(1 + rng.below(5) as u8)))],
        ),
    }
}

// -- The cases ----------------------------------------------------------------

#[derive(Clone, Debug)]
enum Origin {
    /// A template as it is written.
    Template(&'static Template),
    /// A template with one thing changed.
    Changed(&'static Template),
    Random,
}

#[derive(Clone, Debug)]
struct Case {
    seed: u64,
    origin: Origin,
    lp: Loop,
}

impl std::fmt::Debug for Template {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
}

impl Case {
    fn name(&self) -> String {
        format!("l{}", self.seed)
    }

    fn describe(&self) -> String {
        match self.origin {
            Origin::Template(t) => format!("the template `{}`", t.name),
            Origin::Changed(t) => format!("the template `{}`, changed", t.name),
            Origin::Random => "a random loop".to_string(),
        }
    }
}

/// A template, with `noise` before and after its body, and its roles taken in
/// an order of the seed.
fn from_template(seed: u64, template: &'static Template, changed: bool) -> Case {
    let mut rng = Rng::new(seed ^ 0xA5A5);
    let mut roles = [0, 1, 2];
    for i in (1..3).rev() {
        roles.swap(i, rng.below(i + 1));
    }
    let mut lp = (template.build)(&mut rng, roles);
    lp.m0 = rng.below(256) as u8;
    for _ in 0..rng.below(2) {
        lp.body.insert(0, noise(&mut rng));
    }
    for _ in 0..rng.below(2) {
        lp.body.push(noise(&mut rng));
    }
    normalize(&mut lp);
    if changed && let Some(next) = change(&lp, &mut rng) {
        return Case {
            seed,
            origin: Origin::Changed(template),
            lp: next,
        };
    }
    Case {
        seed,
        origin: Origin::Template(template),
        lp,
    }
}

/// The loop of a seed: an eighth are templates as they are, three eighths
/// templates with one thing changed, and half are random.
fn case(seed: u64) -> Case {
    if seed >= EDGE_BASE {
        return edge_cases().swap_remove((seed - EDGE_BASE) as usize);
    }
    let mut rng = Rng::new(seed);
    let template = &TEMPLATES[rng.below(TEMPLATES.len())];
    match seed % 8 {
        0 => from_template(seed, template, false),
        1..=3 => from_template(seed, template, true),
        _ => {
            let mut lp = random_loop(&mut rng);
            normalize(&mut lp);
            Case {
                seed,
                origin: Origin::Random,
                lp,
            }
        }
    }
}

/// The seed of the first edge case: `case` of a seed from here on is the
/// seed - `EDGE_BASE`th of `edge_cases`.
const EDGE_BASE: u64 = 1_000_000;

/// The loops that a rule is most likely to get wrong are those a step from a
/// proved one: for each template, one loop of it with each constant one more
/// and one less, each operator and comparison at its neighbour (`<` and `<=`,
/// `+` and `-`, `/` and `%`), each `if` with its branches swapped, and each
/// statement taken out. A change at random reaches these only by luck, and
/// these stay the same from run to run.
fn edge_cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for (i, template) in TEMPLATES.iter().enumerate() {
        let base = from_template(EDGE_BASE - 1 - i as u64, template, false);
        for lp in edges_of(&base.lp) {
            cases.push(Case {
                seed: EDGE_BASE + cases.len() as u64,
                origin: Origin::Changed(template),
                lp,
            });
        }
    }
    cases
}

fn edges_of(base: &Loop) -> Vec<Loop> {
    let mut out = Vec::new();
    let mut keep = |mut next: Loop, done: bool| {
        normalize(&mut next);
        if done && next != *base && acceptable(&next) && !out.contains(&next) {
            out.push(next);
        }
    };
    for at in 0..count_nodes(base, exprs_mut) {
        for delta in [1u8, 255] {
            let mut next = base.clone();
            let done = change_at(&mut next, exprs_mut, at, &mut |e| {
                if let Expr::Lit(n) = e {
                    *n = n.wrapping_add(delta);
                    true
                } else {
                    false
                }
            });
            keep(next, done);
        }
        let mut next = base.clone();
        let done = change_at(&mut next, exprs_mut, at, &mut |e| {
            if let Expr::Bin(op, ..) = e {
                *op = match op {
                    Op::Add | Op::Mul => Op::Sub,
                    Op::Sub => Op::Add,
                    Op::Div => Op::Rem,
                    Op::Rem => Op::Div,
                    Op::Shr => Op::Shl,
                    Op::Shl => Op::Shr,
                    Op::And | Op::Xor => Op::Or,
                    Op::Or => Op::And,
                };
                true
            } else {
                false
            }
        });
        keep(next, done);
    }
    for at in 0..count_nodes(base, conds_mut) {
        for mirror in [false, true] {
            let mut next = base.clone();
            let done = change_at(&mut next, conds_mut, at, &mut |c| {
                if let Cond::Cmp(rel, ..) = c {
                    *rel = match (*rel, mirror) {
                        (Rel::Lt, false) => Rel::Le,
                        (Rel::Le, false) => Rel::Lt,
                        (Rel::Gt, false) => Rel::Ge,
                        (Rel::Ge, false) => Rel::Gt,
                        (Rel::Eq, _) => Rel::Ne,
                        (Rel::Ne, _) => Rel::Eq,
                        (Rel::Lt, true) => Rel::Gt,
                        (Rel::Gt, true) => Rel::Lt,
                        (Rel::Le, true) => Rel::Ge,
                        (Rel::Ge, true) => Rel::Le,
                    };
                    true
                } else {
                    false
                }
            });
            keep(next, done);
        }
    }
    for at in 0..count_nodes(base, block_walk) {
        for position in 0..6 {
            let mut next = base.clone();
            let done = change_at(&mut next, block_walk, at, &mut |b| {
                if position < b.len() {
                    b.remove(position);
                    true
                } else {
                    false
                }
            });
            keep(next, done);
        }
    }
    for at in 0..count_nodes(base, stmt_walk) {
        let mut next = base.clone();
        let done = change_at(&mut next, stmt_walk, at, &mut |s| {
            if let Stmt::If(_, then, other) = s {
                mem::swap(then, other);
                true
            } else {
                false
            }
        });
        keep(next, done);
    }
    out
}

// -- The report -----------------------------------------------------------------

fn work_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("variants");
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn program(cases: &[Case]) -> String {
    let mut text = PRELUDE.to_string();
    for case in cases {
        text.push_str(&render_fn(&case.name(), &case.lp));
        text.push('\n');
    }
    text.push_str(EPILOGUE);
    text
}

/// `Ok` with the report of `--emit=variants`, one line per check, or the
/// diagnostics, and the program kept in the work directory.
fn dump(name: &str, text: &str, stage: Stage, target: &'static Target, opt: OptLevel) -> String {
    match driver::dump(
        Path::new(&format!("{name}.ers")),
        text,
        stage,
        target,
        opt,
        false,
    ) {
        Ok(out) => out,
        Err(rendered) => {
            let kept = work_dir().join(format!("{name}.ers"));
            fs::write(&kept, text).unwrap();
            panic!(
                "the generated program is not valid:\n{rendered}\nsource kept in {}",
                kept.display()
            );
        }
    }
}

/// What `--emit=variants` says of a check: `proved`, or the reason it stays.
#[derive(Clone, Debug, PartialEq)]
enum Verdict {
    Proved,
    Checked(String),
}

/// The report of the program: for each function, its verdict. A line is
/// `file:line:column: function: proved`, or `..: function: checked: reason`.
fn verdicts(report: &str) -> Vec<(String, Verdict)> {
    report
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, ": ");
            let (_location, name, verdict) = (parts.next()?, parts.next()?, parts.next()?);
            let verdict = match verdict.strip_prefix("checked: ") {
                Some(reason) => Verdict::Checked(reason.to_string()),
                None if verdict == "proved" => Verdict::Proved,
                None => return None,
            };
            Some((name.to_string(), verdict))
        })
        .collect()
}

/// The verdict of each case's loop, in the order of the cases; each case has
/// exactly one check.
fn report(name: &str, cases: &[Case]) -> Vec<Verdict> {
    report_on(name, cases, target::DEFAULT, OptLevel::None)
}

/// `report` for a target and an optimization level.
fn report_on(name: &str, cases: &[Case], target: &'static Target, opt: OptLevel) -> Vec<Verdict> {
    let text = program(cases);
    let lines = verdicts(&dump(name, &text, Stage::Variants, target, opt));
    let by_name: HashMap<&str, &Verdict> = lines.iter().map(|(n, v)| (n.as_str(), v)).collect();
    assert_eq!(
        lines.len(),
        cases.len(),
        "the report has {} lines for {} loops",
        lines.len(),
        cases.len()
    );
    cases
        .iter()
        .map(|case| {
            (*by_name
                .get(case.name().as_str())
                .unwrap_or_else(|| panic!("the report has no line for {}", case.name())))
            .clone()
        })
        .collect()
}

fn env_number(var: &str, default: u64) -> u64 {
    match env::var(var) {
        Ok(text) => text
            .trim()
            .parse()
            .unwrap_or_else(|_| panic!("{var} must be a number, got `{text}`")),
        Err(_) => default,
    }
}

// -- The tests -----------------------------------------------------------------

/// The proof is sound: no loop it proves fails its variant on the model.
#[test]
fn no_proved_variant_fails() {
    let count = env_number("EREBOS_VARIANT_LOOPS", DEFAULT_LOOPS);
    let first = env_number("EREBOS_VARIANT_SEED", 0);
    let mut cases: Vec<Case> = (first..first + count).map(case).collect();
    // The edges stay out of a run that names a seed, which is to look at one
    // loop or a range of them.
    if env::var_os("EREBOS_VARIANT_SEED").is_none() {
        cases.extend(edge_cases());
    }
    // The proof is of MIR, which an optimization level does not change, and
    // `u8` is the same width on both targets; a loop is run on the model when
    // any of the three reports proves it, so that a difference is not hidden.
    // The proof is of MIR, which an optimization level does not change, and
    // `u8` is the same width on both targets; a loop is run on the model when
    // any of the three reports proves it, so that a difference is not hidden.
    let reports: Vec<Vec<Verdict>> = thread::scope(|scope| {
        let handles: Vec<_> = [
            ("variants", target::DEFAULT, OptLevel::None),
            ("variants_opt", target::DEFAULT, OptLevel::Speed),
            ("variants_thumb", &target::THUMBV7M, OptLevel::None),
        ]
        .into_iter()
        .map(|(name, target, opt)| {
            let cases = &cases;
            scope.spawn(move || report_on(name, cases, target, opt))
        })
        .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let verdicts: Vec<Verdict> = (0..cases.len())
        .map(|i| {
            if reports.iter().any(|r| r[i] == Verdict::Proved) {
                Verdict::Proved
            } else {
                reports[0][i].clone()
            }
        })
        .collect();
    let proved: Vec<&Case> = cases
        .iter()
        .zip(&verdicts)
        .filter(|(_, v)| **v == Verdict::Proved)
        .map(|(c, _)| c)
        .collect();

    let threads = thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(16);
    let mut failures: Vec<String> = Vec::new();
    thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|k| {
                let proved = &proved;
                scope.spawn(move || {
                    proved
                        .iter()
                        .skip(k)
                        .step_by(threads)
                        .filter_map(|case| {
                            find_failure(&case.lp, case.seed).map(|f| {
                                format!(
                                    "the proof is wrong for the loop of seed {} ({}): from \
                                     a = {}, b = {}, c = {}, with ready() answering by the \
                                     bits of {:#x}, the variant of iteration {} is \
                                     {}, not below the {} of the iteration before\n{}\
                                     run it again: EREBOS_VARIANT_SEED={} EREBOS_VARIANT_LOOPS=1 \
                                     cargo test --test variants no_proved_variant_fails",
                                    case.seed,
                                    case.describe(),
                                    f.start[0],
                                    f.start[1],
                                    f.start[2],
                                    f.ready,
                                    f.evaluation,
                                    f.now,
                                    f.last,
                                    render_fn(&case.name(), &case.lp),
                                    case.seed,
                                )
                            })
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for handle in handles {
            failures.extend(handle.join().unwrap());
        }
    });
    assert!(failures.is_empty(), "\n{}", failures.join("\n\n"));
}

/// The run is not empty: the loops written to be proved are, those with one
/// thing changed are some proved and some not, and so are the random ones.
#[test]
fn the_run_proves_and_leaves_loops() {
    // Each template as it is written, with several seeds: all proved, and
    // every rule of ADR 0155 among those they are proved by.
    let mut cases = Vec::new();
    for (i, template) in TEMPLATES.iter().enumerate() {
        for k in 0..8 {
            cases.push(from_template(1000 + (i * 8 + k) as u64, template, false));
        }
    }
    let template_cases = cases.len();
    // The seeds of a run, from 0, and then the edges.
    cases.extend((0..400).map(case));
    let edges_from = cases.len();
    cases.extend(edge_cases());
    let verdicts = report("variants_run", &cases);

    let mut rules = std::collections::BTreeSet::new();
    for (case, verdict) in cases[..template_cases].iter().zip(&verdicts) {
        let Origin::Template(template) = case.origin else {
            panic!("the case of seed {} is not a template", case.seed);
        };
        assert_eq!(
            *verdict,
            Verdict::Proved,
            "the template `{}` is not proved, of seed {}:\n{}",
            template.name,
            case.seed,
            render_fn(&case.name(), &case.lp)
        );
        rules.extend(template.rules.iter().copied());
    }
    assert_eq!(
        rules.into_iter().collect::<Vec<_>>(),
        ["D1", "D2", "D3", "D4", "D5", "D6"]
    );

    let (mut changed, mut random) = ((0, 0), (0, 0));
    for (case, verdict) in cases[template_cases..edges_from]
        .iter()
        .zip(&verdicts[template_cases..edges_from])
    {
        let counts = match case.origin {
            Origin::Changed(_) => &mut changed,
            Origin::Random => &mut random,
            Origin::Template(_) => continue,
        };
        if *verdict == Verdict::Proved {
            counts.0 += 1;
        } else {
            counts.1 += 1;
        }
    }
    assert!(
        changed.0 >= 10 && changed.1 >= 10,
        "of the loops with one thing changed, {} are proved and {} are not",
        changed.0,
        changed.1
    );
    let edges = &verdicts[edges_from..];
    let proved_edges = edges.iter().filter(|v| **v == Verdict::Proved).count();
    assert!(
        proved_edges >= 20 && edges.len() - proved_edges >= 20,
        "of the {} edge loops, {proved_edges} are proved",
        edges.len()
    );
    assert!(
        random.0 >= 5 && random.1 >= 10,
        "of the random loops, {} are proved and {} are not",
        random.0,
        random.1
    );
}

/// The test can fail: a loop that steps by 2 up to `n` is not proved, and the
/// model finds the start where its variant wraps (`n` = 255, `i` = 254); the
/// same loop with a step of 1 has no such start.
#[test]
fn the_model_finds_a_variant_that_does_not_decrease() {
    let stepping = |step| Loop {
        cond: Some(cmp(Rel::Lt, var(0), var(1))),
        variant: bin(Op::Sub, var(1), var(0)),
        body: vec![inc(0, step)],
        m0: 0,
    };
    let failure = find_failure(&stepping(2), 0).expect("a step of 2 can wrap the variant");
    assert_eq!((failure.last, failure.now), (1, 255));
    assert!((2..=EVALUATIONS).contains(&failure.evaluation));
    assert!(find_failure(&stepping(1), 0).is_none());

    // A loop whose variant never decreases, in the third variable, and one
    // whose body leaves at once.
    let stuck = Loop {
        cond: None,
        variant: var(2),
        body: vec![Stmt::Assign(M, lit(0))],
        m0: 0,
    };
    assert!(find_failure(&stuck, 0).is_some());
    let leaves = Loop {
        body: vec![Stmt::Jump(Jump::Break)],
        ..stuck
    };
    assert!(find_failure(&leaves, 0).is_none());

    // A loop that goes down where `ready()` is true and up where it is false:
    // the function returns `true`, and only the model's other answers fail.
    let by_the_call = Loop {
        cond: Some(cmp(Rel::Gt, var(0), lit(0))),
        variant: var(0),
        body: vec![Stmt::If(Cond::Ready, vec![dec(0, 1)], vec![inc(0, 1)])],
        m0: 0,
    };
    let failure = find_failure(&by_the_call, 0).expect("a call that answers false");
    assert_ne!(failure.ready, u32::MAX);
}

/// The model means what the language means: for the loops whose runs end, the
/// evaluator (`comptime`) and the model give the same variables.
#[test]
fn the_model_agrees_with_the_evaluator() {
    let cases: Vec<Case> = (0..120).map(case).collect();
    let mut text = String::from(
        "fn check(value: u32, expected: u32) -> u8 {\n    assert(value == expected);\n    0\n}\n\n",
    );
    text.push_str(&program(&cases));
    let mut checked = 0;
    let mut consts = String::new();
    for case in &cases {
        let mut rng = Rng::new(case.seed ^ 0x5EED);
        for k in 0..4 {
            let start = [
                rng.below(256) as u8,
                rng.below(256) as u8,
                rng.below(256) as u8,
            ];
            // At most 256 variants can decrease one after the other.
            if let Outcome::Done(s) = run(&case.lp, start, 300, u32::MAX) {
                let value = (u32::from(s[0]) << 24)
                    | (u32::from(s[1]) << 16)
                    | (u32::from(s[2]) << 8)
                    | u32::from(s[3]);
                consts.push_str(&format!(
                    "const C{}_{k}: u8 = check({}({}, {}, {}), {value});\n",
                    case.seed,
                    case.name(),
                    start[0],
                    start[1],
                    start[2]
                ));
                checked += 1;
            }
        }
    }
    assert!(checked > 100, "only {checked} runs ended");
    // The consts come before `main`, which the program ends with.
    let text = text.replace(EPILOGUE, &format!("\n{consts}{EPILOGUE}"));
    dump(
        "variants_model",
        &text,
        Stage::Mir,
        target::DEFAULT,
        OptLevel::None,
    );
}

/// The proof of the e2e programs of M7.2 on both targets: the checks of
/// `search`, `skip_odd`, `countdown`, `find` and `entered_again` are proved;
/// those of `step_by_two`, `counted`, `leave_by_return`, `leave_by_try` and of
/// `panic_loop_variant.ers` stay.
#[test]
fn the_e2e_programs_are_proved_as_expected() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/e2e");
    let programs: [(&str, &[(&str, bool)]); 2] = [
        (
            "loop_variants.ers",
            &[
                ("search", true),
                ("step_by_two", false),
                ("skip_odd", true),
                ("countdown", true),
                ("find", true),
                ("entered_again", true),
                ("counted", false),
                ("leave_by_return", false),
                ("leave_by_try", false),
            ],
        ),
        ("panic_loop_variant.ers", &[("main", false)]),
    ];
    for (file, expected) in programs {
        let path = dir.join(file);
        let text = fs::read_to_string(&path).unwrap();
        for target in board::RUN_ON {
            let text = board::with_board(&path, &text, target);
            for opt in [OptLevel::None, OptLevel::Speed] {
                let report = driver::dump(&path, &text, Stage::Variants, target, opt, false)
                    .unwrap_or_else(|e| panic!("{file} on {}: {e}", target.name));
                let got: Vec<(String, bool)> = verdicts(&report)
                    .into_iter()
                    .map(|(name, v)| (name, v == Verdict::Proved))
                    .collect();
                let want: Vec<(String, bool)> = expected
                    .iter()
                    .map(|(name, proved)| (name.to_string(), *proved))
                    .collect();
                assert_eq!(got, want, "{file} on {} at {opt:?}:\n{report}", target.name);
            }
        }
    }
}
