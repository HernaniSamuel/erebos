# 0133. Size of the types built at compile time

- Status: Accepted
- Date: 2026-11-18
- Amends: 0128 (a type made at compile time is also bounded in size)

## Context

ADR 0128 bounds the depth of a type made at compile time to 64 levels
(`ty::type-depth`), so that a type function cannot build a type deep enough to
overflow the compiler's stack. Depth does not bound everything: a type whose
arguments repeat a type doubles at each level. `Result(t, t)` nested 30 times
(`fn R(comptime T: type) -> type { Result(T, T) }` and `R(R(R(.. u8)))`, or
`t = Result(t, t)` in a loop) is 30 deep, far below the limit, but its name,
written out in full, is about 2^30 names long: the compiler formats it for the
enum instance it makes and aborts with a failed allocation of 12 GB (found
while closing M6.1, `docs/open-findings.md`). Its layout is tiny, so
`ty::too-large` does not apply. A made type with two type parameters,
`Pair(T, T)` (ADR 0129), has the same growth, and so would its symbols.

The roadmap leaves this to M6.2. The other stack overflows found in M6.1 (deep
types and expressions written in the source, which the parser recurses into)
are about the source, not about types built at compile time; they stay
entries of `docs/open-findings.md` for an ADR of their own. The long chain of
structs under `size_of` is closed by ADR 0129, whose layout keeps its own list
of types to visit so that a chain of made types cannot overflow it.

## Decision

- **The size of a type** is the number of names in it when written out in
  full: 1 for a leaf (an integer type, `bool`, `()`, `type`, `!`, a declared
  struct, bit-field struct, enum or peripheral type); 1 plus the size of `T`
  for `*const T`, `*mut T` and their volatile forms, `&T`, `&mut T` and their
  volatile forms, `[T; N]`, `[T]` and `Option(T)`; 1 plus the sizes of `T` and
  `E` for `Result(T, E)`; 1 plus the sizes of its arguments that are types for
  a made type (ADR 0129). Arguments that are not types count 0.
- **The limit is 1024**, one constant `MAX_TYPE_SIZE` beside `MAX_TYPE_DEPTH`
  in `src/ty/types.rs`, with the message formatted from it. The types the
  programs of the tests write have a few names each, far below it.
- **Where it is checked:** where ADR 0128 checks the depth, in
  `Queries::make_type`, after the depth, before the type is made or named; and
  where a made type is made (ADR 0129). As for the depth, the size of a number
  is computed once, from the sizes of its operands kept beside the depths, in
  constant time, and never by walking the type.
- **The diagnostic:** `ty::type-size`, with ADR 0128's shape: one label at the
  operation. Message: ``a type written with more than 1024 names``. Label:
  ``this type has more than 1024 names written out in full``. Help: ``a type
  whose arguments repeat a type, as `Result(t, t)` built again and again,
  doubles at each level; the limit keeps its name and symbols small
  (ADR 0133)``. After it the type is `{error}`, silently, as after
  `ty::type-depth`.
- A type deeper than 64 is reported as `ty::type-depth` only, since that is
  checked first.

## Consequences

- The `Result(t, t)` abort becomes a diagnostic, at the tenth level (the size
  at level `k` is `2^(k+1) - 1`), and so does
  the same growth through made types.
- Names and symbols of types stay below about 1024 names, so their length is
  bounded too.
- The stack overflows on deep source remain open, as before.

## Alternatives considered

- **Reusing `ty::type-depth`, counting repeated operands** — contradicts ADR
  0128's definition of depth, and gives a depth that is not one.
- **A lazy, truncated name** for `Option` and `Result` instances — saves the
  allocation, but symbols and dumps still need the full name, and the made
  types of ADR 0129 the same; the size grows anyway in the argument tables.
- **A larger limit** (65,536) — still bounds memory, but a symbol of 65,536
  names is useless to read; 1024 is far above any program and can be raised
  when one needs it, as ADR 0128's depth.
- **Covering the parser overflows here** — they need a guard on the nesting of
  the source, not a property of types; their own ADR keeps each change small.
