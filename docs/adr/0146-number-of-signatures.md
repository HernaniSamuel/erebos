# 0146. Number of signatures

- Status: Accepted
- Date: 2026-11-24
- Amends: 0126 (`ty::too-many-instances` also counts signatures), 0136 (the
  number of signatures is limited)

## Context

A signature (ADR 0136) is a generic function with the arguments of its first
`comptime` parameters; it computes the type of the next one. Signatures are not
instances, and no limit counts them. ADR 0141 limits a chain of them, by height;
it leaves a finite tree to M6.4b, which makes such trees possible: a branch of
`if comptime` (ADR 0143) ends each path.

```
fn Both(comptime A: type, comptime B: type) -> type { u8 }
fn F(
    comptime N: u64,
    comptime x: Both(
        if comptime N >> 40 != 0 { [u8; 1 / 0] } else { F(2 * N, 0) },
        if comptime N >> 40 != 0 { u8 } else { F(2 * N + 1, 0) },
    ),
) -> type { u8 }
const T: type = F(1, 0);
```

A call whose arguments all succeed makes an instance after its signatures, and
ADR 0126 counts that one. So what is unbounded today is a tree whose calls fail,
where a leaf of the tree has an error: each of the calls on the path to the leaf
fails with it and makes no instance, and the tree is walked whole, 2^40
signatures for a tree 40 deep, before the leaf's error is shown. Nothing else stops
it: the height is 40.

## Decision

A program that makes more than **100,000 signatures** is
`ty::too-many-instances`, as one that makes more than 10,000 instances is (ADR
0126). The two are counted apart, each with its own constant. The number is ten
times the other because a function of k `comptime` parameters may make k - 1
signatures for each instance, and one more: a program within the limit on
instances reaches this one only with functions of 11 or more.

- A signature is counted when it is made, the first time a call needs it: one
  for each function and distinct list of arguments that comes **before** one of
  its `comptime` parameters, whether the parameter's type needs computing or
  not, and whatever the number of calls. `fn f(comptime N: usize, comptime M:
  usize)` has the signature of `N`, with the empty list, and one for each
  distinct `N`, that of `M`. The list of all the arguments is the instance, not
  a signature.
- When the limit is reached, the signature that would be one more is not made:
  its type is not computed, the argument counts as failed and the call makes no
  instance. From then on no instance and no signature is made and no held
  instance is released, as ADR 0126 says of its limit. The diagnostic is
  reported once, with no label.
- The message is `the program makes more than 100000 signatures of generic
  functions; `F` has the most, n`, naming the function that has the most,
  the first in the program if several. The help names the cause, a generic
  function whose parameter's type calls it in two places.
- If both limits would be reached, the first one reached is reported, alone.
  Whether the program is rejected does not depend on the schedule; which of the
  two limits it names, and which function, may, as ADR 0126 accepts for a
  rejected program.

ADR 0136's "not counted in `ty::too-many-instances`" now reads: not counted
with the instances.

### Conformance tests

- **ui (typeck):** a tree of failing signatures that a branch ends at depth 40:
  the limit, and the error of the leaf, which is reached first, once; the same
  tree at depth 5, with the leaf's error only.
- **unit:** with the limit lowered for the test: a function of two `comptime`
  parameters with as many distinct first arguments as make exactly the limit
  (one more signature than arguments), accepted, and one more, rejected; many
  instances of a function of one `comptime` parameter (one signature),
  accepted. With the real numbers: 10,000 instances of a function of two
  `comptime` parameters that all differ in the first (10,001 signatures),
  accepted as today.
- **ui (order):** a rejected tree, with the items in two orders: the same
  verdict.

## Consequences

- A failing tree of signatures ends with a diagnostic.
- **Almost no program that is accepted today is rejected**: only one with at
  most 10,000 instances and more than 100,000 signatures, which takes functions
  of 11 `comptime` parameters or more, or calls that make signatures and no
  instance.
- A failing tree makes 100,000 signatures before it ends. The time is not
  measured, since the tree needs `if comptime`; the step that builds the limit
  measures it and records it in the plan.

## Alternatives considered

- **Counting signatures with the instances** — one limit, but every call of a
  generic function makes at least one signature, so the useful limit on
  instances would fall, and the two-parameter function above reaches it at half
  as many.
- **10,000 signatures**, the number of ADR 0126 — one number to know, but
  valid programs within the limit on instances would be rejected: 10,000
  instances of a function of two `comptime` parameters that all differ in the
  first, or 5,000 of one of three.
- **No limit** — an exponential tree hangs the compiler.
- **A limit on the depth of signatures** — a chain is already limited by height;
  depth does not bound a tree.
- **A code of its own** — a second name for the same mistake, a generic function
  that calls itself in two places.
