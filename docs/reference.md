# Erebos language reference (M7.1)

This describes the language as the compiler implements it today. The
reasoning behind each rule lives in the ADRs (`docs/adr/`), cited as
"ADR NNNN". When this document and the compiler disagree, that is a bug in
one of them.

## Programs

A program is a **root file** (`.ers`), the one given to `erebos build`,
plus the files of the modules it declares (ADR 0049), plus the module
`core`, shipped inside the compiler (ADR 0052). Each file is a list of
items, in any order: functions, external functions, structs, bit-field
structs (see "Bit-field structs"), enums, constants, statics, external
statics, `comptime` blocks, modules (`mod`), `use` declarations, the
`memory` block, peripheral types and peripherals (see "Peripherals"), and
interrupt handlers (`interrupt fn`, see "Interrupts"). The
root file is the **root module**, and the modules it declares, inline or
in their own files, form a tree under it; each module has its own
namespace (see "Modules and paths"). Items may refer to each other
whatever their order and their files (ADR 0028). The program must contain
exactly one **entry function** and one **panic function**, in any of its
modules, and, to be built into an executable, exactly one **`memory`
block**, which gives the board's memory and what each part of it holds
(ADR 0057, see "Memory maps"):

```
const KIB: usize = 1024;

memory {
    region FLASH { origin: 0x8000_0000, size: 64 * KIB }
    region RAM { origin: 0x8001_0000, size: 16 * KIB }
    code in FLASH;
    data in RAM;
    stack in RAM { size: 2 * KIB }
}

entry fn main() -> ! {
    loop {}
}

panic fn on_panic() -> ! {
    loop {}
}
```

- `entry fn` is where execution starts, after `_start`, which `core` defines
  (see "Startup and memory" below), has set up the stack, `.bss` and
  `.data`. It takes no parameters, must return `!`, and cannot be called from
  Erebos; an `asm` may jump to it (`sym entry`, see "Inline assembly").
- `panic fn` runs when an operation cannot produce a result, such as
  division by zero, an index out of bounds, a failed `assert`, or an enum
  value that is no variant, met by a `match` that no arm matches or by `?`,
  or a value that does not fit the bit field it is written to
  (ADR 0014, 0036, 0040, 0046, 0059). It must return `!`, and may be called
  explicitly. It takes **no parameter, or one of type
  `&core::PanicInfo`**, through which it learns why and where the
  program panicked (ADR 0053, 0116, see "Panic information"):

  ```
  panic fn on_panic(info: &core::PanicInfo) -> ! { ... }
  ```

- `interrupt fn name() at core::arch::Vector::SysTick { ... }` is the handler
  of one interrupt or exception of the target. A program has any number of
  them, at most one per vector, and nothing calls them; the machine does,
  through the vector table or the trap entry that the compiler generates
  from them (ADR 0084, 0085, see "Interrupts").

A build is for one of two targets, chosen with `erebos build --target
<name>`: `riscv32imac-unknown-none-elf` (RV32IMAC, the default) or
`thumbv7m-none-eabi` (ARMv7-M, as on the Cortex-M3); see "Targets" below
(ADR 0010, 0073 to 0077). The language is the same on both. The board is
not part of the target: each program declares its memory in its `memory`
block.

## Lexical structure

- **Comments:** `// to end of line` and `/* block */`; block comments nest.
- **Identifiers:** `[A-Za-z_][A-Za-z0-9_]*`, except `_` alone. No item,
  module or `use` of the program may take a name starting with `__`, which
  the runtime support functions of `core` use, nor `_start`, nor `core`, in
  any module (`resolve::reserved-name`, ADR 0020, 0052); a function of a type
  may not take a name starting with `__` or `_start` either, but may be named
  `core` (ADR 0113); a module of the root module may not be named `llvm` (see "Symbols")
  or `rt` (see "Modules and paths"), nor may a struct, enum or peripheral type
  of it be named `llvm`.
- **Keywords:** `align_of as asm break comptime const continue crate critical
  else entry enum extern false fn for if impl interrupt let loop match mod mut
  offset_of panic pub return self Self size_of static struct super true type
  unsafe use volatile where while`. `self` and `Self` name the receiver and the
  type of an `impl` (see "Functions of a type and methods"); `impl` starts an
  item. `type` is the type of types (ADR 0125). `unsafe` starts a block or marks
  a function (see "`unsafe`"). `where` begins the requirements of a generic
  function (see "Requirements"). `for` starts a loop over a range (see "Control
  flow"); a register or a field named `for` in an SVD file is renamed by
  `erebos svd`, as for every keyword.
  `raw` is a keyword only right after `&`. `memory`, and the words inside a `memory`
  block (`region`, `origin`, `size`, `code`, `data`, `stack`, `in`), are no
  keywords: they are recognized only in their place (see "Memory maps"),
  and are ordinary names elsewhere. Nor are `peripheral`, which starts an
  item only where an item starts and a name follows it; the words
  `read`, `write` and `at`, recognized only inside the two `peripheral`
  items and, `at` before a field's bits, `read` and `write` before a
  field's name and starting its effects, in a bit-field struct, and `at`
  after the signature of an `interrupt fn`; `step`
  after an entry's offset and `over` after a peripheral's address;
  `clears`, `sets`, `toggles` and `modifies`, recognized only in an
  effect; and `in` after an entry's offset (see "Bit-field structs" and
  "Peripherals") and between the type and the range of a `for` (see "Control
  flow"); `decreases`, recognized only after the condition of a `while` and
  right after `loop` (ADR 0154, see "Loop variants"), so that `let decreases:
  u32 = 3;` still compiles and `erebos svd` does not rename a register or a
  field of that name. Nor are `in`, `out`, `lateout`, `inout`, `sym`,
  `clobber_abi`, `options`, `reg` and the names of the options, recognized
  only where an operand or an option of `asm` starts (see "Inline
  assembly"); elsewhere they are ordinary names, `in` included.
- **`..`** ends a literal of a bit-field struct, giving the fields it
  leaves out their defaults, and **`..=`** joins the two ends of a bit
  field's bits (see "Bit-field structs"). `..` also joins the two ends of a
  range, in an index (see "Sub-slices") and in the head of a `for` (see
  "Control flow"); `..=` has no use in either. There are no range
  expressions: a range stands only in those two places. `0..=1` is three
  tokens, and `...` is `..` followed by `.`.
- **A label** (ADR 0153) is one token, `'` immediately followed by an
  identifier with no space: `'outer`, `'row_2`, `'_x`, and `'u8`, as `u8` is a
  name. `'_` is no label, as `_` is no identifier, and neither is `'` before a
  keyword (`'loop`, `'for`, `'self`): a word that is a keyword is no name. A `'`
  that is no label is `lexer::unexpected-character`, with a help that a label is
  `'` and a name. In `'a'` the label is `'a` and the second `'` is the error,
  with a help that Erebos has no character literals and a byte is `b'a'`. A
  label names a loop, in `'outer: for ...` and `break 'outer` (see "Control
  flow"); labels are names of their own, so a label `'i` and a variable `i` do
  not meet.
- **`_`** is a token of its own, the wildcard pattern of `match`, and
  nothing else (ADR 0037): no variable, parameter, item, field or variant
  can be named `_` (`let _: u32` and `const _: u32` are
  `parser::unexpected-token`), and `_` is not an expression. Names that
  only start with `_`, such as `_x`, are identifiers.
- **`::`** separates the segments of a path: a module from its items
  (`uart::init`) and an enum from its variant (`Mode::Run`), see "Modules
  and paths". **`=>`** separates a pattern from its arm's expression.
- **`.`** before a name, where an operand or a pattern starts, names a
  variant of the expected enum (`.Run`, see "Enums"); after an
  expression, it reaches a field (`p.x`).
- **`?`** is the postfix operator of "The `?` operator".
- **Built-in functions:** `assert`, `len`, `slice`, `end`, `compile_error`,
  the nine queries on types (`is_copy`, `is_integer`, `is_signed`,
  `is_pointer`, `is_reference`, `is_array`, `is_slice`, `is_struct` and
  `is_enum`) and the seven queries on fields and functions (`has_field`,
  `field_type`, `has_fn`, `is_generic_fn`, `fn_params`, `fn_param` and
  `fn_return`) are reserved names: no item, module or `use` may have one of
  them, in any module. A call to one of these names is always the built-in;
  variables may still be named so (ADR 0031, 0102, 0131, 0144, 0145, 0148).
- **Integer literals** (ADR 0016): `42`, `0x2A`, `0o52`, `0b10_1010`; `_`
  separates digits. A decimal literal with a leading zero (`017`) is an
  error. Values must fit in 64 bits. There are no suffixes (`1u8`).
- **Byte literals:** `b'a'` has type `u8`. Printable ASCII is written
  directly; escapes are `\n \r \t \\ \' \" \0` and `\xNN` (two hex digits).
- **Byte strings:** `b"..."` holds the same characters and escapes as byte
  literals (`'` may be written directly, `"` needs `\"`). It ends on its
  line: a line break inside it, or a missing `"`, is an error; write `\n`.
  See "Byte strings" below.
- **String literals** (ADR 0079): `"..."` has the characters, escapes and
  errors of a byte string, and exists only inside the parentheses of `asm`,
  as a template, the name of a register or the name of an ABI (see "Inline
  assembly"). It has no type and no value. Anywhere else, a string literal is
  `parser::string-outside-asm`, whose help shows `b"..."`; so is one in an
  operand of `asm`, with a message of its own.
- There are no `char`, text or floating-point values; a byte string is
  bytes, not Unicode text (ADR 0016).

## Types

| Type | Meaning |
|------|---------|
| `u8 u16 u32 u64 usize` | unsigned integers; `usize` is pointer-sized (32 bits) |
| `i8 i16 i32 i64 isize` | two's-complement signed integers |
| `bool` | `true` or `false` |
| `()` | the unit type: no value to speak of |
| `!` | never: the type of an expression that does not finish, of memory only as the type of a payload, which takes no bytes (ADR 0034, 0138) |
| `type` | the type of types: its values are types, written as expressions, and exist only at compile time; never of memory (ADR 0125, see "Types as values and generic functions") |
| `*const T`, `*mut T` | raw pointers |
| `&T`, `&mut T` | a shared and a mutable reference to a `T`: a thin pointer that the compiler checks (ADR 0105, see "References") |
| `&volatile T`, `&mut volatile T` | references whose accesses are volatile, made by borrowing a volatile place; never to a peripheral type, whose references are volatile without the word (ADR 0110, see "Volatile references") |
| `&[T]`, `&mut [T]` | a shared and a mutable reference to a slice: the address of `T` values and how many there are, laid out and passed as the slice `*const [T]` or `*mut [T]` (ADR 0108, see "Slices behind references") |
| `*const volatile T`, `*mut volatile T` | raw pointers whose accesses are volatile (ADR 0013, 0023); never to a peripheral type, whose pointers are volatile without the word (ADR 0058) |
| `[T; N]` | an array of `N` values of type `T`; `N` is a `usize` computed at compile time (ADR 0021, 0029), so a literal too large for `usize` is `ty::literal-out-of-range`, as it is in `#[align(N)]` |
| `*const [T]`, `*mut [T]` | slices: the address of `T` values and how many there are (ADR 0031); `volatile` as for any pointer |
| `Name`, `uart::Name` | a struct declared with `struct Name { ... }`, named by a path (ADR 0021, 0049) |
| `Name`, `uart::Name` | a bit-field struct declared with `struct Name: u8 { ... }`: fields at bit positions of its integer type, `u8`, `u16`, `u32` or `u64`, in which it is stored; a scalar (ADR 0059, see "Bit-field structs") |
| `Name`, `uart::Name` | an enum declared with `enum Name: u8 { ... }`: without payloads, stored as its integer type (ADR 0035); with payloads, a tag and the payload values of its variant (ADR 0039) |
| `Option(T)`, `Result(T, E)` | enums with payloads, made by the functions `Option` and `Result` of `core`: a `T` or nothing, and a `T` or an error `E` (ADR 0045, 0139, see "`Option` and `Result`") |
| `Name`, `uart::Name` | a peripheral type declared with `peripheral Name { ... }`: a device's registers, the type of a peripheral and the pointee of pointers, but never the type of a value (ADR 0058, see "Peripherals") |

Every `let`, parameter and return type is written explicitly; there is no
inference (ADR 0008). `-> ()` may be omitted (ADR 0015). Arrays, structs
and enums with payloads are **aggregates**, and so are slices and references to
slices where a rule depends on it. A bit-field struct is not: it is a **scalar**, stored,
passed and accessed as its integer type (ADR 0059). Every type with values is
**copy** or **non-copy**: a struct or an enum with payloads is non-copy
unless declared `#[copy]`, and a non-copy value is moved, not copied (see
"Copies and moves"). A non-copy type may also be **linear**: its values must be
consumed (see "Linear values").

The names of the built-in types, `bool`, the integer types, `Option` and
`Result`, are no item's: a struct, enum, function, constant, static,
peripheral type, peripheral, module or `use` named so, in any module, is
`resolve::duplicate-type` (ADR 0029, 0045, 0049, 0058). They are seen
from every module, as a single name: `uart::u32` is no type.

A pointer to a sized type, or to a peripheral type, is a **thin
pointer**: a plain address. `[T]` on its own is **unsized**: it exists
only behind a pointer or a reference, and a variable, parameter, return value,
field, array element or payload value of type `[T]`, a `static`, `extern
static` or `const` of that type, a layout query (`size_of`, `align_of`,
`offset_of`) of it, and a slice of `[T]` are errors (`ty::unsized`). The place
`*s` of a slice `s`, raw or a reference, and a sub-slice are places of type
`[T]`: they are indexed, sub-sliced, borrowed and given to `&raw`, and never
read or written whole (see "Slices"). `[[u8; 4]]` is a slice of arrays, and
fine.

**A peripheral type is no type of a value** (ADR 0058). Like `[T]`, it
exists only behind a pointer (`*mut Uart`, a thin pointer) or a reference
(`&mut Uart`, ADR 0110), and as the type of a peripheral. As the type of a
variable, parameter, return value, field, array or slice element, payload
value or type argument of `Option` or `Result`, the type of a `static`,
`extern static` or `const`, an operand of `size_of`, `align_of` or
`offset_of`, or the target of a cast (`0 as Uart`), it is
`ty::peripheral-by-value`, reported once, and the type containing it causes
no further error. `Option(*mut Uart)` and a field of type `*mut Uart` are
fine. As a register's type it is
`ty::register-type` (see "Peripherals"). The one place a peripheral type
is a type besides these is a cluster's type in another peripheral type,
alone or as the element of one array, `[Context; 2]` (ADR 0064): an array
of a peripheral type anywhere else, `*const [Context; 2]` included, is
`ty::peripheral-by-value`.

**`!` is a type of memory only as a payload** (ADR 0034, 0039, 0138). No
value of type `!` exists, so it is an error (`ty::never-in-memory`) as the
pointee of a pointer (`*const !`), the element of an array or slice type
(`[!; 0]`, `*const [!]`, `&[!]`), a field type (a bit field's too), a
register's type, the type of a `static`, `extern static`, `const` or
`comptime` value (but for a `comptime` operand whose check reported a
`compile_error`, see "`compile_error`"), an operand of `size_of`, `align_of`
or `offset_of`, and
under `&raw` (`&raw const x` with `x: !`). As the type of a payload value,
in any enum, and as an argument of `Option` and `Result`, it is accepted
(`Result(u32, !)`, `Option(!)`): see "Variants without a value". Each `!`
written in the other positions is reported once, also where nothing uses
it, and the type containing it causes no further error. `!` stays valid as
the type of an expression, as a return type (`-> !`) and in a `let` whose
initializer never finishes (`let x: ! = loop {};`). An array literal or repeat with an element of
type `!` (`[loop {}; 3]`) has type `!`; its other elements are checked
against the expected element type, or the first element whose type is not
`!`. Use `()` for a type without data.

## Functions

```
fn add(a: u32, mut b: u32) -> u32 {
    b += a;
    b
}
```

- Functions may be called before their declaration. A function may not reach
  itself through calls in code that runs on the target, directly or through
  other functions: that is `analysis::recursion` (see "No recursion").
  Compile-time code may recurse.
- Arguments are checked against parameter types with no conversion other
  than the pointer conversions of "Typing".
- Parameters cannot have type `()` or `!`.
- A parameter written `comptime name: T` takes a value known at compile time,
  and a function with one is **generic**: each distinct set of `comptime`
  arguments is an instance, type checked and compiled as an ordinary function
  (`max(u32, a, b)`, see "Types as values and generic functions"). A function
  whose return type is `type` is a type function, run only at compile time.
- `comptime fn` declares a compile-time function, which only code run at
  compile time calls (see "Compile-time functions").
- A generic function may say what its `comptime` arguments must satisfy, with
  `where` (see "Requirements").
- The return type may be a reference, `-> &T`, tied by the signature to the
  function's one reference parameter, or to read-only static data when it has
  none (see "Returning a reference").
- A function may belong to a struct, an enum or a peripheral type, written in
  an `impl` block and called `Rect::new(...)`; one whose first parameter is
  `self`, `&self` or `&mut self` is a method, called `r.area()` (see
  "Functions of a type and methods"). A function outside an `impl` is
  an item of its module, and takes its parameters explicitly, such as
  `fn area(r: &Rect) -> u32`.
- All functions use the C ABI of the target (ADR 0006): the riscv32 one or
  the AAPCS (see "Targets"). A function of the root module has its own
  name as its symbol, and so has one marked `#[export]`, so C code can call
  it by that name; a function of another module is named by its path,
  `uart.init`, and a function of a type by the path of its type and its
  name, `uart.Uart16550.putc` (ADR 0051, 0113, see "Symbols").
- `#[naked]` makes a function whose body is one `asm` expression and has no
  code of the compiler's around it (ADR 0079, see "Inline assembly"); calling
  one needs an `unsafe` block (ADR 0119).
- `unsafe fn` declares a function whose callers must uphold a condition the
  compiler does not check; calling one needs an `unsafe` block (ADR 0119, see
  "`unsafe`").
- `#[align(N)]` before a function with a body, `N` a power of two, says that
  its first instruction is at a multiple of `N` (ADR 0087, see "Layout").
- `#[stack(N)]` before a function, with a body or an `extern fn`, says how many
  bytes of stack it uses that the compiler does not measure (ADR 0122, see
  "The stack bound"). Every build checks that the program's stack is deep
  enough for the worst path of calls (ADR 0123).

### Aggregates by value (ADR 0025, 0039, 0075)

Structs, arrays and enums with payloads are parameters and return values
like any other type, passed as the C ABI of the target says, so that Erebos
and C call each other with them. On `riscv32imac-unknown-none-elf`:

| Aggregate | Argument | Return value |
|-----------|----------|--------------|
| size 0 | not passed | nothing |
| up to 4 bytes | one register | `a0` |
| up to 8 bytes | a register pair | `a0`, `a1` |
| larger | a pointer to a copy the caller makes | memory the caller provides, through a hidden first argument |

On `thumbv7m-none-eabi` the AAPCS decides, with the **natural alignment** of
the aggregate: the largest alignment of its fields, elements or variants,
each counted with its own `#[align(N)]`, but without the aggregate's own
`#[align(N)]` (1 for a `#[packed]` struct):

| Aggregate | Argument | Return value |
|-----------|----------|--------------|
| size 0 | not passed | nothing |
| 1 to 64 bytes, natural alignment up to 4 | its words, as C's `[N x i32]`, in `r0` to `r3`, then on the stack | size 1, 2, 3 or 4: in `r0`; larger: memory the caller provides, through a hidden first argument |
| 1 to 64 bytes, natural alignment 8 or more | its double words, as `[N x i64]`: it starts at an even register or an 8-aligned stack slot | as above |
| more than 64 bytes | copied into the argument area, aligned to its natural alignment, 4 or 8 (`byval`); its first words may travel in registers | memory the caller provides |

Where an argument that does not fit the registers left is split, its first
words go in registers and the rest on the stack; the rest of the placement
is the AAPCS's, which the compiler does not restate. The `#[align(N)]` of a
struct changes where it is stored, not how it is passed: a struct of four
words with `#[align(16)]` goes as `[4 x i32]`, and one holding a field of
that type as `[2 x i64]`. An aggregate of more than 64 bytes whose own
alignment exceeds that of its argument area is copied by the callee into a
slot of its own alignment, so that its address always has the alignment its
type promises. The bytes of padding, of a register beyond the aggregate
and of a return in `r0` beyond the aggregate's size are unspecified.

On both targets a parameter is always the callee's own copy: changing it
never changes the caller's value. Arrays pass like a struct of the same
layout; C, which has no arrays by value, wraps them in a struct. A slice
passes like the C struct `struct { const T *ptr; size_t len; }`: on riscv32
in a register pair, and returned in `a0`, `a1` (ADR 0031); on thumbv7m as
two words, and returned through memory. A reference to a slice passes exactly
as the slice of its mutability does, as an argument and as a result (ADR 0108,
0118, see "Slices behind references" and "Returning a reference"). An enum
with payloads passes by its
size and alignment, as its C twin, a union, does (see "Enums"); it is
never of size 0, since its tag has a size. Enums without payloads and
bit-field structs are not aggregates: they pass as their integer type
(see "Bit-field structs").

### External functions (ADR 0026)

```
extern fn c_checksum(data: *const u8, n: usize) -> u32;
```

declares a function defined outside the program, in C, assembly or a
vendor library, which the linker finds; `erebos build --link file.o` adds
the object file. It is called like any function, in an `unsafe` block: **every
call to an `extern fn` is an unsafe operation**, whatever its signature, since
the compiler does not see what the callee does (ADR 0119, see "`unsafe`").
Its parameters cannot be
`mut`, and nothing checks the declaration against the definition: as in C,
a mismatch is undefined. An `extern fn` cannot be declared `unsafe` (every
call is already unsafe): `unsafe extern fn` is `parser::misplaced-unsafe`. Its symbol is its own name, in any module; a C
function is declared in one module and brought into the others with `use`
(see "Symbols"). The compiler cannot see its stack either, so an `extern fn`
that code running on the target can reach needs `#[stack(N)]`, with `N` the
whole depth of the external function, the functions it calls back included
(`analysis::missing-stack` otherwise, see "The stack bound"):

```
#[stack(16)]
extern fn c_checksum(data: *const u8, n: usize) -> u32;
```

## Statements and blocks

```
let x: u32 = 1;          // immutable
let mut y: u32 = 2;      // mutable
x + y;                   // expression statement
```

A block `{ ... }` is an expression (ADR 0015). Its value is its final
expression without `;`; with no such expression it has type `()`, or `!` if
it cannot reach its end. A block-like expression (`if`, `match`, `while`,
`loop`, `for`, a labelled loop, `critical`, `unsafe { }`, `{ }`) may stand as a
statement without `;`, but must then have type `()`. A statement that starts
with one ends with it: `if c { } - 1` is not a subtraction.

Names are scoped to their block; a `let` may shadow an earlier name.

## Structs and arrays (ADR 0021)

```
struct Point { x: i32, y: i32 }

let mut p: Point = Point { y: 2, x: 1 };
p.x = p.y + 1;

let mut buf: [u8; 4] = [1, 2, 3, 4];
let zeros: [u32; 16] = [0; 16];
buf[i] = buf[0];
```

- A struct literal gives every field exactly once, in any order; the
  values run in the order written. Only a literal of a bit-field struct
  may leave fields out, with `..` (see "Bit-field structs"); `..` in a
  literal of an ordinary struct is `resolve::missing-default`, its fields
  having no defaults.
- A field is private to the struct's module unless declared `pub`
  (`pub x: i32`): outside, it cannot be named, and the struct cannot be
  built with a literal (ADR 0050, see "Visibility"), except that a literal
  of a bit-field struct may leave out invisible fields with `..`.
- `[a, b, c]` lists every element. `[v; N]` evaluates `v` exactly once,
  even for `N` of 0, and copies it into every element, so `v` must be of a
  copy type (`ty::non-copy-repeat`, see "Copies and moves").
- `s.field` and `a[i]` are places when `s` and `a` are: reading or writing
  one reaches only that field or element. `(*p).field` and `(*p)[i]` reach
  one part through a pointer, or a reference, without copying the whole. A
  reference is dereferenced by the field and the index themselves, `r.field`
  and `r[i]` (ADR 0114, see "References"); a raw pointer is not, and `p.field`
  is `ty::no-fields`.
- **Array indexing is checked.** The index has type `usize`; if it is not
  below the length, the program calls the panic function. An index known
  at compile time that is out of bounds is a compile-time error (see
  "Checks on values known at compile time").
- **Pointer indexing is not.** With `p: *const T` or `*mut T`, `p[i]` is the
  place at address `p + i * size_of(T)`, computed with wrapping arithmetic,
  as in C. `(*p)[i]` with `p: *mut [T; N]` is the checked form, and so is
  `(*s)[i]` with a slice `s`, raw or a reference (see "Slices"). A pointer to
  a peripheral type cannot be indexed (see "Pointers").
- **A range in an index** makes a part of an array, `a[2..5]`, `a[n..]` or
  `a[..n]`: a place of type `[T]`, checked against the length and borrowed
  with `&`, `&mut` or `&raw` (see "Sub-slices").
- `let`, assignment and reading a place copy aggregates whole when their
  type is copy, and move them when it is not: a struct is non-copy unless
  it is declared `#[copy]` (see "Copies and moves"). `==` and `!=` do not
  apply to them; compare their parts.
- A struct may contain itself only behind a pointer (`next: *mut Node`).
- In the condition of `if` and `while`, and in either bound of a `for`, a `{`
  opens the body, so a struct literal there needs parentheses:
  `if (Point { x: 0, y: 0 }).x == 0 { }`.

### Addresses: `&raw`

`&raw const place` and `&raw mut place` give a `*const T` or `*mut T` to a
place: a variable, a static, a peripheral, a byte string, `*pointer`,
`a[i]`, `p[i]`, `(*s)[i]`, a range `a[x..y]` or a field (a range, like
`*s` for a slice `s`, gives a slice; see "Slices"). `&raw` of a place reached
through a raw pointer, or of an `extern static`, only computes an address and
needs no `unsafe` block (ADR 0119, see "`unsafe`"). `&raw mut` needs a mutable place:
not a variable without `mut`, a `static`, an `extern static` without
`mut`, a byte string, part of a temporary, nor anything reached through a
`*const` pointer (`ty::address-of-immutable`). A peripheral is not `mut`,
yet `&raw mut UART0` is allowed: what may be written is its registers'
business (ADR 0058). The result is never a volatile pointer; one to a
peripheral type, as `&raw mut UART0` gives, is accessed volatile through
its pointee (see "Peripherals"). A register has no address
(`ty::register-address`), nor has a register array, an element of one or
a cluster array taken whole; a cluster, single or an element of a cluster
array, has one: `&raw mut PLIC.ctx[1]` is a pointer to the cluster's
peripheral type (ADR 0064). Nor has a bit field, a field of a
bit-field struct, which is no place in memory (`ty::bit-field-address`,
see "Bit-field structs"). A plain `&` makes a reference, not a raw pointer
(see "References").

A constant has no address, and neither does any element, range or field of it:
`&raw const T`, `&raw const T[1]`, `&raw const T[1..3]` and `&raw const S.f` are
`ty::not-a-place` (ADR 0029, 0108). Through a pointer held in a constant, places
are as usual: `&raw mut (*UART).ctrl` and `&raw mut BASE[1]` are fine.

An element, range or field of a value that is not a place, such as `(f())[1]`,
`f()[1..3]`, `({ x })[0]` or `(comptime t())[1]`, is part of a temporary: `&raw const`
of it points into a temporary holding the value where the expression runs,
never into a variable the value came from, nor into the data of a
constant. Such a part cannot be assigned, nor have a `*mut` address
taken.

`&raw const p[i]` is how a pointer is offset by `i` elements.

## Bit-field structs (ADR 0059, 0062)

```
enum WordLength: u8 { Five = 0, Six = 1, Seven = 2, Eight = 3 }

struct Lcr: u8 {
    pub word_length: WordLength at 0..=1 = .Five,
    pub two_stop_bits: bool at 2 = false,
    pub parity: bool at 3 = false,
    pub break_control: bool at 6 = false,
    pub dlab: bool at 7 = false,
}

let mut l: Lcr = Lcr { word_length: .Eight, .. };
l.dlab = true;
let bits: u8 = l as u8;      // 0x83
let m: Lcr = 0x03 as Lcr;
```

A **bit-field struct** is a struct whose name is followed by `:` and an
**integer type**, `u8`, `u16`, `u32` or `u64`, in which it is stored. Each
field gives the **bits** it occupies after `at`, and may give a
**default** after `=`; effects (see "Peripherals") come between the two.
A field may also declare an **access mode** before its name (ADR 0065):

```
bit_struct = "struct" NAME ":" type "{" [ bit_field { "," bit_field } [ "," ] ] "}"
bit_field  = [ "pub" ] [ "read" | "write" ] NAME ":" type "at" bits [ read_effect ] [ write_effect ] [ "=" expr ]
bits       = end [ "..=" end ]
```

An `end` is an expression without assignment, so the `=` after the bits
always starts the default: `at 7 = false` is bit 7 with the default
`false`. A syntax error, such as a field without `at`, `at 0..1` (a
half-open range is no bits), `at` or `=` in an ordinary struct's field,
`read write` before a field's name (a field has one mode word at most) or
a mode after the name, is `parser::unexpected-token`.

**Field access modes (ADR 0065).** `read` makes a field **read-only** and
`write` **write-only**; a field without a mode is read and written as its
register allows. The words are recognized by position only: `read: bool
at 0` is a field named `read`, and `read write: bool at 0` a read-only
field named `write`. A mode checks accesses only in a volatile place, a
register or a place reached through a volatile pointer (see "Peripherals");
in a local, a static or a value, modes mean nothing, and a field is read
and written whatever its mode. A literal may name a `read` field and `..`
gives it its default. The `typeck` and `mir` dumps show a field's mode.

**Bits and field types.**

- Bits are numbered from 0, the least significant. `at 7` is bit 7 alone;
  `at 0..=1` is bits 0 to 1, both included, lowest first. Both ends are
  `u32` values computed at compile time, in the scope of the struct's
  module (see "Compile-time execution"), so constants name them. Bits no
  field covers are **reserved**.
- A field's type is `bool`, `u8`, `u16`, `u32`, `u64` or an enum without
  payloads on one of those four. Any other type is `ty::bit-field-type`
  (a type already in error is not also reported). A `bool` takes exactly
  one bit; an integer type, and an enum's integer type, need at least as
  many bits as the field has, so that a read of the field is a value of
  its type (`ty::bit-field-width`, also for a `bool` of several bits);
  and every variant of an enum must fit in the field's bits
  (`ty::bit-field-width`, once per variant).
- `at 3..=1` is `ty::reversed-bit-range`, and a field reaching past the
  last bit of the integer type `ty::bit-field-outside`. Fields may not
  share a bit: `ty::bit-field-overlap`, once per pair, at the later field,
  labeling the earlier. Overlapping fields are no failed value: each can
  still be read and written.
- Fields are private to the struct's module unless `pub`. A bit-field
  struct needs a field (`resolve::empty-bit-struct`), and a type after
  `:` other than the four integers is `resolve::bit-struct-type`. Two
  fields with one name are `resolve::duplicate-field`. `#[packed]` and
  `#[align(N)]` are `resolve::misplaced-attribute`: the layout is the
  integer's. So is `#[copy]`: a bit-field struct is copy already. So is
  `#[linear]`: a bit-field struct is copy, and a linear value is never copied.
- A bit position or a field type that needs the struct's own bits is
  `ty::cycle`: `at L as u32` with `const L: Lcr`, `size_of(Lcr)` in its
  bit positions or field types (also through a struct holding an `Lcr`),
  or an enum field type with a variant computed from `size_of(Lcr)`.
  A default may use its own struct's size, layout and bits
  (`= size_of(Lcr) == 1`); it is `ty::cycle` only when it needs its own
  value, as through a literal that takes it (ADR 0062).

**Values and literals.**

- A bit-field struct is a type of values, like any struct: a local, a
  parameter, a return value, a field, an element, a payload, a constant
  or a static may have it. It is a **scalar**, not an aggregate: stored,
  passed and accessed as its integer type.
- A literal names every field once, or ends with `..`, after a comma when
  fields come before it, which gives every field it leaves out its
  **default**. `..` is allowed where it leaves out no field. The values
  run in the order written. Reserved bits are 0 in a value built by a
  literal.
- A field left out without a default is `resolve::missing-default`, and
  so is `..` in a literal of an ordinary struct. A literal without `..`
  that leaves fields out is `resolve::missing-fields`, whose help offers
  `..` when every field left out has a default or a write effect.
- A **default** is a value of the field's type computed at compile time,
  once, in the scope of the struct's module. One that fails to evaluate,
  has the wrong type or does not fit in its field
  (`ty::field-value-out-of-range`) is reported once, at the default: a
  literal that takes it reports nothing more, and the body holding that
  literal is not built. It is no failed value of the type. A field with a
  write effect has no default (`resolve::write-effect-default`): `..`
  gives it the value whose write has no effect (see "Peripherals").
- **Visibility.** `..` may leave out a field that is not visible where
  the literal is written, when it has a default or a write effect. A
  literal that names an invisible field, or leaves one out with neither,
  is `resolve::private-field` (ADR 0050).
- `l.f` reads the field: its bits as the field's type, an integer
  zero-extended, a `bool` that is `true` when the bit is 1, an enum
  whose value is those bits. `l.f = v` writes the field, and the other
  fields and the reserved bits keep their values; `l.f += 1` reads the
  field and writes it. A read of a field of a value that is not a place,
  as `(0x83 as Lcr).word_length`, is fine; a write to one is
  `ty::not-assignable`. Unknown and private fields are
  `ty::unknown-field` and `ty::private-field`, as for any struct.
- **A bit field is not a place in memory**: `&raw const l.f` and `&raw mut
  l.f` are `ty::bit-field-address`, also when `l` is a register (not also
  `ty::register-address`), and `offset_of(Lcr, f)` is
  `ty::bit-field-offset`. `&raw` of the whole value is a pointer to its
  integer's bytes, as for any value.
- `==`, `!=`, arithmetic and bitwise operators do not apply
  (`ty::invalid-operand`); a program compares fields, or integers made
  with `as`, which shows that reserved bits take part. A `match` on a
  bit-field struct is `ty::match-type`; a `match` on one of its fields is
  a `match` on that field's type.
- **Enum fields.** An enum field holds whatever its bits hold, so a field
  read is a source of values that are no variant besides memory
  (ADR 0035, 0036; see "Enums"): `(0x83 as Lcr).word_length` is whatever
  bits 0 and 1 of `0x83` are. Such a value is defined as for memory: a
  `match` without a catch-all arm calls the panic function on it. A field
  whose every bit pattern is a variant never gives one.

**Values that do not fit.** A field of `n` bits holds the values from 0 to
2ⁿ − 1, and a value written to it must fit.

- A value known at compile time (see "Checks on values known at compile
  time") that does not fit is `ty::field-value-out-of-range`, in a
  literal, an assignment or a default; a known enum variant always fits.
  A compound assignment is never reported at compile time: the value it
  writes back depends on the field's value.
- Any other value is checked when it is written: if it does not fit, the
  program calls the panic function, with the reason `FieldOutOfRange`
  located at the field's name in the literal or the assignment (see
  "Panic information"). An enum value that is no variant can fail the
  check too. A `bool`, and an integer whose type has exactly the field's
  bits, always fit and have no check; with `-O`, LLVM removes checks it
  proves redundant, as for `x & 0xF`.
- A compound assignment checks the value it writes back: `l.count += 1`
  on a field holding its maximum panics instead of wrapping into the
  neighbouring bits. A program that wants the low bits of a wider value
  masks them itself.

**Conversions.** `as` converts a bit-field struct to any integer type, as
its integer type would (`l as u32` is its bits zero-extended), and an
integer to a bit-field struct only from its own integer type: `0x83 as
Lcr`, `x as Lcr` with `x: u8`. A literal operand takes that integer type.
Every integer is a value of the struct, reserved bits kept. From any
other type, another integer type included, it is `ty::invalid-cast`; so is
`l as Lcr`, and a conversion to `bool`, a pointer, an enum or another
bit-field struct. See "Conversions with `as`".

**Layout, calls and volatile accesses.**

- A bit-field struct has the size and alignment of its integer type, and
  its fields have no byte offset. Its C twin is that integer type. A
  field of an ordinary struct may have it, laid out as that integer.
- It passes and returns as its integer type, zero-extended (ADR 0006,
  0025).
- Through a volatile pointer it is a scalar, accessed in one load or store
  of its integer's width. One on `u64` is `ty::volatile-too-wide`, and
  one of more than a byte reached through a `#[packed]` struct
  `ty::volatile-packed-field`. Reading a field, `(*p).dlab`, is one load
  of the whole value; writing one, `(*p).dlab = true`, is one load and one
  store, not atomic (see "Volatile accesses").

**Evaluation order.** `l.f = v` runs the value, its check, then whatever
the place needs (a pointer, an index and its bounds check), then the read
of the whole value, then the write. `l.f op= v` runs the value, the place,
the read of the whole value, the new field value and its check, then the
write: on a volatile place, a value that does not fit calls the panic
function after the load and before the store. A literal runs its field
values in the order written, each followed by its check; the defaults need
no code. In MIR a bit-field struct is its integer: a field read is a
shift and a mask, a write a mask and an or.

**At compile time.** Bit-field structs work in constants, statics,
`comptime` blocks and expressions as any value. **No value of a
bit-field struct is known at compile time**, in the sense of "Checks on
values known at compile time": not a literal, a constant of the type, nor
`0x83 as Lcr`, and neither is a field read from one nor an integer made
from one with `as`. So `x << (L as u32)` with `const L: Lcr` is checked as
a shift amount that is not known. A field write that does not fit, at
compile time, fails the evaluation (`eval::panic`, "value does not fit
its field").

**Failed values.** A bit position, and a field's type, that are reported
in error are failed values (ADR 0048, see "Failed lengths and
alignments"), and so is a field whose bits are reversed
(`ty::reversed-bit-range`) or reach past the integer
(`ty::bit-field-outside`), or whose width does not suit its type
(`ty::bit-field-width`), or an enum field with a variant whose value
failed. A bit-field struct with a failed value **reaches a failed
value**: its own error is the only one reported, and a body whose locals
or expressions have the type is not built into MIR. An overlap and a
default in error are no failed values.

**What is checked.** When names are resolved: `resolve::bit-struct-type`,
`resolve::empty-bit-struct`, `resolve::duplicate-field`,
`resolve::misplaced-attribute`, `resolve::write-effect-default`,
`resolve::missing-fields`, `resolve::missing-default` and
`resolve::private-field`, as above. Once the values are computed, during
type checking, with the checks that need a failed value skipped, for
every bit-field struct of the program, used or not:
`ty::bit-field-type`, `ty::reversed-bit-range`, `ty::bit-field-outside`,
`ty::bit-field-width`, `ty::bit-field-overlap`,
`ty::field-value-out-of-range` for defaults and `ty::cycle`. When code is
type checked and built: `ty::bit-field-address`, `ty::bit-field-offset`,
`ty::invalid-cast`, `ty::invalid-operand`, `ty::match-type`,
`ty::field-value-out-of-range` for known values written to a field, and,
in a volatile place, `ty::write-to-read-only` and `ty::read-of-write-only`
for a field's access mode (see "Peripherals"). The
`typeck` and `mir` dumps list each bit-field struct after the structs
(see "Building").

## Statics (ADR 0030)

```
static CRC_TABLE: [u32; 256] = crc_table(0xEDB8_8320);
static mut TICKS: u32 = 0;

#[align(64)]
static mut DMA_BUF: [u8; 512] = [0; 512];

extern static mut rx_count: u32;
extern static crc_lookup: [u32; 256];
```

- A static is an item of a module with an explicit type and an initializer,
  which runs at compile time (see "Compile-time execution"). Its type is
  sized and not `!`, and, unlike a constant's, may be non-copy (see "Copies
  and moves"). A static without an
  initializer is a `parser::unexpected-token`; one inside a function body
  is a `parser::local-static`.
- A static is a **place**: one object in memory, with an address
  (`&raw const CRC_TABLE`). Using it reads that memory; it is not copied
  into each use, as a constant is. A non-copy value is never moved out of a
  static, whole or in part (`ty::move-out-of-place`); a `static mut` of a
  non-copy type may be assigned whole, and its copy fields read.
- A `static` cannot be assigned (`ty::assign-immutable`) nor have its
  address taken with `&raw mut` (`ty::address-of-immutable`). A
  `static mut` is read and written like a `mut` variable (`TICKS += 1`,
  `&raw mut DMA_BUF`), with ordinary loads and stores, and borrowed like
  one (`&mut DMA_BUF`, `&TICKS`; see "References to a `static mut`"). A
  handler and the code it interrupts may share one; the ordinary access is
  then a race unless it is inside a `critical` block, and the compiler
  rejects the program otherwise (`analysis::unprotected-static`,
  `analysis::unmaskable-static`; see "Shared statics"). A context that is the
  only one to reach a `static mut` owns it and needs nothing written.
- **A static is read where the read is written**, like a read through a
  pointer, never deferred: in `TICKS + bump()`, where `bump` changes
  `TICKS`, `TICKS` is read before the call.
- Every static is evaluated and emitted, used or not. A static of the root
  module, or one marked `#[export]`, has its own name as its symbol, so C
  code can declare `extern uint32_t TICKS;`; one of another module is named
  by its path, `uart.regs.BASE` (ADR 0051, see "Symbols").
- **Where they live.** A `static` goes to `.rodata`. A `static mut` goes to
  `.data`, or to `.bss` when its initial value is all zero bytes. Padding
  in initial values is zero, and so are the bytes of an enum with payloads
  outside its variant's tag and payload (ADR 0039): a `static mut` holding
  a variant without payload whose value is 0 goes to `.bss`.
- **Read-only memory.** The compiler assumes a `static` never changes and
  may use its value instead of reading it. Writing to one through a pointer
  made by a cast is not defined; at compile time it is an
  `eval::read-only-write`.
- `#[align(N)]` before a static raises its alignment, with `N` following
  the struct rules (`ty::invalid-align`). Unlike on a struct, it does not
  change the size: `DMA_BUF` is 512 bytes at an address that is a multiple
  of 64. An `N` in error is reported once, and the static keeps its type's
  alignment: an alignment that is part of no type makes nothing erroneous,
  and code using the static is built and checked as usual (ADR 0048, see
  "Failed lengths and alignments"). `#[packed]` does not apply to statics
  (`resolve::misplaced-attribute`).

**External statics.** An `extern static` is defined outside the program,
in C, assembly or a vendor library, and found by the linker, like an
`extern fn`; `erebos build --link file.o` adds the object file. It has no
initializer (`parser::unexpected-token` if given one), and nothing checks
that its definition matches. It is a place like a static, read where the
read is written. Without `mut`, it cannot be assigned nor have a `*mut`
address taken, and it promises that its value never changes, which the
compiler may rely on: a global that other code changes must be declared
`extern static mut`. Since the compiler sees no definition, **reading,
writing or borrowing an `extern static`, or a part of one, needs an `unsafe`
block** (ADR 0026, 0119, see "`unsafe`"); `&raw const` and `&raw mut` of one
do not, which is how a linker symbol is named. A `static` and a `static mut`
are safe to use: the checks of ADR 0093 cover the second.
`#[align(N)]` does not apply (`resolve::misplaced-attribute`): the
definition decides the alignment. A symbol of unknown size, as C's
`extern const uint8_t t[];`, is declared with a sized type
(`extern static t: u8;`) and turned into a slice with `slice`.

## Byte strings (ADR 0031)

```
let greeting: [u8; 6] = b"hello\n";      // a copy
let p: *const [u8; 2] = &raw const b"ok"; // no copy
```

- `b"..."` has type `[u8; N]`, `N` being the number of bytes after escapes
  are resolved: `b"a\x00b"` is `[u8; 3]`, `b""` is `[u8; 0]`. Nothing is
  appended; a C string is written `b"abc\0"`.
- A byte string is a **place in read-only memory**, like an unnamed
  `static` of alignment 1. `&raw const` gives its address without a copy,
  and indexing it (`b"abc"[i]`) reads one byte. Using it as a value copies
  it, as for any array. It cannot be assigned (`ty::assign-immutable`) nor
  have a `*mut` address taken (`ty::address-of-immutable`); writing to it
  through a cast pointer is not defined, as for a `static`.
  `&b"..."` is a reference to it, a `&[u8; N]` that converts to a `&[u8]`:
  the form of an `assert` message and of an argument that is a byte string
  (see "Slices behind references" and "Messages in `assert`").
- Each occurrence in the source is one object, wherever and however often
  it is evaluated, the same at compile time and at run time. Identical byte
  strings may share memory, with each other and with other read-only data,
  so whether two of them have the same address is not defined.

## Slices (ADR 0031, 0108)

A slice, `*const [T]` or `*mut [T]`, is the address of its first element
and its length in elements: 8 bytes with alignment 4, exactly the C struct
`struct { const T *ptr; size_t len; }`. A reference to a slice, `&[T]` or
`&mut [T]`, is the same two words under the borrow check (see "Slices behind
references").

```
fn print(s: *const [u8]) {
    let mut i: usize = 0;
    while i < len(s) {
        unsafe { putc((*s)[i]); }
        i += 1;
    }
}

print(&raw const b"hello\n");
```

Making a slice, `slice(p, n)`, and taking its length, `len(s)`, are safe. The
access to its elements through a raw slice, `(*s)[i]`, and a borrow of `*s` or
of a range of it are unsafe operations: each needs an `unsafe` block (ADR
0119, see "`unsafe`"). `&raw const (*s)[i]` is an address and needs none.

**Making a slice.**

- A pointer to an array **converts implicitly** to a slice of its
  elements, with length `N`: `*const [T; N]` to `*const [T]`, and
  `*mut [T; N]` to `*mut [T]` or `*const [T]`. It applies where `*mut T`
  converts to `*const T` (see "Typing"), keeps volatility, and converts only
  the outermost pointer.
- `slice(p, n)`, built in, is the slice of `n` elements (a `usize`)
  starting at `p`: a `*const T` gives a `*const [T]` and a `*mut T` a
  `*mut [T]`, with the same volatility. Nothing is checked; the program
  vouches for it, as for a pointer made from an integer, when it reads or
  writes through the slice. Nothing ties `n`
  to the length of another slice: the checked way to take part of a slice or
  of an array is a range in an index (see "Sub-slices").

**Using a slice.**

- `len(s)`, built in, is the length of `s`, a `usize`, and reads no
  memory. Its argument is any slice, `*const` or `*mut`, volatile or not,
  or a pointer to an array, converted as above: `len(&raw const b"hi")`
  is 2. It takes a reference to a slice or to an array as well (see "Slices
  behind references").
- `(*s)[i]` is the place of element `i`, **checked**: an index not below
  `len(s)` calls the panic function, as for arrays. It can be read,
  written through a `*mut [T]` (`ty::write-through-const` through a
  `*const [T]`), borrowed (see "References") and passed to `&raw`. `s` may
  be a reference to a slice as well as a raw one.
- `s[i]` on a raw slice (`*const [T]`, `*mut [T]`) is an error
  (`ty::slice-pointer-index`): indexing a pointer steps over whole pointees,
  and `[T]` has no size. Write `(*s)[i]`, or `(s as *const T)[i]` for an
  unchecked access. A reference to a slice is not a raw slice: with `s` of type
  `&[T]` or `&mut [T]`, `s[i]` is accepted and is `(*s)[i]` (see "Slices behind
  references").
- `*s` is a place of type `[T]`. It can be indexed, sub-sliced, borrowed
  (`&*s` and `&mut *s` are references to a slice, see "Slices behind
  references") and passed to `&raw` (`&raw const *s` is the slice again);
  reading, writing or copying all of it is a `ty::unsized`. A slice has no
  fields: its length is `len(s)`, not `s.len`.

**A slice is not an address.** Only thin pointers are plain addresses;
a slice is an aggregate of two scalars wherever a rule depends on it:

- Slices cannot be compared (`ty::invalid-operand`); compare their
  addresses and lengths.
- Reading or writing a slice stored in memory through a volatile pointer
  is a `ty::volatile-aggregate`, since it takes two accesses. Through a
  volatile slice, `(*s)[i]` is one volatile access of the element.
- Casts follow the table below; every other pointer cast is as for thin
  pointers.

| From | To | |
|------|----|-|
| slice of `T` | any thin pointer (`*const T`, `*mut U`, `*const [T; N]`, ...) | the address of the first element; the length is dropped |
| slice of `T` | slice of `T` | changes mutability or volatility |
| pointer to `[T; N]` | slice of `T` | length `N`; may change mutability or volatility |
| slice of `T` | slice of `U`, `U` not `T` | `ty::invalid-cast` |
| thin pointer, other than to an array of `T` | slice of `T` | `ty::invalid-cast`; use `slice(p, n)` |
| slice, or integer | integer, or slice | `ty::invalid-cast` |

### Sub-slices (ADR 0108)

```
struct Frame { data: [u8; 16], used: usize }
static MSG: [u8; 6] = b"header";
const NAME: [u8; 4] = b"erbs";

fn write(bytes: &[u8]) { }
fn fill(out: &mut [u8], b: u8) { }

fn forms(mut line: [u8; 8], f: &mut Frame, s: &mut [u8], n: usize) {
    write(&line[2..5]);                         // elements 2, 3 and 4
    write(&line[n..]);                          // `line[n..8]`
    write(&line[..n]);                          // `line[0..n]`
    write(&(*f).data[4..8]);                    // an array field
    write(&MSG[1..3]);                          // a `static`
    write(&b"hello"[1..]);                      // a byte string
    write(&NAME[1..3]);                         // a part of a `const`
    write(&(*s)[1..]);                          // the slice a reference refers to
    write(&(*s)[n + 1..n + 3][1..]);            // a sub-slice of a sub-slice
    fill(&mut line[n..], b' ');                 // `&mut` needs a place that can be written
    fill(&mut (*s)[..2], b' ');
    let raw: *const [u8] = &raw const (*s)[..4];    // the checked `slice(&raw const (*s)[0], 4)`
    let empty: &[u8] = &line[8..];              // empty, at the length
}
```

A **range in an index** makes a place of type `[T]` that is part of an array or
of a slice. It has no value, no type of its own and no meaning outside `[ ]`
and the head of a `for` (see "Control flow"): `a..b` is no expression.

- **Forms.** `base[a..b]` is the elements from `a` up to but not including `b`;
  `base[a..]` is `base[a..L]` and `base[..b]` is `base[0..b]`, with `L` the
  length of `base`. The range is half-open. `a` and `b` are `usize`
  expressions (`ty::mismatched-types` otherwise); a literal takes `usize`. `..`
  binds more loosely than every operator and `as`, so `base[a + 1..b as usize]`
  is `base[(a + 1)..(b as usize)]`. `base[a..=b]` and `base[..]` are
  `parser::unexpected-token`, the first with a help giving `a..b + 1`, the
  second with one giving `&*s` for a slice and the conversion for an array.
- **Bases.** An array place (a variable, a field, an element, `*p` or `*r` with
  `p` or `r` pointing to or referring to an array, a `static`, a byte string),
  or a place of type `[T]`: `*s` for a slice `s`, raw or a reference, or
  another sub-slice (`(*s)[1..][..2]`). A part of a value that is not a place,
  of an array type (`NAME[1..3]` with `NAME` a `const`, `f()[1..3]`, an array
  literal), is a base too, under `&`: the whole value is written to a new
  local and borrowed there, as in "References". `&mut` of it is
  `ty::mut-borrow-of-immutable`; `&raw const` of a part of a `const` is
  `ty::not-a-place`, and of a part of a call's result or an array literal it
  points into a temporary, where `&raw mut` is `ty::address-of-immutable`.
  A range on a reference is the range of what it refers to (`s[a..b]` is
  `(*s)[a..b]`, for a reference to an array or to a slice; ADR 0114). A range
  on a raw slice that is not dereferenced is the error an index there is,
  `ty::slice-pointer-index`, with the help `(*s)[a..b]`. A range on anything
  else (a thin pointer, a pointer to an array, an integer, a reference whose
  referent is none of these) is `ty::cannot-index`, with a label saying a
  range needs the length of an array or a slice, and the help `(*p)[a..b]` for
  a pointer to an array or `slice(p, n)` for a thin pointer to another type.
- **What a sub-slice is.** A place of type `[T]`, like `*s`: it is indexed,
  sub-sliced again, borrowed with `&` or `&mut` (giving `&[T]` or `&mut [T]`)
  and given to `&raw` (giving `*const [T]` or `*mut [T]`, not volatile, as
  `&raw` of any place). Read, written or matched whole it is `ty::unsized`.
  Whether it can be written is its base's business, as for an element: not
  through a `&[T]`, a `*const [T]`, a variable without `mut`, a `static` or a
  byte string (`ty::mut-borrow-of-immutable` under `&mut`,
  `ty::address-of-immutable` under `&raw mut`).
- **Addresses.** A sub-slice has an address where its elements do, by the rules
  of `&raw`, with the same codes: a range on a register array or a cluster
  array is `ty::register-address`, on an array field of a `#[packed]` struct
  that may be misaligned `ty::packed-field-address`. `&` and `&mut` of a range
  on an array behind a volatile pointer or a volatile raw slice give a
  volatile reference to a slice (ADR 0110), while `&raw` of it is a pointer
  that is not volatile; on a `static mut` they are allowed (ADR 0110).
- **Checks.** The base is evaluated first, and with it its length (the length
  of a slice is read then, so code in the bounds that assigns the variable
  holding a raw slice does not change it); then `a`, then `b`. The place
  exists when `a <= b` and `b <= L`, with `L` the length of the base: `N` for
  an array, the slice's for `*s`, and `b - a` of the inner range for a
  sub-slice, so `(*s)[2..4][3]` panics whatever `len(s)` is. Otherwise the
  panic function is called, with the cause `IndexOutOfBounds` located at the
  `[`; no variant is added to `core::PanicReason`. An empty sub-slice (`a == b`,
  and `a == L`) is valid. An index into a sub-slice is checked at run time,
  against its length, even when that length is known while building.
- **Bounds known at compile time** (see "Checks on values known at compile
  time"). On an array, a known bound past `N` is `ty::index-out-of-bounds` on
  its own, and so is a known `a` past a known `b`. A range whose two bounds are
  integer literals inside the array, an omitted bound counting as the literal
  `0` or `N` (`arr[2..]`, `arr[..4]`), costs nothing at run time; any other
  range, a `const` bound included, is checked at run time. On a slice nothing
  is known of the length, and every range is checked at run time.
- **Through a raw slice or pointer** a range is checked against the length the
  raw slice carries and no further: `&raw const (*s)[2..5]` is the checked form
  of `slice(&raw const (*s)[2], 3)`, and `&(*s)[a..b]` through a raw slice that
  is not volatile is a reference the program vouches for, as `&*s` is.
- **At compile time** a sub-slice is evaluated as at run time; one of a
  `static` or a byte string is a slice inside that object, and an out-of-range
  one is `eval::panic`.

## Enums (ADR 0035, 0036, 0039, 0044)

```
enum Mode: u8 {
    Off = 0,
    Idle = 1,
    Run = 3,
}

enum Msg: u8 {
    Nop = 0,
    Led(bool) = 1,
    Write(u8, u16) = 2,
    Wide(u32) = 3,
}

let m: Mode = Mode::Run;
let code: u8 = m as u8; // 3
let w: Msg = Msg::Write(3, 0x1234);
```

**Declaration.**

- An enum is an item, in the namespace of its module. Its name is followed
  by `:` and its **integer type**, any of `u8 u16 u32 u64 usize i8 i16 i32
  i64 isize` (`resolve::enum-type` for any other type), and then its
  variants, separated by commas, with an optional trailing comma.
- **Both are required**: without the integer type, the declaration is
  `parser::enum-without-type`, and a variant without `= value` is
  `parser::variant-without-value`. No value is ever implied, so inserting
  a variant never renumbers the others.
- A variant's value is an expression of the enum's integer type, computed
  at compile time like an array length: `= 1 << 3`, `= BASE + 1`,
  `= Mode::Idle as u8 + 2`. A literal takes the integer type, so `= 300`
  in a `u8` enum is `ty::literal-out-of-range`, and `= -1` needs a signed
  type. A value that needs itself, directly or through other variants or
  constants, is a `ty::cycle`.
- Two variants with one name are `resolve::duplicate-variant`; two with
  one value are `ty::duplicate-discriminant`, naming both. An enum needs at
  least one variant (`resolve::empty-enum`).
- A value that fails to evaluate is reported once, like a constant, and so
  is a value given twice; uses of the enum report nothing more because of
  it (see "`match`" for what a `match` on it does).
- Two attributes apply to an enum: `#[interrupts]` (see "The chip's
  interrupts"), which declares the program's list of the chip's interrupts,
  and `#[copy]`, on an enum with payloads only (see "Copies and moves").
  `#[packed]`, `#[align(N)]` and the others, and `#[copy]` on an enum
  without payloads, are `resolve::misplaced-attribute`, and so is
  `#[linear]`: an enum is linear by holding a linear value (see "Linear
  values").

**Payloads (ADR 0039).**

- A variant may carry a **payload**: one or more types in parentheses
  after its name, separated by commas, with an optional trailing comma,
  before its `= value`: `Write(u8, u16) = 2`. A payload after the value
  (`Write = 2(u8, u16)`) is `parser::unexpected-token`. The payload's
  values are **positional**: they have no names, and are told apart by
  their order.
- `Led() = 1`, parentheses without a type, is `parser::empty-payload`: a
  variant without payload is written without parentheses.
- An **enum with payloads** is one with at least one variant that has a
  payload; the others are **enums without payloads**. The two kinds differ
  in their operations, layout and calls, as below.
- A payload type is any type a field may have: integers, `bool`,
  pointers, slices, arrays, structs and enums of either kind, zero-sized
  types included, and `!` (ADR 0138: a variant with such a payload has no
  value, see "Variants without a value"). `[T]` is not (`ty::unsized`). A
  payload type in error, such as these or an unknown
  name, is reported once, at that type, also in an enum nothing uses, and
  the enum then counts as erroneous: its uses, in `size_of`, in building a
  variant, in a `match` or as a parameter, report nothing more because of
  it. An enum with a payload type that reaches a failed array length or
  alignment, such as `*const Broken`, counts as erroneous too, although
  type errors in its uses are still reported (see "Failed lengths and
  alignments").
- An enum that contains itself by value, directly or through structs,
  arrays and other enums, is `ty::infinite-size`, which names every type
  of the cycle: `Cons(u8, List)` in `enum List` has no size, and
  `Cons(u8, *const List)` is the way to write it. An enum larger than half
  the address space is `ty::too-large`, as a struct is.
- `as` does not apply to an enum with payloads (below), so a variant's
  value cannot be computed from another variant of it:
  `= Msg::Nop as u8 + 1` is `ty::invalid-cast`. A constant holding the
  number serves both.

**Naming and building a variant.**

- `Mode::Run` is the variant `Run` of `Mode`, an expression of type `Mode`.
  It is a value, not a place, like a constant: `&raw const Mode::Run` is
  `ty::not-a-place`, and `Mode::Run = m` is `ty::not-assignable`.
- **`Msg::Write(a, b)`** builds the variant `Write` with the payload values
  `a` and `b`, in order. Each is checked against its payload type as an
  argument is against its parameter: a literal takes that type, and the
  implicit conversions of "Typing" apply. They run left to right. A
  variant without payload is named without parentheses, `Msg::Nop`, also
  in an enum with payloads. The result is a value, not a place, as above:
  `&raw const Msg::Write(3, 4)` is `ty::not-a-place`.
- The number of values must be the payload's: `Msg::Write(3)`,
  `Msg::Write(1, 2, 3)`, `Msg::Write` and `Msg::Nop(1)` are
  `ty::wrong-payload-count`, which says how many values the variant
  carries. So are `Msg::Nop()` and `Mode::Off()`: a variant without
  payload is named without parentheses. `Msg::Write` alone is no function
  either; there are no function values.
- A variant of an enum without payloads is known at compile time, and so
  is such a variant converted with `as` (see "Checks on values known at
  compile time"): `[u8; Mode::Run as usize]` is fine. No value of an enum
  with payloads is known, not even `Msg::Nop`.
- `Mode::Run` is a path (see "Modules and paths"), and so is
  `uart::Mode::Run`: the name before `::` is looked up among items only,
  as the name of a struct literal is, so a local variable named `Mode`
  does not hide the enum. A name that is nothing there is
  `resolve::unknown-path`, an item that is none of a module, an enum and a
  type with functions (a constant, a static) is `resolve::not-an-enum`, and
  `Mode::Walk`, with no such variant and no function of the enum (see
  "Functions of a type and methods"), is `resolve::unknown-function` in a
  call and `resolve::unknown-variant` elsewhere. A variant or a function ends
  the path: `Mode::Run::x` is `resolve::not-an-enum`. `Option` and `Result`
  alone name no enum, and their variants are named through the type with its
  arguments, `Option(u32)::None`: `Option::None` is
  `resolve::not-an-enum` (see "`Option` and `Result`" and "Paths through type
  values").
- Variants are visible wherever their enum is reachable, and only there;
  `.Run` where `Mode` is not is `ty::private-variant` (ADR 0050, see
  "Visibility").

**Variants named by the expected type (ADR 0044).**

```
let m: Mode = .Run;
let w: Msg = .Write(3, 0x1234);
send(.Led(true));
if m == .Off { ... }
```

- **`.Run` and `.Write(a, b)`**, a `.` followed by a variant's name and, for a
  variant with a payload, its values, name a variant of **the enum that is the
  expected type** where they appear, declared, made by a function or `Option`
  and `Result`. Each means what `Mode::Run` or `Msg::Write(a, b)` means there:
  the same type and value, and the same rules. The number of values is checked
  (`ty::wrong-payload-count`, as for `.Write(3)`, `.Write` and `.Nop()`), each
  value against its payload type, which is its expected type, so variants nest:
  `.Some(.Run)` where an `Option(Mode)` is expected. A trailing comma is
  allowed. The result is a value, not a place.
- `.V` takes its enum **exactly where a literal takes its type** (see
  "Typing"), including from a sibling: `if c { m } else { .Off }`, a later
  arm of a `match` or `break` of a loop, `[m, .Off]` and `[.Off, m]`,
  `m == .Run` and `.Run == m`. The one exception is the operand of `as`,
  where a literal takes the target type: nothing converts to an enum, so
  `.Run as u8` has no enum to take.
- **Where no type is expected**, `.V` is `ty::untyped-variant`: as the
  scrutinee of a `match`, the operand of `as` or of `?`, an expression
  statement, and in `.Off == .Run`, where it is reported at the first
  operand. Its help shows `E::V` when exactly one declared enum reachable
  there has a variant of that name, and, for `.None`, `.Some`, `.Ok` and
  `.Err`, how to write an `Option` or `Result` type where the value is
  expected; both when both apply.
- Where the expected type is not an enum, `.V` is `ty::mismatched-types`
  ("expected `usize`, found variant `.Run`"), as in `let x: u32 = .Run;`,
  `a[.Run]` and `if .Run {}`. Where the expected enum has no variant of that
  name, it is `ty::unknown-variant`, found by type checking, as an unknown
  field is. Their helps list only the variants and fields that may be named
  there (ADR 0050). Where the expected type is erroneous, nothing is
  reported. An operator that does not apply to the enum reports its own
  error, as for any operand of it: `.Run < m` is `ty::invalid-operand`.
- A `.V` in error still checks its values, against no type, so that a
  literal among them reports nothing more: `let x: u32 = .Write(3, 4);`
  and `.Bogus(1)` where a `Msg` is expected are one error each.
- A `.` and a name start a `.V` only where an operand starts; after an
  expression, `x.V` is a field access. A statement that starts with a
  block-like expression ends with it, so a `.Nop` on the line after
  `while c {}` starts a new expression.
- `E::V` keeps its meaning, and is how a variant is written where no type is
  expected. Diagnostics show the variants of declared enums as `E::V`, `E`
  being the enum's path (`uart::Mode::Run` for an enum of module `uart`). Where
  they show what to write, in the witnesses and the help of
  `ty::non-exhaustive-match`, the `match` that the help of a rejected cast
  suggests and the examples of `ty::unknown-variant` and `ty::untyped-variant`,
  those of the enums a function makes, `Option` and `Result` included, are
  shown as `.V`, which parses in a pattern where `Slot(u8)::V` does not (ADR
  0140). Where a message identifies a variant (`ty::wrong-payload-count`, the
  name of an instance, the notes of a chain, symbols and dumps), a made enum's
  is `Slot(u8)::V` and those of `Option` and `Result` stay `.V` (ADR 0044); the
  help of `ty::wrong-payload-count` for a pattern still shows `.V(_)` or `.V`,
  which can be pasted into one.
- `Mode` alone is not an expression; like a struct's name alone, it is
  `resolve::unknown-name`.

**Operations on an enum without payloads.**

- `==` and `!=` compare two values of one enum type by their integers.
  Ordering (`<`, `<=`, `>`, `>=`), arithmetic, bitwise and shift operators,
  unary `-` and `!`, and the compound assignments are
  `ty::invalid-operand`: they go through the integer, as in
  `m as u8 < 3`. `&&` and `||` need `bool` operands
  (`ty::mismatched-types`), as for any other type that is not `bool`.
- A literal where an enum is expected, as in `m == 3` or `take(2)`, is
  `ty::mismatched-types`: write a variant, or compare the integer,
  `m as u8 == 3`.
- **`as` converts an enum to any integer type**, as its integer type would
  convert: with `enum Level: i8 { Low = -1 }`, `Level::Low as u32` is
  `0xFFFF_FFFF`. An enum converts neither to `bool` nor to a pointer.
- **Nothing converts to an enum** (`ty::invalid-cast`): not an integer,
  not another enum, not the enum itself. `3 as Mode` reports only this
  error. An integer becomes an enum through a `match`, with arms such as
  `3 => Mode::Run`.
- An enum has no fields: `m.f` and `offset_of(Mode, f)` are
  `ty::no-fields`.

**Operations on an enum with payloads.** It is an aggregate, as a struct
is:

- `let`, assignment and reading a place copy the whole value when the enum
  is `#[copy]`, and move it when it is not (see "Copies and moves").
- `==`, `!=`, ordering, arithmetic, bitwise and shift operators, unary
  `-` and `!`, and the compound assignments are `ty::invalid-operand`;
  tell its variants apart with a `match`. `&&` and `||` need `bool`
  operands (`ty::mismatched-types`).
- `as` converts it to nothing, and nothing to it (`ty::invalid-cast`): it
  is not an integer, and its variant is read with a `match`.
- It has no fields: `m.f` and `offset_of(Msg, f)` are `ty::no-fields`.
  Payload values are reached only by patterns (see "`match`").

Enums of both kinds are valid types of constants, statics, fields, array
elements, payload values, parameters and return values.

**Layout and calls of an enum without payloads.** An enum without
payloads is stored as its integer type: it has that type's size and
alignment, and its value is that integer (`size_of(Mode)` is 1). Its C
twin is that integer type, or C23's `enum Mode : uint8_t { ... }`, as a
field, a parameter or a return value. Across calls it is a scalar, not an
aggregate: passed and returned as its integer type, extended by that
type's signedness (ADR 0006). Through a volatile pointer it is a scalar
too (see "Volatile accesses"). In constants and statics its value is
emitted as its integer, so a `static mut` holding a variant whose value is
0 goes to `.bss`.

**Layout of an enum with payloads.** Each variant is laid out as a struct
whose first field is the **tag**, of the enum's integer type, holding the
variant's value, followed by the payload values in order; a variant
without payload is a struct holding only the tag. The enum's alignment is
the largest alignment of these structs, and its size the largest of their
sizes, rounded up to a multiple of that alignment:

```
enum Msg: u8 { Nop = 0, Led(bool) = 1, Write(u8, u16) = 2, Wide(u32) = 3 }
// Nop:   tag at 0                       size 1, alignment 1
// Led:   tag at 0, bool at 1            size 2, alignment 1
// Write: tag at 0, u8 at 1, u16 at 2    size 4, alignment 2
// Wide:  tag at 0, u32 at 4             size 8, alignment 4
// Msg:   size 8, alignment 4
```

- The tag is at offset 0 in every variant. A payload value never shares
  bytes with it, and starts as close after it as its alignment allows.
- The bytes outside the tag and the payload of the variant held,
  including padding, are unspecified, as padding is: building or writing
  a variant may leave anything there. In constants and statics they are
  zero, so a `static mut` holding a variant without payload whose value is
  0 goes to `.bss`.
- There are no niches: the tag is always stored, whatever the payload
  types.
- A payload type with `#[align(N)]` raises the enum's alignment, as it
  raises a struct's, and such an enum cannot be a field of a packed struct
  (`ty::aligned-in-packed`).
- `size_of` and `align_of` give the size and alignment above.

Its C twin is a union of structs that each start with the tag, which
`tests/c_layout.rs` checks against clang (Rust's `#[repr(u8)]` on an enum
with fields gives the same layout):

```c
union Msg {
    uint8_t tag;
    struct { uint8_t tag; bool on; } led;
    struct { uint8_t tag; uint8_t reg; uint16_t value; } write;
    struct { uint8_t tag; uint32_t value; } wide;
};
```

Zero-sized payload types have no C equivalent; a C twin leaves out those
of alignment 1, which change no offset. A zero-sized payload of larger
alignment, as in `B(u8, [u32; 0])`, raises the variant's alignment and
size, and such an enum has no exact C twin.

**Calls and volatile accesses of an enum with payloads.** Across calls it
is an aggregate of its size and alignment (see "Aggregates by value"), as
its C union is: `Msg` goes in a register pair. So giving one variant a
payload changes the layout and the calling convention of the whole enum,
and its C twin from an integer type to a union. Through a volatile pointer
it is an aggregate too: reading or writing one whole is
`ty::volatile-aggregate`, and since it has no fields, a volatile pointer to
one reaches nothing (see "Volatile accesses").

**Values that are no variant (ADR 0036, 0039).** A value of an enum
without payloads is any value of its integer type; the variants name some
of them. A value of an enum with payloads is any bytes of its size: its
tag is any value of the integer type, and when the tag is a variant's
value, its payload values are read from their places as that variant lays
them out, each as a value of its type. When the tag is no variant's value,
the whole value is **no variant**, and nothing but its tag is ever read.
Since nothing converts to an enum, a program that only writes variants
never holds a value that is no variant, but memory written by other means
can: a pointer cast, a volatile read of a device register, an
`extern static`, the result of an `extern fn`, code outside the program.
A read of an enum field of a bit-field struct is a second source (ADR 0059):
the field holds whatever its bits hold, so a value made from an integer
with `as` can give one without memory.

- Reading, writing and copying such a value are defined, at run time and
  at compile time. For an enum without payloads, so are comparing it with
  `==` and `!=` and converting it with `as`, which behave as for its
  integer. Nothing is checked there.
- Only `match` tells the values apart: a variant pattern never matches a
  value that is no variant, at any position, and a `match` that no arm
  matches calls the panic function (see "`match`").
- The compiler never assumes that an enum holds a variant: as LLVM sees
  it, an enum, or a tag, ranges over its integer type's values (no range
  metadata on loads, no `assume`).

**Variants without a value (ADR 0138).** `!` is the type of a payload value
in any enum, declared or made by a function, written `!` or computed to be it
(`B(u8, !) = 1`, `Result(u32, !)`, `Option(!)`, `Result(!, E)`). A variant
with a payload value of type `!` is a **variant without a value**: no
expression of type `!` finishes, so none can be built. Only `!` itself counts:
a variant that holds an enum all of whose variants are without a value, as
`Option(Result(!, !))`'s `.Some`, is an ordinary variant. Such a variant is
written as any is, `.Err(die())` with `die` returning `!`, and at run time its
value never finishes, so nothing is built. An enum with one is an enum **with
payloads**; its variants keep their declared values and the tag its type.

- The payload value of type `!` takes no bytes and has alignment 1, as a
  zero-sized value does; the other values of its variant keep their sizes
  and places, so `Result(u32, !)` is 8 bytes with alignment 4 and `Ok` at 4,
  `Result(u8, !)` is 2 and 1 with `Ok` at 1, `Result(!, u32)` is 8 and 4
  with `Err` at 4, and `Option(!)` and `Result(!, !)` are 1 and 1 with no
  payload. The C twin has the members of the other values and none for the
  `!`; the type crosses calls as any enum with payloads of its size does
  (see "Aggregates by value").
- The tag of a variant without a value is a **value that is no variant**
  (see above): only memory written by other means can hold it, nothing reads
  the payload it would have, and no `!` is ever read from memory. A `match`
  or a `?` treats it as any tag that is no variant, so it goes to the first
  arm that catches every value, or calls the panic function, also when an arm
  names that variant. Copying such bytes is fine.
- `!` is copy (see "Copies and moves"), so `Result(u32, !)` is copy as
  `Result(u32, u8)` is.
- What stays an error: a parameter whose type is computed to be `!` is
  `ty::param-type` in its instance. So `fn log(comptime E: type, e: E)` has no
  valid instance with `E = !`: a call that asks for `log(!)` makes it, its
  body is checked as that of any instance is, and what the body does with `e`
  is reported besides the parameter, such as the errors of the `put(E, e)` in
  it for a `put` that takes no `!`. Code that must not ask for that instance
  writes the call in the `else` of `if comptime E == (!) {} else { log(E, e) }`
  (see "`if comptime`"). An error can also be passed on with `?`, `return
  .Err(e)` or a payload of an enum of your own, which all take `!`. A `match`
  on a value of type `!` is `ty::match-type`, and `!` stays no type of a field,
  element, pointee, `static`, constant or layout query, in made types too
  (`ty::never-in-memory`).

How a `match` and `?` treat them is in "`match`" and "The `?` operator".

## `match` (ADR 0037, 0040 to 0044)

The examples of this section use these enums, not those of "Enums":

```
enum Mode: u8 { Off = 0, Run = 1 }

enum Msg: u8 {
    Nop = 0,
    Led(bool) = 1,
    Write(u8, u16) = 2,
    Wide(u32) = 3,
    SetMode(Mode) = 4,
    Clear(u8) = 5,
    Pair(u8, u8) = 6,
}
```

```
match state {
    State::Idle => start(),
    State::Run | State::Wait => {
        step();
    }
    State::Done => return,
}

let reply: u8 = match cmd {
    CMD_RESET => reset(),
    0x10 | 0x11 => read(cmd),
    b'q' => 0,
    let other: u8 => unknown(other),
};

match msg {
    Msg::Nop => 0,
    Msg::Led(true) => 1,
    Msg::Led(false) => 2,
    Msg::Write(0x10 | 0x11, let v: u16) => special(v),
    Msg::Write(let r: u8, 0) | Msg::Clear(let r: u8) => clear(r),
    Msg::Write(let r: u8, let v: u16) => write(r, v),
    Msg::SetMode(Mode::Run) => 4,
    _ => 5,
}
```

**Syntax.**

- `match scrutinee { arms }`, where an arm is `pattern => expression`. Arms
  are separated by commas, with an optional trailing comma.
- **An arm whose expression starts with a block-like expression** (`{ }`,
  `if`, `match`, `while`, `loop`, `for`, a labelled loop) **ends with it**, as a
  statement does, and needs no comma. So after `0 => {}`, `-1 => {}` is the next arm, not
  a subtraction. To continue such an expression, put it in parentheses.
- As in the condition of `if`, a `{` after the scrutinee opens the arms,
  so a struct literal there needs parentheses.
- `match` is an expression and block-like: as a statement without `;` it
  must have type `()`.

**What can be matched.** The scrutinee is an integer, a `bool` or an enum,
with or without payloads. Any other type is `ty::match-type`: pointers,
slices, structs, arrays, `()` and `!`. The scrutinee has no expected type,
so `match 3 { ... }` is `ty::untyped-literal`.

**Patterns.** A pattern is checked against the type of its **position**:
the scrutinee, or a payload value of a variant that the pattern names at
an enclosing position, whose type that variant's declaration gives.

| Pattern | Matches |
|---------|---------|
| `_` | every value |
| `let name: T`, `let mut name: T` | every value, copied (a copy type) or moved (a non-copy type) into a new variable |
| an integer literal, `-` and an integer literal | that value |
| a byte literal (`b'q'`) | that byte, at a `u8` position |
| `true`, `false` | that value |
| `Mode::Run` | that variant, without payload |
| `Msg::Write(p, q)` | that variant, with payload values that match `p` and `q` |
| `.Run`, `.Write(p, q)` | as `E::Run` and `E::Write(p, q)`, `E` being the position's enum (ADR 0044) |
| `NAME`, `uart::NAME` | the value of the constant the name or path names |
| `p \| q \| ...` | any of the alternatives |

- **Literals** take their position's type, as against any expected type:
  `300` at a `u8` is `ty::literal-out-of-range`, and `-1` at an unsigned
  type is `ty::negate-unsigned`. A byte literal is a `u8`. A literal
  against a type it does not have, such as `b'q'` against a `u32`, `0`
  against a `bool`, an enum or a struct, or `true` against an integer, is
  `ty::mismatched-types`.
- **A variant** must be of its position's enum (`ty::mismatched-types`
  otherwise), and is resolved as in an expression
  (`resolve::unknown-variant`, `resolve::not-an-enum`). Its payload
  patterns are checked against the types its own declaration gives, even
  when it does not fit its position.
- **A variant with a payload** (ADR 0040), `Msg::Write(p, q)`, matches a
  value whose tag is the value of `Msg::Write` and whose payload values
  match `p` and `q`, in order. Each is any pattern, including a variant
  of another enum with its own payload, or an or-pattern: patterns nest to
  any depth. A trailing comma is allowed. There must be a pattern for each
  value: `Msg::Write(_)`, `Msg::Write()` and a bare `Msg::Write` are
  `ty::wrong-payload-count`, and so are `Msg::Nop(_)`, `Msg::Nop()` and
  `Mode::Off()`, since a variant without payload is matched without
  parentheses. There is no `..`: `Msg::Write(_, _)` writes every
  position, so adding a value to a variant makes every pattern naming it
  an error.
- **`.Run` and `.Write(p, q)`** (ADR 0044) are variant patterns of **the
  enum that is the position's type**, and mean what `E::Run` and
  `E::Write(p, q)` mean there, for exhaustiveness, dead arms, bindings and
  code; they mix with `E::V` patterns, inside payloads and as
  alternatives. At a position whose type is not an enum, `.V` is
  `ty::mismatched-types` ("expected `u8`, found variant `.Run`"); with no
  such variant, `ty::unknown-variant`; at a position of erroneous type,
  nothing is reported. In each of these cases its payload patterns are
  checked against an erroneous type: a `let` among them binds its written
  type and reports nothing more, so `.Bad(let v: u32)` is one error. The
  number of patterns is checked as for `E::V`
  (`ty::wrong-payload-count`).
- **At a position whose type is a struct, an array, a pointer, a slice or
  `()`**, only `_` and `let` match. A literal or a variant there is
  `ty::mismatched-types`; a constant is one of the errors below.
- **A bare name is always a constant.** The leading `.` tells a `.V`
  pattern from it, so no name in a pattern changes meaning. It must name a
  `const` item; a name that names nothing is `resolve::unknown-name`, and
  one that names a local variable, a parameter or an item that is not a
  constant (a static, function, struct or enum) is
  `resolve::not-a-constant`; a module is `resolve::misused-module`. A
  local variable shadows a constant of the same name here as anywhere, so
  it is then `resolve::not-a-constant` too; to compare with the constant,
  write `let x: T => if x == NAME { ... }`.
- **A path** of several segments, such as `uart::LIMIT`, names a variant
  or a constant, as in an expression; one whose last segment names another
  item is `resolve::not-a-constant`, and one whose last segment names
  nothing `resolve::unknown-name`, or `resolve::unknown-variant` after an
  enum. A path followed by patterns in parentheses that names no variant,
  as `uart::LIMIT(p)`, is `resolve::unknown-variant`.
- **Only constants of an integer type, `bool` or an enum without payloads
  are patterns.** A constant of any other type, such as an enum with
  payloads, a struct or a pointer, is `ty::constant-pattern-type`,
  wherever it stands, and nothing else is reported about it; match an
  enum with payloads with its variant patterns. A constant of one of the
  allowed types must have its position's type (`ty::mismatched-types`
  otherwise), also at a struct, array, pointer, slice or `()` position: a
  `u8` constant where a struct is matched is `ty::mismatched-types`, not
  `ty::constant-pattern-type`. It matches its value, computed at compile
  time, whatever that value is: a constant of an enum type may hold a
  value that is no variant, and then matches exactly that value.
- **A new variable is always written with `let` and its type**, which must
  be its position's type, with no conversion (`ty::mismatched-types`);
  without the type, the pattern is `parser::let-without-type`. The variable
  holds the value at its position, a copy of it when its type is copy and
  a move out of the scrutinee when it is not (see "Copies and moves"), and,
  with `let mut`, may be assigned. It exists in its arm's expression only,
  where it shadows, as a value, any item or variable of the same name; it is
  not visible in the rest of the pattern: in `Msg::Pair(let X: u8, X)`, the
  second `X` is a constant named `X`. One name bound twice in one pattern,
  or in one alternative of an or-pattern, as in
  `Msg::Write(let a: u8, let a: u16)`, is `resolve::duplicate-binding`.
- **Or-patterns** list alternatives of any pattern, at any position:
  `Msg::Write(0x10 | 0x11, _)`. There are no parentheses around patterns.
- A **catch-all arm** is one whose pattern is `_`, a `let`, or an
  or-pattern with a `_` alternative.
- There are no range patterns (`b'0'..=b'9'`), guards (`pat if cond`),
  struct or array patterns, nor `..` in a payload; a range is written as a
  `let` arm with an `if`.

**Bindings in or-patterns (ADR 0041).** An or-pattern may bind variables,
in an alternative or inside one at any depth, when every alternative binds
the same names, each with the same type and mutability:

- Each alternative writes its own `let` with its type. Together they
  declare one variable per name, in the arm's expression, which holds the
  value at the position where the alternative that matched binds it. When
  several alternatives match, the first one, left to right, binds it: with
  `Msg::Pair(let a: u8, 7) | Msg::Pair(5, let a: u8)`,
  `Msg::Pair(5, 7)` gives `a` the value 5.
- A name that some alternatives bind and others do not, or that some bind
  with `let mut` and others with `let`, is `resolve::inconsistent-binding`,
  reported once per name and or-pattern, at the first alternative that
  binds it and the first that does not, or at the first `let` and the
  first whose mutability differs. So `let x: u8 | 3` is this error, and in
  `let x: u8 | let x: u8` the second alternative is dead
  (`ty::unreachable-pattern`).
- The first alternative's `let` gives the variable its type. Each later
  `let` of that name with another type is `ty::mismatched-types` at its
  type, and only that is reported about it, even when its type differs
  from its position's type too.
- The rule holds at every or-pattern: `Msg::Write(let r: u8, 0 | 1)` is
  fine, since the inner alternatives bind nothing, and
  `Msg::Write(let r: u8 | 3, _)` is `resolve::inconsistent-binding`. A
  name that an inner or-pattern binds inconsistently is reported there,
  and counts as bound by the alternative that contains it, so the outer
  or-pattern reports nothing more about it.

**Choosing an arm.** The scrutinee runs **once, before any arm**, and is
read where it is written: through a volatile pointer,
`match (*uart).status` is exactly one volatile read. The arms are tried in
order; the first whose pattern matches runs, and its value is the value of
the `match`. Patterns run no code: constants are already values, and every
pattern, at any depth, tests the one value the scrutinee gave, so the
order in which it tests its positions cannot be observed. A `match` that
no arm matches calls the panic function. Since every `match` is
exhaustive, only a value that is no variant can cause it, at a position
that an arm examines with a variant pattern: a tag, or a payload value of
an enum type (ADR 0036, 0040). A position matched only by `_` and `let`
is never examined: `Msg::SetMode(_)` matches a `Mode` that is no variant.
At compile time, a `match` that no arm matches is an `eval::panic` whose
cause is "enum value is no variant".

On an integer, a `bool` or an enum without payloads, a `match` compiles to
a switch on the scrutinee's integer (an LLVM `switch`), as a C `switch`
does. Its default is the catch-all arm, the call to the panic function on
an enum without one, and unreachable on a `bool` or an integer whose every
value is listed.

On an enum with payloads, a `match` tests its arms in order (ADR 0042).
It compiles to a switch on the tag of the scrutinee's copy (the scrutinee
itself when it is a place of a non-copy type, which a `match` does not move;
see "Copies and moves"), with a case
for each variant that an arm names at the top, as its pattern or as an
alternative of its or-pattern. Under each case is the **chain** of that
variant: in arm order, each top-level alternative that is the variant,
and then the first catch-all arm, or, without one, the call to the panic
function. The default of the tag switch goes to the first catch-all arm,
or else to the call to the panic function: the variants no arm names and
the tags that are no variant reach it. With `Msg::Write(1, _) => 0,
Msg::Led(true) | _ => 1`, the chain of `Msg::Write` is `Msg::Write(1, _)`
and then the second arm, that of `Msg::Led` is `Msg::Led(true)` and then
the second arm, and the default is the second arm.

Each alternative of a chain is tested in turn; the first that passes runs
its arm, and one that fails goes to the next alternative of the chain. An
alternative is tested by its payload positions, in the order they are
written, depth first:

- `_` and `let` test nothing;
- a literal or a constant is a switch on its position with one case, and
  a variant a switch with one case on its position's integer or tag,
  followed by the tests of its own payload positions;
- an or-pattern tests its alternatives in order: the first that passes
  goes on to the positions after the or-pattern, and one that fails goes
  to the next alternative; when the last fails, the pattern that contains
  the or-pattern fails. Alternatives written next to each other that are
  literals, constants or variants written without a payload are one switch
  with one case per value, as in `0x10 | 0x11` or `Mode::Off | Mode::Run`.

A test that fails never goes back into an earlier or-pattern: the
positions of a pattern are disjoint, and patterns read no memory, so which
of its alternatives passed does not change whether a later position
matches. A test at an enum position fails on a value that is no variant,
as on any variant it does not name. A chain without a catch-all arm ends
in the call to the panic function, even at a variant whose arms test only
`bool` and integer positions, which no value reaches; nothing tells LLVM
that a tag or a payload value holds a variant.

Each pattern written is tested in one place: the positions after an
or-pattern are generated once, every alternative that passes jumping to
them, and the arm's expression is generated once. The code of a `match`
is thus linear in its patterns, plus one jump per variant to its first
catch-all arm or to a panic call. An arm may test again a position that
an earlier arm of its chain tested, as
`Msg::Write(0x10 | 0x11, let v: u16)` after `Msg::Write(0x10, 7)`: at
`-O0`, a `match` costs what a chain of C `if`s costs, and `-O` merges
much of it.

A `let` copies its position into its variable where its position is
reached, before the tests after it, and a catch-all `let` arm copies the
scrutinee's copy into its variable where the arm is entered, at one place
for every chain and the tag default. A copy made for an alternative that
then fails is never read: in
`Msg::Write(let r: u8, 0) | Msg::Clear(let r: u8)`, `Msg::Write(5, 1)`
copies 5 into `r` before the `0` fails, and the arm's expression runs
only when a whole alternative passed, which copied every variable it
binds on its way. So when several alternatives match, the first one, left
to right, binds, since it is tested first.

This is for a binding of a copy type. A binding of a non-copy type is not
copied where its position is reached: it is moved out of the scrutinee at the
end of its alternative, once the whole alternative has matched and before the
jump to the arm, so an alternative that fails after it moves nothing; a
catch-all `let` arm moves the whole scrutinee where the arm is entered. The
alternatives of one arm may each bind a non-copy name, each moving at its
own end (see "Copies and moves").

**Typing.** As for `if`: with an expected type, each arm's expression is
checked against it, with the implicit conversions of "Typing"; without
one, the first arm whose type is not `!` gives the type and the others are
checked against it. Arms of type `!` fit any type, and a `match` whose arms
all have type `!` has type `!`.

**Exhaustiveness.** Every `match` is exhaustive: its arms together match every
value of the scrutinee's type, or the `match` is `ty::non-exhaustive-match`,
which lists what is missing. At every position, the values of an enum are its
variants that have a value (ADR 0138), each with every value of its payload,
and not the values that are no variant; a `bool` needs `true` and `false`, an
integer every value of its type. At the top, an integer in practice needs a
catch-all arm, though listing all 256 values of a `u8` or `i8` counts too, and
its message asks for a `_` or `let` arm.

Otherwise the missing values are listed as patterns, **witnesses**. They
are found by examining positions in the order they are written: the
scrutinee first, and a variant's payload positions, left to right, in its
place. At each position, the arms still considered are those that match
what the witness has so far:

- if every one of them has `_` or `let` there, or none remains, the witness has
  `_` there; but a `match` without arms lists every variant that has a value of
  an enum scrutinee, and `true` and `false` for a `bool` one;
- at an enum position, each variant that has a value is examined in turn, in
  declaration order (no witness names a variant without one), the arms
  considered for it being those whose pattern there is
  that variant, a constant holding its value, `_` or `let`; a variant no
  arm is left for is written with `_` at each of its payload positions
  (`Msg::Wide(_)`);
- at a `bool` position, `true` and then `false`;
- at an integer position, each value the arms name, in the order they
  first name it, and then one value they do not name, if one exists: the
  one closest to zero, the non-negative one first.

A complete witness that some arm still matches is dropped. The search
stops at the fourth witness (ADR 0043): the first three are shown, in the
order found, followed by "and more" when a fourth exists; three or fewer
are all listed, joined with "and". With the arms `Msg::Nop`,
`Msg::Led(true)` and `Msg::Write(0, 5)`, the missing values are
`Msg::Led(false)`, `Msg::Write(0, 0)`, `Msg::Write(1, _)` and more, and a
`match` without arms on `Msg` lists `Msg::Nop`, `Msg::Led(_)`,
`Msg::Write(_, _)` and more. The message does not say how many more:
counting them would mean finding them all, and their number can grow
exponentially with the patterns. A witness writes the variants of declared
enums as `E::V`, `E` being the enum's path, whichever way the arms write
them, and those of the enums a function makes, `Option` and `Result`
included, as `.V` (ADR 0044, 0140), which a pattern accepts where the
path `Slot(u8)::V` is no pattern: `.None`, `.Err(_)`,
`.Some(Mode::Run)`, `uart::Mode::Run`. The help of the message is built
from the witnesses, so the arm it suggests parses. When a shown witness names a
variant of an enum that is not reachable from the module of the `match`,
the help says to cover such values with `_` (ADR 0054, see
"Visibility").

**Dead arms.** An arm that matches no value the arms before it leave is
`ty::unreachable-pattern`, reported once for the arm, pointing at the first
earlier arm that covers it alone, if there is one. When only some
alternatives of an arm are dead, at any depth, each of those is reported:
in `Msg::Led(true | true)`, the second `true`. Examples: `0` twice;
`Mode::Run` after a constant whose value is `Mode::Run`; anything after a
catch-all; `_ | 3`; a `_` after `true` and `false`. For an enum, at every
position, the values are all those of its integer type, so a `_` after
every variant is not dead while values that are no variant remain, and
neither is `Msg::SetMode(_)` after `Msg::SetMode(Mode::Off)` and
`Msg::SetMode(Mode::Run)`.

**Variants without a value (ADR 0138).** A pattern may name a variant
without a value, and gives the payload value of type `!` a pattern: `_` and
`let e: !` are accepted there, and a literal, a variant or a constant is the
error it is at a position of a struct type (`ty::mismatched-types` or
`ty::constant-pattern-type`). An alternative that names such a variant, at
any depth, **matches no value**, and so does an or-pattern none of whose
alternatives is left when those are taken away; a nested or-pattern with some
left means those.

- **Exhaustiveness:** `match r { .Ok(let v: u32) => v }` is exhaustive for
  `Result(u32, !)`, `match o { .None => 0 }` for `Option(!)`, and `match r { }`
  for `Result(!, !)`. The arm of the variant is optional, so a generic
  function whose `match` has `.Ok` and `.Err(let e: E)` arms is accepted in
  its instance with `E = !` and with `E = u8`. A `match` that misses `.Ok`
  on `Result(u32, !)` lists `.Ok(_)` only.
- **Dead arms:** an alternative that matches no value covers nothing, and is
  never `ty::unreachable-pattern` itself: `.Err(_)` written twice or after
  `_` is accepted. Every other alternative is judged as if those were not
  written, so two ordinary arms where the first covers the second are still
  dead beside such an arm, and a `_` after `.Ok(_)` and `.Err(_)` is not dead,
  since the tag of `Err` is a value that is no variant.
- **Which arm runs:** the tag of a variant without a value is a tag that is no
  variant (see "Enums"): it goes to the first catch-all arm or calls the
  panic function, also when an arm names that variant.
- **An arm that never runs**, all of whose alternatives match no value, is type
  checked like any other and is **no code**: it is not built into MIR, as code
  after an expression of type `!` is not. Its moves, borrows and linear values
  are not followed (a use after a move there is not reported, a type error is),
  and its calls are in neither the graph of recursion nor that of the stack
  bound. A call in it still names its instance, which is checked and compiled
  as any. An `unsafe` block in it is used by what it holds.
- **The type of the `match`** comes from its arms, those that never run
  included: `match r { .Ok(_) => 1 }` on `Result(!, !)` has the type of `1`.
  Without arms it is `!`. When no arm can run, control does not continue
  after the `match`, whatever its type, and the code after it is not built
  into MIR.

Both checks examine once the values that the arms do not tell apart, so
or-patterns at many positions cost what they write. Deciding
exhaustiveness can still take time exponential in the patterns in the
worst case: arms over many `bool` positions can state any boolean
formula, and asking whether they cover every value asks whether it
always holds. No limit is imposed (ADR 0043).

**When the checks run.** Exhaustiveness and dead arms are part of type
checking: their errors appear with `--emit=typeck`, and a function with
one of them does not type check, so it is not lowered to MIR and the
checks of "Checks on values known at compile time" do not run on it. They
use the values of the constants and variants in the patterns, computed at
compile time. A `match` **needs the values of an enum** `E` (ADR 0040,
0044) when some alternative, at a position whose type is `E`, is a variant
pattern (`E::V` or `.V`) or a constant pattern, whatever its own type, or
when it has no arms and its scrutinee is of type `E`; it then uses the
value of every variant of `E`. The kind of a pattern counts, not whether
it fits: a constant that is `ty::constant-pattern-type` counts, and the
payload positions of a variant pattern have the types its own declaration
gives, so `H::X(Mode::Run)` where a `G` is matched needs the values of `G`
and of `Mode`, and is `ty::mismatched-types`. The payload positions of a
`.V` pattern have the types that the variant `V` of its position's enum
gives them; when its position is no enum, or that enum has no variant
`V`, they have no type, as have the extra values of a variant pattern
with too many. A position with no type needs nothing: a constant or a
`.V` there needs no enum, and an `E::V` there needs `E` and gives its own
payload positions their declared types. Positions matched only by `_` and
`let` need no value.

- A constant that fails to evaluate is reported once, and a `match` using
  it as a pattern is not checked for exhaustiveness or dead arms, so
  nothing more is reported. A constant whose evaluation needs the function
  whose `match` uses it as a pattern is a `ty::cycle`.
- A `match` that needs the values of an enum one of whose values failed to
  evaluate or repeats another is not checked for exhaustiveness or dead
  arms either: only the enum's errors are reported, and the build stops at
  them. The function still type checks, but is not lowered to MIR, with or
  without a catch-all arm: a variant may lack an arm at some position, and
  the `match` would panic on it as if it were no variant. An evaluation
  that needs the function fails without a diagnostic of its own, as for a
  body whose checks failed. A `match` that needs no value of such an enum
  is checked as usual: with `enum T: u8 { A = 0, B = 0 }`, the second `_`
  of `match t { _ => 1, _ => 2 }` is `ty::unreachable-pattern`, and so is
  the second `H::R(_)` of `match h { H::R(_) => 1, H::R(_) => 2 }` with
  `enum H: u8 { R(T) = 0 }`.
- A `match` that needs the values of an enum is a `ty::cycle` in a
  function that runs while one of them is computed, as `f` in
  `enum E: u8 { A = f(E::B), B = 1 }` when `f` matches an `E` against
  `E::B`, even with a `_` arm, or a value holding an `E` against
  `Holder::Of(E::B)`. One that needs no value adds no such dependence:
  with `fn f(e: E) -> u8 { match e { _ => 5 } }`, `E::A` is 5. Its
  scrutinee and arms are uses like any other, so `match E::A { _ => 5 }`
  there is still a `ty::cycle`.

## `Option` and `Result` (ADR 0045, 0139)

```
enum ParseError: u8 { Empty = 0, BadDigit(u8) = 1, Overflow = 2 }

fn checked_mul10(v: u32) -> Option(u32) {
    if v > 429_496_729 { return .None; }
    .Some(v * 10)
}

fn digit(c: u8) -> Result(u32, ParseError) {
    if c < b'0' || c > b'9' {
        return .Err(.BadDigit(c));
    }
    .Ok((c - b'0') as u32)
}

match digit(c) {
    .Ok(let v: u32) => v,
    .Err(.BadDigit(let b: u8)) => bad(b),
    .Err(_) => 0,
}
```

**The types.** `Option(T)` and `Result(T, E)` are enums with payloads made
by two functions of `core` (ADR 0139), declared in `rt/core.ers` as any
function that makes a type is (see "Types made by functions"):

```
pub fn Option(comptime T: type) -> type {
    #[copy(is_copy(T))]
    enum: u8 { None = 0, Some(T) = 1 }
}

pub fn Result(comptime T: type, comptime E: type) -> type {
    #[copy(is_copy(T) && is_copy(E))]
    enum: u8 { Ok(T) = 0, Err(E) = 1 }
}
```

The type `Option(T)` is the one the instance of `core::Option` with the type
`T` makes, so two equal arguments are one type. Everything "Enums" and
"`match`" say of an enum with payloads holds for them: their layout and how
they cross calls, that they are aggregates (no `==`, `as`, fields or whole
volatile access), that they may be constants, statics, fields, array
elements, payload values, parameters and return values, that no value of
them is known at compile time, that a tag other than 0 and 1 is no variant,
and how a `match` reads them. They have **no functions yet**: `is_some`,
`unwrap_or` and the like are not in `core`, and a program writes a `match`.
A call of either keeps a form of its own, which is not that of an ordinary
generic function, and the compiler makes their types itself: the instances
are no level of a chain of instances, count for no limit of instances, and
their members need no evaluation. No diagnostic is ever found in the bodies
above, and none points into `rt/core.ers`: whatever could go wrong in their
members is an argument that was rejected where the program wrote it.

**Writing them.**

- The arguments are parsed as expressions of type `type` (ADR 0125):
  `Option(*const u8)`, `Option(Byte)` with a type alias, `Result(T, E)` with
  `comptime` parameters. In a type position each argument is a type
  position; in an expression, each is any expression of type `type`, a
  variable of a type function included (`t = Option(t);`, see "Types written
  as expressions"), where an ordinary call needs a `comptime` argument and
  names no variable.
- **Three spellings** name the same two functions of `core`, and what is
  written means the same: the plain names `Option` and `Result`, seen from
  every module; the path `core::Option(u8)`; and a `use` with another name,
  `use core::Result as R;`, then `R(u8, E)`. Each is the type
  `Result(u8, E)`, in types and in expressions, and a wrong count through
  any is `resolve::type-argument-count`, naming the function as written
  (`core::Result`, `R`). `Option` or `Result` alone in a type position is
  that error too, through each spelling.
- `Option(T)` and `Result(T, E)` are written wherever a type is: `let`,
  parameters, return types, fields, array elements, pointees
  (`*const Option(u32)`), constants, statics, payloads, layout queries,
  casts, `extern fn` signatures, `let` patterns, and as type arguments
  themselves (`Option(Option(u8))`). The type arguments are separated by
  commas, with an optional trailing comma.
- `Option` takes one type argument and `Result` two. Any other count, as
  in `Option`, `Option()`, `Option(u8, u8)` and `Result(u32)`, is
  `resolve::type-argument-count`, which says how many it takes; so are
  parentheses after any other type, which takes none: `u32(u8)`,
  `Point(u8)`, `u32()`.
- A **type argument** is any type a payload value may have (see "Enums"):
  integers, `bool`, pointers, slices, arrays, structs, enums of either kind,
  zero-sized types (`Result((), ParseError)`), and `!` (ADR 0138): an
  infallible `Result(u32, !)` is a type, an `Option(!)` too (see "Variants
  without a value"); `[T]` is not (`ty::unsized`), nor is `type`
  (`ty::type-in-memory`), a reference (`ty::reference-position`) or a
  peripheral type (`ty::peripheral-by-value`). An argument that is none of
  these is reported **at the argument**, with the code and the words it has in
  any other position, and for a type a function computes, in the instance that
  computes it, with its chain of instances; the whole type is then erroneous. A
  type argument in error, such as these or an unknown name, is reported once,
  also where nothing uses the type, and the whole type then counts as
  erroneous: its uses report nothing more because of it. One with a type
  argument that reaches a failed array length or alignment, as `Option(*const
  Broken)`, counts as erroneous too, although type errors in its uses are still
  reported (see "Failed lengths and alignments").
- **One type per set of arguments**: two `Option(T)` are the same type
  when their arguments are, compared once array lengths are computed, so
  `Option([u8; 4])` and `Option([u8; 2 + 2])` are one type, while
  `Option(u32)` and `Option(u16)` are two (`ty::mismatched-types`).
  Diagnostics write them with their arguments and computed lengths:
  `Result([u8; 4], ParseError)`.
- A type that contains itself through a type argument, as `struct Node { next:
  Option(Node) }`, is `ty::infinite-size`, labelled at the first struct or enum
  of the cycle that the **program** declares or makes, the `Option(Node)` shown
  in the path; `Option(*const Node)` is the way to write it. Having no
  declaration, an `Option(T)` or `Result(T, E)` larger than half the address
  space is `ty::too-large` at each place it is written, as an array type is,
  when every argument has a layout; one whose argument has none, too large
  itself or in a cycle, reports nothing more.
- `Option` and `Result` are names of built-in types, which no item may
  have: an item, module or `use` of the program with either name is
  `resolve::duplicate-type`, `use core::Option;` and `use core::Result;`
  included (a `use` named `Option`). The two functions declared in `core` are
  the only items that have the names.
- **Copy.** `Option(T)` is copy when `T` is, and `Result(T, E)` when `T` and
  `E` are, by the `#[copy]` conditions above, evaluated when something asks
  whether the type is copy (see "Copies and moves"). A cycle of `#[copy]`
  conditions that goes through them gives them no label and does not name
  their condition in its note, so it reads as one between the conditions of
  the program.

**Their variants.** `.None`, `.Some(v)`, `.Ok(v)` and `.Err(e)` are
named by the expected type (ADR 0044, see "Enums"), in expressions and in
patterns, and are reachable from every module. In an expression they also
have a path through the type with its arguments, `Option(u32)::None` and
`Option(u32)::Some(3)` (ADR 0140, see "Paths through type values"); in a
pattern they do not (`::` after a call is no pattern; write `.Some(let x:
u32)`). `Option::None`, without the arguments, in an expression or a
pattern, is `resolve::not-an-enum`, whose help shows both spellings,
`Option(T)::None` and `.None`. Diagnostics show these variants as `.V`,
witnesses included: `.None`, `.Err(_)`, `.Some(Mode::Run)`.

**Layout and calls.** A `u8` tag at offset 0, then the payload value as
close after it as its alignment allows, as for any enum with payloads:

| Type | Size | Alignment | Payload at |
|------|------|-----------|------------|
| `Option(u8)` | 2 | 1 | 1 |
| `Option(u32)`, `Option(*mut T)` | 8 | 4 | 4 |
| `Option(())` | 1 | 1 | 1, of size 0 |
| `Option([u32; 0])` | 4 | 4 | 4, of size 0 |
| `Option(u64)` | 16 | 8 | 8 |
| `Result(u32, ParseError)`, `ParseError` on `u8` without payloads | 8 | 4 | `Ok` 4, `Err` 1 |

There are no niches: address 0 is valid (ADR 0019), so `Option(*mut T)`
takes 8 bytes. Their C twins are unions of structs that each start with
the tag, which `tests/c_layout.rs` checks against clang:

```c
union OptionU32 {
    uint8_t tag;                                  /* 0: None */
    struct { uint8_t tag; uint32_t value; } some; /* 1: Some */
};
```

They cross calls as aggregates (see "Aggregates by value"): `Option(u8)`
in one register, `Option(u32)` and `Result(u32, ParseError)` in a
register pair, `Option(u64)` in memory.

`--emit=typeck` and `--emit=mir` list each `Option(T)` and `Result(T, E)`
the program uses as an enum, after the declared enums, sorted by their
displayed name, with no `core::` and with nothing of the two functions or
their instances, as for the rest of `core` (see "`core`").

Their layout, calling convention and C twins are those they had when
the compiler built them in (ADR 0045), and no program changed with ADR 0139.
Functions on them, such as `is_some` or `unwrap_or`, wait for a later step;
`Option(T)::f(..)` is the path that will call one (see "Paths through type
values").

## The `?` operator (ADR 0046)

```
fn shift_in(acc: u32, d: u32) -> Option(u32) {
    checked_add(checked_mul10(acc)?, d)
}

fn two_digits(a: u8, b: u8) -> Result(u32, ParseError) {
    .Ok(digit(a)? * 10 + digit(b)?)
}
```

- **Syntax.** `e?` is a postfix operator, binding as tightly as calls,
  indexing and field access: `f()?.x` is `(f()?).x`, `-f()?` is
  `-(f()?)`, `*p?` is `*(p?)`, and `f()??` applies it twice. A statement
  that starts with a block-like expression ends with it, so
  `match r { ... }?` at the start of a statement is
  `parser::unexpected-token`; write `(match r { ... })?`. A type ends at
  its last token, so `x as T?` is `parser::unexpected-token` too.
- **Types.** The operand is typed on its own, with no expected type, and
  must be an `Option(T)` or a `Result(T, E)`, that is, a type made by
  `core::Option` or by `core::Result` (ADR 0139), whose variants it finds by
  name, `Some` and `None`, `Ok` and `Err`: anything else, a declared enum
  with payloads or an enum a function of the program makes, with the same
  variants included, is `ty::try-operand`, and a `.V` operand is
  `ty::untyped-variant`. `e?` has type `T`.
- The enclosing function must return an `Option(U)` for an `Option` operand,
  and a `Result(U, E)` with **the same `E`** for a `Result` operand, `U` being
  any type: the return type must be made by the same function as the operand's
  (a function that returns an enum of the program with the variants of `Result`
  gets `ty::try-return`). `E` may be `!`. Same means identical: none of the
  implicit conversions of "Typing" applies, so a `Result(T, *mut u8)` operand
  in a function returning `Result(U, *const u8)` is an error. Otherwise,
  including in a function returning `()`, `!` or a declared type, it is
  `ty::try-return`, which shows the operand's type and the return type; for
  another `E` it says that errors are never converted (ADR 0008): a function
  that mixes error types converts them itself, with a `match`.
- An operand of type `!`, as `(loop {})?`, gives `e?` the type `!`, and an
  erroneous operand the erroneous type; neither reports anything, and the
  return type is not checked. An erroneous return type, or one whose type
  arguments are in error, reports nothing more either.
- **Meaning.** `e?` runs `e` once, where it is written, then reads its
  tag. On `Some` or `Ok`, its value is the payload. On `None`,
  the function returns `.None`; on `Err`, it returns `.Err(x)`, `x` being
  the payload. The payload is copied when its type is copy; when it is not,
  the operand is moved, and cannot be used whole afterwards (see "Copies and
  moves"). On a tag that is no variant, it calls the panic
  function, as a `match` without a catch-all arm does; at compile time,
  that is an `eval::panic` whose cause is "enum value is no variant". So
  `e?` behaves as

  ```
  match e {
      .Ok(let v: T) => v,
      .Err(let x: E) => return .Err(x),
  }
  ```

  with `.Some` and `.None` for an option. Since the function returns
  there, in `f(a()?, b())`, when `a()` fails, `b()` does not run.
- **Variants without a value (ADR 0138).** Neither the success nor the
  failure is taken when its variant has no value (see "Enums"). On
  `Result(T, !)`, `e?` gives the value of `Ok`, and any other tag calls the
  panic function: a driver generic over its error type, called with `E = !`,
  passes errors on with `?` and has none to pass. On `Result(!, E)` and
  `Option(!)`, `e?` has type `!`: it returns the failure, or calls the panic
  function, and the code after it is not built into MIR (see "`match`"), so
  `serve()?;` as the last statement of a function is a server that only an
  error ends. The rule of types does not change: the function returns the same
  kind, with the same `E`, `!` included, so `?` on a `Result(T, !)` in a
  function returning `Result(U, u8)` is `ty::try-return`.
- **At compile time.** `?` returns from the enclosing function, so it
  cannot appear where `return` cannot (see "Compile-time execution"): in a
  `comptime` expression or block, the initializer of a constant or a
  static, a variant's value, or a value required at compile time (an
  array length, a repeat count, the argument of `#[align(N)]`), it is
  `resolve::return-in-comptime`. A function using `?` may be called at
  compile time like any other.
- **Code.** A switch on the operand's tag with two cases, or one for the
  variant that has a value, whose default calls the panic function; as for a
  `match`, nothing tells LLVM that the tag holds a variant.

## Copies and moves (ADR 0094, 0096 to 0099)

```
struct Disabled { pin: u32 }
struct Output { pin: u32 }

#[copy]
struct Point { x: i32, y: i32 }

fn into_output(p: Disabled) -> Output {
    Output { pin: p.pin }
}

fn f(d: Disabled, p: Point) {
    let o: Output = into_output(d);     // `d` is moved
    let q: Point = p;                   // `p` is copied
    let r: Point = p;                   // fine: `p` is still there
    let e: Output = into_output(d);     // error: analysis::use-after-move
}
```

Every type with values is **copy** or **non-copy**. Using a value of a copy
type copies it, as always (ADR 0021). Reading a whole value of a non-copy
type **moves** it: the place it came from cannot be used again until it is
assigned a new value, and the compiler rejects the program when it is. A
non-copy value is used at most once, which is how a value that stands for a
resource (a pin in one state, a handle) is consumed by the function that
changes its state. Moving and copying are the same machine operation: a move
writes nothing to the place it leaves, and nothing runs when a value is moved
from, goes out of scope or is overwritten. A value that goes out of scope
moved, partly moved or not is valid.

### Which types are copy (ADR 0096)

Copy are: integers, `bool` and `()`; `type` (a type is a value with nothing
to own, ADR 0125); enums without payloads; bit-field
structs; raw pointers, slice pointers included; shared references `&T`,
whatever `T` is, a reference to a slice `&[T]` included; an array whose
element type is copy; `!`, which has no value to duplicate (ADR 0138);
`Option(T)` with `T` copy; `Result(T, E)` with `T` and `E` copy (both by the
`#[copy(is_copy(T))]`
and `#[copy(is_copy(T) && is_copy(E))]` of their declarations in `core`, ADR
0139, so `Result(u32, !)` is copy as `Result(u32, u8)` is); and a struct or an
enum with payloads declared `#[copy]`, or `#[copy(e)]` with `e` true. Every
other type with values is non-copy: a struct or an enum with payloads without
the attribute or with a false condition, the arrays, `Option` and `Result` that
contain one, and the mutable references `&mut T` and `&mut [T]`. `!` is not
linear. `[T]` and peripheral types have no values and no kind.

Whether a struct or an enum is copy is what it declares. A type is never
copy because its fields are: a handle made of integers is non-copy until its
author says otherwise.

- `#[copy]` goes before a struct that is not a bit-field struct, or an enum
  with payloads, with `#[packed]` and `#[align(N)]` if they are there. It
  changes neither the layout nor the calling convention. It is given once
  (`resolve::duplicate-attribute`). On a bit-field struct, an enum without
  payloads, which are copy already, or any other item it is
  `resolve::misplaced-attribute`.
- `#[copy]` is `#[copy(true)]`; `#[copy(e)]` takes a condition `e` of type
  `bool`, required at compile time (a literal, a constant, a call of a function,
  `is_copy(T)`). A struct or an enum
  is copy when its condition is true, and `#[copy(false)]` is valid and the same
  as no attribute. A condition that is not a `bool` is `ty::mismatched-types`,
  and one whose evaluation fails reports its own error. The condition of a type
  made by a function may also name the `comptime` parameters of that function
  and `Self` (see "Types made by functions"). `#[copy(e)]` with `#[linear]` is
  `resolve::conflicting-attributes` whatever `e` is. Whether a type is copy
  reads its condition and nothing else; the condition of a declared type is
  evaluated when the type is checked, or earlier if something needs it, and
  every condition is evaluated and its errors reported whether or not the type
  is used.
- A condition that is an error, or that needs whether its own type is copy
  (`#[copy(is_copy(Self))]`, or two types whose conditions ask each other), is
  a failed value of the type (see "Failed lengths and alignments"): its uses
  report nothing more, and the code that uses it is not built. A cycle of
  conditions is `ty::cycle`, reported once, at the condition written first.
- Every field of a struct and every payload value of an enum whose condition
  is true must be of a copy type: one that is not is `ty::copy-field-not-copy`,
  at the attribute, once per field or payload value, labelling it and naming
  its type. The help suggests `#[copy]` on the struct or enum that makes the
  type non-copy, found inside arrays, `Option` and `Result` arguments, and
  says that the condition is false for a type that has `#[copy]` with a false
  condition. The declaration decides: a field whose type is reported is not
  reported again where it is used as a field of another `#[copy]` type. The
  check is not made for a condition that is false: `#[copy(is_copy(T))]` on a
  type made with a `T` that is not copy makes that instance non-copy, and
  is no error.
- `is_copy(t)` is a built-in function: `t` is an expression of type `type`, and
  the result a `bool`, true when the type is copy, by the list above. It is
  true for `!`, which has no value to duplicate (ADR 0138), and false for
  peripheral types and for `[T]`, which have no kind and no value. The value
  of a struct or an enum is its condition. Its argument is a value of type
  `type`, so a call is a compile-time expression: in a body
  compiled for the target it is written in a place required at compile time
  (`comptime is_copy(T)`, a constant, an array length), otherwise it is
  `ty::type-at-run-time`; `is_copy(5)` is `ty::mismatched-types`. `is_copy` is a
  reserved name, like `len` (`resolve::reserved-name`). It may be called in a
  `#[copy(..)]` condition, a constant, a `comptime` expression, an argument of
  a `comptime` parameter, a requirement and the body of a type function or a
  compile-time function. It is one of the queries on types (see "Queries on
  types"), and the one whose answer is more than what the type is.

### What moves

A **use** of a place reads it, takes its address or names a part of it. A use
that reads a whole value of a non-copy type moves it:

- the initializer of a `let` and the right side of an assignment;
- an argument of a call;
- a returned value, a `break` value, the value of a block, an `if` or a
  `match` arm;
- a field of a struct literal, an element of an array literal and a payload
  value of a variant;
- the operand of `?` (its payload is then a value like any other).

A use of a copy type copies. A **discarded place** computes a place and
neither moves nor uses it: the expression of an expression statement when it
is a place of a non-copy type, or a block (`{ ... }` or `critical { ... }`)
whose tail is a discarded place, recursively. So `a;`, `a.f;`, `{ a };`,
`{ { a } };` and `critical { a };` do not move `a`, and are valid after `a`
was moved. An index in the place is evaluated and checked, and the place is
typed as for any use (a discarded `*p` of a volatile aggregate is still
`ty::volatile-aggregate`). A statement is therefore no way to consume a
value. Any other discarded expression computes its value: a call, a literal
and also an `if` or a `match`, which choose a value and so move what their
arms give (`if c { a } else { b };` moves `a` or `b`). A place of a copy type
is read as before, so a volatile read written as a statement
(`UART0.lsr;`, see "Volatile accesses") still happens.

### Places a value is moved out of (ADR 0097)

A non-copy value may be moved out of a place whose path from its root goes
only through fields, and whose root is a local, a parameter or a temporary:

- `a`, `a.f`, `a.f.g` with `a` a local or a parameter. Moving `a.f` moves
  that field only, and `a` is then **partly moved**.
- A payload value bound by a pattern of `match` (see below), at any depth of
  payloads and fields: out of that part of the scrutinee.
- A field of a temporary, as `make().h`.

It may not be moved out of:

- an element of an array, by `a[i]` whatever `i` is, also when the array is a
  temporary's (`make().items[i]`);
- a place through a pointer or a reference: `*p`, `p[i]`, `(*p).f`, `(*s)[i]`,
  `*r`, `(*r).f`, and so `r.f` and `r[i]`;
- a static, or a part of one.

Reading such a place whole when its type is non-copy is
`ty::move-out-of-place`, at the use, whose message says which of the three
the place is, and whose help suggests `#[copy]` when the type is a struct or
an enum with payloads whose fields are all copy. Copy parts of those places
are read as usual (`DRIVER.count`, `p[i].n`, `make().items[1].n`), and so is
a place that is only named: a discarded place or a `match` scrutinee. An
array of a non-copy type is moved whole only. A pointer or a reference to a
non-copy type is valid, and a non-copy value is written through it (`*p = v`
moves `v`, and so does `*r = v` with `r: &mut T`); the whole value is not read
back through it. A `static mut` of a non-copy type may be assigned whole, have
its copy fields read and its address taken with `&raw`.

### `match` and moves

A `match` on a place reads the tags and the values its patterns test, which
are copy, and moves only what its bindings of non-copy types bind. So
`match state { .Idle => ..., .Busy(let n: u32) => ... }` leaves `state`
usable, and `match msg { .Data(let h: Handle) => ... }` moves the payload
value `h` out of `msg` in that arm only, leaving `msg` partly moved. A `let`
arm binds the whole scrutinee and moves it whole. A scrutinee that is not a
place is a temporary, as always.

- A binding of a non-copy type moves from a scrutinee that is a static, an
  array element or a place through a pointer as a read of it would:
  `ty::move-out-of-place`, labelled at the binding and at the scrutinee.
  A `match` on such a place that binds only copy values is valid.
- A binding moves its value once the whole alternative it belongs to has
  matched, so an alternative that binds a value and then fails a later test
  moves nothing.
- For that, a binding of a non-copy type inside an or-pattern that is nested
  in a payload, as `b` in `.Pair(.A(let b: Buf) | .B(let b: Buf), 0)`, is
  `ty::non-copy-binding-in-or-pattern`, at the binding: the positions after
  such an or-pattern are tested once for all its alternatives, so at the end
  of the alternative the place to move from is not known. The alternatives
  of an arm (`.A(let b: Buf) | .B(let b: Buf) => ...`) are not nested and may
  bind non-copy values; so may a binding next to a nested or-pattern, and
  bindings of copy types anywhere.

### Uses after a move (ADR 0097, 0099)

At each point, a part of a place is **moved** if a path from the start of the
function reaches the point through a move of that part, or of a place
containing it, and through no assignment to it since. Then:

- Reading, moving, borrowing (`&`, `&mut`) or taking the address (`&raw
  const`, `&raw mut`) of a place is an error when the place, a place
  containing it, or a part of it is moved. Reading a copy field that was not moved out of a partly moved struct
  is valid, and so is a `match` that reads the tag of an enum whose payload
  value was moved, the tag being untouched.
- Assigning a whole place (`a = v;`, `a.f = v;`) gives it a value again, with
  every part of it: after `a.f` is moved, `a.f = v;` makes `a` whole again,
  and `a = f(a)` moves `a` into the call and gives it the result. An
  assignment to a part of a place that was moved whole is an error: after
  `a` is moved, `a.f = v;` does not rebuild it.
- A move in a loop reaches the next iteration through the loop's back edge,
  so a value moved in a loop and not assigned again in it is an error at its
  use in the next iteration, including its own move.
- The same holds on the paths of `if`, `match`, `while`, `loop`, `for` and `?`: a
  value moved on one path is moved after the paths join.

Each fault is `analysis::use-after-move`, at the use. The message is `use of
moved value`, `use of partly moved value` (a part of the used place was
moved) or `assignment to a part of the moved value`, with the place. The use
is labelled, and so is each move that reaches it, in the order of the
source: "moved here", or "moved here, in an earlier iteration of the loop"
for a move that comes after the use in the source. The help suggests
`#[copy]` as for `ty::move-out-of-place`, or says that a moved place is valid
again once assigned.

One fault is one error. Once a use is reported, the moves that reached it are
dropped on the paths through it, so a later use that does not move, such as
two more reads of `a.n` after `consume(a)`, is not reported again. A use that
is itself a move makes its own move: after `consume(a)`, each further
`consume(a)` is an error, since it moves a value that its predecessor moved.
A use reached by two moves, one on each branch of an `if`, is one error with
two labels.

**What the analysis follows.** Only named variables and parameters: a local
the source names. A value in a temporary the compiler makes (the result of a
call, a literal or variant being built, the elements of `[.None; N]`) is not
named by any text and is never reported. Statics and places through pointers
are never moved from, so what they hold is always valid.

**When it runs.** On the MIR of each body, once it is built and before
anything evaluates it: functions, the initializers of constants and statics,
`comptime` expressions and blocks, and `core`. A body that fails is not
evaluated: a `const` whose initializer calls a `comptime` function with a use
after a move reports `analysis::use-after-move` and nothing from the
evaluation, and a `comptime` expression used twice reports its errors once.
`--emit=typeck` analyses only the bodies that compile-time evaluation reaches,
since type checking evaluates constants and so makes `query` build them;
`--emit=mir` and the stages after it analyse every body. A body that already
failed to lower to MIR, to type check or to pass the checks of "Checks on
values known at compile time" is not analysed, and reports only its own
errors.

### Constants, `comptime` and `[v; N]` (ADR 0096)

- A `const` of a non-copy type is `ty::non-copy-constant`, at its type: using
  a constant copies its value into each use, which would forge the value
  that the type stands for. So is a `comptime` expression of a non-copy
  type, at the expression. A `comptime` function may build, move and return
  non-copy values while it runs; only a value that leaves compile-time
  evaluation as a constant must be copy: a `const` of a copy type may be
  computed by a function that builds a handle on the way.
- The initializer of a `static` is not one: `static S: Driver = ...;` with
  `Driver` non-copy is valid, a `static mut` of one may be assigned, and its
  copy fields read, as above.
- `[v; N]` with `v` of a non-copy type is `ty::non-copy-repeat`, at `v`,
  whatever `N` is (it is computed at compile time and may be 0 or 1). The
  one exception is a `v` that is a variant written without payload values,
  as `.None` or `State::Free` (a block or parentheses around it do not
  count): it holds no non-copy value, so repeating it forges nothing, and
  `static mut SLOTS: [Option(Handle); 32] = [.None; 32];` is valid, where
  `[.Some(h); 32]` is not. The helps suggest `#[copy]`, and listing each
  element in an array literal.

### In MIR (ADR 0098)

`--emit=mir` prints `move _3` where a whole value of a non-copy type is read
from a local or a part of one, and `copy _3` for a copy type. Evaluation and
code generation read the two alike. A `match` on a place of a non-copy type
is tested in the place itself, with no copy of the scrutinee, and a binding
of a non-copy type is moved at the end of its alternative, before the jump to
its arm. The elements of `[v; N]` of a non-copy enum are filled by writing
the tag of the variant into each, with no value moved.

## Linear values (ADR 0101 to 0103)

```
mod dma {
    #[linear]
    pub struct Transfer { channel: u32 }        // private field

    pub fn start(channel: u32) -> Transfer {
        Transfer { channel: channel }
    }

    pub fn wait(t: Transfer) -> u32 {
        let channel: u32 = t.channel;
        end(t);                                 // only here, where `channel` is visible
        channel
    }
}

fn run() -> u32 {
    let a: dma::Transfer = dma::start(1);
    let b: dma::Transfer = dma::start(2);
    dma::wait(b) + dma::wait(a)                 // both consumed: fine
}

fn forgets() {
    let a: dma::Transfer = dma::start(1);       // error: analysis::linear-not-consumed
}
```

A **linear** type is a non-copy type whose values must be consumed: a linear
value is moved before every point where the function holding it returns, and
is never overwritten. It is how a handle that must be given back (a transfer
to wait for, a token to return) is kept from being forgotten. A linear type is
never copy, so every rule of moves applies to it.

### `#[linear]` and which types are linear (ADR 0101)

- `#[linear]` goes before a struct that is not a bit-field struct, with
  `#[packed]` and `#[align(N)]` if they are there. It changes neither the
  layout nor the calling convention. It takes no argument
  (`resolve::attribute-argument`) and is given once
  (`resolve::duplicate-attribute`). With `#[copy]` or `#[copy(e)]` on the same
  struct it is `resolve::conflicting-attributes`. On a bit-field struct, an enum with or
  without payloads, or any other item it is `resolve::misplaced-attribute`.
- A type is linear when it is a struct declared `#[linear]`, or holds a linear
  type: a struct with a field of one, an enum with a payload value of one,
  `Option(T)` with `T` linear, `Result(T, E)` with `T` or `E` linear, and an
  array or a slice whose element type is linear. It is computed from the
  parts, not declared: an enum is never marked, since any module that sees it
  builds its values and takes them apart with `match`, so a mark would bind
  nobody. A raw pointer to a linear type is copy and not linear.
- A `#[copy]` struct or enum with a field or payload value of a linear type is
  `ty::copy-field-not-copy`, as for any non-copy field. The helps of the
  errors of moves do not suggest `#[copy]` for a linear type.
- The mark says that a value must be consumed, not who may build or end one:
  that is visibility's. A struct literal is allowed only where every field is
  visible (ADR 0050), and so is `end`. A `#[linear]` struct with a private
  field, even of type `()`, is built and ended by its module only; one with
  only `pub` fields, or with none, by any module that sees it.

### Where a linear value may not be held (ADR 0101)

No element of an array, no place through a pointer or a reference and no
static is ever moved out of (see "Places a value is moved out of"), so a
linear value put there could never be consumed. These are rejected by type checking:

- **A static** whose type is linear, `extern static` included, is
  `ty::linear-static`, at its type. A static of a pointer to a linear type is
  valid.
- **An array or a slice type whose element type is linear** is
  `ty::linear-array`, once per type, at the first place that has it: where the
  type is written (a field, a payload value, a parameter, a return type, a
  `let`, a static, a type argument, the pointee of a pointer such as
  `*const [Transfer; 4]` or `*const [Transfer]`, a cast, a layout query), or
  an expression whose type reaches it while the types of its operands do not
  and no type was written for it: an array literal, a repeat expression such
  as `[.None; 4]` of `Option(Transfer)`, `slice(p, n)` with `p: *const
  Transfer`. A nested array (`[[Transfer; 2]; 2]`) is reported once, at the
  inner one. An array of linear elements that comes as a type value,
  `[Transfer; 2]` written as an argument, is reported where something needs a
  layout of it (`size_of(T)` with `T = [Transfer; 2]`), once per type like the
  others; as a value only, it is not.
  A body whose types include such an array is not built into MIR:
  the error is the one at the written type. A type written in a branch of an
  `if comptime` counts only where the branch is taken (see "`if comptime`"),
  when the body that holds it is checked. So where one of two places is in
  such a branch, which is first does not follow the order of checking: a
  place written outside every generic function and the members of every made
  type, in a branch or not, comes before one written inside either, and both
  before an expression that makes the type. Within each of the first two
  kinds, those of the structs come first, then those of the functions, each
  with its signature and body, then those of the constants, statics,
  `comptime` blocks and enums, each of these in the order of the source.
- **A write through a pointer or a reference of a value of a linear type**
  (`*p = t`, `p[i] = t`, `(*p).f = t`, `*p = .Some(t)`, `*r = t`) is
  `ty::linear-through-pointer`, at the assignment. Taking the address of a
  place that holds a linear value with `&raw` is valid, and so is reading or writing its copy fields through
  the pointer: raw pointers are unchecked.

`extern fn` and `#[export]` functions may take and return linear types. C is
outside every check (ADR 0026): a value passed to an `extern fn` counts as
consumed, and one it returns, or one that C passes to an `#[export]` function,
is a new value the function must consume.

### What gives a value, and what consumes it (ADR 0102)

The **linear parts** of a value are the values of `#[linear]` structs in it:
the value itself if its type is one, and those that its fields and payload
values hold at any depth. A part is **held** by a place from when a value is
written into it until it is consumed; at a point it is held if some path from
the start of the function reaches the point holding it.

A value comes into a function as a parameter, as the result of a call, or as
a struct literal of a `#[linear]` type, with fields or none (`Tok {}`).
Wherever it is moved (a `let`, an assignment, a binding, an argument), the
place it is moved into holds it. A value that is moved nowhere stays held
where it was made: `make();` and `Tok {};` leave a temporary holding it, and
the analysis follows temporaries, which the analysis of moves does not. A
literal gives a value only once all its fields are written, so
`Transfer { a: f()?, b: g()? }` owes nothing at its `?`.

A linear part is **consumed** when it, or a place that contains it, is:

- **moved**: passed as an argument, returned, assigned or bound to another
  place, given to a literal, a `break`, the value of a block or an arm, or the
  operand of `?`. What it is moved into holds it now;
- **ended** by `end`;
- shown not to be there by a test of a tag: in the arm `.None` of a `match`
  on an `Option(Transfer)`, the payload of `.Some` holds nothing, so nothing
  is owed. Every test of the tag counts, the arms of a `match` and the tests
  of `?`.

A discarded place (`t;`), reading a copy field (`t.channel`), `&raw` of the
place and a borrow of it, `&t` or `&mut t`, consume nothing. `.Some(_)` and a
`_` arm that covers `.Some` leave the payload held. A value that is known to be `.None` is precise when
it is written as `.None` in the function and reaches its variable by moves;
the result of a call or a parameter is known only after a test of its tag.
The refinement is done by the tests of the tag of the place itself, as
`match` and `?` build them (see "In MIR"), and uses the value of each variant
(ADR 0104).

### Returns, paths that do not return, and overwrites

- **Returns.** At every `return`, at the end of the body and at every `?` that
  returns, no linear part may be held by a variable, a parameter or a
  temporary. The value being returned is moved to the caller, so it is not
  held. One that is still held is `analysis::linear-not-consumed`. A linear
  value that reaches the statement that made it again through a loop without
  being consumed (`start(1);` or `let t: Transfer = start(1);` in a loop) is
  this error too.
- **Paths that do not return owe nothing**: a call to a function returning
  `!`, a check that panics, an `asm` with `noreturn`, a loop with no exit.
  So the entry function and the handlers that return `!` are checked for
  overwrites only, and a program keeps its handles in functions that return,
  which it calls from them.
- **Overwrites.** Writing a place while a linear part of it, or the place
  itself, is held is `analysis::linear-overwritten`, at the write: `t =
  start(2);` over an unconsumed `t`, `s.h = v` over a held field. Writing a
  copy field of a held `#[linear]` struct is no overwrite. A value written
  over a place that holds one of the same origin, as when it comes round a
  loop, is reported as not consumed.
- A use of a value after it was moved or ended is `analysis::use-after-move`.
  The analysis of linearity runs on a body only when the analysis of moves
  accepted it, so a use after a move is not reported again as a value never
  consumed.

One value is one error, whatever the number of returns and writes it reaches,
at the point where it came in (the call, the literal, or the function for a
parameter). The message names the place that holds it (`t`, `s.h`, `o` (in
`.Some`), and "this value" for a temporary) and its type; there is a label at
each return it reaches and where it was moved to the place that holds it. A
call that gives several parts at once (a struct of two transfers) is one
error naming the parts still held. The helps say how to consume the value.
Like the analysis of moves, it runs on the MIR of each body, `comptime`
bodies and the initializers of constants included, before anything evaluates
it, so a `const` whose initializer calls a `comptime` function that forgets a
value reports `analysis::linear-not-consumed` and nothing from the evaluation.

### `end` (ADR 0102)

`end(e)` ends the value of a `#[linear]` struct: it is the way a module that
may build one takes it out of the program. It is a built-in like `len`: a call
by that name is always it, no item (a function, a static, a module, a `use`)
may be named `end` (`resolve::reserved-name`), while locals, parameters,
fields and functions of a type may: `end(x)` is the built-in and `t.end()` or
`Transfer::end(t)` the function of the type. A method taking `self` is how a
module consumes a linear value it was handed: `fn wait(self) { ...; end(self); }`. It is an expression of type `()` and does nothing at run time.

- `e` must be of a `#[linear]` struct, else `ty::end-type`: not an integer, a
  pointer, a struct that is not marked, nor an `Option`, a `Result`, an enum
  or a struct that merely holds a linear value, whose value is taken out with
  `match` or by moving the field first.
- Every field of that struct must be visible where `end` is written, by the
  rule of struct literals, else `ty::end-private-field`, labelling the first
  field that is not. Whoever may build a value may end it. A struct with no
  field is ended anywhere.
- `e` is moved: it must be a place a value may be moved out of, or a
  temporary (`end(start(1))`), else `ty::move-out-of-place`. A call with a
  number of arguments other than one is `ty::wrong-arg-count`.
- `end` consumes the value whole. Its linear fields must be consumed before,
  by moving them out (`let inner: Token = t.inner;` and then passing `inner`
  on): one still held when `end` runs is `analysis::linear-not-consumed`, at
  `end`. Its fields that are only affine are let go. So `e` may be partly
  moved, which is how a struct with linear fields is ended; this is the one
  use of a partly moved place that is no `analysis::use-after-move`. A use of
  `e` after `end` is one, labelled at the `end`.

### In MIR (ADR 0103, 0104)

`--emit=mir` prints `new _3;` where a struct literal of a `#[linear]` type is
complete, after the write of its last field and before the value is moved (for
a literal with no fields, where the literal is), and `end _3;` for `end(e)`,
after `e` is written to a temporary when it is not a local. Neither generates
code nor is evaluated at compile time; they are what the analysis follows: a
literal with no fields writes nothing else, and leaves no other trace.

The validator (ADR 0095) has the rules L1 to L4 and E1: `new` and `end` name a
local, followed by fields and payloads, of a `#[linear]` struct (L1); no struct
is both `#[copy]` and `#[linear]` (L2); no local or static has a type that
reaches an array or slice of a linear type, and no static a linear type (L3);
nothing of a linear type is written through a pointer (L4); and each case of a
`switch` on the tag of an enum with payloads is the value of exactly one of its
variants (E1). They judge the compiler, as every rule of the validator does:
type checking rejects the programs that would break them.

## References (ADR 0105 to 0112)

```
struct Ring {
    buf: [u8; 8],
    head: usize,
    count: usize,
}

fn push(r: &mut Ring, b: u8) -> bool {
    if r.count == 8 {
        return false;
    }
    let at: usize = (r.head + r.count) % 8;
    r.buf[at] = b;
    r.count += 1;
    true
}

fn peek(r: &Ring) -> u8 {
    r.buf[r.head]
}

fn count(r: &Ring) -> usize {
    (*r).count                              // the same as `r.count`
}

fn demo() -> usize {
    let mut ring: Ring = Ring { buf: [0; 8], head: 0, count: 0 };
    let ok: bool = push(&mut ring, 7);      // `ring` is lent to `push` for the call
    let shared: &Ring = &ring;
    count(shared) + count(shared)           // `&Ring` is copy
}
```

A **reference** is an address the compiler checks. `&T` is a **shared**
reference to a `T`, which reads it; `&mut T` is a **mutable** reference, which
reads and writes it. Both are passed and stored as a thin pointer, 4 bytes
with an alignment of 4, so a reference costs what a raw pointer costs; a
reference to a slice, `&[T]` or `&mut [T]`, is a slice, 8 bytes (see "Slices
behind references"). What
the compiler adds is a check that, while a reference is used, the place it
refers to is used only in ways that cannot disagree with it (see "The borrow
check"). References are **second-class** (ADR 0094, 0118): they are held by a
parameter or a `let` and lent to calls, and a function may return one tied to
its one reference parameter (see "Returning a reference"); they are never
stored in a field, an element, a payload, a `const` or a `static`, or held in
a variable that changes, so none outlives the borrow it was made from and no
lifetime is ever written. A reference may refer to a
`static mut`, to a peripheral or a cluster, and to a volatile place, in which
case it is itself volatile (see "References to a `static mut`", "References to
peripherals and clusters" and "Volatile references").

### Types and expressions (ADR 0105)

- `&T` and `&mut T` are types, and so are `&volatile T` and `&mut volatile T`
  (see "Volatile references"). `&e` and `&mut e` make a reference to the place
  `e`; they are prefix operators at the precedence of `*` and `&raw`, so
  `&a.b` borrows the field and `&x as *const u32` casts the reference. `&raw`
  followed by `const` or `mut` is still a raw address (see "Addresses:
  `&raw`"); `&raw` followed by anything else borrows a place whose path
  starts with a variable named `raw`. `&&T` and `&&e` are read as two `&`, and
  rejected below, not as a syntax error.
- `*r` is the place `r` refers to, as `*p` is for a pointer: it is read, it is
  written when `r` is a `&mut`, it is borrowed again, and it is given to
  `&raw`. Writing through a `&` is `ty::write-through-const`.
- **Fields and elements through a reference** (ADR 0114). A field `r.f`, an
  index `r[i]` and a range `r[a..b]` with `r` of a reference type, `&T`, `&mut
  T` or a volatile one, are those of what it refers to, `(*r).f`, `(*r)[i]`
  and `(*r)[a..b]`: the place is the one `(*r)` gives, with its mutability
  (`r.f = 1` needs a `&mut`; through a `&` it is `ty::write-through-const`),
  its volatility, its checks and its borrows (`&mut r.buf[0..4]` borrows
  `(*r).buf`). One level only, since a reference never refers to a reference.
  `(*r).f` and `(*r)[i]` stay valid and mean the same, and a program may mix
  both. The base may be any expression of a reference type, `(if c { &a } else
  { &b }).count`. What is reached must have the field or admit the index: `r.f`
  with `r: &u32` is `ty::no-fields` and `r[i]` is `ty::cannot-index`, naming
  `u32` and saying it is reached through the reference. A **raw pointer** is
  not followed: `p.f` is `ty::no-fields`, with the help `(*p).f`, `p[i]` steps
  over whole pointees (see "Pointers"), and `s[i]` on a raw slice is
  `ty::slice-pointer-index`; the dereference of a pointer stays written, as it
  is the one access the compiler does not check, and it needs an `unsafe` block
  (see "`unsafe`"). With `p: *const [u8; 4]` the
  place `p[1]` is the next array after `*p`, while with `r: &[u8; 4]`, `r[1]`
  is an element of `*r`. `*e` on a value that is neither a pointer nor a
  reference is `ty::deref-non-pointer`. `(*r)[i]` with `r: &[T; N]` is
  checked as an array index is (see "Structs and arrays").
- The referent is a sized type with values, or `[T]`, a slice (see "Slices
  behind references"). `&!` is `ty::never-in-memory`, labeled "as the referent
  of a reference"; `&Timer`, with `Timer` a peripheral type, is allowed (ADR
  0110), as `*mut Timer` is. `[T]` follows the rules of the slice behind a
  pointer for its element: `&[&u8]` is `ty::reference-position`, `&[Timer]` is
  `ty::peripheral-by-value` and `&[!]` is `ty::never-in-memory`.
- A literal under `&` takes the referent of the expected type
  (`let c: &u32 = &5;`, `let c: &[u8; 0] = &[];`); a value of type `!` under
  `&` or `&mut` is `ty::never-in-memory`.

### What may be borrowed (ADR 0105)

```
struct Pair { a: u32, b: u32 }
static LIMIT: u32 = 8;
const TABLE: [u32; 3] = [1, 2, 3];
fn make() -> Pair { Pair { a: 1, b: 2 } }

fn places(p: *mut Pair, mut v: Pair, arr: [u32; 4]) {
    let a: &Pair = &v;                  // a variable, a parameter
    let b: &u32 = &v.a;                 // a field
    let c: &u32 = &arr[2];              // an element
    let d: &u32 = &LIMIT;               // a static without `mut`
    let e: &[u8; 2] = &b"ok";           // a byte string
    let f: &Pair = unsafe { &*p };      // through a raw pointer: needs `unsafe`
    let g: &mut u32 = unsafe { &mut (*p).b };
    let h: &mut u32 = &mut v.b;
}

fn values() {
    let i: &Pair = &make();             // a value that is not a place
    let j: &u32 = &make().a;            // a part of one
    let k: &u32 = &TABLE[1];            // a part of a constant
    let m: &() = &();                   // a zero-sized referent
}
```

`&place` borrows a place: a variable, a parameter, a field or an element of
one, a `static`, an `extern static`, a `static mut` or an `extern static mut`,
a peripheral, a cluster or an element of a cluster array, a byte string, or a
place through a reference or through a raw pointer (`&*p`, `&(*p).f`, `&p[i]`;
a reference made through a volatile one is volatile). A place of type `[T]`
can be borrowed too, `&*s` for a slice `s` or a sub-slice `&a[2..5]`, and
gives a reference to a slice (see "Slices behind references"). A reference
made through a raw pointer is the program's word, as `slice(p, n)` is: the
borrow check follows nothing through a raw pointer. The borrow of a place
through a raw pointer, `&*p`, `&mut (*p).b`, `&p[i]`, and the borrow of an
`extern static` or of a part of one, are unsafe operations: each is written in
an `unsafe` block (`ty::unsafe-required` otherwise, ADR 0119, see "`unsafe`").
`&raw const` and `&raw mut` of the same places need none.

- `&mut place` needs a place that can be written, by the rules of `&raw mut`:
  not a variable or parameter without `mut`, a `static`, an `extern static`
  without `mut`, a byte string, nor a place through a `&` reference or a
  `*const` pointer. Otherwise it is `ty::mut-borrow-of-immutable`, with a
  message and a help for each reason.
- **A value that is not a place** (`&f()`, `&Pair { a: 1, b: 2 }`, `&5`,
  `&CONST`) is borrowed `&` from a variable of its own: the value is written to
  a new local that nothing else uses, and borrowed. It lives as long as any
  local does, the whole call of the function, so the reference never outlives
  it. `&mut` of such a value is `ty::mut-borrow-of-immutable` ("a temporary
  value"): a write through it would reach nothing the program can read.
- **A part of a value that is not a place** (`&f().a`, `&TABLE[i]` with `TABLE`
  a `const`, `&(comptime t())[1]`) is borrowed the same way, from the new local
  that holds the whole value; the constant's data is copied there. `&mut` of
  such a part is `ty::mut-borrow-of-immutable` too.
- A **zero-sized referent** (`&()`, an empty struct, `&[u8; 0]`) is an address
  that is never read or written through, as `&raw` gives one.
- The rules of `&raw` that hold for any address hold for `&` and `&mut`, with
  the same codes: a bit field is `ty::bit-field-address`, a register, a
  register array or a cluster array `ty::register-address`, a possibly
  misaligned field of a `#[packed]` struct `ty::packed-field-address`, and a
  place of type `!` `ty::never-in-memory`.
- `&` or `&mut` of a place reached through a `volatile` pointer, a volatile raw
  slice or a volatile reference gives a volatile reference, `&volatile T` or
  `&mut volatile T` (ADR 0110); any other place gives one that is not (see
  "Volatile references"). A register has no address and is
  `ty::register-address`.
- `&` and `&mut` of a `static mut` or an `extern static mut`, or of a field, an
  element or a sub-slice of one, are allowed (ADR 0110; see "References to a
  `static mut`"). So are `&` and `&mut` of a peripheral, of a cluster and of an
  element of a cluster array (see "References to peripherals and clusters").
  The borrow check follows them, across calls too (`analysis::borrow-conflict`,
  `analysis::borrow-conflict-in-call`, ADR 0111).

### References to a `static mut` (ADR 0110, 0111)

```
static mut SAMPLES: [u32; 8] = [0; 8];
static mut FILLED: usize = 0;

fn sum(s: &[u32]) -> u32 { /* ... */ }
fn clear(s: &mut [u32]) { /* ... */ }

fn total() -> u32 {
    let mut t: u32 = 0;
    critical {
        t = sum(&SAMPLES[0..FILLED]);   // a handler fills SAMPLES
        clear(&mut SAMPLES);
        FILLED = 0;
    }
    t
}
```

`&X` and `&mut X`, with `X` a `static mut` or an `extern static mut`, are
allowed, and so are `&X.f`, `&mut X[i]` and the sub-slice `&mut X[0..n]`. The
rules that hold for any place hold for them; `&mut` of a `static` or an `extern
static` without `mut` is `ty::mut-borrow-of-immutable`. At compile time a
borrow of a `static mut` is what `&raw` of it is, and a read or write through
the reference is `eval::static-mut`, or `eval::extern-static` for an `extern
static mut`.

A borrow **names** the static at the place of the borrow, as `&raw` does, and
the check of shared statics counts it as a place (see "Shared statics"). In the
thread context, a borrow of a static that a handler also reaches must be inside
a `critical` block, or on a path of calls that passes through one
(`analysis::unprotected-static`); a borrow in an unmaskable handler of a static
another context reaches is `analysis::unmaskable-static`; a borrow in a
maskable handler needs nothing, as the other accesses there. A **use** of the
reference names nothing: `*r`, `(*r)[i]` and passing `r` on are not places of
that check, because the reference was taken where the static was protected and
cannot leave that protection. A static reached from one context only is not
shared, and its borrows are allowed anywhere.

**No reference leaves a `critical` block.** A reference is not the value of the
block (see "Where a reference may be"). A `break` whose value is a reference
is `ty::reference-position`, at the value, when its loop is outside the
innermost `critical` block around it, and so is a `return` whose value is a
reference, inside any `critical` block of its function (ADR 0118), whatever the
reference borrows:

```
fn leaves(x: u32) -> u32 {
    let a: &u32 = loop {
        critical { break &x; }          // error: ty::reference-position
    };
    critical {
        let b: &u32 = loop { break &x; };   // fine: the loop is inside
        *b + *a
    }
}

struct Ring { buf: [u8; 8], head: usize }

impl Ring {
    fn peek(&self) -> &u8 {
        critical {
            return &self.buf[self.head];    // error: ty::reference-position
        }
    }

    fn peek_outside(&self) -> &u8 {
        let at: usize = critical { self.head };
        &self.buf[at]                       // fine: the value is computed inside
    }
}
```

A `break` to a loop inside the block, one out of the block with a value that
is not a reference, and a `break` with no value (the wait of "Enabling, waiting
and testing") are unchanged, and so is a `return` whose value is not a
reference. The rule is on the type of the value, not on what it borrows: even
`return first(&self.buf)` inside the block is rejected, though its result
holds only the caller's borrow, and the program computes the value inside and
returns after the block. A `return` inside two nested blocks is one error. The
message is "a reference cannot be the value of a `return` out of a `critical`
block", and the label says the reference would outlive the critical section.
A reference cast to a raw pointer with `as` and used outside the
block is allowed: a raw pointer is the program's word, as one taken with
`&raw` is. (`?` cannot carry a reference: `Option` and `Result` hold none.)

### References to peripherals and clusters (ADR 0110, 0111)

```
peripheral Uart16550 {
    write thr: u8 at 0x0,
    read lsr: u8 at 0x5,
}
peripheral UART0: Uart16550 at 0x1000_0000;

fn putc(u: &mut Uart16550, byte: u8) {
    while u.lsr & 0x20 == 0 {}
    u.thr = byte;                           // the same as `(*u).thr = byte`
}

fn ready(u: &Uart16550) -> bool {
    u.lsr & 0x20 != 0
}

fn demo() {
    putc(&mut UART0, b'h');
    let r: bool = ready(&UART0);
}
```

`&P` and `&mut P`, with `P` a peripheral, and `&P.c`, `&mut P.c` and `&mut
P.cs[i]`, with `c` a cluster and `cs` a cluster array (see "Peripherals"), are
allowed. The reference is `&T` or `&mut T` with `T` the peripheral type, and
through it a program reaches registers as through a pointer to `T`.

- A peripheral is not `mut`, and `&mut` of one is allowed, as `&raw mut` is:
  what may be written is the registers' business.
- A register reached through the reference is accessed volatile, one load or
  store of its width (see "Volatile accesses"), with its access mode checked as
  through a pointer. Writing one through a `&T` is `ty::write-through-const`,
  and writing a `read` register through a `&mut T` is the error it is through a
  `*mut T`.
- `*u` read or written whole and a peripheral type as the type of a value are
  `ty::peripheral-by-value`, as through a pointer; `(*u)[i]` is
  `ty::cannot-index`, since `*u` is no array (`ty::peripheral-index` is for
  indexing the pointer itself, `p[i]`).
- A register, a register array, a cluster array taken whole and a bit field
  have no address: `&mut UART0.thr` and `&UART0.cs` are `ty::register-address`
  (`ty::bit-field-address`), because a reference to one would reach it without
  its access mode.
- A reference to a peripheral type is written without `volatile`:
  `&volatile Uart16550` and `&mut volatile Uart16550` are
  `ty::volatile-peripheral`.
- The borrow check follows a peripheral inside a function and across calls
  (see "The borrow check"): `putc(&mut UART0, &mut UART0)` and a `&mut` of a
  cluster in use while a register of the same peripheral is written are errors.
  Which context reaches a peripheral is the business of the check of shared
  statics, which counts a borrow of a peripheral, or of a cluster of one, as a
  place that names it, where the borrow is taken (see "Shared statics"); a use
  of the reference names nothing. The reference is the handle to a peripheral
  inside its context (ADR 0115).
- At compile time a borrow of a peripheral is what `&raw` of it is, and a
  register access through it is `eval::volatile-access`.

### Volatile references (ADR 0110, 0112)

```
struct Desc { addr: u32, len: u32 }
struct Ring { head: u32, desc: [Desc; 4] }

fn head(r: &volatile Ring) -> u32 {
    (*r).head                           // one volatile load
}

fn next(d: &mut volatile Desc) {
    (*d).len += 1;                      // one volatile load and one store
}

fn pass(p: *mut volatile Ring) -> u32 {
    unsafe {
        next(&mut (*p).desc[1]);        // a `&mut volatile Desc`
        head(&*p)
    }
}
```

A reference may be **volatile**, as a pointer may (ADR 0013, 0023):
`&volatile T` and `&mut volatile T` are the shared and the mutable volatile
reference to `T`; the word follows `&` and `mut`, as it follows `*const` and
`*mut`.

- **Making one.** `&place` and `&mut place` give a volatile reference exactly
  when the place is volatile: when the last pointer or reference on its path,
  through `*` or an index of a pointer or a slice, is a volatile one. `&*p` and
  `&mut (*p).desc[i]` with `p: *mut volatile Ring` give `&volatile Ring` and
  `&mut volatile Desc`; `&(*r).head` with `r: &volatile Ring` gives
  `&volatile u32`; `&(*s)[i]` through a `*const volatile [T]` gives
  `&volatile T`. A variable, a parameter, a static and a peripheral are never
  volatile places, so their borrows never give one. This differs from `&raw`,
  whose pointer is never volatile: a program converts that pointer with `as`,
  and nothing converts to a reference, so the borrow keeps the volatility or it
  would be lost with nothing at the use to show it.
- **Using one.** An access through one is volatile, with the guarantee and the
  errors of "Volatile accesses": `*r` of a struct is `ty::volatile-aggregate`,
  a `u64` is `ty::volatile-too-wide`, a field of a packed struct that needs
  alignment is `ty::volatile-packed-field`, and a write through a `&volatile`
  is `ty::write-through-const`.
- **Slices.** `&volatile [T]` and `&mut volatile [T]` are laid out and passed
  as `*const volatile [T]` and `*mut volatile [T]`; `(*s)[i]` is checked against
  the length and is one volatile access, `len(s)` reads nothing.
- **Conversions.** `&mut volatile T` converts to `&volatile T` where `&mut T`
  converts to `&T`, and `&volatile [T; N]` and `&mut volatile [T; N]` to the
  volatile references to `[T]` where arrays convert to slices. A volatile
  reference never converts to one that is not, nor the other way, for the
  reason ADR 0024 gives for pointers: `ty::mismatched-types`, with a help that
  says neither converts to the other.
- **Casts.** A volatile reference casts where the volatile raw pointer of its
  mutability casts: `r as *mut volatile T`, and on to any pointer `as` reaches.
  Nothing casts to a reference.
- **Kinds and positions.** `&volatile T` is copy and `&mut volatile T` is not,
  and they may be where any reference may be, an `extern fn` or `#[export]`
  signature included, passed as the pointer of their mutability.
- **At compile time** an access through one is `eval::volatile-access`.

The borrow check treats a volatile reference as any other: what it borrows
through a raw pointer it does not follow, and what it borrows through a
reference it follows from that reference.

### Where a reference may be (ADR 0105)

A reference type may be written only as the type of a parameter that is not
`mut`, of any function (with a body, an `extern fn`, a `#[export]` or a
`#[naked]` function), as the type of a `let` without `mut`, and as the return
type of a function, at its top (`-> &T`, see "Returning a reference").
Anywhere else it is `ty::reference-position`, at the written type, with a label
naming the position:

```
// each of these is ty::reference-position
struct Holder { r: &u32 }                       // a field
fn mutable(mut r: &u32) { }                     // a `mut` parameter
fn array(a: u32, b: u32) {
    let both: [&u32; 2] = [&a, &b];             // an element; and the literal
    let mut r: &u32 = &a;                       // a `let mut`
    let n: &&u32 = &&a;                         // a referent
    let p: *const &u32 = &raw const r;          // a pointee
}
extern fn lookup(r: &u32) -> Option(&u32);      // a type argument, below the top of a return type
```

The positions are: the type of a field, a payload value, an array or slice
element, a type argument (`Option(&u32)`, `size_of(&u32)`, which asks a layout
no reference has), a `static`, `extern static` or `const`, the pointee of a
pointer, the referent of a reference, and a `mut` parameter or a `let mut` (a
reference is bound once, and a help says to declare a new `let`). A return
type is not a position when the reference is at its top; below the top it
holds one of the others, so `-> Option(&u32)`, `-> [&u32; 2]`, `-> *const
&u32` and `-> &&u32` are reported at the inner reference, as a type argument,
an element, a pointee and a referent, and a return type has no case of its
own. A `comptime` parameter cannot have a reference type
(`ty::comptime-parameter-type`, see "Types as values and generic functions"); a
type that holds one, `[&u8; 2]`, is `ty::reference-position` instead (ADR 0136). A
reference is a valid `comptime T: type` argument (`first(&u8, r)`, ADR 0132):
the positions above are checked on each instance's types as well as on the
types written (see "References as type arguments"). A type that comes as a
value and holds a reference below its top, `[&u8; 2]`, `*const &u8`,
`Option(&u8)`, is a value like any other, which a query may ask about
(`is_copy(Option(&u8))`); where something needs a layout of it, as `size_of(T)`
with `T = [&u8; 2]` does, it is `ty::reference-position` at the type written
there, in the instance. A type that
holds a reference is reported once, at the outermost reference that is in a
forbidden position (`&&u32` as a field is one error, at the whole), and a type
that failed already, as `&!`, is not reported again.

The expressions of a reference type are an argument of a call, the initializer
of a `let`, the operand of `*`, `as` or an expression statement, the base of a
field, an index, a range in an index or a method call (ADR 0114), the value a
function returns when its return type is a reference (its tail, or the operand
of a `return`), and the value of an `if`, a `match`, a block or a `loop`
through its `break` values, itself in one of these positions. A call of a
function that returns a reference is one, in the same positions:

```
fn positions(a: u32, b: u32, c: bool) -> u32 {
    let r: &u32 = if c { &a } else { &b };
    let s: &u32 = loop { break &a; };
    &a;
    *r + *s + read(&a) + read(if c { &a } else { &b }) + *same(&a)
}
fn read(p: &u32) -> u32 { *p }
fn same(p: &u32) -> &u32 { p }
```

Those that would make a type with a reference below its top are
`ty::reference-position` at the expression, at the innermost one that makes the
type and not at those above it: an array literal of references (`[&a, &b]`),
and `&`, `&mut` or `&raw` of an operand that is a reference (`&r`, `&&a`,
`&raw const r`), and so `&f(&x)` when `f` returns a reference, which would be
a reference to a reference (when `f` returns anything else its result is
borrowed, as `&make()` borrows a value of its own). So are the value of a
`critical` block, which would outlive the protection it was taken in (and the
value of a `break` or of a `return` out of one, see "References to a `static
mut`"), and a `comptime` expression of a reference type, since a value
computed at compile time is never a reference. `*f(&x)`, `f(&x).field`,
`f(&x)[i]` and `f(&x).g()` are places and calls through the result, not
references to it.
Each place is reported: `let a: [&u32; 2] = [&x, &y];` has an error at the
written type and another at the literal. A constant or a static of a reference
type has no value, and its uses report nothing more. The panic function's
one parameter is a `&core::PanicInfo` (ADR 0053, 0116), a parameter like any
other, and the entry function and the handlers take no parameters, so none of
them holds a reference from its caller.

### Kinds, conversions, casts and comparisons (ADR 0105)

```
fn read(p: &u32) -> u32 { *p }
fn bump(p: &mut u32) { *p += 1; }

fn kinds(a: &mut u32, b: &u32) -> u32 {
    let c: &u32 = b;                    // `&T` is copy: `b` is still there
    bump(a);                            // an argument is lent: `a` is still there
    bump(a);
    let d: &mut u32 = a;                // a `let` moves `a`
    *d = read(c) + read(b);
    *a                                  // error: analysis::use-after-move
}

fn casts(r: &u32, m: &mut u32) -> usize {
    let p: *const u32 = r as *const u32;
    let w: *mut u32 = r as *mut u32;    // allowed, as `*const u32 as *mut u32` is
    let q: *mut u32 = m as *mut u32;
    r as *const u32 as usize
}
```

- `&T` is copy, whatever `T` is. `&mut T` is not copy, and not linear. A `let
  d: &mut T = a;` moves `a`. Passing a variable or a parameter of type
  `&mut T` as an argument **lends** it for the call and does not move it
  (see "The borrow check").
- **`&mut T` converts to `&T`**, where `*mut T` converts to `*const T`
  (ADR 0024), at the same places (see "Typing"). The `&` it gives is a shared
  borrow of `*r` that lasts as long as it is used, so the `&mut` it came from
  is not moved: `let seen: &Ring = r;` and `count(r)` with `count(r: &Ring)`.
  Only the outermost reference converts; a `&T` never becomes a `&mut T`
  (`ty::mismatched-types`, with a help).
- **A reference to an array converts to a reference to a slice**, `&[T; N]` to
  `&[T]` and `&mut [T; N]` to `&mut [T]` or `&[T]`, at the same places (see
  "Slices behind references").
- **Casts.** `r as P`, with `P` a raw pointer type, is allowed where `p as P`
  is for `p` of type `*const T` (from a `&T`) or `*mut T` (from a `&mut T`),
  so `&T as *mut T` is allowed, as `*const T as *mut T` is. It ends what the
  borrow check follows: the raw pointer is unchecked from there. A reference
  casts to nothing else: `r as usize` and every other target is
  `ty::invalid-cast`, with a help giving `r as *const T as usize`. A cast
  to a reference, from any type, is `ty::invalid-cast`, with a help giving
  `&*p`. A `&mut` that is cast is moved. An operand of `asm` is not a
  reference (`ty::asm-operand-type`): cast it to a raw pointer first.
- **Comparisons.** `==`, `!=` and the orderings on references are
  `ty::invalid-operand`, with a help giving `*a == *b` to compare the values
  and `a as *const T == b as *const T` to compare the addresses. Neither
  meaning is implied.

### Slices behind references (ADR 0108, 0109)

```
fn sum(bytes: &[u8]) -> u32 {
    let mut total: u32 = 0;
    let mut i: usize = 0;
    while i < len(bytes) {
        total += bytes[i] as u32;           // the same as `(*bytes)[i]`
        i += 1;
    }
    total
}

fn fill(out: &mut [u8], b: u8) {
    let mut i: usize = 0;
    while i < len(out) {
        out[i] = b;
        i += 1;
    }
}

fn demo(raw: *mut [u8]) -> u32 {
    let mut buf: [u8; 8] = [0; 8];
    fill(&mut buf, 7);                      // `&mut [u8; 8]` becomes `&mut [u8]`
    let a: u32 = sum(&buf);                 // `&[u8; 8]` becomes `&[u8]`
    let b: u32 = sum(&b"hello");            // so does a byte string
    let c: u32 = sum(&buf[2..6]);           // a sub-slice
    let whole: &[u8] = unsafe { &*raw };    // from a raw slice that is not volatile
    a + b + c + sum(whole)
}
```

`&[T]` is a **shared reference to a slice** and `&mut [T]` a **mutable reference
to a slice**: `[T]` is the referent of a reference as it is the pointee of a
raw pointer. Everything said of references holds for them: where they may be
written and made (`ty::reference-position` elsewhere), `&[T]` is copy and
`&mut [T]` is not, a `&mut [T]` variable is lent to a call, no comparison, no
move out of and no linear write through one. A reference to a slice is a slice:
the address of the first element and the length, two words, 8 bytes with an
alignment of 4, with the layout of `*const [T]`; like every reference, its
debug type is not emitted.

**Making one.**

- **From a place of type `[T]`.** `&*s` and `&mut *s` borrow the slice `s`
  points to or refers to, whole. Through a raw slice the reference is the
  program's word, as `&*p` is for a thin pointer, and the borrow check follows
  nothing; the borrow goes through a raw pointer, so it needs an `unsafe`
  block (ADR 0119, see "`unsafe`"); through a volatile one it is a volatile reference to a slice
  (ADR 0110). Through a reference it is a reborrow. `&mut *s` needs a
  `*mut [T]` or a `&mut [T]` (`ty::mut-borrow-of-immutable` otherwise).
  `&a[2..5]` and `&mut a[2..5]` borrow a sub-slice (see "Sub-slices").
- **Conversion.** A reference to an array **converts implicitly** to a
  reference to a slice of the same elements, with length `N`: `&[T; N]` to
  `&[T]`, and `&mut [T; N]` to `&mut [T]` or `&[T]`. It applies where `&mut T`
  converts to `&T` (see "Typing"), converts only the outermost reference, and
  is a borrow like that conversion: a `&mut [T; N]` variable or parameter
  converted is lent, not moved. `&b"hello\n"` is a `&[u8]` where one is
  expected, and `&[1 as u8, 2, 3]` is one too (`&[1, 2, 3]` is
  `ty::untyped-literal`, as an array literal is anywhere no type is
  expected). A conversion that changes the element type, a `&[T; N]` to a
  `&mut [T]`, and a reference to an array to a raw slice (`let p: *const [u8] =
  a;`) are `ty::mismatched-types`. `slice(p, n)` takes a raw pointer and
  gives a raw slice; given a reference it is `ty::mismatched-types`, with a help
  naming `&(*s)[a..b]`.
- **Casts.** A reference to a slice casts as the raw slice of its mutability
  does, by the table in "Slices": `s as *const [T]` (from `&[T]`), `s as *mut
  [T]` (from `&mut [T]`) and `s as *const T`, with the length dropped, are
  allowed, and `s as usize` is `ty::invalid-cast`. A reference to an array
  casts as the pointer to an array does, so `&[T; N] as *const [T]` is allowed
  with length `N`. Nothing casts to a reference.

**Using one.**

- `(*s)[i]` is the place of element `i`, **checked** against the length, as
  through a raw slice: an index not below `len(s)` calls the panic function,
  with the cause `IndexOutOfBounds`. It can be read, written through a `&mut
  [T]` (`ty::write-through-const` through a `&[T]`), borrowed and given to
  `&raw`. `s[i]` is `(*s)[i]`: an index, like a field, dereferences the
  reference (ADR 0114, see "Types and expressions"), and `s[a..b]` is
  `(*s)[a..b]`. Through a raw slice the dereference stays written
  (`ty::slice-pointer-index`).
- `*s` can be indexed, sub-sliced, borrowed (`&*s`, `&mut *s`) and given to
  `&raw`; reading or copying all of it is `ty::unsized`.
- `len(s)` takes a reference to a slice, as it takes a raw slice, and a
  reference to an array, whose length is `N` (the operand is evaluated for its
  effects). It reads the reference, never the elements, and moves nothing:
  `len(s)` with `s: &mut [T]` leaves `s` usable.
- `&(*s)[i]` and `&*s` through a raw slice that is not volatile are references
  that are not; through a volatile one they are volatile references (ADR
  0110).

```
fn casts(s: &[u32], m: &mut [u32]) {
    let a: *const [u32] = s as *const [u32];
    let b: *const u32 = s as *const u32;    // the length is dropped
    let c: *mut [u32] = m as *mut [u32];
    let d: *const [u8] = &b"ok" as *const [u8];
}

fn lengths(buf: [u8; 4], r: &[u8; 4], s: &mut [u8]) -> usize {
    len(&buf) + len(r) + len(s) + len(s)    // `len(s)` moves nothing
}

fn errors(s: &[u8], raw: *const [u8]) {
    let a: u8 = raw[0];                     // error: ty::slice-pointer-index
    let b: [u8; 4] = *s;                    // error: ty::unsized
    let c: &mut [u8] = &mut *s;             // error: ty::mut-borrow-of-immutable
    (*s)[0] = 1;                            // error: ty::write-through-const
    let d: usize = s as usize;              // error: ty::invalid-cast
    let e: bool = s == s;                   // error: ty::invalid-operand
    let f: &mut [u8] = s;                   // error: ty::mismatched-types
}
```

**Across the C ABI.** A reference to a slice is passed, at every call and on
every target, exactly as the raw slice of its mutability is: the C struct
`struct { const T *ptr; size_t len; }`, by the rules of "Aggregates by value".
`extern fn`, `#[export]` and `#[naked]` functions may take `&[T]` and `&mut
[T]`, as they may take references; the C side vouches for the address and the
length. A reference to a slice is **returned** as the raw slice of its
mutability is (ADR 0118, see "Returning a reference"): in `a0` and `a1` on
riscv32, and through memory the caller provides on thumbv7m, by the rules of
"Aggregates by value". Code generation gives it no attribute a raw slice
lacks.

```
extern fn c_sum(bytes: &[u8]) -> u32;        // C sees `struct { const uint8_t *ptr; size_t len; }`

#[export]
fn erebos_fill(out: &mut [u8], b: u8) { }

#[export]
fn erebos_tail(s: &[u8], at: usize) -> &[u8] {   // C receives the same struct
    &s[at..]
}
```

**What does not change.** Raw slices, `slice` and `len` of a raw slice are as
"Slices" says. `PanicInfo`'s `file` and `message` stay `*const [u8]`, since a
reference is never a field; a handler that wants a `&[u8]` from one writes
`&*info.message` (see "Panic information"). The message of `assert` and the
panic function's parameter are references (ADR 0116, see "Messages in
`assert`").

At compile time a reference to a slice is used as a reference is: a `static`
or a byte string converts, a sub-slice of one is a slice inside it, and a
function taking or returning one runs in the evaluator (a value computed at
compile time is never a reference, so it is never the result of a `const`).

```
static TABLE: [u32; 4] = [1, 2, 3, 4];
fn first_and_last(s: &[u32]) -> u32 { (*s)[0] + (*s)[len(s) - 1] }
const TOTAL: u32 = first_and_last(&TABLE);              // 5
const MIDDLE: u32 = first_and_last(&TABLE[1..3]);       // 5
```

### Moves and linear values through a reference (ADR 0105)

- A value of a non-copy type is not moved out of `*r` or a place through it,
  as it is not out of a place through a pointer: the owner would hold a value
  that is gone. It is `ty::move-out-of-place`, whose label names the
  reference; so is `r.f`, and a method taking `self` called on `r` (see
  "Functions of a type and methods"). A copy value is read as from any place, and a non-copy value is
  written through a `&mut` (`*r = v` moves `v`).
- A value of a linear type is not written to `*r` or a place through it: the
  value already there would be dropped without being consumed. It is
  `ty::linear-through-pointer`, whose message says "through a reference". A
  linear value may be borrowed, `&` or `&mut`, and a borrow consumes nothing:
  the value is still held and is consumed later as before; its copy fields are
  read and written through the reference.
- Borrowing a moved place is `analysis::use-after-move`, and the borrow check
  runs only on a body that analysis accepted.

### Signatures, the C ABI and compile time (ADR 0105)

A reference is passed, at every call and on every target, exactly as a raw
pointer to its referent is: one register or stack word, whatever the size of
the referent. A reference to a slice is the exception that is not one: it is
passed as the slice of its mutability, two words (see "Slices behind
references"). A struct behind a reference crosses by address, where a struct by
value would go in registers (see "Aggregates by value"). `extern fn`,
`#[export]` and `#[naked]` functions may take references; the C side
vouches for what it does with the address, as it does for raw pointers and
linear values, and on the Erebos side the call lends the reference for its
duration:

```
extern fn c_add_pair(acc: &mut u32, p: &Pair) -> u32;      // C sees `uint32_t *`, `const struct Pair *`

#[export]
fn erebos_scale(out: &mut u32, input: &u32) {
    *out = *input * 3;
}
```

A function that returns a reference returns it exactly as it returns a raw
pointer of the same mutability and volatility: one register, or, for a
reference to a slice, the raw slice (see "Returning a reference"). Code
generation gives references, as parameters and as results, no LLVM attribute
that a raw pointer lacks (`noalias`, `nonnull`, `dereferenceable`): what the
borrow check proves is not passed to the optimizer.

A function that takes and uses references runs at compile time as any
function does, and the evaluator runs a borrow as it runs `&raw`: a borrow of a
`static` is what `&raw const` of it is (see "Compile-time execution"), and a
read through it is what a read through that pointer is. So a read through a
borrow of a `static mut` is `eval::static-mut`, and an access through a borrow
of a peripheral, or through a volatile reference, `eval::volatile-access`. The
address of a static cannot become an integer before linking
(`eval::pointer-to-int`). A function that returns a reference runs too, and
what it returns is used, `len(rest(&B, 1))`, but no evaluation gives a
reference as its result: a `const` or a `comptime` expression of a reference
type is `ty::reference-position`. A reference to a local of a call that has
returned, made through a raw pointer and returned, is `eval::dangling-pointer`
when it is used (ADR 0030); a borrow of such a local is rejected before the
evaluation runs, as `analysis::returned-borrow`.

```
static TABLE: [u32; 3] = [10, 20, 30];
fn middle(r: &[u32; 3]) -> u32 { (*r)[1] }
const MIDDLE: u32 = middle(&TABLE);             // 20
```

### Returning a reference (ADR 0118)

```
struct Ring {
    buf: [u8; 8],
    head: usize,
}

impl Ring {
    fn peek(&self) -> &u8 {                     // tied to `self`
        &self.buf[self.head]
    }

    fn slot(&mut self, i: usize) -> &mut u8 {
        &mut self.buf[i]
    }
}

struct Config {
    rate: u32,
    parity: u8,
}

impl Config {
    fn baud(&mut self, rate: u32) -> &mut Self {
        self.rate = rate;
        self
    }

    fn parity(&mut self, p: u8) -> &mut Self {
        self.parity = p;
        self
    }
}

fn first(s: &[u8]) -> &u8 {                     // tied to `s`
    &s[0]
}

fn rest(s: &[u8], at: usize) -> &[u8] {         // `at == len(s)` is the empty slice
    &s[at..]
}

fn reason(r: u32) -> &[u8] {                    // no reference parameter: static data
    match r {
        0 => &b"division by zero",
        _ => &b"unknown",
    }
}

fn demo() -> u8 {
    let mut cfg: Config = Config { rate: 0, parity: 0 };
    cfg.baud(115200).parity(2);                 // chaining
    let mut ring: Ring = Ring { buf: [0; 8], head: 0 };
    *ring.slot(3) = 7;                          // a result as a place
    let p: u8 = *ring.peek();
    let n: usize = len(rest(&ring.buf, 8));     // 0
    p + *first(reason(0)) + n as u8
}
```

A function may have a reference type as its **return type**: `&T`, `&mut T`,
`&[T]`, `&mut [T]` and the volatile forms, at the top of the return type only
(below it, a reference is `ty::reference-position`, see "Where a reference may
be"). Which reference parameter the result is tied to is read off the
signature, and nothing is inferred (ADR 0008): no lifetime is written, and the
check of a call reads only the callee's signature, as the check of a body reads
only the body. The **reference parameters** are the parameters whose type is a
reference, `self` written `&self` or `&mut self` among them; the others (`self`
by value, integers, raw pointers, structs) count for nothing.

| Reference parameters | Result | The result borrows |
|----------------------|--------|--------------------|
| exactly one, `&U` or `&mut U` | `&T` | through that parameter, or read-only static data |
| exactly one, `&mut U` | `&mut T` | through that parameter |
| exactly one, `&U` | `&mut T` | error: `ty::reference-return` |
| none | `&T`, not volatile | read-only static data only |
| none | `&mut T`, or volatile | error: `ty::reference-return` |
| two or more | any | error: `ty::reference-return` |

The one reference parameter is the result's **tied parameter**. A volatile
result follows the same table: a `&mut volatile Desc` tied to a `&mut volatile
Ring` parameter is a reborrow of part of it, and the body decides what it can
produce, since no reference converts between volatile and not (ADR 0110) and a
`&mut` is reached only through a `&mut` (ADR 0105).

**Read-only static data** is a `static` or an `extern static` without `mut`, a
byte string, or a field, element or sub-slice of one. A `static` without `mut`
and a byte string are never written; an `extern static` without `mut` is
written by nothing in the program, and whether C writes it is C's to vouch for,
as for every `extern` item. That is all a function with no reference parameter
can return, besides a reference made through a raw pointer (below), and a
reference to a `static mut` or to a peripheral is not. A function with one
reference parameter may return static data too, and it keeps that parameter
borrowed while the result is in use, since the signature cannot say otherwise;
a function that only selects static data by a value, as `reason` does, takes no
reference.

The value returned converts where its expected type asks: a `&mut T` to a `&T`,
a reference to an array to a reference to a slice, a byte string `&[u8; N]` to
a `&[u8]` (see "Kinds, conversions, casts and comparisons" and "Slices behind
references"). A **getter** returns a reference to a part of `self`, `fn
buf(&self) -> &[u8; 8]`, and a method `&mut self -> &mut Self` returns `self`,
so that calls can be chained (see "Functions of a type and methods").

**The errors.** A signature the table rejects is `ty::reference-return`, one
per function, at the return type, with a label at each reference parameter, on
any function that declares a return type: with a body, a method, an `extern
fn`, a `#[export]` or a `#[naked]` function. The message and the help depend on
the case:

- two or more reference parameters: "cannot return a reference when N
  parameters are references", the return type labelled "returns `T`, tied to
  which one?", and the help "a returned reference is tied to the one reference
  parameter: pass one reference, or return an index or a copy";
- a `&mut` result with one `&` parameter: "cannot return a `&mut` tied to a `&`
  parameter", with the help "make the parameter `&mut`, or return a `&`";
- a `&mut` or volatile result with no reference parameter: "cannot return a
  `&mut` when no parameter is a reference" (or "a volatile reference"), with
  the help "with no reference parameter, a returned reference borrows read-only
  static data, which is never `&mut` or volatile: return a raw pointer".

```
static mut COUNTER: u8 = 0;

fn two(a: &u8, b: &u8) -> &u8 { a }             // error: ty::reference-return
fn up(a: &u8) -> &mut u8 { &mut COUNTER }       // error: ty::reference-return
fn none() -> &mut u8 { &mut COUNTER }           // error: ty::reference-return
```

The `const` or `static` of a reference type is `ty::reference-position` alone,
never also `ty::reference-return`: its type is not a return type.

What the body may return is checked by the borrow check ("What a body may
return"), so that a function cannot return a reference to its own memory, and
what a call's result borrows is told there too ("What a call's result holds").
A `return` of a reference out of a `critical` block is
`ty::reference-position` (see "References to a `static mut`").

**A reference made through a raw pointer** may be returned, `&*p`, as the
program's word, as it may be made and lent anywhere: the borrow check follows
nothing through a raw pointer. The borrow `&*p` goes through a raw pointer, so
it is an unsafe operation and is written in an `unsafe` block (ADR 0119, see
"`unsafe`"); the rules of this section are unchanged. Its reach is wider than
one body, since the signature grants the meaning once, for every caller. `fn
counter() -> &u32 { unsafe { &*(&raw const COUNT) } }`, with `COUNT` a `static
mut`, has no reference parameter, so each call's result is read-only static
data that holds nothing. It compiles when one context owns `COUNT`; when a
handler also reaches it, the thread's `&raw const COUNT` outside `critical` is
`analysis::unprotected-static`. The shared form takes the pointer inside a block
and leaves it as a raw pointer, since no reference leaves `critical`:

```
fn counter() -> &u32 {
    let p: *const u32 = critical { &raw const COUNT };
    unsafe { &*p }
}
```

Every caller then reads `*counter()` outside any protection while a handler may
write `COUNT`: that is the program's word, given once in `counter`.

**Functions with fixed callers.**

- An **`extern fn`** may return a reference under the same table. C vouches
  for what it returns, as it vouches for reference parameters and for linear
  values. One with no reference parameter that returns a `&T` promises
  read-only data for the whole run, as an `extern static` without `mut` does;
  a program that cannot promise that returns a raw pointer and writes `&*p` at
  the call. Calling an `extern fn` is itself an unsafe operation (ADR 0119), so
  the call and the `&*p` are in `unsafe` blocks.
- An **`#[export]`** function may return one; its body is checked as any body,
  and C receives a pointer or the C struct of a slice (see "Slices behind
  references").
- A **`#[naked]`** function may declare one; its body is the assembly, which
  vouches for it.
- The entry function, the handlers and the panic function are unchanged: the
  first two take no parameters and return nothing or `!`, and the panic
  function returns `!`.

**In the C ABI.** A returned reference is returned as the raw pointer of its
mutability and volatility, whatever the referent: one register, or, for a
reference to a slice, the raw slice, in `a0` and `a1` on riscv32 and through
memory the caller provides on thumbv7m (see "Aggregates by value"). It has no
LLVM attribute.

**What is not here.** A reference is not stored: `-> Option(&T)`, a field, an
element, a `const` and a `static` of a reference type are
`ty::reference-position`. There is no written lifetime and no `&static T`; no
result tied to several parameters (an error, above); no `split_at_mut` (see
"Slices behind references"); no reference moved forward in a loop, since a
`let` of a reference is bound once, so a loop over a buffer keeps an index
(a function may not recurse to walk it, see "No recursion"); no two-phase
borrow (see "The call `x.f(args)`"); and a `&T` result of a `&mut` parameter
stays a mutable loan (see "The borrow check").

### The borrow check (ADR 0106, 0111)

Each `&place` and `&mut place` that runs makes a **borrow** of the place,
shared or mutable. The check is an analysis of one function (ADR 0107), with no
lifetime written, that finds the accesses that conflict with a borrow in use;
a second analysis of the whole program finds the conflicts between a borrow of
a static or a peripheral and what the functions it is lent to reach (see
"Across calls", below).

**How long a borrow lasts.** A borrow is **in use** at a point when a variable,
a parameter or a value the compiler keeps that may hold the reference, or a
reference made through it, is used after that point. It lasts until the **last
use**, not to the end of a scope:

```
fn last_use() {
    let mut x: u32 = 1;
    let r: &mut u32 = &mut x;
    *r = 1;
    x = 2;                              // fine: `r` is not used again
}

fn late_use() {
    let mut x: u32 = 1;
    let r: &mut u32 = &mut x;
    x = 2;                              // error: analysis::borrow-conflict
    *r = 1;
}
```

- A borrow passed to a call, `f(&mut x)`, is in use until the call returns; if
  the call returns a reference, its result holds the borrow for as long as the
  result is in use (see "What a call's result holds").
- A reference copied (`let b: &u32 = a;`) or moved keeps the borrows it may hold
  in use while either copy is used. One that may hold one of several, such as
  `if c { &a } else { &b }`, keeps all of them in use.
- A borrow through a reference, `&mut *r` or `&(*r).f` (`&r.f`), keeps in use
  the borrows `r` may hold for as long as it is itself in use.
- Uses follow control flow: a use in a later iteration of a loop keeps a borrow
  in use across the back edge.

**Places and overlap.** The check follows places made of a variable, a
parameter, a value the compiler keeps, a static (with or without `mut`) or a
peripheral, then fields, elements, and dereferences of a reference. Two
places **overlap** when one contains the
other or both are the same, compared part by part from their root. Two
different fields of one struct do not overlap (`&mut s.a` and `&s.b` may be in
use together); two elements of one array always do, whatever their indexes,
even constant ones (`&mut a[0]` and `&a[1]` may not), and so do the elements
and sub-slices of one array or slice (see "Slices and sub-slices", below).
Two different statics never overlap, and a static and a peripheral never do.
**Parts of a peripheral always overlap**, as elements of an array do: two
registers, two clusters, two elements of a register or cluster array, and a
register and a cluster, whatever their offsets, because two registers may share
bytes (a `read` and a `write` register at one offset, alternate registers), so
`&mut UART0.ch[0]` and `UART0.ctrl = 1` conflict while the borrow is in use, as
do `(*u).thr` and `(*u).lsr` through a `u: &mut Uart16550`. Two peripherals
overlap when their bytes meet, which only `over` allows (ADR 0066), whatever
the parts. `*r` and the places through it are places of their own, rooted at
`r`: using `*r` is using the borrow `r` holds, never a conflict with it. A
place through a **raw pointer** is not followed: borrowing it makes a
reference the check holds nothing for, and accessing it conflicts with no
borrow.

**Conflicts.** An access to a place conflicts with a borrow in use of an
overlapping place:

| Access | conflicts with a borrow in use that is |
|--------|-----------------------------------------|
| a read (a copy, a test of a tag, `&raw const`, `len`) | mutable |
| a `&` borrow, the conversion of a `&mut` to a `&`, or of a reference to an array to a `&[T]` | mutable |
| a write (an assignment, a call's result, an `asm` output, `&raw mut`) | shared or mutable |
| a move, or `end` | shared or mutable |
| a `&mut` borrow, a `&mut [T; N]` converted to a `&mut [T]` included | shared or mutable |

The access through the reference itself is never a conflict: `*r = 1` while `r`
holds a `&mut x` writes through the borrow. A borrow of `*r` (a **reborrow**) is
in conflict with the uses of `r` and `*r` while it is in use:

```
fn reborrow(r: &mut u32) {
    let q: &mut u32 = &mut *r;
    *r = 1;                             // error: analysis::borrow-conflict
    *q = 2;
}
```

**Calls.** The arguments of a call are evaluated left to right, each before the
call starts, and the borrows they make are held until it returns:

```
struct Pair { a: u32, b: u32 }
fn two(p: &mut u32, q: &u32) { }
fn pair(p: &mut Pair, q: &Pair) { }
fn first(n: u32, p: &mut Pair) { }
fn last(p: &mut Pair, n: u32) { }
fn inc(p: &u32) -> u32 { *p + 1 }

fn calls(mut x: u32, mut p: Pair, mut a: [u32; 4]) {
    pair(&mut p, &p);                   // error: analysis::borrow-conflict
    last(&mut p, p.a);                  // error: `p.a` is read while `&mut p` is held
    first(p.a, &mut p);                 // fine: `p.a` is read first
    two(&mut p.a, &p.b);                // fine: different fields
    two(&mut a[0], &a[1]);              // error: two elements always overlap
    x = inc(&x);                        // fine: the result is written after the call
}
```

**Lending.** An argument that is a variable or a parameter of type `&mut T` is
lent, not moved: the call receives a reborrow `&mut *r`, in use until it
returns. So `r` is usable again after the call and not by a later argument of
the same call, and the conversion of a `&mut T` to a `&T` is a shared reborrow
in the same way, wherever it happens. A `&mut` that is anything else, such as
the value of an `if` or a block, is moved, as any value is.

```
struct Ring { buf: [u8; 8], head: usize, count: usize }
fn push(r: &mut Ring, b: u8) -> bool { true }
fn count(r: &Ring) -> usize { (*r).count }

fn lent(r: &mut Ring) -> usize {
    push(r, 1);                         // lent
    push(r, 2);                         // lent again
    let seen: &Ring = r;                // a shared borrow of `*r`
    push(r, 3);                         // error: analysis::borrow-conflict
    count(seen)                         // the use that keeps it in use
}
```

**Slices and sub-slices.** The places gain the parts of a slice by the rule that
holds for arrays (ADR 0108, 0109):

- two elements of one slice always overlap, whatever their indexes;
- a sub-slice overlaps every element and every sub-slice of the same base,
  whatever its bounds, and the base itself: `&mut buf[0..4]` and `&buf[4..8]`
  are not in use together, as `&mut (*s)[0..2]` and `&(*s)[3]` are not;
- `*s` and the places through it are rooted at `s`, as for any reference: an
  access through `s`, or a reborrow of a part of `*s`, is an access through the
  borrows `s` holds, and `len(s)` is a read of `s`. A reborrow of a slice
  through a reference keeps in use the borrows the reference holds, so `len(s)`
  while a `&mut (*s)[1..]` is used later is a conflict. Through a raw slice
  nothing is followed.

A `&mut [T]` or a `&mut [T; N]` is **not split** into two halves in use
together: that would need a function with two results, and the language has no
tuples and no binding of two references at once (ADR 0108, 0118), or literal
bounds compared, which the check does not do for indexes either. A program
that needs both halves borrows them one after the other.

```
fn write(bytes: &[u8]) { }
fn two(a: &mut [u8], b: &mut [u8]) { }
fn touch(a: &mut u8, b: &u8) { }
fn fill(out: &mut [u8], n: usize) { }
fn fill_to(n: usize, out: &mut [u8]) { }

fn halves(mut buf: [u8; 8]) {
    two(&mut buf[0..4], &mut buf[4..8]);        // error: two sub-slices of one array overlap
}

fn elements(s: &mut [u8]) {
    touch(&mut (*s)[0], &(*s)[1]);              // error: two elements always overlap
}

fn reborrow(s: &mut [u8]) {
    let t: &mut [u8] = &mut (*s)[1..];
    let n: usize = len(s);                      // error: `len(s)` reads `s` while `t` is in use
    fill(t, n);
}

fn lent(s: &mut [u8]) {
    fill(s, len(s));                            // error: `s` is lent to the call, then read
    fill_to(len(s), s);                         // fine: the length is read first
}

fn converted(mut buf: [u8; 4], m: &mut [u8; 4]) {
    let r: &[u8; 4] = &buf;
    let s: &[u8] = r;
    buf[0] = 1;                                 // error: `s` is used later
    write(s);
    let t: &mut [u8] = m;
    let u: &[u8] = m;                           // error: `t` is used later
    fill(t, 0);
}
```

`fill(s, len(s))` is the case of `f(&mut x, x.a)`: the first argument lends `s`
to the call, and the second reads it while the loan is in use. The help says
to take the value into a `let` before. `touch(&mut (*s)[0], &(*s)[1])` on a
slice is two errors, since the check of the second index reads `s` before the
second element is borrowed; on an array it is one.

**What a call's result holds (ADR 0118).** At a call of a function that returns
a reference, the result **holds what its tied argument holds**: the borrows the
argument may hold at the call, and, since an argument of a reference type is
lent or copied, the borrow of the argument itself. A call with no reference
argument gives a result that holds nothing. A borrow held by a result lasts
until the last use of what holds it, like every borrow:

```
fn first(s: &[u8]) -> &u8 { &s[0] }

fn held(mut buf: [u8; 4]) -> u8 {
    let b: &u8 = first(&buf);
    buf[0] = 1;                         // error: analysis::borrow-conflict
    *b
}

fn released(mut buf: [u8; 4]) -> u8 {
    let b: &u8 = first(&buf);
    let v: u8 = *b;
    buf[0] = 1;                         // fine: `b` is not used after its read
    v
}
```

- A `&mut` argument that is a variable or a parameter is lent by a reborrow `&mut
  *r`, and the result holds that reborrow, so `r` and `*r` are not used while
  the result is: with `slot(r: &mut Ring, i: usize) -> &mut u8`, `let x: &mut u8
  = slot(r, 0); r.head = 1; *x = 2;` is a conflict, and `*x = 2; r.head = 1;`
  is not.
- A `&T` result of a `&mut` parameter holds the mutable reborrow, as in Rust: it
  is not downgraded to a shared borrow, so reading the receiver while a `&u8`
  from `ring.top()` (`top(&mut self) -> &u8`) is used later is a conflict. A
  program that wants both reads first, or takes the value out.
- A result is a value of a reference type, in the positions where one may be
  (see "Where a reference may be"); a `&mut` result is moved where it goes, and
  a `let` that holds one is lent to calls as any `&mut` variable is. In a chain,
  `cfg.baud(1).parity(2)`, each receiver is a reborrow of the previous result
  (ADR 0114), which holds what it held: `cfg` is borrowed until the last call of
  the chain returns, and usable after it. There is no two-phase borrow, so
  `ring.slot(ring.count())` is a conflict and is written with a `let`.
- A result with no reference argument holds nothing, so `table() -> &[u8; 4]`
  does not keep any variable of its caller borrowed.
- **Across calls.** A result that holds a borrow of a static or a peripheral
  keeps it in use during the calls made while the result is live, and a callee
  that reaches the static against the table is
  `analysis::borrow-conflict-in-call` (see "Across calls", below).

**What a body may return (ADR 0118).** The parameters of a body hold nothing
at its start: what the tied parameter refers to was borrowed by the caller,
and the caller's check holds it. Every borrow the body makes is a site with a
path rooted at a variable, a parameter that is not a reference, a value the
compiler keeps, a static, a peripheral, or the `Deref` of a reference. The set
a local holds is the union of every site on every chain of copies, reborrows
and tied calls that produced its value. At each `return`, and at the body's
tail, each site in the set of the returned value is classified by its root:

- rooted at a **`Deref` of a reference**: accepted; it borrows through the
  reference, and whatever that reference holds is classified on its own;
- rooted at a **`static` without `mut`**, a byte string included: accepted;
- rooted at a **variable** (a parameter that is not a reference, `self` by
  value, a value the compiler keeps for `&f()`, `&Config { .. }` or `&CONST`),
  at a **`static mut` or `extern static mut`**, or at a **peripheral** or a
  cluster of one: `analysis::returned-borrow`.

A body may therefore return parts of its tied parameter (`&r.buf[i]`,
`&s[a..b]`, `&mut self.ch[1]`), the parameter itself (`self` in a chain), a
copy of it, a reborrow of it held in a `let`, a call's result tied to it, and
read-only static data; and references made through a raw pointer, which hold
no borrow. It may not return a value whose chain reaches a borrow of its own
memory, of a `static mut` or of a peripheral, however it gets there: `let t:
&[u8; 4] = &local; &t[1..]` is rejected, and so is `first(&local)`. A `static
mut` and a peripheral are refused because the caller's check holds nothing for
the result, so it could not see which static the result reaches: two results
of such a function could be in use together, one `&mut`, with no conflict
found, and a direct access of the static beside the result would conflict with
nothing; in a static shared with handlers, the reference would also outlive the
protection it was taken in. The handle to a peripheral is a reference passed
down (see "References to peripherals and clusters"). A method of a peripheral
type may return a cluster of the receiver (`fn timer(&mut self, i: usize) ->
&mut Timer { &mut self.timer[i] }`): that is a reborrow through `self`, which
the caller borrowed where it named the peripheral. No function returns a
reference to a named peripheral (`&mut UART0`), and a register keeps no
address (`ty::register-address`), so no getter returns one.

```
fn total() -> &u32 {
    let total: u32 = 1;
    let t: &u32 = &total;
    t
}
```

Built as `main.ers` with `--emit=mir`, it is `analysis::returned-borrow`:

```
analysis::returned-borrow

  × cannot return a reference to `total`, a local of this function
   ╭─[main.ers:3:19]
 2 │     let total: u32 = 1;
 3 │     let t: &u32 = &total;
   ·                   ───┬──
   ·                      ╰── `total` is borrowed here
 4 │     t
   ·     ┬
   ·     ╰── returned here
 5 │ }
   ╰────
  help: return the value, or a part of the reference parameter
```

**The error.** `analysis::returned-borrow` has its primary
label at the borrow ("`x` is borrowed here"), a label "returned here" at the
expression that writes the return place, and a help by case. The message names
the root and not the part: "cannot return a reference to `x`, a local of this
function", "cannot return a reference to a temporary value of this function",
"cannot return a reference to a constant, which has no address of its own"
(help: declare a `static` to return a reference to it; a `const` of a scalar
type and a literal, `&8`, are told so too), "cannot return a
reference to `COUNT`, a `static mut`" (or "an `extern static mut`"; help: a
returned reference cannot borrow a `static mut`: borrow it in the caller and
pass the reference in, or return a raw pointer and write `&*p` where it is
used) and "cannot return a reference to `UART0`, a peripheral" (help: borrow
the peripheral or its cluster in the caller and pass the reference in). There
is one error per borrow and `return`, so a borrow reaching two `return`s is two
errors at the same borrow with different "returned here" labels, and one
borrow reaching one `return` by two paths is one error. For a body whose tail
is an `if` or a `match`, "returned here" is at the whole expression, not at the
arm that borrows. The analysis runs only on a body with a borrow in it: a body
with none returns only its tied parameter's borrow or a reference made through
a raw pointer.

**What the check does not change.** A use after a move stays the analysis of
moves': the borrow check runs only on a body that analysis accepted, and the
analysis of linearity runs on the same bodies (a borrow neither gives nor
consumes a linear value). Paths that do not return use nothing after them, so no
borrow is in use there. `critical` blocks change nothing: a borrow taken inside
one is checked like any other. A `sym` operand naming a `static mut` or an
`extern static mut` counts as a write of the whole static, since assembly may do
anything with the address (`let r: &mut u32 = &mut COUNT; unsafe { asm(..., sym COUNT); }
*r = 1;` is `analysis::borrow-conflict`); a `sym` of a `static` without `mut`
is no access. Elements of one array cannot be borrowed `&mut`
together, nor two sub-slices of it; a program that needs two borrows the array
whole or copies one out.

**The error.** `analysis::borrow-conflict`, one per access, at the access. The
message names the access and the place, as the analysis of moves names places
(`x`, `s.f`, `a[_]`, `*r`, `(*r).f`, and `a[_.._]` for a sub-slice): "cannot assign to `x` while it is
borrowed", "cannot use `x` while it is borrowed as mutable", "cannot borrow `x`
as mutable while it is borrowed", "cannot borrow `x` while it is borrowed as
mutable", "cannot move out of `x` while it is borrowed", "cannot end `x` while
it is borrowed", "cannot take `&raw const` of `x` while it is borrowed as
mutable", "cannot take `&raw mut` of `x` while it is borrowed"; for a borrow
the compiler made, "cannot lend `r` to this call while it is borrowed" and
"cannot convert `r` to `&` while it is borrowed as mutable", "cannot convert `r`
to a slice while it is borrowed as mutable" (a reference to an array to a
`&[T]`) and "cannot convert `r` to a mutable slice while it is borrowed" (to a
`&mut [T]`). A place the compiler keeps is "this value". The labels are the access, each borrow in
conflict ("`x` is borrowed as mutable here", "`r` is lent to this call", "`r` is
converted to `&` here", "`r` is converted to a slice here") and, for each, one later use that keeps it in use ("the
borrow is used later here"). A borrow the program wrote keeps its own
description: `&buf` converted to a `&[u8]` is the one borrow of `buf`, "`buf` is
borrowed here". The conversion of a reference to an array that is already held
(a variable, a parameter or another value of a reference type) is a reborrow
described as "lent to this call" when a `&mut [T; N]` variable or parameter is an
argument for a `&mut [T]` parameter, and as "converted to a slice here" in every
other case; a shared one from a `&mut [T; N]` is "converted to a slice here" and
not "converted to `&` here". A `&(*r)[0..N]` the program wrote, over the whole
of an array, is told the same way, since its MIR is the same. A use comes after
the access in the program when
it is in the access's own block after it, or is the call that the access is an
argument of, which reads its arguments when it runs, after all of them are
evaluated, whatever the span of the call; the first of those in source order is
the one labeled (ADR 0107 orders ties exactly). When every use is reached only round a loop, the first of
them is labeled "the borrow is used in the next iteration of the loop". When a
borrow in conflict is held through the result of a call (ADR 0118), the borrow
gets one more label, at that call, "the result of this call holds the borrow":
the nearest call on the chain of copies, reborrows and tied calls from the
later use back to the borrow, and, where the chains fork, the one of lowest
block and then statement number in MIR, so that the label does not depend on
the order of the search. A
borrow held by no call, or with no later use, has no such label. The help
says to end the borrow first: use the reference before, or take the value out
into a `let` before borrowing it. Errors are ordered by the span of the access,
and those with the same span, message and labels are dropped.

**Across calls (ADR 0111, 0112).** A static or a peripheral is named by any
function, so a callee can reach what its caller lent it, with no reference in
between. A borrow of one is therefore checked against the functions it is lent
to, and against any function called while it is held:

```
static mut COUNT: u32 = 0;
static mut BUF: [u8; 16] = [0; 16];

fn bump(r: &mut u32) {
    COUNT += 1;                         // the same memory as *r
    *r += 1;
}

fn refill() { BUF[0] = 1; }

fn lend() {
    bump(&mut COUNT);                   // error: borrow-conflict-in-call
}

fn held() {
    let r: &mut [u8; 16] = &mut BUF;
    refill();                           // error: it writes BUF
    (*r)[0] = 2;
}
```

During a call, the borrows in use are those "Calls" above says: what the
arguments may hold, and what is held by anything used after the call, the
result of an earlier call that returns a reference among it (ADR 0118): a
`&mut` of a `static mut` passed to `pick(r: &mut u32) -> &mut u32` inside a
`critical` block is in use during a later call made while the result is used
after it, and that call reaching the static is `analysis::borrow-conflict-in-call`. For each
whose place starts at a static or a peripheral, the accesses of the callee, and
of every function the callee reaches through calls, to an overlapping place
conflict with it by the table above: `bump(&mut COUNT)` with `bump` reading or
writing `COUNT`, a `&BUF` lent to a function that writes `BUF`, takes `&raw
mut BUF` or names it in `sym`. An access through the callee's own reference
parameters is an access through the borrow, as in one function: `*r += 1` is
what the borrow is for. These are accepted, as in one function: `f(&BUF)` with
`f` reading `BUF`, `f(&mut S.a)` with `f` touching only `S.b`, a callee that
reaches the static through its reference only, and a borrow that ends before
the call.

- The panic function is **not followed** from a check: it never returns, and the
  only reference it is given is to the check's own `PanicInfo` (ADR 0111,
  0116), so once it runs no borrow is used again. A driver
  `write(u: &mut Uart16550, s: &[u8])` indexing `s` has a check, and a panic
  function that prints through `UART0` does not make `write(&mut UART0, s)` an
  error. A call of the panic function written by name, and a call of another
  function returning `!`, are followed as any call is.
- What is reached through a raw pointer is not followed, nor is code outside the
  program: an `extern fn` reaches nothing, and `sym f` is no call.
- The check does not depend on contexts. It holds in the thread context, in
  handlers and in functions nothing calls, and a conflict of this kind is found
  whatever the shared-static check reported.

`analysis::borrow-conflict-in-call` is one error per call and borrow in use. The
message names the place and what the callee does ("`COUNT` is borrowed during
this call, and the callee reads it"); the primary label is on the call ("`bump`
reaches `COUNT` while it is borrowed"), with a label on the borrow ("`COUNT` is
borrowed `&mut` here"), one on the later use when the borrow is held across the
call, one on each further call of the shortest path to the access ("`g` is
called here"), in their own files when the path crosses files, and one on the
access ("`COUNT` is read here"). The first access in the order of the search is
the one labelled. The help says to pass the reference on instead of naming the
static in the callee, or to end the borrow before the call. The error needs a
program without errors in any body, as the check of shared statics does: it is
reported at `--emit=mir` and every later stage (`--emit=variants` too), after the analyses of one body
passed. Compile-time evaluation runs bodies before this check has seen the
whole program, and runs a conflict as the program says it; the program is
rejected afterwards.

### References in MIR (ADR 0107, 0109, 0112)

`--emit=mir` prints a reference type as `&T`, `&mut T`, `&[T]` or `&mut [T]`,
with `volatile` after `&` or `&mut` for a volatile one (`&volatile T`, `&mut
volatile T`), and a borrow as `&_1` or `&mut (*_2).0`:

```
fn lend(r: &mut u32, mut x: Pair) -> u32 {
    bump(r);                            // _5 = &mut (*_1); call bump(move _5)
    let n: u32 = read(r);               // _6 = &(*_1); _7 = call read(copy _6)
    let m: u32 = *&make().b;            // _8 = call make(); _9 = &_8.1
    bump(&mut x.a);                     // _11 = &mut _2.0; call bump(move _11)
    n + m
}
```

- **Building.** `&place` and `&mut place` are one assignment from the place
  type checking resolved. A value that is not a place is written to a **new**
  local, never a reused temporary, and borrowed from there (`_8 = call make();
  _9 = &_8.1`). A lent argument is `_t = &mut *r` and `move _t`, and the
  conversion of a `&mut` is `_t = &*q`. A borrow is never a simple operand: a
  place argument before it is read into a temporary first, so `first(p.a, &mut
  p)` reads `p.a`, then borrows `p`.
- **Through a reference, and method calls** (ADR 0114). `r.f` and `r[i]` build
  what `(*r).f` and `(*r)[i]` build: one `Deref` projection of the reference.
  A method call builds the call of its explicit form, `Ring::push(&mut r, 7)`:
  the receiver first, a borrow of its place made at the receiver (`_6 = &mut
  _1`, and for a reference `r`, `_3 = &mut (*_1)`, a reborrow), or its value for
  `self`, then the other arguments left to right
  (`_7 = call ring.Ring.push(move _6, const 7_u8)`). Nothing in MIR tells the
  two forms apart.
- **Slices.** A place of type `[T]` is reached by the `Deref` of a slice, raw or
  a reference, or by a sub-slice, and is followed by `Index` or a sub-slice, or
  is the whole place of a `Ref` or an `AddressOf`, which then gives a reference
  to a slice or a raw slice. `Index` applies to an array or a `[T]`; the
  projection `Subslice(from, to)` is dumped `[_8.._9]`, with two `usize` locals,
  and `ConstSubslice(from, to)`, for bounds known to be inside an array, `[0..4]`.
  Through a reference to a slice `(*s)[i]` is `len(s)`, a check of `_i < _n`,
  then the place `(*_1)[_13]`, so it has a path rooted at `s`; through a raw
  slice it stays `(*_a).Offset(_i)`, with no path. `&*s` and `&mut *s` are a
  `Ref` of `*s`, and `&raw const *s` is still a copy of `s`. A sub-slice
  `base[a..b]` is `base`'s length, then `a` and `b` into new locals, the two
  checks `a <= b` and `b <= L` with the cause `IndexOutOfBounds` at the `[`, and
  the place `base[_a.._b]`; a range of an array with two literal bounds in range
  is `ConstSubslice` and has no check. The conversion of a reference to an array
  is one `Ref` of `ConstSubslice(0, N)`: `_6 = &_2[0..4]` for `&buf` converted,
  `&(*_q)[0..4]` for a reference `q` already held, which is lent by it when it is
  a `&mut` variable passed to a call. `len` of a reference to a slice is
  `SliceLen` of the place, which moves nothing, and of a reference to an array
  the constant `N`. A cast from `&[T]` to `*const [T]`, or from `&mut [T]` to
  `*mut [T]`, is a `Cast`.
- **A `&mut` base is read in place.** When a variable `r` of type `&mut T` is
  the base of a place whose index is not simple, as `(*r).buf[(*r).head]`, the
  place is built on `r` itself: `r` is neither moved nor reborrowed to hold the
  base while the index is evaluated, since nothing evaluated before the access
  can assign a reference variable (it is bound once). A `&` base is copied.
- **Calls that return through memory.** When a call has an argument of a
  reference type and its result is returned through memory (ADR 0025, 0075), the
  result goes to a temporary slot that is copied to the destination after the
  call, so that `x = f(&x)` never gives the callee one address as both its
  result and its argument.
- **The validator** (ADR 0095) has T8, which says the message of a failed
  `assert` is an operand of type `&[u8]`, not volatile (ADR 0116; MIR building
  converts what the message converts from, so a `&mut [u8]` has become a
  `&[u8]`), and P5, which says the panic function takes no parameter or one
  thin reference, not a reference to a slice (ADR 0116; the type checker
  decides which one: `ty::panic-param`). It has, for references, T1 (`Deref`
  applies to a reference, giving its referent; `Offset` does not), T5 (the
  type of a borrow is the reference to its place's type with the same
  mutability and the volatility of the place, the place is not a register, a
  `&mut T` does not fit a `&T`, a volatile reference fits only the same
  volatile reference type, a cast goes from a reference to a thin raw pointer
  and never to a reference; for a slice, a `Ref` or an
  `AddressOf` of a place of type `[T]` gives a reference to a slice or a raw
  slice, a reference to a slice fits only its own type, and a `Cast` goes from
  `&[T]` or `&mut [T]` to the raw slice of the same mutability and elements)
  and the rules: R1, a reference
  type is only the type of a local, never reached by another type (not a field,
  a payload value, an array or slice element, a pointee or a referent), nor the
  type of a static; a body's return type may be one, at its top (`_0` of type
  `&T`), and its type reaches no other reference, as for every local (ADR 0118);
  R2, no place that is written,
  borrowed `&mut` or given to `&raw mut` goes through the `Deref` of a shared
  reference; R3, the place of a borrow is a local followed by `Field`,
  `Index`, `ConstIndex`, `Element`, `ConstElement`, `Subslice`,
  `ConstSubslice`, `Deref` and `Offset` projections only; R4, a local
  assigned the address of a static or of a peripheral (`const static S`,
  `const peripheral P`) is a temporary: nothing else writes it, and no `&` or
  `&raw` takes its own place, so that the analyses can read `(*_t)` as the
  static or the peripheral; R5 (ADR 0118), a body whose return type is a
  reference has at most one parameter of a reference type, that parameter
  exists and is a `&mut` when the return type is a `&mut`, and the return type
  is a shared reference that is not volatile when there is none: it is the
  signature rule of type checking, stated for MIR, so that every call of such a
  body has at most one reference argument (the arguments of a call fit its
  parameters exactly, P3) and a body built otherwise fails
  the validator rather than misleading the analysis; U1, a place of type `[T]` is followed only by
  `Index` or a sub-slice, or is the whole place of a `Ref` or an `AddressOf`,
  and no operand, destination, `asm` operand, `SliceAddress`, `SliceLen` or
  `switch` names one. T1 says where `Index`, `Subslice` and `ConstSubslice`
  apply (an array or a `[T]`; a `ConstSubslice` with `from <= to <= N`), S7 and
  T2 that the two locals of a `Subslice` exist and are `usize`. Type checking
  rejects the programs that would break them.
- **The analysis** is `src/analysis/borrows.rs`, run by `check_body` after the
  analysis of moves and, with the analysis of linearity, only on a body that
  passed it; a body with no borrow does no work. It computes which borrows each
  local of a reference type may hold, which locals are live, and which borrows
  are in use at each access, and reports the conflicts above. `Index` of a
  `[T]`, `Subslice` and `ConstSubslice` are each one element step in a path, so
  they overlap every element and sub-slice of the same base and the base. Like
  the analysis
  of moves it runs on the MIR of each body before anything evaluates it, so a
  `const` that calls a function with a conflict reports
  `analysis::borrow-conflict` and nothing from the evaluation. **A call's
  result** (ADR 0118) of a reference type is set to what the call's one
  reference argument held before the call, or to nothing when the call has none;
  `Terminator::Return` reads `_0` when it is a reference, so a borrow it holds is
  in use until the function returns; and, after the fixed points, each site in
  the set of `_0` at a `Return` is classified by its root, as "What a body may
  return" says. The label of a call whose result holds a borrow in conflict is
  found after the fixed points, only for an error, by a walk back over the
  definitions of the local that is read.
- **Statics and peripherals** (ADR 0111, 0112). A static is reached through
  its address, `_t = const static S`, then `(*_t)`; a peripheral the same way,
  with `const peripheral P`. By R4 the analysis reads a place whose base is
  such a temporary followed by `Deref` as rooted at the static or the
  peripheral, so a path's root is a variable, a static or a peripheral, named
  in a label by its path with `::` (`COUNT`, `uart::BUF[_]`, `UART0.thr`).
  `Field`, `Element` and `ConstElement` of a place of a peripheral type are
  element steps, also below a `Deref` of a reference to the type, so two parts
  of one peripheral always overlap; two different peripherals overlap when
  their bytes meet, which `over` allows. A `sym` of a `static mut` or an
  `extern static mut` is a write of the whole static. A `Ref` dumps as `&mut
  (*_9)`, `_9` being the temporary of the static or the peripheral, and
  `&volatile T` and `&mut volatile T` are printed as written.
- **Across calls** is `src/analysis/call_borrows.rs`, run on the assembled MIR
  by `analysis::check` after the check of shared statics, whatever that
  reported. For each `Statement::Call` of a body that holds a borrow rooted at
  a static or a peripheral, it takes the borrows in use during the call (the
  ones the arguments may hold and those held by what is live after it, from the
  fixed points of the borrow analysis) and searches the calls the callee
  reaches, breadth first, in the order of the check of shared statics (the two
  share one walk of the call graph, which differs in its edges: this one follows
  `Statement::Call` only). The first access in that order to an overlapping
  place that conflicts by the table above is the error. A `Terminator::Panic`
  is not an edge, since once the panic function runs no borrow is used again; a
  call of the panic function written by name is. The search is kept per callee.
- **Code generation** lowers a reference as a pointer (`ptr` in LLVM IR), a
  borrow as the address of its place, and keeps in memory a local whose place a
  borrow names, as it does for `&raw`. An access through a volatile reference is
  a volatile access, and a volatile reference to a slice has the layout of the
  volatile raw slice. The evaluator runs a borrow of a volatile place as
  `&raw`, and an access through a volatile reference or a register is
  `eval::volatile-access`. A reference to a slice is the slice
  struct of two words; a place of type `[T]` is lowered to an address and a
  length (the slice's for a `Deref`, `to - from` for a sub-slice), and a `Ref`
  or an `AddressOf` of one stores both. The length is loaded only where it is
  stored, so `(*s)[i]` loads none.

## Functions of a type and methods (ADR 0113, 0114)

```
mod ring {
    pub struct Ring {
        buf: [u8; 8],
        head: usize,
        count: usize,
    }

    impl Ring {
        pub fn new() -> Self {
            Self { buf: [0; 8], head: 0, count: 0 }
        }

        pub fn push(&mut self, b: u8) -> bool {
            if self.count == 8 {
                return false;
            }
            let at: usize = (self.head + self.count) % 8;
            self.buf[at] = b;
            self.count += 1;
            true
        }

        pub fn count(&self) -> usize {
            self.count
        }

        pub fn into_count(self) -> usize {
            self.count
        }
    }
}

use ring::Ring;

fn demo() -> usize {
    let mut r: Ring = Ring::new();
    let ok: bool = r.push(7);               // Ring::push(&mut r, 7)
    let n: usize = r.count();               // Ring::count(&r)
    let same: usize = Ring::count(&r);      // the call written out
    r.into_count()                          // Ring::into_count(r): moves r
}

fn lend(r: &mut Ring, shared: &Ring) -> usize {
    r.push(1);                              // Ring::push(&mut *r, 1): lent for the call
    shared.count() + r.count()
}
```

A **function of a type** is a function written in an `impl` block and
belonging to a struct, an enum or a peripheral type. A driver groups its
functions with its type, and its callers write `Ring::new()` and `r.push(1)`
instead of naming the module and the function. A function of a type is a
function: MIR, compile-time evaluation, code generation and the C ABI see one
whose first parameter is the receiver, as if it were written `fn push(r: &mut
Ring, b: u8)`. It may be an `unsafe fn` (`pub unsafe fn`), and a call to it,
written `Ring::f(..)` or `r.f(..)`, is an unsafe operation (ADR 0119, see
"`unsafe`"); `unsafe` before the `impl` itself is `parser::misplaced-unsafe`.
A type made by a function has no `impl` block: its functions are written inside
its expression, and are generic over the arguments of the type (see "Types made
by functions").

**`impl` blocks.**

- `impl Name { fns }` is an item. `Name` is one name, never a path, and must
  name a **struct** (a bit-field struct too), an **enum** or a **peripheral
  type** (a cluster's type too) **declared in the module of the `impl`**: not
  one brought in with `use`. Anything else, a built-in type, `Option`, a type
  of another module, a constant, a static, a peripheral such as `UART0` rather
  than its type, a function or a module, is `resolve::impl-type`; a name that
  names nothing is `resolve::unknown-type`. Either is reported once, at the
  name, and the functions of the block are not lowered, so that their `Self`
  and `self` give no further error.
- A type may have **several** `impl` blocks, in its module, in any order, as
  items may be in any order.
- An `impl` takes no `pub` (`parser::misplaced-pub`) and no attribute
  (`resolve::misplaced-attribute`), and inside a function body it is
  `parser::local-impl`, as `mod` and `use` are. `core` may have `impl` blocks
  for its own types, under the same rules.
- Between its braces are **functions with a body** only: `fn` and `pub fn`,
  with the attributes `#[align(N)]`, `#[naked]` and `#[stack(N)]`, and
  `comptime fn`, which takes none of those (see "Compile-time functions"). Any
  other item, an `extern fn`, an `entry fn`, a `panic fn` or an `interrupt fn`
  is `parser::impl-item`; `#[export]` on a function of a type is
  `resolve::misplaced-attribute` (C calls a function of a type through a plain
  `#[export]` function that calls it).
- The functions of the type are **not items of the module**: the module's
  namespace does not hold them, and a single name never names one. Each type
  has a namespace of its functions, shared, for an enum, with its variants
  (`Mode::Run` and `Mode::parse`): two functions of a type with one name, in
  one `impl` or in two, or a function and a variant, are
  `resolve::duplicate-item`. A function may have the name of a field: `x.count`
  is the field and `x.count()` the function.
- An `impl` must be in the module of its type: a driver cannot add functions to
  a type another module declares, such as a peripheral type that `erebos svd`
  generates; it wraps the calls in functions of its own.

**Receivers.** A function of a type whose first parameter is written in one of
these four forms has a **receiver**, and is a **method**:

| Written | Parameter | Type |
|---------|-----------|------|
| `self` | `self` | `Self` |
| `mut self` | `self`, assignable | `Self` |
| `&self` | `self` | `&Self` |
| `&mut self` | `self` | `&mut Self` |

- The receiver is the **first parameter**, written without a type, which comes
  from the `impl`; it is an ordinary parameter, a local named `self`. The rules
  of parameters hold: a reference receiver is bound once (it is not `mut`), and
  `self` by value of a peripheral type is `ty::peripheral-by-value`, so the
  methods of a peripheral type take `&self` or `&mut self`.
- `self` by value moves the value, or copies it if the type is copy. It is how
  a method consumes a linear value: `fn wait(self) { ...; end(self); }`.
- A receiver that is not the first parameter, or is in a function that is not
  in an `impl`, is `parser::misplaced-self`. The other forms, `self: Ring`,
  `&volatile self` and `&&self`, are not receivers and are
  `parser::unexpected-token`: there is no volatile receiver.
- A function of a type without a receiver, such as `new`, is called `T::f(...)`
  only.

**`Self`.** Inside an `impl`, `Self` is its type, wherever the type's name
could be written: in signatures and bodies, as a type (`-> Self`, `&mut Self`,
`*const Self`), in a struct literal (`Self { .. }`) and before `::` (`Self::new()`,
`Self::Run` for an enum). `Self` outside an `impl`, and `self` in an
expression of a function that has no receiver, are `resolve::unknown-self`.

```
enum Mode: u8 {
    Idle = 0,
    Run(u32) = 1,
}

impl Mode {
    fn start(n: u32) -> Self {
        Self::Run(n)
    }

    fn parse(n: u32) -> Self {
        if n == 0 { Self::Idle } else { Mode::start(n) }
    }

    fn is_run(&self) -> bool {
        match *self {
            .Run(_) => true,
            .Idle => false,
        }
    }
}
```

**Naming a function: `T::f`.**

- A path whose segment names a struct, a bit-field struct or a peripheral type,
  followed by `::`, names a function of that type with its next segment, which
  ends the path: `Ring::new()`, `ring::Ring::new()`, `Self::new()`. Before an
  enum the next segment is a variant or a function.
- **Every** function of a type is callable so, methods included, with the
  receiver passed as the first argument, of exactly its parameter's type:
  `Ring::push(&mut r, 1)`, `Ring::count(&r)`. This is an ordinary call, and
  nothing is borrowed for it.
- A function of a type is named in a call, and in the `sym` operand of an
  `asm` (`sym Ring::push`, which is its symbol). It is a function like any
  other: there are no function values, and it may run at compile time, as the
  initializer of a `static` does: `static mut R: Ring = Ring::new();`.
- A segment after a type that names no function (and, for an enum, no variant)
  is `resolve::unknown-function` in a call, saying in which type it was looked
  up, and the error of its position elsewhere. A function of a type named
  where a type, a value or a pattern is expected (`let x: Ring::new`, `Ring::new`
  as a value) is the error of that position, with a label calling it "a
  function of `Ring`". A segment after a name that is neither a module, an
  enum nor a type that may have functions is `resolve::not-an-enum`.
- A `use` cannot name a function of a type (`resolve::use-type-function`), as
  it cannot name a variant: the type is always written, `Ring::new()`, or
  `use ring::Ring;` first.

### The call `x.f(args)` (ADR 0114)

`x.f(a, b)` calls the function `f` of the type of `x`, passing a receiver made
from `x`, then `a` and `b`. What `f` does to `x`, whether it moves, copies or
borrows it, and mutably or not, is in `f`'s signature and not written at the
call.

1. **The type.** If the type of `x` is a reference, `&T`, `&mut T` or a
   volatile one, the type is its referent `T` and the **receiver place** is
   `*x`; otherwise the type is that of `x` and the receiver place is `x`. One
   level only, since a reference never refers to a reference. A raw pointer is
   never followed: `p.f()` is an error whose help writes `(*p).f()`.
2. **The function.** `f` is looked up among the functions of that type. A type
   that has none, or none named `f`, is `ty::unknown-method`; when the type
   has a field named `f` the help says that a field is not called, and on a
   slice or an array `x.len()` gets the help that the length is the built-in
   `len(x)`. A function without a receiver is `ty::not-a-method`, whose help
   writes `T::f(...)`. A function not visible where the call is written is
   `ty::private-method`, pointing at the call and at the function.
3. **The receiver.** With `P` the receiver place, the first argument is:

   | Receiver | First argument |
   |----------|----------------|
   | `self`, `mut self` | `P`, moved or copied |
   | `&self` | `&P` |
   | `&mut self` | `&mut P` |

   exactly as if it were written there, so every rule of those expressions
   holds, with its code. `&mut P` of a place that cannot be written (a `let`
   without `mut`, a `static`, a place through a `&T`) or of a value that is not
   a place is `ty::mut-borrow-of-immutable`; `&P` of a value that is not a
   place borrows a local of its own; `P` of a non-copy type through a reference
   is `ty::move-out-of-place`; `&mut P` of a `static mut` is a borrow of it,
   with the rules of "References to a `static mut`"; `&mut UART0` of a
   peripheral is a reference to its type.
4. **The arguments** are checked against the other parameters as in any call;
   `ty::wrong-arg-count` counts them without the receiver.

So `r.push(1)` with `r: Ring` is `Ring::push(&mut r, 1)`, and with `r: &mut
Ring` it is `Ring::push(&mut *r, 1)`, a reborrow that lends `r` for the call.
`UART0.putc(b'x')` is `Uart16550::putc(&mut UART0, b'x')`, and inside a method
`self.push(b)` reborrows `*self`.

```
peripheral Uart16550 {
    write thr: u8 at 0x0,
    read lsr: Lsr at 0x5,
}

struct Lsr: u8 {
    pub data_ready: bool at 0,
    pub thr_empty: bool at 5,
}

impl Lsr {
    fn can_send(self) -> bool {
        self.thr_empty
    }
}

peripheral UART0: Uart16550 at 0x1000_0000;

impl Uart16550 {
    fn ready(&self) -> bool {
        self.lsr.can_send()                 // `self` by value: one read of the register
    }

    fn putc(&mut self, byte: u8) {
        while !self.ready() {}
        self.thr = byte;
    }
}

fn hello() {
    UART0.putc(b'h');                       // Uart16550::putc(&mut UART0, b'h')
}
```

- **Registers.** A register keeps no address (see "Peripherals"), so a method
  of a bit-field struct called on a register, `UART0.lsr.can_send()`, works
  with `self` by value: one volatile read of the register, then a copy. With
  `&self` or `&mut self` it is `ty::register-address`, whose help says that a
  method taking `self` by value reads a register, and a bit field of a register
  is `ty::bit-field-address`, as for `&`. A register reached through a pointer
  or a reference is still a register. Bit-field structs are copy, so `self` by
  value is the natural receiver of their methods; on one held in a variable
  every receiver works.
- **Volatile places.** `&P` and `&mut P` of a volatile place are volatile
  references, which no receiver takes: a method called through a volatile
  reference, or on a volatile place, is `ty::mismatched-types`, with a help
  saying that a method has no volatile receiver.
- **Linear values.** A method taking `self` consumes a linear value, and the
  value is moved at the call, so a use after it is `analysis::use-after-move`:
  `t.wait()` and then `t.wait()` again.

**Order, and the borrow check.** The receiver is the first argument, and the
arguments run left to right (see "Evaluation order"): `x` runs first, and its
borrow is taken there, before the other arguments. The borrow check sees the
call as written with the receiver explicit: a borrow of `P`, made where `x` is
written and lent to the call, in use until it returns. There is **no two-phase
borrow**, so an argument that reads the receiver while a `&mut` borrow of it
is in use is `analysis::borrow-conflict`, with the borrow labelled at the
receiver. `v.push(v.len())` and `self.set(self.get() + 1)` are written with a
`let` that splits them:

```
struct Counter {
    n: u32,
}

impl Counter {
    fn get(&self) -> u32 {
        self.n
    }

    fn set(&mut self, v: u32) {
        self.n = v;
    }

    fn bump(&mut self) {
        let next: u32 = self.get() + 1;
        self.set(next);
    }

    fn bump_wrong(&mut self) {
        self.set(self.get() + 1);           // error: analysis::borrow-conflict
    }
}
```

**Names.**

- A function of a type may have the name of a built-in function or type (`end`,
  `len`, `assert`, `slice`, `u32`, `Option`): it is named only after `T::` or
  `x.`, so `end(x)` written alone is still the built-in, and `t.end()` or
  `Transfer::end(t)` the function of the type.
- `_start` and the names starting with `__` stay reserved
  (`resolve::reserved-name`). `llvm` is reserved for a struct, a bit-field
  struct, an enum and a peripheral type of the root module, as for a module
  there, whether or not it has functions (see "Symbols").
- In diagnostics and in the `hir` and `typeck` dumps a function of a type is
  shown by the path of its type and its name, `ring::Ring::push`, and
  `Ring::push` for a type of the root module. The functions of a type come in
  the order of their `impl` blocks, blocks ordered by file and offset, and
  within a block as written. The `typeck` dump shows a method call as `method
  ring::Ring::push (&mut self)`, and marks a receiver that is a reference, as
  any base dereferenced for a field or an index, with `, dereferenced`.

```
struct Config {
    baud: u32,
}

impl Config {
    fn len(&self) -> u32 { self.baud }
    fn end(self) -> u32 { self.baud }
}

fn names(c: Config) -> u32 {
    let a: u32 = c.len();
    let n: u32 = len(&b"abc") as u32;      // the built-in
    a + n + c.end()
}
```

**Visibility.** A function of a type without `pub` is visible in the module
that declares the type and in that module's descendants, as a private item is.
One with `pub` is visible wherever the type is reachable, and only there, so a
module keeps the operations of its private types to itself: `m::make().f()`
is `ty::private-method` when `m`'s type is private, whether or not `f` is
`pub`. `T::f` is usable where each segment is visible, `f` included, else
`resolve::private-item`, pointing at the use and at the function; `x.f()` is
judged the same way, with `ty::private-method`. As for other items, visibility
is checked where a name is used, never in signatures, and changes no symbol.

**Symbols.** The symbol of a function of a type is the path of its type joined
by dots, then its name: `push` of `Ring` in module `ring` is `ring.Ring.push`,
and of a `Ring` of the root module `Ring.push` (see "Symbols"). A type and a
module of one name cannot share a module's namespace, so such a symbol never
equals the symbol of an item or of another function of a type.

**Getters and chaining (ADR 0118).** A method may return a reference (see
"Returning a reference"), so a getter returns a reference to a part of `self`,
`fn buf(&self) -> &[u8; 8]` or `fn slot(&mut self, i: usize) -> &mut u8`, and a
part of a non-copy type has one. A getter of a value that is copy and that the
caller wants copied still returns the copy: `fn count(&self) -> usize`. The
result is tied to the receiver, the method's one reference parameter, so the
receiver is borrowed for as long as the result is used (see "The borrow
check"). A method `&mut self -> &mut Self` returns `self`, and a call on its
result is a call on a receiver that is a reborrow of that result (the base of a
method call may be any expression of a reference type), so one expression
configures a driver, and the receiver is borrowed until the last call of the
chain returns:

```
struct Config {
    rate: u32,
    parity: u8,
}

impl Config {
    fn baud(&mut self, rate: u32) -> &mut Self {
        self.rate = rate;
        self
    }

    fn parity(&mut self, p: u8) -> &mut Self {
        self.parity = p;
        self
    }
}

fn setup(cfg: &mut Config) {
    cfg.baud(115200).parity(2);             // Config::parity(Config::baud(&mut *cfg, 115200), 2)
}
```

A method of a peripheral type may return a reference to one of its clusters,
`fn timer(&mut self, i: usize) -> &mut Timer { &mut self.timer[i] }`, a
reborrow through the receiver that the caller borrowed where it named the
peripheral (`DUAL.timer(1).load = 5;`). A register keeps no address
(`ty::register-address`), so no getter returns one, and no function returns a
reference to a named peripheral (`analysis::returned-borrow`).

```
#[linear]
struct Transfer {
    channel: u32,
}

impl Transfer {
    fn start(channel: u32) -> Self {
        Transfer { channel: channel }
    }

    fn wait(self) -> u32 {
        let c: u32 = self.channel;
        end(self);                          // the built-in; `self.end()` would be a method
        c
    }
}

struct Counter {
    n: u32,
}

impl Counter {
    fn new() -> Self {
        Counter { n: 0 }
    }
}

static mut TICKS: Counter = Counter::new();     // a function of a type runs at compile time

fn run() -> u32 {
    Transfer::start(1).wait()
}
```

**What there is not.** No `impl` outside the module of its type; no two-phase
borrow of the receiver (`ring.slot(ring.count())` is a conflict, written with
a `let`); no volatile receiver; no associated constants or types; no functions
of `Option`, `Result`, arrays or built-in types, and no generic types; no
method returning a reference that is stored (`-> Option(&T)`, see "Returning a
reference").

## Layout (ADR 0022, 0039)

| Type | Size | Alignment |
|------|------|-----------|
| `u8 i8 bool` | 1 | 1 |
| `u16 i16` | 2 | 2 |
| `u32 i32 usize isize`, thin pointers, references to sized types | 4 | 4 |
| `u64 i64` | 8 | 8 |
| slices (`*const [T]`, `*mut [T]`), references to slices (`&[T]`, `&mut [T]`) | 8 | 4 |
| `[T; N]` | `N * size(T)` | `align(T)` |
| an enum without payloads on the integer type `T` (ADR 0035) | `size(T)` | `align(T)` |
| a bit-field struct on the integer type `T` (ADR 0059) | `size(T)` | `align(T)` |
| an enum with payloads (ADR 0039), `Option(T)` and `Result(T, E)` (ADR 0045) | the largest variant's size, rounded up to the alignment | the largest variant's alignment |
| `()` | 0 | 1 |

`[T]`, `!` and peripheral types have no layout a program can ask for (see
"Types"); a peripheral type's registers, register arrays and clusters are
placed at their offsets, and it has an extent and an alignment instead
(see "Peripherals"). Each
variant of an enum with payloads is laid out as a struct of its tag and its
payload values (see "Enums"). A bit-field struct's fields have no byte
offset (`offset_of` of one is `ty::bit-field-offset`); the struct itself
may be a field of an ordinary struct, laid out as its integer, and its C
twin is that integer type (`tests/c_layout.rs` checks a struct holding
them).

A struct's fields are laid out **in declaration order**, never reordered:
each at the next offset that is a multiple of its alignment. The struct's
alignment is its largest field alignment (1 with no fields), and its size
is rounded up to a multiple of it. This matches the target's C ABI for the
types C has; `tests/c_layout.rs` checks it against clang. Padding bytes have
unspecified values.

- `size_of(T)`, `align_of(T)` and `offset_of(T, field)` are `usize`
  constants; their argument is a type.
- `#[packed]` before a struct removes padding and gives it alignment 1.
- `#[align(N)]` before a struct raises its alignment to `N`, a power of two
  not below the natural alignment, and rounds its size up to `N`. An `N`
  that fails to evaluate or to type check, or is `ty::invalid-align`, is
  reported once, and the struct then counts as erroneous, as does every
  type that reaches it (see "Failed lengths and alignments"). Before a
  static, it raises the static's alignment by the same rules, without
  changing its size; there, an `N` in error leaves the type's alignment
  (see "Statics").
- `#[align(N)]` before a function with a body (a plain, naked, entry, panic
  or handler function; ADR 0087) says that its first instruction, when the
  function is in the object, is at a multiple of `N`: LLVM may align it
  further, never less. `N` is computed at compile time as for a struct or a
  static, a power of two up to the same limit, or `ty::invalid-align`; a
  function has no natural alignment in the language, so `#[align(1)]` is
  valid and changes nothing. An `N` in error is reported once and leaves the
  function without alignment. The attribute takes effect only where the
  function is emitted: on one that LLVM inlines and drops, which has no
  address, or that runs only at compile time, it has none and no diagnostic.
  `#[export]` or a `sym` operand keeps the function. Given twice it is
  `resolve::duplicate-attribute`, on an `extern fn` it is
  `resolve::misplaced-attribute`, and `#[packed]` stays misplaced on a
  function. `--emit=mir` shows it on the line before the function, and
  `--emit=llvm-ir` as the function's `align`.
- `#[copy]` before a struct (not a bit-field struct) or an enum with payloads
  declares it copy, or copy when its condition holds with `#[copy(e)]`, and
  may go with `#[packed]` and `#[align(N)]`. It changes
  neither the layout nor how the type crosses calls (see "Copies and moves").
- `#[linear]` before a struct (not a bit-field struct) declares it linear, and
  may go with `#[packed]` and `#[align(N)]`, not with `#[copy]`. It changes
  neither the layout nor how the type crosses calls (see "Linear values").
- `#[packed]` and `#[align(N)]` cannot be combined, and a packed struct
  cannot contain a type with `#[align(N)]`, at any depth: through fields,
  array elements or payload values.
- Every object is placed at an address aligned for its type, including
  over-aligned locals, except inside a packed struct.
- A place reached through a field of a packed struct, at any depth, may be
  misaligned. It is read and written with misaligned accesses; taking its
  address with `&raw` is an error when its type needs alignment.
- Zero-sized types (`()`, `struct Empty {}`, `[T; 0]`) occupy no memory.
  Their addresses are aligned but otherwise unspecified, and may coincide
  with other objects'.
- A `bool` in memory is a byte: storing writes 0 or 1, and any nonzero byte
  reads as `true`.

## Compile-time execution (ADR 0027, 0029, 0030)

The compiler runs ordinary Erebos code wherever a value must be known
before the program runs. Any function can be called there; whether it can
run is found out by running it.

```
const BAUD: u32 = 115_200;
const DIVISOR: u32 = clock_hz() / (16 * BAUD);
const UART: *mut volatile Uart = 0x1000_0000 as *mut volatile Uart;
const CRC_TABLE: [u32; 256] = crc_table(0xEDB8_8320);

comptime {
    assert(size_of(Header) == 7);
}

fn f() -> u32 {
    let d: u32 = comptime baud_divisor(48_000_000, BAUD);
    d
}
```

- **`const` items** have an explicit type, which must be copy
  (`ty::non-copy-constant`), and any initializer. A constant
  is a value, not a place: it has no address (`&raw const` of it, or of
  any element or field of it, is an error) and cannot be assigned. Using it
  whole copies it; indexing it or reading a field reads only that part,
  straight from read-only data. Every constant is evaluated, used or not.
  `const` inside a function is an error; use `let x: T = comptime ...;`.
  A constant of type `type` is a type alias (see "Types as values and generic
  functions").
- **The initializers of statics** run at compile time too (see "Statics").
- **`comptime expr`** evaluates `expr` at compile time. Like `return`, it
  covers the whole expression to its right: `comptime f(1) + y` is
  `comptime (f(1) + y)`; write `(comptime f(1)) + y` to limit it. It passes
  the expected type through. Its value is a value like the call it
  replaces, not a place, and of a copy type (`ty::non-copy-constant`). The
  variables it declares exist only while it is evaluated, so they may have a
  type that the program that runs cannot hold (`comptime { let t: type = u8;
  is_integer(t) }`); so do those of the argument of a `comptime` parameter.
- **`comptime { ... }`** items run their block when the program is
  compiled, typically for checks with `assert`.
- **`assert(cond)`** and **`assert(cond, msg)`**, built in: at run time a
  false condition calls the panic function; at compile time it fails the
  compilation (`eval::assertion-failed`). See "Messages in `assert`".
- **Values required at compile time:** array lengths, repeat counts
  (`[v; N]`), the argument of `#[align(N)]`, the values of a `memory`
  block (see "Memory maps"), and the offsets of registers and addresses
  of peripherals (see "Peripherals") are `usize` expressions, such as
  `[u8; 2 * SECTOR]`; the bit positions of bit fields are `u32`
  expressions, and their defaults values of the field's type (see
  "Bit-field structs"). Two array types are the same when their lengths
  have the same value; diagnostics show the value.
- Also required at compile time (ADR 0125, 0126): a type written as an
  expression in a type position (`let r: Reg(true)`, which may name constants
  and the `comptime` parameters of the function it is in), and the argument of a
  `comptime` parameter in a call (`max(u32, x, y)`, `fill(u8, 16, &mut buf,
  0)`), which names no variable (`ty::not-comptime`). A call of a function
  with `comptime` parameters, at compile time as at run time, calls the
  instance for those arguments (see "Types as values and generic functions").
  So is the condition of an `if comptime`, which, as such an argument, is
  evaluated while its body is checked (ADR 0143, see "`if comptime`"). So is
  each requirement of a `where` (ADR 0149, see "Requirements").
- A function declared `comptime fn` is called only in these places and in
  compile-time bodies (ADR 0147, see "Compile-time functions").

What runs at compile time follows the target exactly (32-bit `usize`,
wrapping arithmetic, the layouts above), and cannot:

- use the enclosing function's variables (`ty::not-comptime`), nor `return`
  or `?` out of it (`resolve::return-in-comptime`);
- access memory through a volatile pointer, or a register however it is
  reached (`eval::volatile-access`), call an `extern fn`, or read or write
  through a pointer made from an integer (computing an address from one,
  as in `&raw mut (*UART).ctrl`, is fine; `&raw mut UART0` is such a
  pointer, see "Peripherals");
- read or write a `static mut` (`eval::static-mut`), whose value is only
  known at run time, or an `extern static` (`eval::extern-static`), defined
  outside the program; taking the address of either is fine;
- write a `static` or a byte string (`eval::read-only-write`);
- convert a pointer into an object to an integer, or read its bytes as
  one, since its address exists only after linking, or copy or overwrite
  only some of a pointer's bytes (`eval::pointer-to-int`);
- compare pointers whose run-time answer is not known (see "Comparing
  pointers" below);
- compare, or access memory through, a pointer to a variable of a call
  that has returned (`eval::dangling-pointer`); copying it is fine;
- read bytes never written, such as the padding of a variable, or the
  bytes of an enum with payloads outside its variant's tag and payload
  (in a `static` or a constant those read as zero, as in the object
  file);
- call the panic function, explicitly or through a failed check; the panic
  function's body never runs at compile time;
- run more than 10,000,000 steps (MIR statements and terminators) or nest
  more than 256 calls. Each evaluation has its own budget.

A value that needs itself, directly or through other items, is a
`ty::cycle`; reading a `static` asks for its value, but taking its address
does not. Data the compiler emits has zero padding, so builds are
reproducible byte for byte.

### Failed lengths and alignments (ADR 0048, 0058)

```
const N: usize = 1 / 0;
struct Broken { x: [u8; N], y: u32 }

#[align(3)]
struct Odd { x: u32 }

enum E: u8 { A(*const Broken) = 0, B = 1 }
```

A **failed value** is an array length, or the argument of `#[align(N)]`
before a struct, that is reported in error, whatever the error: a failed
evaluation (a division by zero, a failed `assert`, the step limit, a
`ty::cycle`), a type error (`[u8; true]`, a length of type `u32`), or, for
an alignment, `ty::invalid-align` (not a power of two, as `#[align(3)]`,
too large, or below the struct's natural alignment, as `#[align(2)]`
would be on `Odd`). The error is reported once, where the value is
written. The condition of `#[copy(e)]` that is reported in error is a failed
value of its type too (see "Which types are copy"), and so is any of these in
a type made by a function, in the instance whose arguments make it fail:
that instance's type reaches a failed value, and the others do not.

A register's offset, a register's type in error and a peripheral's
address are failed values too (ADR 0058): an offset or an address whose
evaluation fails or that is no `usize`, and a register type that is `!`,
`[T]`, reaches a failed value, or is `ty::register-type` (see
"Peripherals", which also says when a register type reaching a failed
value is reported). So are the `step` and the array length of a register
array or a cluster array in error, and a cluster whose type reaches a
failed value (ADR 0064). So are the bit positions and field types of a
bit-field struct in error, and fields whose bits are reversed, outside
the integer or too narrow or wide for their type (ADR 0059, 0062; see
"Bit-field structs"). A register whose bit-field struct type fails keeps
its width: its peripheral type does not fail with it, and only bodies
using that register are left out.

A type **reaches** a failed value when it is, or contains at any depth, an
array whose length failed, a struct whose alignment failed, a bit-field
struct with a failed value, or a peripheral type with a failed offset or
register type: as a field, an array element, a payload value, a type
argument, or behind a pointer or a slice. `[u8; N]`, `Broken`, `Odd`,
`*const Broken`, `*const [Odd]` and `Option(*const Broken)` all reach one.
So does a peripheral type that contains itself through clusters, whose
`ty::infinite-size` explains it (see "Peripherals").
Such a type counts as erroneous, as one containing `!` does (see "Types"),
and so does a peripheral whose type reaches a failed value or whose
address failed:

- **Type errors are still reported.** Code using the type is type checked
  to the end, and reports its own errors: with `p: *const Broken`,
  `let q: *const Broken = 0 as *const u8;` is `ty::mismatched-types` and
  `(*p).z` is `ty::unknown-field`. Only what depends on the type's
  variants or layout reports nothing: a `match` on an enum that reaches a
  failed value is not checked for exhaustiveness or dead arms, and its
  payload patterns are checked against an erroneous type, so neither
  `match e { E::B => 0 }` nor a pattern `E::A(let v: u32)` is an error
  (see "`match`"); `?` with such an operand or return type checks nothing
  (see "The `?` operator"). A type that is itself in error, such as
  `[u8; N]`, reports nothing anywhere: `let a: [u8; N] = 5;` is no error.
- **Layout queries have no value.** `size_of`, `align_of` and `offset_of`
  of such a type have none, `size_of(*const Broken)` included, although a
  pointer's size does not depend on its pointee. What is computed from
  them is not evaluated and reports nothing: a constant, an `assert`, a
  variant's value, and another length or alignment, which then fails in
  turn, so that `struct V { a: [u8; size_of(Broken)] }` and
  `#[align(align_of(Odd))] struct U { x: u8 }` reach a failed value too,
  without an error of their own.
- **Code reaching it is not built.** A body (a function, the initializer
  of a constant or a static, a `comptime` expression or block) is not
  lowered to MIR when its return type, a parameter or local, the type of
  one of its expressions, or the operand of a `size_of`, `align_of` or
  `offset_of` in it reaches a failed value, or when it names an erroneous
  peripheral, all of this in the code that was checked: what a branch not
  taken of an `if comptime` holds does not count. It is then neither run at
  compile time nor checked for the
  values known at compile time (see "Checks on values known at compile
  time"): `7 / 0` in a function taking a `*const Broken` reports nothing,
  nor does a constant that calls it. Such errors appear once the failed
  value is fixed.
- **Errors that hold whatever the value are kept.** A type containing one
  that reaches a failed value is still checked, with a failed length
  counted as 0 and a failed alignment as the struct's natural one, the
  least either can be, so that each error found would be one whatever the
  value: a `#[packed]` struct containing a type with `#[align(N)]`, failed
  or not (`ty::aligned-in-packed`), an `#[align(N)]` below the alignment
  of a field that reaches a failed value (`ty::invalid-align`, as
  `#[align(2)] struct W { o: Odd }`), and a type too large
  (`ty::too-large`): an array, as `[Broken; 0x4000_0000]`, `Broken` being
  at least 4 bytes, and a struct, an enum or an `Option` or `Result` that
  grows too large from those least sizes. Each is reported where it would
  be for any other type.

The `#[align(N)]` of a static is no failed value: it is part of no type.
One in error is reported, and the static keeps the alignment of its type
(see "Statics"). Nor is that of a function (see "Layout"): one in error is
reported, and the function has no alignment.

Since whether a body is built depends on the lengths and alignments of
the types it mentions, behind pointers too, a length or alignment of `S`
computed by a function that takes a `*const S` is a `ty::cycle`, although
the layout of `S` does not depend on that function:

```
const N: usize = f(0 as *const S);
fn f(p: *const S) -> usize { 4 }
struct S { x: [u8; N] }
```

This is kept (ADR 0134): it is the documented behaviour, for the types made by
functions as for declared ones, and a program that meets it computes the length
from something else. A made struct whose length is computed by a function over
a `*const Self`, an `#[align(N)]` or a `#[copy(e)]` condition likewise, is
`ty::cycle` in its instance. The cycle needs a member computed by a function
over a pointer to the type it belongs to: a type that names itself through
`*const Self` is no cycle, and neither is `#[copy(is_copy(T))]` with a `T` that
points back at the type, since whether a type is copy reads its condition and
nothing else.

For the same reason, a register's offset whose computation names a
pointer to its own peripheral type, as `read status: u32 at (0x4 as *mut
Regs) as usize` in `Regs`, is a `ty::cycle`, whichever of the offset and
the type's layout is computed first (see "Peripherals").

### Pointers in results (ADR 0030)

A result (a constant, the initial value of a static, a `comptime` value)
may hold pointers and slices into statics, `extern static`s and byte
strings. Their addresses exist only after linking: the data the compiler
emits holds them as relocations the linker fills in. So statics may point
at each other:

```
struct Node { next: *const Node, value: u32 }
static A: Node = Node { next: &raw const B, value: 1 };
static B: Node = Node { next: &raw const A, value: 2 };
```

- A pointer must point into its object or one past its end, and a slice
  must lie wholly inside its object; anything else is
  `eval::pointer-out-of-bounds`. An `extern static` is exempt: its declared
  size need not be its real one, so a pointer or slice into one may have
  any offset and length.
- A pointer into memory the evaluation itself created (its variables) is
  `eval::pointer-escapes`.

### Comparing pointers (ADR 0030)

A comparison at compile time gives the answer it would have at run time,
or is an error (`eval::pointer-compare`) where that answer is not known:

- Pointers into **the same object** compare by offset with `==` and `!=`.
  `<`, `<=`, `>` and `>=` are answered only when both offsets are between 0
  and the object's size, inclusive; outside, the address may have wrapped.
- Pointers into **different objects** are known to differ (`==` is false,
  `!=` true) only when both point strictly inside their objects, and
  neither object is a byte string or an `extern static`. Every other
  comparison between different objects is an error: any ordering, and `==`
  or `!=` when either pointer is one past the end of its object, either
  object has size zero, or either is a byte string or an `extern static`.
  At run time those may be equal: one object may start where another ends,
  byte strings may share memory, and two `extern static`s may name the
  same object.
- Pointers made from integers compare by address. Comparing one with a
  pointer into an object is an error.

### Messages in `assert` (ADR 0031, 0053, 0116)

```
comptime {
    assert(size_of(Header) == 7, &b"Header must match the wire format");
}
assert(n < 4, &buf[0..len]);
```

- The message is a `&[u8]`, or a reference that converts to one: a `&[u8;
  N]` (`&b"..."`), a `&mut [u8]` or a `&mut [u8; N]` (see "Slices behind
  references"). Anything else is `ty::mismatched-types`: a `&[u32]`, a
  `&volatile [u8]` (an `assert` message is not read volatile) and a raw
  `*const [u8]`. For a raw slice or a pointer to an array of `u8` that is not
  volatile, the error has a help naming the form to write: `&b"..."` for
  `&raw const b"..."`, `&p` for `&raw const p` or `&raw mut p` of another
  place, and `&*msg` for any other expression, which makes a reference from
  it. When the message is a block, an `if` or a `match`, the help is on the
  tail or the branch that is wrong, as it is on the message itself.
- The message is a use of the reference for the borrow check: its borrow is
  in use until the panic function is called, on the failing path only. A
  message that borrows a place a `&mut` in use also reaches is
  `analysis::borrow-conflict`, and one that borrows a `static mut` is a place
  of the rule of shared statics.
- The message runs **only when the condition is false**, like the right
  operand of `||`: an exception to the left-to-right order of arguments.
- At compile time, `eval::assertion-failed` shows the message: printable
  ASCII as it is, other bytes as `\xNN`. A message that cannot be read
  reports that error instead.
- At run time, when the panic function takes a `&core::PanicInfo`,
  the message reaches it as the `message` field, cast to a `*const [u8]`
  (ADR 0053, 0116, see "Panic information"). When it takes no parameter, the
  message is still evaluated, and dropped, before it is called: what runs
  before the panic function does not depend on its signature.

## Types as values and generic functions (ADR 0124 to 0127, 0143 to 0149)

`type` is the type of types. A type is written as an expression wherever a value
is expected, a function may return one, and a function with `comptime`
parameters is **generic**: each distinct set of arguments is an **instance**,
type checked and compiled as an ordinary function, and arguments are never
inferred (ADR 0008). This is the Zig model: there is no trait system, no
generic declaration form and no `impl` with parameters. A generic function may
state what its arguments must satisfy with `where`, checked at each call (see
"Requirements").

```
const Word: type = u32;                         // a type alias

fn Reg(wide: bool) -> type {                    // a type function
    if wide { u32 } else { u16 }
}

fn max(comptime T: type, a: T, b: T) -> T {     // a generic function
    if a > b { a } else { b }
}

fn fill(comptime T: type, comptime N: usize, buf: &mut [T; N], v: T) {
    let mut i: usize = 0;
    while i < N {
        (*buf)[i] = v;
        i += 1;
    }
}

fn main_part(buf: &mut [u8; 16]) {
    let w: Word = max(u32, 3, 9);               // the instance `max(u32)`
    let r: Reg(false) = 7;                      // a `u16`
    fill(u8, 16, buf, 0);                       // the instance `fill(u8,16)`
}
```

### `type` and types written as expressions (ADR 0125)

`type` is a keyword and a type. A value of type `type` is a type, compared as
types are: after array lengths are computed, `[u8; 4]` and `[u8; 2 + 2]` are
one type, and a type alias is the type it denotes. `type` is a **copy** type
(see "Which types are copy"), so a constant of type `type` is read, and a
`comptime T` passed on, as often as needed.

These expressions have type `type`, and their value is the type they denote:

| Expression | The type it denotes |
|---|---|
| a path naming a struct, bit-field struct, enum or peripheral type; a built-in type name (`u8`, `bool`, ...); `Self` where it names a type | that type |
| a path naming a constant of type `type`, or a `comptime` parameter of type `type` | its value |
| `type` | the type `type` |
| `*const e`, `*mut e`, `*const volatile e`, `*mut volatile e` | the raw pointer to `e` |
| `&e`, `&mut e`, `&volatile e`, `&mut volatile e`, with `e` of type `type` | the reference to `e` |
| `[e; n]`, with `e` of type `type` | the array of `n` `e`s; `n` is a `usize` required at compile time, as any length |
| `[e]`, an array literal of one element, with `e` of type `type` | the slice type `[e]`, valid behind a pointer or a reference as always |
| `()`, where the expected type is `type` | the unit type |
| `!` followed by a token that cannot begin an expression | the never type |
| `Option(e)`, `Result(e, f)`, also as `core::Option(e)` or through a `use` | the enums that the functions `Option` and `Result` of `core` make (ADR 0045, 0139); `e` and `f` may be variables of a type function |
| a call of a function that returns `type` | the type it returns |

`e` and `f` are expressions of type `type`. Some forms are an expression with
another meaning when their operand is not a type, and the operand's type
decides: `&x` with `x` a variable is a borrow, `[x; 4]` a repeat and `[x]` an
array literal, as ever, and with `x` of type `type` they are types. An array
literal of several elements of type `type` is `ty::type-in-memory`.
`&volatile e` and `&mut volatile e` exist only as types (a volatile reference
is made by borrowing a volatile place with `&`, see "Volatile references"), so
with an operand that is not a type they are `ty::not-a-type`. `()` is the unit
type where `type` is expected: as the argument of a `type` parameter, the
initializer of a constant of type `type`, or the right operand of `==` or `!=`
whose left one is a type (`T == ()`); elsewhere it is the unit value. `!`
followed by a token that can begin an expression (`{`, `(`, a name, `-`, `*`,
`&`, `&&`, a literal, `!`, `type`, ...) is the logical or bitwise not of it, as
ever, so `!{ .. }` and `!( .. )` are nots and the never type before `{` is
written `(!)`; before `)`, `,`, `;`, `]`, `}`, `=>` and the binary operators that
cannot begin an expression (`==`, `+`, `|`, ...), it is the never type. `*const`
and `*mut` never begin a dereference, so they need no rule. The parser reads all
of these in every expression; type checking decides which are types. A type
that is also an expression keeps its type syntax: in a type position, `Name(args)`
has expressions as its arguments (below).

A type value is shown as the type it denotes, lengths computed, in every
diagnostic. One that is erroneous, because its computation failed, is reported
once where it failed and counts as erroneous after that: its uses report nothing
more (ADR 0048).

### Type positions and type aliases

Where a type is written (a `let`, a parameter, a return type, a field, an
element, a pointee, a cast's target, a payload, a static, a constant, the
operand of `size_of`, `align_of` and `offset_of`), the grammar of types stays,
and gains:

- a path may name a **constant of type `type`**, or a `comptime` parameter of
  type `type`, however that type is written: `type`, or computed to be `type`
  (`const A: type = type;` and `const C: A = Point;`, `comptime T: A`, ADR
  0137). A name of such a constant or parameter is a type in a type position,
  and is passed and compared as a type value;
- `Name(args)` is a call whose arguments are expressions: of `Option` or
  `Result`, whose arguments are then types written as expressions
  (`Option(*const Node)`; a wrong number is `resolve::type-argument-count`), or
  of a function returning `type`;
- a call may be followed by `::` and calls of type functions, and a path
  through a type value may be called: `Pair(u8, u16)::First()`, `P::First()`
  with `P` a constant or `comptime` parameter written `type`, `T::First()`,
  and `Self::First()` in the functions of a made type, with a type function
  named after the `::` (ADR 0140, see "Paths through type values"). A name
  without arguments after a call, `Pair(u8, u16)::First`, is
  `parser::unexpected-token`;
- a path naming anything else (a constant of another type, a function, a
  static) is `ty::not-a-type`, and so is a call of a function that does not
  return `type`. HIR resolves the name only, and type checking reports it, so
  that one code covers a path whose meaning is known when names are resolved
  and a `comptime` parameter whose type only type checking knows. A struct,
  enum, bit-field struct or peripheral type named where a value is expected is
  a type value, not `resolve::unknown-name`. The path of a type position used
  as a peripheral's type or a cluster's keeps `resolve::unknown-type` for a
  constant, a function or a static.

The value of a type position is **required at compile time** (ADR 0029), as an
array length is: it is evaluated where it is written, may name constants and the
`comptime` parameters of the function it is in, and no variable of the body
(`ty::not-comptime`; the arguments of `Option` and `Result` are read as types
and not run, so a variable there is `resolve::unknown-type`, as any name that
is no type is).

`const Byte: type = u8;` is a **type alias**: `let b: Byte` is `let b: u8`,
`*const Byte` is `*const u8`, and diagnostics show `u8`. `pub` applies as to any
constant (ADR 0050). A constant's declared type may itself be a constant of type
`type` (`const X: Byte = 7;`); `Byte` is evaluated first, and a constant whose
type needs its own value, directly or through others, is `ty::cycle`. A constant
whose type is `type` is a value, not memory (see "Compile-time execution"), so
a constant is where `type` may be a declared type.

### Type functions

A function whose declared return type is `type` and that has a body is a **type
function**. It runs only in the evaluator: it is type checked like any function
(once, when it has no `comptime` parameter, ADR 0028), but its body is marked
`comptime` in MIR, so it is never compiled for the target, nor a root or a node
of the graphs of "No recursion" and "The stack bound". Being one is a property
of the function, never of an instance.

- It may hold variables of type `type` (`let mut t: type = u8;`), assign them,
  branch on them, loop over them and return them. The values of other types it
  computes are ordinary compile-time values (see "Compile-time execution").
  It returns a type that exists (`Reg(true)` above is `u32`) or makes one as
  its final expression (see "Types made by functions").
- Its parameters that are not of type `type` need not be `comptime` (`wide:
  bool`): it runs only at compile time, so every argument of a call to it is
  already a value required at compile time. A parameter of type `type` must be
  `comptime`, in every function.
- A call of it is allowed only where a value is required at compile time: a type
  position, a constant, a `comptime` expression, a `comptime` block, an
  argument of a `comptime` parameter, an array length, and the body of another
  type function or of any other compile-time body. Anywhere else in a body
  compiled for the target it is `ty::type-at-run-time`.
- A type function with a `comptime` parameter (`fn Wide(comptime W: bool) ->
  type`) is generic, as any function is: each set of arguments is an instance,
  and an instance of a type function is a compile-time body (see "Calls and
  instances").

### `type` is no type of memory

No memory holds a type. `type` as the type of a field, an array or slice
element, a payload, a pointee (`*const type`, `&type`), a type argument of
`Option` or `Result`, a register, a bit field, a `static` or `extern static`,
the operand of `size_of`, `align_of` or `offset_of`, or the target of `as` is
`ty::type-in-memory`, reported once, and the type containing it is erroneous as
one containing `!` is (ADR 0034). The same holds when the `type` is not written
but computed: a constant or a `comptime` parameter whose value is `type`, used
in such a position, is reported where the type is written. A type made of
types is made only of values that fit: `*const type`, `[type; 2]` and
`Option(type)` are never made, and `[T]` and `!` fail as they do where
written (`ty::unsized`; `*const !` and `[!; 2]` are `ty::never-in-memory`, while
`Option(!)` is a type, ADR 0138), at the expression that makes the type.

Where a value of type `type` may be (`ty::type-at-run-time` otherwise):

- a parameter of type `type` must be `comptime`, in any function, an `extern fn`
  result of type `type` included (it has no body to be a type function);
- in a body compiled for the target, outside the operand of `comptime`, a `let`
  of type `type`, a call of a type function, a comparison of types and any other
  expression of type `type` are `ty::type-at-run-time`, except in a type
  position and in a place required at compile time. Compile-time bodies (a
  constant's, a `comptime` block's, a type function's, a compile-time
  function's, a requirement's, an array length's) hold them freely.

`==` and `!=` compare two types and give a `bool`: `T == u8`, `Byte == u8`,
`[u8; 4] == [u8; 2 + 2]`. The comparison needs both values, so inside a body
compiled for the target it is written under `comptime` (`comptime T == u8`, or
`if comptime T == u8`), where its value is a constant. No other operator applies
to a type
(`ty::invalid-operand`: `T < u8`, `T + u8`), and `as` converts no type, neither
to nor from `type`: a type as the operand of `as` is `ty::invalid-cast`, and
`type` as its target `ty::type-in-memory`. In the evaluator a type is an opaque
number, like a pointer into an object: reading its bytes as an integer, through a
pointer cast, is `eval::pointer-to-int`, with a message that says it is a type.

### How deep and how large a type made at compile time may be (ADR 0128, 0133)

A type made at compile time nests at most 64 levels. The depth counts the
constructors on the longest path: `u8`, a struct, an enum and the other named
types are 0 (a struct is a name, whatever its fields hold), `*const T`, `*mut
T`, `&T`, `&mut T`, `[T; N]` and `[T]` are 1 plus the depth of `T`, `Option(T)`
is 1 plus the depth of `T`, `Result(T, E)` 1 plus the larger of the depths
of `T` and `E`, and a type made by a function 1 plus the greatest depth of its
arguments that are types (1 when it has none: `Ring(u8, 4)` is 1,
`Ring(Ring(u8, 4), 4)` is 2). `*const *const u8` is 2. Making a type of 65 levels is
`ty::type-depth`, at the expression that makes it (in a type function, the
`*const t` of the loop), and the type is then `{error}`, which every type
accepts, so nothing else is reported about it. The limit catches a type
function that wraps a type without end:

```
fn Wrap() -> type {
    let mut t: type = u8;
    while true {
        t = *const t;   // ty::type-depth
    }
    t
}
```

Depth does not bound everything: a type whose arguments repeat a type doubles
at each level, and its name written out in full doubles with it. So a type made
at compile time has at most **1024 names**. The **size** of a type is the number
of names in it when written out in full: 1 for a leaf (an integer type, `bool`,
`()`, `type`, `!`, a declared struct, bit-field struct, enum or peripheral
type), 1 plus the size of `T` for a pointer, a reference, `[T; N]`, `[T]` and
`Option(T)`, 1 plus the sizes of `T` and `E` for `Result(T, E)`, and 1 plus the
sizes of its arguments that are types for a type made by a function (arguments
that are not types count 0). `Result(t, t)` built again and again has size
2^(k+1) - 1 at level `k`, so the tenth level is the first past the limit:

```
fn Doubling(levels: u32) -> type {
    let mut t: type = u8;
    let mut i: u32 = 0;
    while i < levels {
        t = Result(t, t);       // ty::type-size at the tenth level
        i += 1;
    }
    t
}
```

Making a type of more than 1024 names is `ty::type-size` ("a type written with
more than 1024 names"), at the expression that makes it, where `ty::type-depth`
is reported, and the type is then `{error}`, silently. A type too deep and too
large is `ty::type-depth` only, which is checked first. For a type made by a
function, both are reported at its `struct` or `enum` keyword, as a diagnostic
of the instance that makes it, with its chain. A type made by a
function with two parameters (`Pair(T, T)`) and type functions nested
(`R(R(R(..)))`) grow the same way, and meet the limit as a diagnostic, never as
an abort of the compiler.

The limits are for types made at compile time. A type written out in the source
nests as deep as the parser can read it, and a deep one still overflows the
stack of the compiler (see `docs/open-findings.md`).

### How deep compile-time evaluations may nest (ADR 0141, 0142)

Computing a value at compile time may need another value computed first: a
constant that names a constant, a `comptime` expression in a function that an
evaluation calls, a length in its body, a type, the members of a made type. The
compiler computes the second inside the first. The depth of this nesting is
limited, so that a chain that never ends, or that is only very long, is a
diagnostic and not an overflow of the stack of the compiler, and the limit is
the same whatever the order in which the compiler meets the items.

An **evaluation** is the computation of one value at compile time (of a
constant, a static, a variant's value, a `comptime` expression or block, that of
the condition of an `if comptime` among them, the argument of a `comptime`
parameter, a requirement, an array length, a repeat count, the argument of an
attribute, the bits or the default of a bit field, the condition of a
`#[copy]`, or a type computed at compile time), or the computation of the
members of one made type. It is told apart by the place where it is written and
the instance it is in: `Ring(u8, 4)` written in two places is two evaluations of
a type, while the members of `Ring(u8, 4)` are one. A value that needs no
computing is none: a literal, a parameter that stands alone as a type or a
length, `Self`, and a call of `Option` or `Result` in a type position, whose
arguments are evaluations only if they are computed. A length that is only a
constant's name, `[u8; K]`, is computed, and needs the constant's.

An evaluation **needs** another if its result is asked for while the first is
computed, whether it is computed then or was computed before, and whether it is
asked for directly or through something else that the first needs: the check or
the MIR of a function that it calls, a layout, a signature (see "Depth, number
and chain of instances"), whether a type is copy. The address of a static needs
no value of the static, so two statics that point to each other need neither of
the other's evaluations. The members of a made type that a computed type holds,
through pointers too, are needed by whatever asked for the type, not by the
evaluation of the type, which ended before (see "When the members are
computed"). What an evaluation needs is fixed by the program, not by what was
computed first.

Evaluations that need each other form a **group**: those that each need the
other, directly or not (an evaluation in no cycle is a group of one). A group of
more than one is either `ty::cycle` or made types that point to each other. The
**height** of a group is the number of evaluations in it plus the greatest
height of the groups its evaluations need, 0 if they need none, and the height of
an evaluation is its group's. Without cycles this is the length of the longest
chain of evaluations, each needing the next. Made types that point to each other
count the members of each type once, whatever the number of their fields, so a
ring of N makers that hold pointers to each other has height N + 1. What a chain
counts, for each item in it:

| A chain of items, each needing the next | Evaluations an item |
|---|---|
| a constant, or a static that reads a constant, naming the next, directly or through a function | 1 |
| a function with `comptime f2()`, an argument `id(f2())`, a condition `if comptime f2() == 0`, a length `[u8; f2()]` or, in a type function, `let x: f2() = 0;` | 1 |
| a signature whose parameter's type calls the function again | 1 |
| a maker with a field that holds the next type, by value or behind a pointer | 1 |
| a maker with a length, an `#[align(N)]`, a variant's value or a condition of `#[copy]` that needs the next type's members | 2 |

The last item of a chain counts 1, since it needs nothing that computes a value,
so a chain of N items has height N where each counts 1, and 2N - 1 where each
counts 2.

An evaluation of height more than **256** is `eval::nesting-depth`. The number is
the same in a debug and a release build, and counts every evaluation above,
generic or not:

```
const K1: u32 = K2 + 1;
const K2: u32 = K3 + 1;
// ... one constant for each of the next 254 ...
const K257: u32 = 1;      // K1 has height 257: eval::nesting-depth, at K1
```

A chain of 256 constants is accepted, written in whatever order. A chain of
makers through a length, an `#[align(N)]`, a variant's value or a condition of
`#[copy]` is at most 128 makers long, and through a pointer or by value at most
256, whatever the order in which the compiler meets them. A program with more
than 255 made types that all reach each other through pointers is rejected,
though its evaluations may be nested only a few deep: a hub that points to 300
types that point back counts 302.

The diagnostic's message is ``compile-time evaluations nested more than 256
deep``, with one label, ``this needs others, which need others, more than 256
deep``, and a help; it names no instance and has no chain of instances. It is
reported once for each position, where the evaluation is written (a constant's
or a static's name, an expression, a length, a type, the `struct` or `enum`
keyword of a made type): at the first position, by file and offset, that the
chain repeats, and at the outermost evaluation when it repeats none. A program
where no evaluation was refused (a hub that nests only a few deep and has a
height over 256) has one report, at the evaluation of the least
height over 256, the first by position: a hub of 300 types is one report, at the
`struct` keyword of `Hub`. It is left
out when the chain is `ty::instantiation-depth`: if the evaluation it would be
reported at, or anything it needs, is in an instance that is reported as too
deep, the report of the instance, with its notes, says more (`comptime f(N + 1)`
without end is one `ty::instantiation-depth`). So a chain of signatures that
never ends, which makes no instance (`fn F(comptime N: usize, comptime x: F(N +
1, 0)) -> type { u8 }`), is `eval::nesting-depth`. The verdict, whether a program
has either report, does not depend on the order of the items; in a program that
is rejected, the position of the label and the set of the chains that are
reported may (two chains of 300 are both reported if each is entered at its head,
and one may not be if it is entered at its tail), but one endless chain that
repeats at most 128 positions gives the same output in any order.

The compiler computes the evaluations on its own stack, which is 256 MB, reserved
and not used, on a thread that `driver` starts, so a caller of the library has it
too. A thread that cannot be started is an error of the command, `cannot start
the thread of the compiler, which needs a stack of 256 MB`, not a compilation on
the stack of the caller. The limit does not cover what the parser overflows on, a
deep expression or type written in the source (see `docs/open-findings.md`), so
a chain of 256 evaluations that each hold an expression of about 30 levels or
more is not covered either. Nor does it end a finite tree of signatures, which
`if comptime` makes possible: the number of signatures has a limit of its own
(see "Depth, number and chain of instances").

### `comptime` parameters (ADR 0126)

`comptime name: T` declares a `comptime` parameter, anywhere in a function's
parameter list, after `self` in a function of a type:

```
fn splat(comptime T: type, comptime v: T) -> T { v }

impl Buf {
    fn get(&self, comptime I: usize) -> u8 { self.data[I] }
}
```

- `T` is `type`, an integer type, `bool`, or an enum without payloads. Anything
  else is `ty::comptime-parameter-type`, found at the call that would make an
  instance (below). `comptime v: T` with `T` a struct is the same, found per
  instance. This is judged on the type that is denoted, however it is written
  (ADR 0136): with `const Switch: type = Mode;` and `enum Mode: u8 { .. }`,
  `comptime m: Switch` is `comptime m: Mode`; `comptime n: Byte()` with `fn
  Byte() -> type { u8 }` is `comptime n: u8`; an enum without payloads made by a
  function (`comptime m: Mode()`) is an enum without payloads; `comptime T: A`
  with `const A: type = type;` is a parameter of type `type`.
- The types of the parameters after a `comptime` parameter, the type of a later
  `comptime` parameter and the return type may name it: `a: T`, `buf: &mut [T;
  N]`, `-> T`, `fn splat(comptime T: type, comptime v: T)`. A parameter's type
  naming a `comptime` parameter written after it is `resolve::unknown-name`, and
  so is an `#[align(N)]` naming one: the attributes of a function are outside
  its scope, since they are evaluated once per function, not per instance.
- **When a parameter's type is computed** (ADR 0136). A type may be written as
  any type position allows (a constant of type `type`, a call of a type function,
  an array length), in a `comptime` parameter as in any other, and in the first
  parameter too: `comptime n: Byte()`, `a: [u8; K]`. The type of a `comptime`
  parameter is computed **at the call**, before the instance exists, since its
  argument is checked against it and is part of the instance, and with the
  arguments of the `comptime` parameters before it only: none for the first,
  which is all its type can name. It is computed once for each distinct list of
  those arguments: a second call with the same ones, the instance and an
  instance of a function of a made type whose maker has the parameter (see
  "Functions of a made type") all use the type computed first. The type of any
  other parameter is computed in the instance, with every `comptime` argument
  bound, as the return type is. A generic function that no call names computes
  none of its parameters' types, except those that a query computes of a
  function of a made type (see "Queries on fields and functions").
- In the body, a `comptime` parameter is a **constant of its instance**: it is
  read as a value, used in types, array lengths, repeat counts and `comptime`
  expressions, and is no place. `N = 3` is `ty::not-assignable`, `&mut N` is
  `ty::mut-borrow-of-immutable` and `&raw mut N` is `ty::address-of-immutable`;
  `&N` borrows a temporary, as it does for a constant. `comptime mut x: u8` is
  `parser::unexpected-token` ("expected identifier"): a parameter is `comptime`
  or `mut`, never both.
- A function with at least one `comptime` parameter is **generic**.
- A function that the target, C or assembly calls by its symbol has one
  signature and one symbol, so it has no `comptime` parameter: the entry
  function, an `interrupt fn`, the panic function, an `#[export]` function, an
  `extern fn` and a `#[naked]` function. Each `comptime` parameter on one is
  `resolve::generic-fixed-symbol`, at the parameter. A `sym` operand naming a
  generic function is `ty::asm-sym`: no instance is named.
- A generic function may be an `unsafe fn`, a function of a type, and may return
  a reference (see "Returning a reference"), whose rules apply to each
  instance's signature.

### Calls and instances

A call writes every argument, the `comptime` ones in their places:
`max(u32, x, y)`, `fill(u8, 16, &mut buf, 0)`, `ring.get(3)` for `fn get(&self,
comptime I: usize)`. Nothing is inferred. An argument of a `comptime`
parameter is **required at compile time** (ADR 0029): it is evaluated where the
call is written, may name constants and the `comptime` parameters of the
function it is in, and naming a variable of the body is `ty::not-comptime`, as
are `return`, `?`, and a `break` or `continue` that leaves the argument. (A
branch not taken of an `if comptime` in the argument may hold these four, but
names no variable: see "`if comptime`".) Its type is checked against the
parameter's type with the earlier `comptime` arguments substituted
(`max(u32, x, y)` checks `x` and `y` against `u32`). A wrong number of
arguments is `ty::wrong-arg-count`, as for any call. At compile time, the
evaluator makes the same call.

**An argument whose own check failed is not evaluated.** It has failed so if
checking it reported an error (other than what a constant that its patterns
name reports, which is the constant's own), also one that would leave code that
could run, such as `ty::assign-immutable`; or if evaluating it needs something
that failed: the type of a variable it declares, the type of one of its
expressions or the operand of a layout query in it, or a peripheral it names.
Until the argument is fixed, nothing that evaluating it would report is
reported (a failed `assert`, a division by zero, the step limit, the analyses
of its moves, borrows and linear values), and the call makes no instance, whose
errors wait with the rest. An error elsewhere in the function does not stop the
evaluation, and nor does a `ty::unsafe-required` or a
`ty::unused-unsafe` in the argument: with no other error, it is evaluated. The
condition of an `if comptime` follows the same rule. Evaluating either asks for
the types of the variables that it declares itself and of no other variable of
the function, whose type may fail, or need an endless chain of types, without
stopping it.

**The order of checking** (ADR 0136, 0149). A call checks its arguments in two
passes: first the arguments of the `comptime` parameters, left to right, each
checked against its type and evaluated; then the instance is found or made, and
the other arguments are checked, left to right, against the instance's
signature. Between the two passes, the requirements of the function are
checked, if it has any, and the instance is found or made only if all of them
hold (see "Requirements").
A `comptime` argument is thus checked before the run-time arguments to its left,
so `fn pick(a: [u8; K], comptime n: u8)` checks `n` first, and `a` against the
instance's type. This is the order of checking only: an accepted program does
the same either way, and diagnostics are shown in source order. At run time the
arguments that are passed are evaluated left to right as in any call (ADR 0018),
and `comptime` arguments have no evaluation at run time.

If a `comptime` argument or its parameter's type fails, no instance is made: each
later `comptime` argument is checked against `{error}`, which every type accepts,
and each other argument, wherever it stands in the list, is checked against its
parameter's type if that type **needs no computing**, and against `{error}`
otherwise. A type needs computing if, as written, it holds a name of a constant
or of a `comptime` parameter, a call (of a type function, also through a path as
`Pair(u8, u16)::First()` or `P::First()`, and also `Option(..)` and
`Result(..)`, whatever their arguments), `Self` in a made type, a `comptime`
expression, or an array length that is not an integer literal: `u8`, `&Point`,
`[u8; 4]` and `*const Mode` need none. The same holds when no instance is made
because of `ty::too-many-instances`, or because a requirement is false or
fails. So a wrong argument of a type that needs
no computing is reported with a failed `comptime` argument, and one of a
computed type is reported once the `comptime` argument is fixed. A call that
makes no instance always has a report that says why.

- An **instance** is the function and the values of its `comptime` arguments, in
  order. Two calls with the same values call the same instance: types are
  compared as types, integers and `bool` by value (`-3` and `3` differ), enum
  values by variant. A function that is not generic is its one instance, with no
  arguments.
- An instance is type checked with each `comptime` parameter bound to its value,
  built into MIR and analysed like any body: its moves, its borrows, its linear
  values, its `unsafe`, its recursion and its stack are checked as if it had been
  written out by hand (see "No recursion", "`unsafe` in generic bodies"), all
  but for the branches of each `if comptime` that it does not take (see
  "`if comptime`").
- Its **signature** (the types of its parameters and its result, with the
  arguments substituted) is all a call needs; its body is checked apart. The
  `comptime` parameters are not parameters of the instance: they are not passed,
  and take no place in the C ABI.
- **Every instance made is compiled for the target**, used at run time or not,
  as every function that is not generic is (ADR 0028), unless it is an instance
  of a type function or of a compile-time function, which is a compile-time
  body.
- **A generic function that is never instantiated** gets name resolution only
  (ADR 0028): the `resolve::` errors of its signature, its requirements and its
  body are reported (`resolve::unknown-name`,
  `resolve::generic-fixed-symbol`, ...), and `ty::not-comptime` in them, and
  nothing else, not a type error and not what is recorded over the types it
  writes (`!` or `type` in memory, an unsized element, a reference in a position
  of "Where a reference may be"). Every check that needs types runs in each
  instance, with the arguments substituted. The one exception is a function of a
  made type with no `comptime` parameter of its own: the types of it that a
  query computes (`fn_param`, `fn_return`) are type checked, and may report any
  error of a type, though no instance is made (see "Queries on fields and
  functions"). The branch not taken of an `if comptime` gets name resolution
  only too, in every function (see "`if comptime`").
- An argument may make a signature that breaks a rule: `fn id(comptime T: type,
  x: T) -> T` as `id(type, u8)` has a parameter `x` of type `type` that is not
  `comptime`, which is `ty::type-at-run-time` in that instance. `id` is not a
  type function for it, though its return type is `type` there. `[T; 4]` with
  `T = type` is `ty::type-in-memory` in the instance, and so on for the
  positions of "`type` is no type of memory".
- A type computed from the parameters (`[u8; N * 2]`, `Wide(W)`, a `comptime`
  expression) is a compile-time body of its own per instance, evaluated with
  the instance's arguments; a body that is only a parameter (`T`, `N`) takes the
  argument directly.
- A `comptime` parameter of a type that has no values (`comptime s: Point`)
  leaves nothing to make an instance from. The check of the signature at each
  call that would make one reports `ty::comptime-parameter-type`, at the
  parameter in the generic function, with the call and the chain of the code
  that calls as notes, and makes no instance; the arguments after it are checked
  as above. The same report found by several calls is shown once.

### Depth, number and chain of instances (ADR 0126)

None of the following depends on the order in which the compiler meets
instances, which follows the on-demand schedule of ADR 0028: moving an item in
the source, or adding a constant that evaluates a call earlier, changes no
verdict and no output.

- A **call edge** goes from a checked body (a non-generic item's, an instance's
  or a signature's, below) to each instance one of its calls names, at that
  call's site. A type, array length or `comptime` expression computed inside an
  instance counts as the instance. A call in a branch not taken of an `if
  comptime` is no call edge, and makes no instance (below).
- The **depth** of an instance is the number of edges of the shortest path to it
  from an item that is not generic, which is at depth 0: `max(u32)` called from
  `main` is at depth 1. An instance more than 64 calls from such an item is
  `ty::instantiation-depth`, at the last call of its shortest chain, with the
  instances of the chain as notes. `fn f(comptime N: usize) { f(N + 1); }` stops
  there.
- **Checking is done in two parts**, so that no verdict rests on the order. While
  checking, each instance gets a provisional depth, that of the body whose call
  made it plus one, which is never less than its depth. An instance whose
  provisional depth is more than 64 is **held**: its body is not checked yet,
  and nothing it would call is made. When nothing is left to check, the depths
  are computed from all the edges, breadth first from the items that are not
  generic; a held instance within 64 is released and checked, which may add
  edges and instances, and the two parts repeat until none is released. An
  instance checked at a provisional depth above its depth is not checked again.
  Holding an instance only delays: the loop is the only thing that asks whether
  an instance is held. The members of a made type and the condition of its
  `#[copy]` are computed when something needs them, whether the instance that
  made the type is held or not (ADR 0142), as a body is, so no type or value
  stays failed because of where the compiler met its instance first; what ends
  an endless chain is the limit on the nesting of evaluations (see "How deep
  compile-time evaluations may nest"). The loop does not compute the members of
  the types that a held instance makes, and does not check its **parts**, the
  bodies of the lengths, types and `comptime` expressions written in a generic
  function, which are instances of their own: they are checked, each after its
  instance, when it is released. The parts of an instance that stays held are
  never checked by the loop and count as failed with it, and a part is still
  checked on demand, by whatever evaluates it. What is written in a signature is
  no part of a held instance, and is checked as before.
- **Only the first instance past the depth is reported.** An instance still held
  when nothing is left to check is `ty::instantiation-depth` if no instance
  before it on its chain is. An instance made past one that is reported is not
  reported itself, so a mistake gives one report, where an endless chain of
  evaluations that make instances (`comptime f(N + 1)`) would make about 200 of
  them. Which instances these are does not depend on the order: depth and chain
  do not. A signature on the chain is never reported. A recursion that goes
  from signature to signature makes held instances none of which is on the
  chain of another, since each signature makes one at the depth of the next
  signature, so the instances whose chain has a signature past the limit are
  grouped by the first such signature, and a group is one mistake (ADR 0151).
  The instances whose chain has none are reported as above. A group gives
  nothing more when one of those is made by the node that made its signature;
  otherwise one instance of it is reported: the shallowest, then the one whose
  call sites come first, then by name. Two separate mistakes under the same
  first signature give one report, and so do two endless calls in the
  `comptime` parameter types of one body when one makes a held instance and
  the other a signature past the limit; the second shows when the first is
  fixed.
- A held instance that a compile-time evaluation calls is **forced**: its body is
  checked when the evaluator needs it and keeps its own diagnostics, and it may
  make instances, held or not by the same rule. If it is still held when nothing
  is left and no instance before it on its chain is reported, it is
  `ty::instantiation-depth` all the same, its diagnostics staying. The
  evaluation of a program forces the same bodies whatever the order of its
  items.
- The **chain** of an instance is one shortest path to it: among the edges into
  it from bodies one level shallower, the one whose call site comes first (the
  files in the order the compiler numbers them, then the offset), then the chain
  of that body, and so on to an item that is not generic.
- The **number** of instances is bounded as well: depth bounds a chain, not a
  tree, and `fn f(comptime N: u64) { f(N * 2); f(N * 2 + 1); }` makes 2^64
  instances within depth 64. A program that makes more than 10,000 instances is
  `ty::too-many-instances`, reported once with no label, naming the generic
  function with the most instances when the limit is reached (the first in the
  program if several) and their number. No further instance or signature is
  made, the call that asked for it has type `{error}` with no further report, no
  held instance is released, and the instances made and not checked count as
  failed. Only the instances made by calls are counted, not the compile-time
  bodies inside them.
- The **number of signatures** (below) is bounded too, and counted apart (ADR
  0146): a program that makes more than 100,000 is `ty::too-many-instances`. It
  is what ends a finite but exponential tree of signatures whose calls fail, and
  so make no instance to count, which an `if comptime` makes possible: a
  function whose parameter's type calls it twice, with a branch that ends each
  path. A signature is counted when it is made, the first time it is needed:
  one for each function and distinct list of arguments that comes **before** one
  of its `comptime` parameters, whether that parameter's type needs computing or
  not, and whatever the number of calls. So `fn f(comptime N: usize, comptime M:
  usize)` has the signature of `N`, with the empty list, and one for each
  distinct `N`, that of `M`. The signature with **all** the arguments is made,
  and counted once for each distinct list, only where something needs it: the
  requirements of the function, or a query on the types of a function of a made
  type (below). The signature that would be one more than the limit is not made:
  its type is not computed, the argument is checked against `{error}` and not
  evaluated, the later parameters get no signature and the call makes no
  instance. It is reported once, with no label, as ``the program makes more than
  100000 signatures of generic functions; `F` has the most, n``, naming the
  function that has the most (the first in the program if several), with a help
  that names the usual cause, a generic function whose parameter's type calls it
  in two places.
- Either limit stops both: after the first one reached, no instance and no
  signature is made and no held instance is released, so that one is reported,
  alone. Whether a program is rejected does not depend on the order of its
  items; which of the two limits it names, and which function, may.
- An **`if comptime` stops a chain** (ADR 0143), since the branch not taken
  makes nothing. With `fn f(comptime N: usize) -> usize { if comptime N > 0 { 1
  + f(N - 1) } else { 0 } }`, a call of `f(63)` in an item that is not generic
  is accepted, since `f(0)` is at depth 64, and `f(64)` is
  `ty::instantiation-depth`. An ordinary `if` stops nothing: with `if N > 0` the
  instance `f(0)` checks `f(N - 1)` too, makes `f(4294967295)` (`usize` is 32
  bits and compile-time arithmetic wraps as the target's does) and goes on to
  `ty::instantiation-depth`. So two instances of one function may call each
  other without a cycle, through a branch that ends the chain, and each is a
  node of its own in "No recursion". Made types have finite chains the same way
  (see "When the members are computed").
- The **signature** of a generic function with the arguments of its first
  `comptime` parameters is what computes the type of the next one (ADR 0136):
  `g` with `N = 0` computes `Len(N)` in `fn g(comptime N: usize, comptime x:
  Len(N))`. It is a node of the graph, besides the instances:
  - A call checked in a body, an instance's, a non-generic item's or a
    signature's, is an edge from that body to the signature of each `comptime`
    parameter whose argument it gets to check, at the call's site, whether the
    type is computed now or was for an earlier call. A call written in a type
    that a signature computes, or in an array length inside it, is an edge from
    the signature to the instance it names, at that call's site.
  - The signature with **all** the `comptime` arguments is where the
    requirements of the function are evaluated (see "Requirements") and where a
    query computes a type of a function of a made type (see "Queries on fields
    and functions"). Each call of a function with requirements is an edge to
    it, at the call's site, whether the verdict was reached before or not, and
    so is each such query, at the query's. What is said of signatures here and
    below holds for it, except for the name in its note.
  - A signature counts one level of depth, and the instance that the same call
    makes is at that same depth: a call in a `comptime` parameter's type makes
    instances exactly as deep as the same call in the instance's body.
  - A signature is no instance. It is never held, never `ty::instantiation-depth`
    itself, not counted with the instances (it has the limit of its own, above),
    not compiled, and shown in no dump and no symbol. One that is past the limit
    makes instances that are past it, which are reported, and no more.
  - Its note, in the chain of a failure found while it computes a type, is
    ``in `g`, called at main.ers:3:17``: the function without arguments, as the
    report of `ty::comptime-parameter-type` names it. A signature and the
    instance that the same call makes have paths of the same call sites, and no
    two of them hold the same call (a call in a `comptime` parameter's type
    belongs to that parameter's signature alone), so the order of checking
    breaks no tie between them. The signature with all the arguments of a
    function of a made type has the type's arguments in its name, ``in
    `Ring(Point, 4)::sum`, called at ..``.
  - A chain of instances is stopped by the limits above. A chain made only of
    signatures makes no instance for them to count, and is stopped by the
    limit on the nesting of evaluations, `eval::nesting-depth` (see "How deep
    compile-time evaluations may nest"). A tree of signatures, which nests no
    deeper than its longest path, is stopped by the limit on their number.

### What an instance reports (ADR 0126)

What an instance's checking finds is reported in the generic function's body,
at the span written there, with one **note per level of the instance's chain**
after the diagnostic's own help and notes, innermost first:

```
ty::mismatched-types

  × mismatched types
    ╭─[main.ers:15:9]
 14 │ fn differ(comptime T: type, x: T) -> T {
 15 │     x + true
    ·         ──┬─
    ·           ╰── expected `u16`, found `bool`
 16 │ }
    ╰────

  in `differ(u16)`, called at main.ers:25:5
```

The chain is that of the instance's shortest path, so the notes list each
generic instance from the one that holds the error to the last one called from an
item that is not generic, each with the call that made it. A diagnostic of an
instance is kept with the instance, and a final pass over all the diagnostics,
when nothing is left to check and before they are shown, adds the notes,
removes the duplicates and orders them:

- Two diagnostics with the same code, severity, message and labels are one, shown
  with the chain that comes first (chains compared call site by call site from
  the outermost): the same mistake in `same(u8)` and `same(u16)` is reported
  once, with the chain of the first. The same error found at a call and in a
  body (`ty::comptime-parameter-type`) merges as well.
- Diagnostics are ordered by the position of their primary label, those with
  none last (ADR 0028). Between two at one position, those of non-generic code
  come first, in the order of emission, then those of instances ordered by chain
  and then by message, no longer by order of emission, which follows the
  schedule.
- An evaluation that fails inside an instance (an `assert` of `check(1)` called
  from a constant) and the analyses of the whole program that name an instance's
  body (`analysis::recursion`, `analysis::borrow-conflict-in-call`, the rules of
  shared statics) carry the chain of the instance. `analysis::stack-overflow`
  and the other stack diagnostics do not: their note is the contexts of the
  bound, and the names of instances are in their paths.
- `ty::unsafe-required` follows the same rules; `ty::unused-unsafe` is reported
  once with no note (below).

**What the type of a `comptime` parameter reports** (ADR 0136). A diagnostic found
while a signature computes a type, at a position in the generic function, is
found in that signature: it gets the notes of the signature's chain (a note for
each level, the signature's as ``in `g`, called at ..``), and the final pass
orders it and removes its duplicates as it does for an instance's. The first
call that needs a signature reports, once for the signature:

1. what evaluating the type reports: a division by zero in a length, an
   `assert` that fails, a `ty::cycle` (a parameter's type that needs itself,
   directly or through a constant), `ty::not-a-type` for a constant or a call
   that is not of type `type`;
2. what the rules on where a type may be written report of this parameter's
   type: `[T]` without a size (`ty::unsized`), `type` or `!` as a part of a type
   in memory (`ty::type-in-memory`, `ty::never-in-memory`), a reference where
   none may be (`ty::reference-position`), a peripheral type by value
   (`ty::peripheral-by-value`). They are the rules an instance applies to every
   type it writes (see "References as type arguments" and "`type` is no type
   of memory"), with their codes, and apply to a type that is written out and to
   one that is computed alike.

If neither reports anything and the type is not one of the four kinds, each call
reports `ty::comptime-parameter-type`, as above. If either reports, it does not:
`comptime x: [T; 2]` with `T = &u8` and `comptime x: [&u8; 2]` are both
`ty::reference-position` alone, as they are for a parameter that is not
`comptime`. A reference, `!` or `()` as the whole type breaks no rule of
position and stays `ty::comptime-parameter-type`; the rule that a parameter may
not be `()` or `!` (`ty::param-type`) is about values passed at run time, and
`comptime` arguments are not passed. A peripheral type is the exception to "a
computed type alike": written out, it is `ty::peripheral-by-value`, but through
`T` no rule reports it (in a signature or in an instance), so `comptime x: T`
with `T` a peripheral type stays `ty::comptime-parameter-type`, and a run-time
`x: T` in an instance is `ty::too-large` from its layout (an entry of
`docs/open-findings.md`). Nothing of this is reported for a generic function
that no call names.

### Symbols and dumps of instances (ADR 0126)

An instance's symbol is its function's symbol followed by its `comptime`
arguments in parentheses, separated by commas with no space: `max(u32)`,
`uart.fill(u8,16)`, `Buf.get(2)`, `pin.set(pin::PinState::Output)`. Each argument
is spelled so that two different instances never share a symbol:

| Argument | Spelled |
|---|---|
| an integer | in decimal, with a `-` if negative: `16`, `-3` |
| a `bool` | `true`, `false` |
| an enum value | the enum's full path, `::` and the variant: `pin::PinState::Output` |
| a built-in type | its name: `u8`, `bool`, `()`, `!`, `type` |
| a struct, bit-field struct, enum or peripheral type | its full path from the root module: `uart::Config`, `Point` |
| `*const T`, `*mut T`, `*const volatile T`, `*mut volatile T` | so, with one space after `const`, `mut` and `volatile` |
| `&T`, `&mut T`, `&volatile T`, `&mut volatile T` | so, with one space after `mut` and `volatile` |
| `[T; N]` | `[T;N]`, `N` in decimal |
| `[T]` | `[T]` |
| `Option(T)`, `Result(T, E)` | `Option(T)`, `Result(T,E)` |

A constant of type `type` is spelled as the type it denotes. Diagnostics show the
same spellings with a space after each comma and semicolon (`fill(u8, 16)`,
`[u8; 4]`). Symbols then hold parentheses, commas, colons and spaces, never `", "`
or `": "`, which LLVM and ELF accept; every tool of the repository that reads
symbols (the `--emit=stack` report, the readers of `tests/stack.rs`) reads them
whole. An instance's symbol is never written in a linker script or in assembly,
since `sym` cannot name one.

`--emit=typeck` and `--emit=mir` list a generic function's instances in its
place in the source order, sorted by symbol, each as a function named by its
symbol with the parameters that are not `comptime` (`fn max(u32)(a: u32, b: u32)
-> u32`); the generic function itself is not listed, since it is not checked.
MIR's bodies are numbered in the same order once every body is built (the
functions in HIR order, each one's instances after it, sorted by symbol), so the
order of functions in the object file does not depend on the schedule.

### Recursion, the stack and `unsafe` in generic bodies (ADR 0126, 0127)

Each instance is a body of its own in the graphs of "No recursion" and "The
stack bound": `max(u8)` and `max(u16)` are two nodes, an instance that calls
itself is `analysis::recursion` as any function is, and instances that call each
other with different arguments are a chain, finite by the depth above. A type
function, a compile-time function, their instances and a requirement are
compile-time bodies, like a constant's: marked `comptime`, never a root, never
compiled for the target; an ordinary function that only such bodies and other
compile-time bodies call may recurse. An
argument of a `comptime` parameter is evaluated as a `comptime` expression is,
and like one it exempts nothing: a function that only such arguments call is
still a root if it is compiled for the target (see "No recursion").

**`unsafe` in generic bodies.** Whether an operation is unsafe can depend on a
type argument:

```
fn first(comptime P: type, p: P) -> u8 {
    unsafe { *p }      // unsafe for P = *const u8, safe for P = &u8
}
```

- The check of `unsafe` runs on each instance's typed body, which is the code
  the instance checks: a branch not taken of an `if comptime` has no part in it.
  An unsafe operation outside an `unsafe` block is `ty::unsafe-required` in the
  instance that has it, reported in the generic body with the chain, once for
  identical reports.
- **A block of a generic function is used when one of its instances uses it.**
  The uses of the instances are joined, and a block that no checked instance uses
  is `ty::unused-unsafe`, once, at its `unsafe` keyword, with the same label and
  help as in any function and with no note of an instance. A block that holds
  an `if comptime` is reported only if, besides, each branch of it is taken by
  some instance (see "`unsafe { }`"). In `first` above,
  `first(*const u8, p)` uses the block, so `first(&u8, r)` in the same program is
  accepted; a program whose only instance is `first(&u8, r)` gets
  `ty::unused-unsafe`. A type, length or `comptime` expression computed inside an
  instance is part of the function: its `unsafe` blocks join with the function's.
  The error is reported after every instance has been checked, so it comes last
  in the work of type checking, and sorted by position like the others.
- A generic function that is never instantiated has no checked body and reports
  nothing, but for the types of a function of a made type that a query
  computes: they are checked, so that an operation in one needs its block
  (`ty::unsafe-required`) and a block in one that nothing checked uses is
  `ty::unused-unsafe` (ADR 0148, see "Queries on fields and functions"). A block
  is not reported either when the uses of its function are not all known: when
  a `ty::instantiation-depth` leaves an instance of the function never
  checked, and, when `ty::too-many-instances`, of either limit, stopped
  the instances, for every generic function (the program is rejected by the
  other error all the same). An instance that was checked and failed counts: an
  operation in error marks its block used, so a failed instance adds no
  `ty::unused-unsafe`.
- **An `unsafe fn` is so in every instance.** `unsafe` is written on the
  declaration, never computed: a call to any instance of a generic `unsafe fn`,
  as a function or a method, is unsafe operation 5, and no form makes a
  function's `unsafe` depend on a `comptime` parameter.
- A library's `unsafe` block can be reported in a program that only uses the
  safe instances; the fix is in that program's choice of type, or a block that
  only wraps what is unsafe in every instance.

### `if comptime` (ADR 0143)

An **`if comptime`** is an `if` whose condition begins with the keyword
`comptime`, written right after `if`. Only the branch that the condition selects
in each instance is checked and compiled, where an ordinary `if` checks both
branches, even if its condition is known at compile time.

```
fn put(comptime T: type, v: T) {
    if comptime is_integer(T) {
        put_int(T, v);
    } else if comptime T == bool {
        put_bool(v);
    } else {
        compile_error(&b"`put` takes an integer or a `bool`")
    }
}
```

**The form.**

- The condition is the operand of that `comptime`, which covers all of it, as
  any `comptime` does: `if comptime a && b { .. }` is `if comptime (a && b)
  { .. }`. A block may be the operand: `if comptime { true } { .. }`.
- `if (comptime c)`, `if !comptime c` and `if c && comptime d` are ordinary
  `if`s, all of whose branches are checked: the parser decides by the token
  right after `if`.
- Each `if` of an `else if` chain is one or the other by itself (`else if
  comptime c`). An ordinary `else if` in the branch not taken of an `if
  comptime` is left out with it.
- It may be written wherever an expression may, in any body: a generic function,
  a function that is not generic, a type function, a constant's initializer, a
  `comptime` block or operand, an argument, a length. A made type is still only
  the final expression of its function, so no branch makes one
  (`resolve::made-type-position`).

**The condition** is a `comptime` expression of type `bool`
(`ty::mismatched-types` for another), and what is said of such expressions
holds: it names no variable of the body (`ty::not-comptime`), `return` and
`?` cannot leave it (`resolve::return-in-comptime`), it is an evaluation for the
limit on nesting (see "How deep compile-time evaluations may nest"), and it
exempts nothing from "No recursion". It is evaluated **while its body is
checked**, right after the condition itself is checked, as the argument of a
`comptime` parameter is. A condition that needs the check of its own body is
`ty::cycle`, as in `fn f() -> bool { if comptime f() { true } else { false }
}`. If the condition fails (its check or its evaluation, as for such an argument
in "Calls and instances", or a refusal by `eval::nesting-depth`), **no branch is
checked**, the `if` has the erroneous type, and nothing is reported but what
made it fail, `ty::if-without-else` included.

**The branch not taken.** The value selects one branch: the first for `true`;
for `false` the `else`, or nothing if there is none. The other branch is **not
taken**. It gets what a generic function that is never instantiated gets (ADR
0028): what the parser reports, and what is reported while names are resolved
(the `resolve::` errors, a wrong number of arguments of a built-in function, a
variable named in a `comptime` expression, `ty::not-comptime`). An `if comptime`
inside the argument of a `comptime` parameter hides no variable from the rule of
that argument: one named in either branch is `ty::not-comptime`. The rest of
that rule does not look at the branch: a `return`, a `?`, and a `break` or
`continue` that would leave the argument are not reported in it. (In the operand
of a `comptime` they are reported while names are resolved, as
`resolve::return-in-comptime` and `resolve::outside-loop`, in either branch.)
With a condition that failed, no branch is taken, and the same holds of both.
Beyond this, nothing in the branch exists:

- it is not type checked, and no type, array length, repeat count or `comptime`
  expression written in it is computed;
- it makes no instance, no signature, no made type and no call edge;
- no type of a variable that it declares, or that a pattern in it binds, is
  computed or needs a layout;
- none of the rules on a type as written looks at the types in it (`!` or `type`
  in memory, an unsized element, the positions of a reference, an array of a
  linear type);
- it has no MIR, so no analysis, no check of "Checks on values known at compile
  time", no call graph and no stack bound sees it: a recursion in it is none,
  and a move, a borrow or an `end` in it does not happen.

This holds in **every body**, that of a function that is not generic too, which
is its one instance. With `const DEBUG: bool = false;`, `if comptime DEBUG
{ log(..); }` is conditional compilation, and a type error in the branch goes
unreported until the constant changes. Only the code of branches is left out,
never an item: a function that is not generic, which only such a branch calls,
is checked and compiled as every one is.

What is written in a branch that is taken is checked with the body that holds the
`if`: in a generic function with the instance's chain in the notes. The types
and array lengths written in a branch are computed when a check takes the
branch, also in code that is not generic, where those written outside a branch
are computed whatever uses them. A branch written in the members of a made type
is part of them, and is reported when they are computed, if it is taken.

**The type.**

- With an `else`, the type of an `if comptime` is that of the branch taken,
  checked against the expected type if there is one, so that the conversions of
  "Typing" apply in it. The branch not taken has no type to agree with. If the
  branch taken has type `!`, so has the `if`.
- Without an `else`, the `if` gives no value: where a value other than `()` is
  expected it is `ty::if-without-else`, **whatever the condition is**.
  Otherwise its branch, if taken, is checked against `()`, and the `if` has type
  `()`, as an ordinary `if` without `else` has, even if the branch taken
  diverges: a function that returns `!` cannot end in one.

Only a branch is left out. The code after an `if comptime` that returns is
checked as any code after a `return` is:

```
if comptime T == u8 { return 1; }
compile_error(&b"..")          // checked in the instance for `u8` too
```

so alternatives are written as an `else if` chain.

An `if comptime` also ends chains of instances and of made types (see "Depth,
number and chain of instances" and "When the members are computed"), and the
check of `unsafe` looks at the branches taken (see "`unsafe { }`"). A
parameter of type `!` still has no valid instance (see "Variants without a
value"): a driver generic over its error type that must not call such a function
writes

```
if comptime E == (!) {} else { log(E, e) }
```

**Dumps.** `--emit=ast` and `--emit=hir` show both branches, and mark the `if`
with its field `comptime: true`, which is `false` in any other `if`.
`--emit=typeck` writes `if comptime true` or `if comptime false`, the value of
the condition, and lists the expressions of the condition and of the branch
taken, the variables declared in the code checked, and no length, type or
`comptime` expression body of a branch not taken. `--emit=mir` has no condition
and no branch: the code of the branch taken is where the `if` is. In every body
of that dump a variable has a local only if it is declared in the code built:
one declared in the branch not taken has none, nor has one declared in what is
evaluated apart, a `comptime` operand (the condition of an `if comptime` is one)
or the argument of a `comptime` parameter.

### `compile_error` (ADR 0144)

`compile_error(msg)` is a built-in function, and **checking a call of it is an
error**, `ty::compile-error`, in every body that is checked: not in a generic
function that is never instantiated (but for the types of a function of a made
type that a query computes, which are checked, see "Queries on fields and
functions"), nor in a branch not taken of an `if comptime`, and always in code
that is checked, whether or not it could run (after a `return`, in a `match`
arm, in the right operand of `&&`). A function that is not generic is checked
whether or not anything calls it. Under `if comptime` it rejects the instances
that reach it, in the function's own words.

**The message** is a borrowed byte string literal, `&b"..."`, in parentheses or
not. Any other argument is `ty::compile-error-message`, at the argument, in
place of `ty::compile-error`, so a call gives one error: a variable, a constant,
`b"..."` without `&`, `&mut b"..."`, `&raw const b"..."`, a block around a
literal. The message is read when the program is compiled and never evaluated.
An argument that is no message has its names resolved, and nothing more: it is
not type checked and calls nothing, and an array length or a type written in
it is neither computed nor reported. A block of `unsafe` around the call is not
`ty::unused-unsafe` for what the argument held.
`ty::compile-error-message` names no instance, so several instances that check
one such call report it once, with the first chain. Another number of arguments
than one is `ty::wrong-arg-count`, reported while names are resolved.

**The type** of a call is `!`, whether its message is good or not, so it is valid
where any value is expected, and the code around it reports nothing because of
it. The body it is in has failed, as with any error of type checking, and what
depends on it follows the usual rules with no report of its own: an evaluation
that needs the body has a failed value (see "Failed lengths and alignments"), a
call whose signature failed makes no instance, and a caller of a failed instance
is checked against its signature. Being an expression of type `!`, the call is
subject to what is said of any, as `(loop {})` is: `&` of it is
`ty::never-in-memory`, a `match` on it is `ty::match-type`, and where it is the
left operand of a binary operator, the right operand is checked against `!`, so
that a value there, a literal too, is `ty::mismatched-types`.
There is one exception: a `comptime` operand whose check reported a
`compile_error`, that of `if comptime compile_error(..)` among them, gets no
`ty::never-in-memory`, which any other `comptime` operand of type `!` gets; the
`comptime` expression has the type `!`.

**The diagnostic** is:

| Where the call is checked | Message |
|---|---|
| in an instance of a generic function, or in a body computed inside one | ``` `put(Point)`: `put` takes an integer or a `bool` ``` |
| in a signature | the same with the function without arguments, `` `put` ``; in the signature with all the arguments of a function of a made type, with the type's, `` `Ring(Point, 4)::sum` `` |
| anywhere else | the message alone |

The instance is named as the notes of its chain name it (`Ring(u8, 4)::push` for
a function of a made type). The message is shown with printable ASCII as it is
and other bytes as `\xNN`, a line break as `\x0a`. The one label is at the call,
``rejected by `compile_error` ``, the notes are those of the instance's chain,
and there is no help: the message is the help. The attributes of a function of a
made type are evaluated once for the function and are in no instance, so theirs
is the message alone; those of a made struct, as its `#[align(N)]`, are in the
instance that makes it. The rules of "What an instance reports" give:

- two instances that reach one `compile_error`: two diagnostics, since their
  names differ, each with its own chain;
- one instance reached from two callers: one, with the chain that comes first;
- two calls of `compile_error` in one instance: two;
- two signatures of one function that reach one `compile_error`: one, since a
  signature is named without arguments; two such signatures of a function of a
  made type, for two types, are two, since their names differ.

`compile_error` is a reserved name: an item, module or `use` with it is
`resolve::reserved-name`, while a variable or a function of a type may have it,
and a call of the name alone is always the built-in.

### Queries on types (ADR 0145)

A **query** is a built-in function of one expression of type `type` that gives a
`bool`: `is_copy` (ADR 0131, see "Which types are copy"), and eight that ask for
a kind of type, which no comparison of types states.

| Query | True for |
|---|---|
| `is_integer(t)` | the ten integer types: `u8`, `u16`, `u32`, `u64`, `usize` and the signed ones |
| `is_signed(t)` | the signed integer types: `i8`, `i16`, `i32`, `i64`, `isize` |
| `is_pointer(t)` | a raw pointer, `*const` or `*mut`, volatile or not, to a slice type or to a peripheral type included |
| `is_reference(t)` | a reference, `&` or `&mut`, volatile or not, to a slice type or to a peripheral type included |
| `is_array(t)` | `[T; N]` |
| `is_slice(t)` | a pointer or a reference to a slice type: `*const [T]`, `&mut [T]`, ... |
| `is_struct(t)` | a struct, declared or made, one of `core` too; not a bit-field struct, not a peripheral type |
| `is_enum(t)` | an enum, with payloads or without, declared or made, `Option(T)` and `Result(T, E)` included |

- The answer is that of the type the argument denotes, through aliases, computed
  types and `comptime` parameters. For every other type it is `false`: `bool`,
  `()`, `!`, `type`, `[T]` by itself, a bit-field struct, a peripheral type.
  Those that are one type are asked with `==` (`T == bool`).
- `is_slice` is true together with `is_pointer` or `is_reference`, since a slice
  in Erebos is the pointer or the reference. The other kinds exclude each other,
  except that a type for which `is_signed` is true is one for `is_integer`.
- The eight ask only what a type is. They need no layout, no members of a made
  type and no `#[copy]` condition, so they are never part of a cycle, and do not
  fail because the type reaches a failed value: `is_struct` of a struct with a
  failed length is true. An argument that is itself erroneous, such as a type
  whose computation failed, makes the call fail with no report. (`is_copy` asks
  more: its answer for a struct or an enum is its condition.)
- Where a query may be called is as for `is_copy`. Its argument is a value of
  type `type`, so a call is a compile-time expression: in a body compiled for the
  target it is written in a place required at compile time (the condition of an
  `if comptime`, a `comptime` expression, an argument of a `comptime` parameter),
  otherwise it is `ty::type-at-run-time`. It may also be called anywhere in a
  compile-time body: a constant, a `#[copy(..)]` condition, the body of a type
  function or a compile-time function, a requirement. An argument that is not of
  type `type` is `ty::mismatched-types`, and another number of arguments
  `ty::wrong-arg-count`.
- Each name is reserved: an item, module or `use` with it is
  `resolve::reserved-name`, while a variable or a function of a type may have it,
  and a call of the name alone is always the built-in.
- None of these gives a part of a type, and no query gives an element, a pointee
  or a length: generic code over arrays takes them as `comptime` parameters. The
  types of a field and of the parts of a signature are asked with the queries on
  fields and functions (see below).
- Dumps print a query by its name: `is_integer` in `--emit=typeck`,
  `is_integer(_1)` in `--emit=mir`. Where the type is known when the MIR is
  built, as that of a `comptime` parameter, the MIR holds the answer as a
  constant.

### Compile-time functions: `comptime fn` (ADR 0147)

`comptime fn` declares a **compile-time function**, which only code that runs at
compile time calls:

```
comptime fn log2(n: u32) -> usize {
    if n <= 1 { 0 } else { 1 + log2(n / 2) }
}

fn f() -> usize {
    let bits: [u8; log2(64)] = [0; log2(64)];  // lengths: at compile time
    comptime log2(1024)
}
```

**The form.**

- `comptime` is written right before `fn`, after `pub` if there is one (`pub
  comptime fn`), wherever a function with a body may be: in a module, in an
  `impl` block and in a struct or enum expression of a made type.
- Where an item starts, `comptime` begins a `comptime` block or a function, and
  the next token decides: before anything but `fn` or `{` (`comptime unsafe
  fn`, `comptime extern fn`, `comptime entry fn`) it is
  `parser::unexpected-token`. In an `impl` or a made type, anything but `fn`
  after it is the same error, except `{`: a `comptime` block there is
  `parser::impl-item`.
- There is no `unsafe comptime fn` (`parser::unexpected-token`): the evaluator
  checks every access that a compile-time body makes, so no caller has a
  promise to keep. `unsafe { }` blocks in its body are as in any body.
  (`unsafe comptime { }` stays `parser::misplaced-unsafe`.)
- `#[export]`, `#[naked]`, `#[align(N)]` and `#[stack(N)]` are about code in the
  program, and on one they are `resolve::misplaced-attribute`.
- Everything else of a function holds: parameters, `comptime` ones too (so it
  may be generic, with requirements), receivers, a return type of any type and
  `Self`. As in every function, a parameter of type `type` is `comptime`.
- A function whose declared return type is `type` is a type function without
  the keyword. `comptime fn F() -> type` is the same function, and nothing
  reports the keyword as redundant. The rules below on calls are for a
  `comptime fn` that is no type function. The declared return type decides: one
  declared `-> T` is a compile-time function even in an instance where `T` is
  `type`.

**What it is.** A compile-time function, and each of its instances, is a
**compile-time body**, as a type function is:

- It is never compiled for the target: it has no code and no symbol in the
  object file, and it is marked `comptime` in MIR. It is never a root or a node
  of the graphs of "No recursion" and "The stack bound", so it may recurse
  (`log2` above), within the evaluator's limits on calls and steps (see
  "Compile-time execution"). Its symbol still counts for
  `resolve::duplicate-symbol` (see "Symbols").
- In its body, a query on types, or on fields and functions, may be called
  anywhere without `comptime`, and a variable may hold a type.
- It is checked as any function is: one that is not generic whether or not
  anything calls it, a generic one in its instances only.
- It runs in the evaluator, with its rules: a volatile access, an `asm` and a
  call of an `extern fn` are errors when an evaluation reaches them.

**Where it may be called.** A call is a compile-time expression. It may be
written

- in a compile-time body: another compile-time function, a type function, the
  initializer of a constant or a static, a `#[copy(..)]` condition, a
  requirement, a `comptime` block;
- in any place required at compile time (see "Compile-time execution"): a
  `comptime` expression, the argument of a `comptime` parameter, the condition
  of an `if comptime`, an array length, a repeat count, the argument of an
  attribute, a variant's value and the others. The rule is the one that says
  where a query on types may be called.

Anywhere else it is **`ty::comptime-fn-at-run-time`**, at the call, written
`f(..)`, `T::f(..)` or `x.f(..)`, with a help to write `comptime` before it.
Each such call is reported: `double(double(n))` is two errors. A call is not
evaluated at compile time just because its function is a compile-time one:
where code is evaluated shows where it is written. A `sym` operand that names a
compile-time function, or a type function, is `ty::asm-sym`: it has no symbol.

`--emit=typeck` and `--emit=mir` show one as `comptime fn`, and `--emit=ast`
and `--emit=hir` show its mark.

### Queries on fields and functions (ADR 0148)

Seven more built-in functions ask which fields and functions a type has, mainly
for requirements. `t` is an expression of type `type`, `name` is a name written
as such, and `i` is an expression of type `usize`.

| Query | Gives |
|---|---|
| `has_field(t, name)` | `bool`: `t` is a struct with a field `name` visible here |
| `field_type(t, name)` | `type`: the type of that field |
| `has_fn(t, name)` | `bool`: `t` has a function `name` visible here |
| `is_generic_fn(t, name)` | `bool`: that function has `comptime` parameters of its own |
| `fn_params(t, name)` | `usize`: the number of its parameters |
| `fn_param(t, name, i)` | `type`: the type of its parameter number `i`, from 0 |
| `fn_return(t, name)` | `type`: its return type |

```
comptime fn is_bus(comptime B: type) -> bool {
    has_fn(B, read)
        && !is_generic_fn(B, read)
        && fn_params(B, read) == 2
        && fn_param(B, read, 0) == &mut B
        && fn_param(B, read, 1) == u8
        && fn_return(B, read) == u8
}
```

- **The name** is one identifier, as the field of `offset_of(T, field)` is. It
  is not resolved: a variable, constant or item with that name changes nothing.
  Any other argument in its place (a path of two segments, a literal, a name in
  parentheses, `self` or `Self`, any other expression) is
  `resolve::member-name`, at the argument, and nothing more is reported of it.
  No byte string and no constant gives a name.
- **Fields.** `has_field(t, f)` is true when `t` denotes a type for which
  `is_struct` is true (a struct, declared or made, one of `core` too) with a
  field `f` visible where the call is written. It is false for every other
  type, a bit-field struct and a peripheral type among them, and for a field
  that is private there. `field_type(t, f)` is the type that the declaration
  writes, and for a made struct the one that its members computed in that
  instance.
- **Functions.** `has_fn(t, f)` is true for a struct, an enum, a bit-field
  struct or a peripheral type, declared or made, with a function `f` visible
  where the call is written; a variant is no function, nor is a field, and a
  compile-time function is one. It is false for every other type. It reads the
  name and the visibility only, so it is true for a function whose requirement
  is false for `t`, which no call can use.
- **Signatures.** `fn_params(t, f)` counts the parameters written in the
  function's own list, the receiver included (2 for `fn read(&mut self, at: u8)
  -> u8`). `fn_param(t, f, i)` is the type of parameter `i` of that list, with
  `Self` and the type's arguments substituted: parameter 0 of that `read` is
  `&mut B` when `t` is `B`. `fn_return(t, f)` is the return type, `()` when
  none is written. The parameters that a function of a made type takes from its
  type (see "Functions of a made type") are not counted anywhere.
- **A function with `comptime` parameters of its own** has no single signature,
  since its types may name them: `has_fn` is true for it, `is_generic_fn` tells
  it apart, and `fn_params`, `fn_param` and `fn_return` of it are an error.
- **Visibility** is judged from the module the call is written in (see
  "Visibility"): in a function of a made type, the module of its maker. A
  requirement and a generic function written in two modules may see different
  fields; what the body of an instance uses is checked there, as always.

**No instance.** A query makes no instance of the function it asks about and
checks none of its requirements. For a function of a declared type the types
are those of its one signature. For a function of a made type, whose types are
computed with the type's arguments, `fn_param` and `fn_return` compute the one
type asked for in the function's **signature with all its `comptime`
arguments** (see "Requirements"), whether the function has requirements or not
and whether the type needs computing or not. `has_fn`, `is_generic_fn` and
`fn_params` make no signature.

- The query is a call edge from the body it is checked or evaluated in to that
  signature, at the query's place, as a call is. What fails in the type is
  found in the signature and gets the notes of its chain.
- The type is checked there as any type of an instance is: the rules on where a
  type may be written apply to it (`ty::unsized`, `ty::reference-position`,
  `ty::type-in-memory`, ...), so do those of `unsafe` and `compile_error`, and
  a broken one makes the query fail. The rules on the parameters of a function,
  such as `ty::param-type`, do not apply: nothing is passed. So a query may
  report errors in a function that is never instantiated, in the types that it
  computes and nowhere else in that function.
- An instance that a call makes computes the same types again, and a failure
  found by both is one diagnostic. `--emit=typeck` and `--emit=mir` show such a
  type's computed body twice when a query and an instance both compute it.

**Errors.** `eval::member-query` is an error of the evaluation that asked, with
its chain: `field_type` of a field for which `has_field` is false;
`is_generic_fn`, `fn_params`, `fn_param` or `fn_return` of a function for which
`has_fn` is false; `fn_params`, `fn_param` or `fn_return` of a function with
`comptime` parameters of its own; and `fn_param` of a parameter past the last.
The message says what is missing, as ``` `read` of `Uart` has 2 parameters;
parameter 2 was asked for ```, and the label what to ask first. An argument that
is erroneous, such as a type whose computation failed, makes the query fail with
no report, and so does a field or a parameter whose type failed.

Only an evaluation that runs the query reports it. Where the type is known when
the MIR is built, as that of a `comptime` parameter, the MIR holds the answer
as a constant if there is one; a query that has none stays an operation there.
So `has_fn(B, read) && fn_params(B, read) == 2` is `false`, with no error, for
a `B` without `read`, in every body: `&&` does not evaluate its right operand
after a `false` one. **`&&` guards only what the evaluation of its right operand
itself runs.** A type position (a length, the operand of `size_of`), the
argument of a `comptime` parameter and a `comptime` expression are bodies of
their own, computed whatever is written before them: for a `B` without the
field `regs`, `has_field(B, regs) && size_of(field_type(B, regs)) == 4` is
`eval::member-query`, as `false && wide([u8; 1 / 0])` reports the division. A
comparison such as `field_type(B, regs) == u8` is guarded, and `if comptime
has_field(B, regs) { .. }` guards all of these. Neither can be written around a
parameter's type, where `if` is no type: a type function that asks `has_field`
in an `if` serves there. Requirements guard each other too (see
"Requirements").

**Cycles.** `has_field`, `has_fn`, `is_generic_fn` and `fn_params` read only the
names of fields, functions and parameters, which are written in the declaration
or the expression: they compute no members of a made type and are part of no
cycle. `field_type`, `fn_param` and `fn_return` need types:

- **Of a made type** they compute all the members, which are computed together,
  also where the type that they give needs none (`&self`): in the members of a
  made type, asking one of these of the type itself is `ty::cycle`, whichever
  field or function it names. A field that the type does not have is
  `eval::member-query` before any member is computed.
- **Of a declared type** they compute only the type asked for. So asking for
  another field of the struct whose field is being computed is no cycle: in
  `struct S { a: field_type(S, b), b: u16 }`, the field `a` is a `u16`. It is
  `ty::cycle` only where the type asked for needs, directly or through others,
  what asks for it.

A cycle may be reported even in a right operand that no evaluation would run.
Where the type asked about is known when the MIR is built, the answer is found
then, and so is its cycle: `false && field_type(S, b) == u8` in a length in the
type of the field `b` of a declared struct `S` is `ty::cycle`. A made type is
known so through a constant that denotes it or through a `comptime` parameter.
In its own members, `Self` and a call that makes it (`M()`) are not: the body
makes the type when it runs, so a query on one of them is a cycle only where an
evaluation runs it, and the same right operand with `field_type(Self, b)` is
accepted there. `size_of(Self)` and `size_of(M())` are `ty::cycle` even in such
an operand, since the operand of `size_of` is a type position.

**Where a call may be written** is as for the queries on types: anywhere in a
compile-time body, and in a body compiled for the target only in a place
required at compile time (`ty::type-at-run-time` otherwise). An argument `t`
that is not a type and an `i` that is not a `usize` are
`ty::mismatched-types`, and another number of arguments is
`ty::wrong-arg-count`. `field_type`, `fn_param` and `fn_return` give a type, so
they may be written where a type is expected (`let r: field_type(T, regs)`),
and a path may go through them (`field_type(S, f)::new()`).

Each name is reserved, as those of the queries on types: an item, module or
`use` with it is `resolve::reserved-name`, while a variable or a function of a
type may have it, and a call of the name alone is always the built-in.
`--emit=typeck` writes the query with the name, `has_field regs`, and its type
argument on the line below; `--emit=mir` writes `has_field(_1, regs)`.

### Requirements: `where` (ADR 0149)

A generic function may say, in its signature, what its `comptime` arguments must
satisfy. A call whose arguments do not is reported at the call, and makes no
instance.

```
fn read_word(comptime B: type, bus: &mut B, at: u8) -> u16
    where is_bus(B)
{
    let hi: u16 = bus.read(at) as u16;
    let lo: u16 = bus.read(at + 1) as u16;
    (hi << 8) | lo
}

fn Ring(comptime T: type, comptime N: usize) -> type
    where is_copy(T), N > 0
{
    struct {
        slots: [T; N],

        pub fn sum(&self) -> u32
            where is_integer(T)
        {
            let mut total: u32 = 0;
            let mut i: usize = 0;
            while i < N {
                total += self.slots[i] as u32;
                i += 1;
            }
            total
        }
    }
}
```

**The form.**

- `where` is a keyword. It follows the return type, or the parameter list when
  there is none, and comes before the body, or before the `;` of a function
  without one. It takes one or more **requirements**, separated by commas; a
  comma after the last is allowed.
- Each is parsed as the condition of an `if` is, so that the `{` of the body
  ends it: `where N > M { .. }` is the requirement `N > M` and the body. A `{`
  or a `;` where a requirement would start is what follows the list, so `where {` is
  `parser::unexpected-token` ("expected a requirement"), and a requirement that
  is a block is written in parentheses, `where ({ .. })`.
- A requirement is a `comptime` expression of type `bool`
  (`ty::mismatched-types` for another). It may name what the types of the
  parameters may name (constants, items, `Self` in a function of a type) and
  **every `comptime` parameter** of the function, in any position of the list,
  those that a function of a made type takes from its maker included. A run-time
  parameter in it is `ty::not-comptime`, and `return` or `?` is
  `resolve::return-in-comptime`.
- Only a **generic function** has requirements: one with `comptime` parameters,
  or a function of a made type, whose instances hold the type's arguments. A
  type function, a compile-time function and an `unsafe fn` that are generic may
  have them. On any other function, an `extern fn` among them, `where` is
  `resolve::where-not-generic`, and its requirements are not looked at. (A
  `comptime` parameter on a function that has a fixed symbol, such as the entry
  function, is `resolve::generic-fixed-symbol`, and no second error is about
  its `where`.)

A requirement on a function of a made type with no `comptime` parameter of its
own makes a function that **some instances of the type** have: with `r: Ring(u8,
4)`, `r.sum()` is accepted, and with `r: Ring(Point, 4)` it is rejected at the
call. The typestate pattern may be written this way too. With `PinState` an enum
without payloads, a call of `set_high` on a `Pin(PinState::Input)` is
`ty::requirement-not-met`:

```
fn Pin(comptime state: PinState) -> type {
    struct {
        pin: u32,

        pub fn set_high(&mut self)
            where state == PinState::Output
        {
            // ...
        }
    }
}
```

**When requirements are checked.** A call of a generic function checks its
arguments in the two passes of "Calls and instances", with one step between
them: after the `comptime` arguments, **the requirements**, in the order they
are written, each evaluated with every `comptime` argument bound, stopping at
the first that is `false` or that fails. Only then is the instance found or
made, and the other arguments checked. This holds for every call that names an
instance: a call written as such, a method call, a call through a type value, a
call in a type position or in the type of a parameter, and the calls checked in
compile-time bodies. A call in a branch not taken of an `if comptime`, or in
code that is never checked, checks no requirement.

- Requirements are evaluated **once for each distinct list of `comptime`
  arguments**, the first time a call needs them, and the verdict is kept for
  every later call with those arguments, from any body.
- Since the first requirement that is false stops the others, a requirement may
  assume those before it, in every position: with `where has_field(T, regs),
  size_of(field_type(T, regs)) == 4`, a `T` without `regs` is rejected by the
  first, and the second is not evaluated, nor is anything in it reported.
- A requirement does not see the body, and nothing in the body is checked
  against the requirements: the body is checked in each instance.
- A requirement **guards nothing of the `comptime` arguments**: each is checked
  against its parameter's type, and that type computed, before any requirement.
  `fn f(comptime T: type, comptime x: T) where is_integer(T)` called as
  `f(Point, p)` is `ty::comptime-parameter-type`, not
  `ty::requirement-not-met`. What it guards is the instance: the types of the
  run-time parameters and of the result, and the body.

**A requirement is a compile-time body**, as a constant's initializer is: marked
`comptime` in MIR, never compiled for the target and never a root of "No
recursion". So an ordinary function that only requirements and other
compile-time bodies call may recurse, and a program with one builds (see "The
stack bound"). This differs from a `comptime` expression in a run-time body,
which exempts nothing: a requirement is written in the signature, outside every
run-time body.

**The signature with all the arguments.** The requirements are evaluated in a
node of the graph of call edges: the signature of "Depth, number and chain of
instances" with the whole list of `comptime` arguments. It follows the rules of
those signatures. It counts one level of depth, and the instance that the same
call makes is at that depth; it is never held, never `ty::instantiation-depth`
itself, never compiled, and shown in no dump; it counts in the limit of 100,000
signatures. The first thing that needs it makes it: a call of a function with
requirements, or `fn_param` or `fn_return` on a function of a made type (see
"Queries on fields and functions"), which computes types in it and evaluates no
requirement. Each call that asks for the verdict is an edge from the calling
body to it, a call written in a requirement is an edge from it, and each
requirement is an evaluation for the limit on nesting. Its note in a chain is
``in `read_word`, called at main.ers:20:9``, the function without arguments; the
one of a function of a made type has the type's arguments, ``in `Ring(Point,
4)::sum`, called at ..``. The place is that of the call or the query.

- A requirement whose evaluation needs the same verdict, as in `fn f(comptime N:
  usize) -> u32 where f(N) > 0 { .. }`, is **`ty::cycle`** ("the verdict on the
  requirements of `f(1)` depends on its own value"), reported once in the
  signature, with its chain. The verdict then fails: no instance is made, and no
  call with those arguments has a report of its own. A cycle that is first met
  from outside the signature, as through a function that is not generic and is
  checked before any call asks for the verdict, is reported as any other
  `ty::cycle`, from what was asked for first, without the signature's chain.
- A requirement that needs the verdict for ever new arguments (`where f(N + 1)
  > 0`) is no cycle: each evaluation nests in the one before, and ends in
  `eval::nesting-depth`.

**A requirement that is not met.** If one is `false`, no instance is made, and
**each call** that checks it is **`ty::requirement-not-met`**:

```
ty::requirement-not-met

  × the call `read_word(u32)` does not meet the requirement `is_bus(B)`
    ╭─[main.ers:21:5]
 20 │ fn g(x: &mut u32) {
 21 │     read_word(u32, x, 0);
    ·     ──────────┬─────────
    ·               ╰── requirement not met
 22 │ }
    ╰────

  required at main.ers:13:11
```

- The message names the instance, as the notes of a chain name it
  (`Ring(Point, 4)::sum` for a function of a made type), and the requirement as
  written: its source text without comments, with each run of white space made
  one space (a comment counts as white space; white space inside a literal is
  kept).
- The one label is at the call. A note gives the place of the requirement,
  before the notes of the chain of the body that holds the call. There is no
  help: the requirement's name is the explanation, and a `compile_error` in the
  body is the way to say more.
- As for anything an instance reports ("What an instance reports"), two calls at
  two places are two diagnostics; one call in a generic body that two instances
  check with the same arguments is one, with the chain that comes first; and
  one that two instances check with different arguments is one for each.

**A requirement that fails** (its check reports, its evaluation stops with an
error of the evaluator, or it reaches a failed value) is reported once, where
it is found, with the notes of the signature's chain: an error of its check at
its place in the generic function, an error of the evaluator where the
evaluation stopped (in `is_bus`, say). A value that failed elsewhere was
reported there. No call reports `ty::requirement-not-met` for it, and no
instance is made. The rules on a type as written, which an instance applies to
what it writes, apply to what a requirement writes: they are reported from the
signature, a broken one fails the requirement, and a requirement that is not
evaluated reports none.

With no instance, whether a requirement was false or failed, the call is checked
as one whose `comptime` argument failed (see "Calls and instances"): each other
argument against its parameter's type if that type needs no computing, and
against `{error}` otherwise, and the call has the type `{error}`.

**A function that no call names** gets name resolution only, its requirements
too: the `resolve::` errors and `ty::not-comptime` are reported, and nothing
else.

A requirement is a value, not a constraint that the compiler reasons with. It
chooses between no functions (there is no overloading), so a call whose
requirement is false is an error. One that holds does not prove that the body
type checks: an `unsafe fn`, a compile-time function, a function whose own
requirement is false, or one visible to the requirement and not to the generic
function passes the queries, and the body, or the call in it, reports in the
instance. `compile_error` stays for what a requirement does not say.

**Dumps.** `--emit=ast` and `--emit=hir` show the requirements of a function,
and `--emit=typeck` shows nothing of them, as of a signature. `--emit=mir` shows
each requirement evaluated as a compile-time body, `comptime fn
requirement(args)() -> bool`, once for each list of arguments (two requirements
of one function have the same name), and the lengths and types written in one as
it shows those of a signature.

### What generic functions do not have yet

- `Option` and `Result` have no functions (`is_some`, `unwrap_or`, ...): a
  program writes a `match` (see "`Option` and `Result`"). A struct literal
  after a call, `Ring(u8, 8) { .. }`, and a path through a call in a pattern
  are not there (see "Paths through type values").
- No requirement is checked against a body, and none chooses between functions
  (ADR 0149): a body is checked in its instances only.
- No function types and no function pointers, so a signature is asked for part
  by part; no queries on the registers of a peripheral type or on the fields of
  a bit-field struct; and a query's name is never computed (ADR 0148).
- No query that gives an element, a pointee or a length, no `match` or `while`
  at compile time (`match comptime x` and `while comptime c` are an ordinary
  `match` and `while` over a `comptime` expression, with every arm and the body
  checked), and no message of `compile_error` computed at compile time (ADR 0143
  to 0145).
- `comptime` parameters have the four kinds of type above.
- No inference of `comptime` arguments and no default arguments.
- A reference is a valid type argument (`first(&u8, r)`); see "References as
  type arguments".

## Types made by functions (ADR 0129 to 0135)

A function whose return type is `type` may **make** a new struct or enum,
written as an expression in its body, and the same arguments give the same
type. A generic data structure is one function: each set of arguments is a type
of its own, with its own layout and functions and no cost at run time.

```
fn Slot(comptime T: type) -> type {
    #[copy(is_copy(T))]
    enum: u8 {
        Empty = 0,
        Full(T) = 1,
    }
}

fn Ring(comptime T: type, comptime N: usize) -> type {
    assert(N > 0);                      // statements may come before the type
    #[copy(is_copy(T))]
    struct {
        slots: [T; N],
        head: usize,
        pub count: usize,

        pub fn new(fill: T) -> Self {
            Self { slots: [fill; N], head: 0, count: 0 }
        }

        pub fn push(&mut self, v: T) -> bool {
            if self.count == N {
                return false;
            }
            self.slots[(self.head + self.count) % N] = v;
            self.count += 1;
            true
        }

        pub fn pop(&mut self) -> Slot(T) {
            if self.count == 0 {
                return .Empty;
            }
            let v: T = self.slots[self.head];
            self.head = (self.head + 1) % N;
            self.count -= 1;
            .Full(v)
        }
    }
}

const ByteRing: type = Ring(u8, 8);             // a name for the type

fn fresh(comptime R: type) -> R { R::new(0) }   // through a `comptime` parameter

fn demo() -> usize {
    let mut r: ByteRing = ByteRing::new(0);     // `ByteRing::new`, see below
    r.push(7);                                  // `x.f()` as for any type
    let s: Ring(u8, 8) = fresh(Ring(u8, 8));    // the same type, written again
    r.count + s.count
}
```

### The expression (ADR 0129)

```
made_type   = { attr } ( made_struct | made_enum )
made_struct = "struct" "{" [ field { "," field } [ "," ] ] { fn_decl } "}"
made_enum   = "enum" ":" int_type "{" [ variant { "," variant } [ "," ] ] { fn_decl } "}"
```

`field` and `variant` are those of the items (see "Structs and arrays",
"Enums"): a field may be `pub`, a variant has an explicit value and may have
payloads. The functions after them are described under "Functions of a made
type". `struct` followed by `{`, and `enum` followed by `:`, begin a made type
wherever an expression may begin; `struct Name` and `enum Name` in a body stay
the parser errors they are. An attribute before an expression that is not a made
type is `parser::unexpected-token`. A made type has no form for a bit-field
struct or a peripheral type.

- `#[packed]`, `#[align(N)]` and `#[linear]` may be written on a made struct,
  and `#[copy]` or `#[copy(e)]` on a made struct and on a made enum with
  payloads, under the rules of the items (see "Layout", "Copies and moves",
  "Linear values"), and with their errors (`#[copy]` on a made enum without
  payloads is `resolve::misplaced-attribute`, so is `#[interrupts]` on one).
- A made type is written only as the **final expression of the body of a
  function whose return type is written `type`**, outside any nested block, `if`
  or loop: the value the function returns. Statements may come before it.
  Anywhere else, a second one in a function included, it is
  `resolve::made-type-position`, at the `struct` or `enum` keyword, with a help
  saying so: a nested block, an `if`, a `let`, a `return` (`return struct { .. };`
  too), a constant (`const Q: type = struct { .. };`), a function that returns
  another type, or one whose return type is an alias of `type`: the rule reads
  the return type as written, so that it is checked when the function is
  lowered, before any constant is evaluated. So a function makes at most one
  type, and the type it makes is its instance's (below).
- Every parameter of a function that makes a type is `comptime`, a receiver
  included: one that is not is `resolve::made-type-parameter`, at the parameter,
  with a help saying to write `comptime`. So the arguments that tell two made
  types apart are exactly the instance's. A type function that makes no type
  keeps the rule of "Type functions": its parameters other than `type` need not
  be `comptime`. A function of a type (an `impl` function) may make a type as
  any function may.

### What the members see

The **members** of a made type are its field types, its payload types, the
values of its variants and the arguments of its attributes (the condition of
`#[copy(e)]` included). They see the items of the module, the `comptime`
parameters of the function (constants of the instance, see "`comptime`
parameters") and `Self`, which names the made type itself. They do not see the
function's local variables or its parameters that are not `comptime`: naming a
local is `resolve::unknown-name`, with a help saying that a member sees the
`comptime` parameters and constants. An item of the module with the name of a
local is the one seen. They are type positions and places required at compile
time (see "Compile-time execution").

`Self` in a member is the type, in a type position and as a value of type
`type`; `Self::name`, and `Self` used as a literal or a call, are
`resolve::unknown-self` in the members (inside a function of the type they
mean what they say, see below). `Self` in the function's body, outside the made
type, keeps its meaning there: `resolve::unknown-self` in a function that is not
a function of a type.

### The type is the instance (ADR 0129)

**A made type is the instance of the function that makes it.** Two calls with
the same `comptime` arguments, compared as for any instance (see "Calls and
instances"), give the same type, from any module and through any path:
`Ring(u8, 8)`, a constant `const ByteRing: type = Ring(u8, 8);`, a generic
function given `T = u8`. Two different instances are two different types, even
with the same fields, and so are two functions that make the same fields: a
`Ring(u8, 8)` where a `Ring(u8, 4)` is expected is `ty::mismatched-types`, with
both shown. The type exists from the moment its instance evaluates the
expression, before its members are computed, so a member may name it:
`next: *const Self`, or `*const Ring(T, N)` inside `Ring`, is a pointer to the
type being made. A field holding the type itself by value is
`ty::infinite-size`, as for an item.

A function that makes a type but that nothing evaluates makes no type: as for a
generic function never called, only the `resolve::` errors of its members are
reported, for a non-generic one too (`fn P() -> type { struct { x: &u8 } }`
reports nothing if `P` is never evaluated).

- **Names.** A made type is shown, in diagnostics and dumps, as its function is
  shown (by its path from the root module, so two functions of one name in two
  modules are told apart) followed by its arguments in parentheses:
  `Ring(u8, 64)`, `ring::Ring(u8, 64)`, `Slot(Ring(u8, 4))`. A function without
  parameters shows its type with empty parentheses, `Point3()`, so that it reads
  as made. `--emit=typeck` lists the made types right after the function that
  makes them, sorted by how they are shown, with their members; the order in
  which the compiler made them shows nowhere.
- **Symbols.** As an argument in a symbol, a made type is spelled by the
  function's full path, then its arguments in parentheses with no space
  (`ring::Ring(u8,64)`); see "Symbols and dumps of instances".
- **Depth and size.** A made type counts as `Option` does for the limits of
  "How deep and how large a type made at compile time may be": its depth is 1
  plus the greatest depth of its arguments that are types, 1 if it has none, and
  its size is 1 plus the sizes of those arguments. Both are given when the
  type is made, so no path numbers a made type as a leaf first. A made type past
  either limit is `ty::type-depth` or `ty::type-size`, at its `struct` or `enum`
  keyword, with the chain of its instance, and the instance's value is then
  `{error}`, silently.
- **Visibility.** A made type has no name in a module. Its module is the
  module of the function that makes it, and it is **reachable where that
  function is visible**: a `pub` function makes types reachable wherever the
  function can be named, also through a `pub use`, a private one only in its
  module and descendants; for a function of a type, the reachability of its
  owner type decides (a `pub` one is reachable where the owner is). Fields
  without `pub` are visible in that module and its descendants and `pub` fields
  wherever the type is reachable (see "Visibility"), a variant wherever the type
  is. The codes are those of the items whatever way the type was named:
  `ty::private-field` for a field read, `resolve::private-field` for a literal
  that gives or leaves out one, `ty::private-variant` for a `.V` of an enum that
  is not reachable, `ty::private-method` for a function.

### When the members are computed (ADR 0129)

A made type's members are computed **after the type is made, never inside the
evaluation that makes it**: making a type only gives it its number. They are
computed, once, at the first of: a check or an evaluation that needs them (its
layout, a field, a variant, whether it is copy or linear, whether it reaches a
failed value, a type that comes out of a computation holding it), and the loop
over instances checking the instance that made it (see "Depth, number and chain
of instances"). So every made type has its members computed and checked, used or
not, and making a type never computes another's members. What is written in
the members is not reported while the function is checked, but when they are
computed, once, with the chain of the instance.

A member's value may need another made type's members
(`[u8; size_of(Ring(T, N + 1))]`, `#[copy(is_copy(Ring(T, N + 1)))]`, a
variant's value or an `#[align(N)]` using `size_of` of another instance); the
evaluation then computes that type's members inside the computation of the
first. Computing the members of a made type is one evaluation, and a member
whose value needs another type's members is another (the table of "How deep
compile-time evaluations may nest" counts the two); **such nesting is limited
with the nesting of every other evaluation**, to a height of 256 whatever the
order in which the types are asked for, as `eval::nesting-depth`. A finite chain
through any number of different makers up to that height (70 functions `F1` to
`F70`, each with a length `size_of(F2())`, ..., `size_of(F70())`, which is
about 140 evaluations) is accepted, in whatever order the compiler meets the types.
The members are computed when something needs them whether or not the instance
that made the type is held (see "Depth, number and chain of instances").

A call written in a member (a type function such as `Ring(T, N + 1)`, a
function that computes a length) is a call edge from the instance that made the
type, at the call's span, and gives the instances it makes their depth and
chain as a call in the body does. A chain through one maker, `*const Ring(T, N +
1)` inside `Ring` or `inner: Ring(T, N + 1)`, is endless unless an `if
comptime` ends it, since a branch not taken names no instance. An endless one is
bounded as a chain of calls is: the first instance past depth 64 is
`ty::instantiation-depth`, with its chain, and no program makes more than
10,000 instances (`ty::too-many-instances`), whatever the order in which the
compiler meets them. A maker may so hold a finite chain of its own types:

```
fn Next(comptime N: usize) -> type { if comptime N == 0 { u8 } else { List(N - 1) } }
fn List(comptime N: usize) -> type { struct { n: usize, next: *const Next(N) } }
```

Each item of this chain is two levels of depth, `List` and `Next`, so
`List(31)` in a constant is the longest accepted. A chain through a length,
`pad: [u8; size_of(Next(N))]` in place of `next`, has the same edges and the
same limit. The walks of type checking that follow members from one
struct or enum to the next (the layout, the check of "Failed lengths and
alignments" and the derivation of linear) keep their own list of types to visit
instead of recursing on the compiler's stack, so a chain of types, even of
several thousand declared structs, is a diagnostic or accepted, never an
overflow of the stack at that point. MIR building does recurse from a struct to
the one it holds by value, and overflows on a long enough chain of structs used
by value in a body (`docs/open-findings.md`).

### What is checked in each instance (ADR 0129)

The members are computed in each instance, with the `comptime` parameters bound
to its arguments, and each check an item's members get applies to them:
duplicate fields and variants and the other `resolve::` checks (once, when the
function is lowered, since they need no argument), `ty::infinite-size`,
`ty::too-large`, `ty::reference-position` (see "References as type arguments"),
the variants' values and `ty::duplicate-discriminant` for two equal ones in one
instance, the attributes' rules and the layout of "Layout". What a check finds
in an instance is reported in the function's body, at the span written there,
with one note per level of the chain of the instance, as any diagnostic of an
instance is ("What an instance reports"):

```
fn Holder(comptime T: type) -> type {
    struct { r: T }                  // ty::reference-position, in `Holder(&u8)`
}
const H: type = Holder(&u8);
```

- A made type is laid out as the item with the same members would be (see
  "Layout"), and crosses calls by value with the rules of "Aggregates by value".
  Code generation sees a struct or an enum.
- The argument of `#[align(N)]`, of a made struct, may name the `comptime`
  parameters, unlike the attributes of a function (see "`comptime`
  parameters"). It is evaluated in each instance with the other members: a
  failure of the argument itself (`8 / (N - 1)` with `N = 1`) is reported for
  every instance, used or not. Whether its value is a valid alignment, which
  needs the struct's natural alignment and so its layout, is reported when the
  struct is laid out (`ty::invalid-align`, `ty::aligned-in-packed`), not when
  it is made: a made struct that nothing lays out reports neither. A failed
  `#[align(N)]` is a failed value of that instance's type (see "Failed lengths
  and alignments").
- `#[copy]` without an argument on a made type with a `T` that is not copy is
  `ty::copy-field-not-copy` in that instance; `#[copy(is_copy(T))]` makes the
  instance simply not copy (see "Which types are copy"). Linear is derived from
  the fields in each instance, as for an item.
- A made type with a failed member (a length in error, a failed `#[align(N)]`
  or `#[copy(e)]`) reaches a failed value, and counts as erroneous: its uses
  report nothing more and the code using it is not built (ADR 0048). The
  other instances are not affected.
- A maker that nothing evaluates is silent, under `--emit=mir` and after it as
  under `--emit=typeck`: what is computed in the members of its type (a variant
  value, an `#[align(N)]` argument, a `#[copy(e)]` condition, an array length)
  is built into no body, so it is not reported either, whether the maker is
  generic or not.

### Functions of a made type (ADR 0130)

After the fields of a made struct, or the variants of a made enum, come its
**functions**, as in an `impl` block (see "Functions of a type and methods"):
functions with a body, `fn` or `pub fn`, `unsafe fn` and `comptime fn` (see
"Compile-time functions") included, with the receivers `self`, `mut self`,
`&self` and `&mut self`, and requirements if wanted (see "Requirements").
Anything else inside (an `extern fn`, the entry or panic function, an interrupt
handler, a constant, a struct, ...) is `parser::impl-item`; a field or a
variant after a function is
`parser::unexpected-token`, so a function after the last member needs a comma
before it. Attributes are those of a function of an `impl`, less two: `#[naked]`
and `#[export]` are `resolve::misplaced-attribute`, since these functions have
instances and a function called by its symbol has none. The argument of the
function's `#[align(N)]` sees constants only, not the `comptime` parameters of
the function that makes the type: a function's attributes are evaluated once
per function, not per instance.

- The functions are in the namespace of the type with its variants: two of one
  name, or a function and a variant of one name, are `resolve::duplicate-item`;
  a function may have the name of a field or of a built-in. A parameter of a
  function, `comptime` or not, with the name of a `comptime` parameter of the
  function that makes the type is `resolve::duplicate-param`, at the inner one.
- A function sees the items of the module, `Self` (the made type), the
  `comptime` parameters of the function that makes the type, and its own
  parameters; not that function's locals (`resolve::unknown-name`).
  `Self { .. }` is a literal of the type and `Self::V` a variant of it, with
  the `resolve::` codes of a literal of a declared type for a missing, unknown,
  duplicate or private field (the members are lowered once, so these are found
  when the function is lowered) and `ty::wrong-payload-count` for the number of
  values of a variant. `Self::f(..)` calls a function of the type. A name the
  type lacks after `Self::` is `resolve::unknown-function` when called,
  `resolve::unknown-variant` in an enum and `resolve::unknown-name` in a struct;
  `Self { .. }` in a made enum is `resolve::unknown-type`. A pattern does not
  resolve `Self::V`: write `.V`.
- **Instances, made on demand.** A function of a made type is generic over the
  `comptime` parameters of the function that makes its type, followed by its
  own: `push` of `Ring(u8, 64)` and `push` of `Ring(u16, 64)` are two instances,
  and `get(3)` of `Ring(u8, 64)` a third with its own argument. The type's
  arguments are part of the type and never written at the call; the function's
  own `comptime` arguments are written in their places (`ring.get(3)`). An
  instance is made by a call that names it, and only then: **a function of a
  made type that no call names is never checked**, it gets name resolution
  only (its `resolve::` errors are reported, its type errors are not), even when
  its type is made. The one part of it that may be checked without a call is a
  type of it that a query computes (`fn_param`, `fn_return`, on a function with
  no `comptime` parameter of its own): it is type checked, and may report any
  error of a type, with no instance made (see "Queries on fields and
  functions"). Every instance made is checked and compiled for the target
  as any instance is, with the call edges, depth, chain and diagnostics of
  "Calls and instances", and is a body of its own for "No recursion" and "The
  stack bound" (a function of a made type that calls itself is
  `analysis::recursion` in that instance). A function of a made type whose
  return type is `type` is a type function.
- **Names and symbols.** A function of a made type is shown as its type followed
  by `::` and its name, `ring::Ring(u8, 64)::push`, and an instance with its own
  arguments adds them, `Ring(u8, 64)::get(3)`; the note of a chain names it so.
  Its symbol is the symbol of the function that makes the type, the type's
  arguments in parentheses, a dot, its name, and its own arguments if it has any:
  `ring.Ring(u8,64).push`, `Ring(u8,64).get(3)`, `Slot(ring::Ring(u8,4)).take`,
  and `Point3().new` for a function without parameters. A diagnostic that names
  a function by its declaration and not an instance (`ty::wrong-arg-count`,
  `ty::private-method`) says `ring::Ring::push`.
- **Calls.** `x.f(..)`, on a value of a made type or a reference to one (see
  "The call `x.f(args)`"), and `Self::f(..)` inside the made type, call the
  function of the type; so does a path through a type value, below. A function
  without a receiver is called `T::f(..)`, and one with a receiver may be called
  so with the receiver as the first argument (`T::push(&mut *r, 1)`).

### Paths through type values (ADR 0130)

A path **whose segment before the last names a constant, or is a `comptime`
parameter, whose declared type is written `type`** (ADR 0137, below), names
something of the type that value denotes, with its last segment:

```
const ByteRing: type = Ring(u8, 8);
const ByteSlot: type = Slot(u8);

fn reset(comptime T: type) -> T { T::new(0) }

fn demo() {
    let r: ByteRing = ByteRing::new(0);                                // a function
    let p: ByteRing = ByteRing { slots: [0; 8], head: 0, count: 0 };   // a literal
    let m: Slot(u8) = ByteSlot::Full(3);                               // a variant
}
```

- `A::f(..)` calls the function `f` of the type; `A::V` and `A::V(..)` are the
  variant `V` of an enum, in an expression; `A { .. }` is a struct literal of
  the type, with the rules of "Structs and arrays" on the fields.
- `A` is one name, or a path through modules to a constant
  (`types::Byte::new()`). A `comptime` parameter is always one name; a path of
  three names before `::` through a parameter is not a type value.
- The type may be declared or made: `const P: type = Point; P::new()` is
  `Point::new()`.
- **The declared type must be written `type`** (ADR 0137). HIR lowering decides
  that a name is a type value before any type is computed, so it sees the
  declared type as written only. Through a constant or a `comptime` parameter
  whose declared type is computed, even to `type` (`const A: type = type;` and
  then `const C: A = Point;` or `comptime T: A`), a call, a variant and a
  literal have the errors of a constant or a parameter of any other type:
  `resolve::not-an-enum` and `resolve::unknown-type` for a constant,
  `resolve::unknown-path` and `resolve::unknown-type` for a parameter. When the
  declared type needs computing (see "Calls and instances"), the error has the
  help "its type is computed, and a path goes through a constant or a `comptime`
  parameter only if its type is written `type`"; with a type of another kind
  (`u32`, `[u8; 2]`) it has none, since the name could never have been a type
  value. A pattern gets no help either: no pattern goes through a type value,
  written `type` or not. Everything else about such a constant or parameter is
  as for one written `type`: it names a type in a type position, and takes and
  compares types. A program that meets the rule writes `type`.
- HIR lowering resolves the segments before the last to the constant or the
  parameter and keeps the last as a name, since the type is known only once
  its value is computed; type checking resolves the rest, in each instance, with
  the instance's chain. **An error keeps the code it has for a declared type
  named directly**: a missing, unknown or duplicate field and a field that is
  not visible are `resolve::missing-fields`, `resolve::unknown-field`,
  `resolve::duplicate-field` and `resolve::private-field` (here reported by type
  checking), a variant built with the wrong number of values is
  `ty::wrong-payload-count`, an enum that is not reachable `ty::private-variant`
  and a function that is not visible `ty::private-method`.
- Two cases have no counterpart for a declared type: a type that has no function
  or variant of the name, or none at all (`u8`, a pointer), is
  `ty::unknown-method` for a call and `ty::unknown-variant` for a variant,
  naming the type; a literal of a type that is not a struct is
  `ty::not-a-struct`. A bit-field struct is not a struct for this: its literal
  is written with its own name.
- In a pattern, a path through a type value is not resolved: it stays
  `resolve::not-an-enum` (a constant) or `resolve::unknown-path` (a parameter),
  and a `.V` pattern matches made enums as any enum. `::` after a call is no
  pattern either: `Option(u32)::None` in a pattern is
  `parser::unexpected-token`. A call in a type position through a constant or
  a parameter (`let x: T::f() = ..`) is a type now, as below.
- Generic code may call the functions of a type it is given (`T::new()`) without
  any declaration of what `T` offers; an instance whose `T` lacks it is
  rejected in that instance (`ty::unknown-method`). A requirement may say what
  `T` must offer, so that the call that gives such a `T` is rejected instead
  (see "Requirements").

### Paths through a call that gives a type (ADR 0140)

A call of a path may be followed by `::`, a name and, in an expression, its
arguments. What comes after the `::` is the path through a type value above,
with its rules, codes and visibility, on the type the call gives:

```
fn demo() {
    let r: Ring(u8, 8) = Ring(u8, 8)::new(0);        // a function
    let m: Slot(u8) = Slot(u8)::Full(3);             // a variant
    let n: Option(u32) = Option(u32)::None;          // a variant of `Option`
    let s: Option(u32) = Option(u32)::Some(3);
    let c: Counter(u8) = Pair(u8, u16)::Wrapped()::new(4); // in the middle
}
```

```
call_path = call { "::" ident "(" args ")" } "::" ident [ "(" args ")" ]
call      = path "(" args ")"
```

- **In an expression**, `Ring(u8, 8)::new(0)` calls the function `new` of the
  type the call gives, and `Option(u32)::None` and `Option(u32)::Some(3)` are
  variants (`Option` and `Result` included, see "`Option` and `Result`"). A call
  in the middle gives the type the next name is looked up in:
  `Pair(u8, u16)::Wrapped()::new(4)`, where `Wrapped` is a type function of
  `Pair` that returns `Counter(A)`. The result is a value as any call or
  variant is. It parses as an operand where a call does (`Ring(u8, 8)::new(0)
  .count() + 1`, `if Flag(u8)::on() { }`, after `&`, `-`, `*` and `as`).
- **What comes before `::` is a type position** (ADR 0125): it is read,
  checked and evaluated as the same text is in `let x: Ring(u8, 8)`. Its value
  is required at compile time and may name constants and `comptime`
  parameters (`Sensor(Bus, E)::new(..)` in a generic function), and no
  variable: `ty::not-comptime` in the arguments of a type function
  (`Ring(u8, n)::new(0)`), and `resolve::unknown-type` in those of `Option`
  and `Result`, which are read as types (`Option(x)::None`), as in a type
  position. It needs no `comptime` and is not `ty::type-at-run-time`. A call of
  a function that does not return `type`, of a variant or of a built-in such as
  `len` has the error it has in a type position (`ty::not-a-type`, ...). The
  declared return type of the function called need not be written `type`, unlike
  the type of a constant a path goes through (ADR 0137): the syntax says that a
  type is meant.
- **What comes after** resolves in type checking, in each instance:
  `ty::unknown-method`, `ty::unknown-variant`, `ty::wrong-payload-count`,
  `ty::private-method` and `ty::private-variant` as above, with the chain of the
  instance. An unknown name after the call in a function nobody calls is not
  reported, as for any path through a type value.
- **The text before `::` is a path and its arguments, or such a call followed by
  others.** A method call (`x.f()::g`), a parenthesized expression, `.V(..)`, an
  index, a literal or a block before `::` is `parser::unexpected-token`.
  `Option(u32)::None::x` is too, at the second `::`: a name without parentheses
  ends the path.
- **There is no struct literal after a call**: `Ring(u8, 8) { .. }` is what it
  was (a parser error or, in `if f(x) { .. }`, the condition and its block).
  A constant of type `type`, a function of the type such as `new`, or `Self {
  .. }` is the way.
- **In a type position** the same call is a type, `type_call = path "(" args
  ")" { "::" ident "(" args ")" }`: a call of a type function of a type that a
  call gives, `x: Pair(u8, u16)::First()`, of a type that a constant or a
  `comptime` parameter written `type` denotes, `x: P::First()` and `x:
  T::First()`, and, in the signatures and bodies of the functions of a made
  type, of `Self`, `Self::First()`. It is resolved as in an expression, in each
  instance, and its value must be a type, else `ty::not-a-type` (the function
  "returns `u32`, not `type`"; a variant named with parentheses is the same).
  It is a call, so it needs computing (see "Calls and instances") and the call
  written in it is a call edge as any in a type position. A name without
  arguments after `::` is no type: after a call it is `parser::unexpected-token`
  ("expected `(`"), and `P::X` keeps the error it had. The same form is read
  where a type is written as an expression (`Option(Pair(u8, u16)::First())`),
  and a variable in its arguments is `ty::not-comptime`, as in any type
  function's.
  A generic driver names the types its parameter offers this way:
  `fn read(comptime B: type, b: &mut B) -> Result(u8, B::Error())`.
- **In the members of a made type** `Self` still names only the type:
  `Self::First()` is `resolve::unknown-self`. A path to a function of the type
  itself by another way, as `W(T)::First()` in a field of `W`, and one through
  a constant that denotes the struct whose field it is, needs the members of a
  type whose members are being computed and is `ty::cycle`, as a length that
  calls a function through such a constant is. `D::First()` in a field of the
  declared struct `D` names the function without looking at `D` and is
  accepted, unless `First` itself needs `D`'s members (`ty::cycle`), and a
  function's return type naming itself, `fn Loop() -> Loop()::First()`, is
  `ty::cycle`.
- **In a pattern** nothing changes: `::` after a call is no pattern, and a path
  through a constant or a parameter is not resolved. `.V` names the variant at
  every position, since its type is known.
- A path through a constant whose declared type is computed, in a type position
  (`x: Computed::First()`), is `resolve::not-an-enum` with the help of ADR 0137
  above.

### `#[copy(cond)]` and `is_copy` (ADR 0131)

A made type is copy for some arguments and not others by the condition of its
`#[copy(e)]`, which may name `is_copy(T)` and the `comptime` parameters, and is
evaluated in each instance when its members are computed:
`Ring(u32, 4)` is copy and `Ring(Transfer, 4)`, with a `Transfer` that is not,
is not. The rules, `is_copy` and the failures of a condition are under "Which
types are copy".

### References as type arguments (ADR 0132)

A reference type is a valid argument of a `comptime T: type` parameter
(`first(&u8, r)`). The positions of "Where a reference may be" are checked on
each instance's types: every type written with a `comptime` parameter, in a
signature, a body or the members of a made type, is checked with the parameters
substituted. With `T = &u8`, `let mut m: T`, `[T; 2]`, `*const T`, `Option(T)`,
`size_of(T)`, a `mut` parameter `x: T`, a field or a payload `x: T` and `&[T]`
are each `ty::reference-position`, at the type written with `T`, with the label
of its position and the chain of the instance; so `Ring(&u8, 4)` is an error at
its field `slots: [T; N]`. A parameter `x: T` and a `let m: T` stay valid:
those are the positions a reference may have. A reference computed outside a
generic function (`const Alias: type = &u8;` and `static S: Alias`) is judged
the same way.

A return type is that of "Returning a reference": `-> T` with `T = &u8`
returns a reference under its rules, checked on each instance's signature
(`fn id(comptime T: type, x: T) -> T` called as `id(&u8, r)` is valid, and an
instance that breaks the rules, `max(&u8, a, b)` with its two reference
parameters, is `ty::reference-return`, in that instance with its chain). A
reference below the top of a return type (`-> Option(T)`, `-> [T; 2]`) is
`ty::reference-position`. The rules on expressions of a reference type already
see each instance's types.

### What stays as it was (ADR 0134, 0135)

- **A pointer to a type that reaches a failed value reaches it too** (ADR 0048,
  kept by ADR 0134): `*const Broken` is erroneous, `size_of(*const Broken)` has
  no value, and a length or alignment computed by a function that takes a
  pointer to its own type is a `ty::cycle`, for a made type in its instance as
  for a declared one (see "Failed lengths and alignments").
- **A `comptime` expression exempts nothing from "No recursion"** (ADR 0135,
  as ADR 0120 and 0126): a function that only `comptime` expressions, arguments
  of `comptime` parameters and array lengths written with `comptime` call is a
  root if it is compiled for the target, and may not recurse. A recursive
  computation at compile time is written in a constant's initializer, a type
  function or a compile-time function, which the `comptime` expression calls or
  reads.

### What types made by functions do not have yet

- One made type per function, as its final expression; no made type in a branch,
  a loop, a constant or a `let`, and no second type from one function.
- No bit-field struct or peripheral type as an expression.
- Paths through type values in patterns, and a struct literal after a call
  (`Ring(u8, 8) { .. }`); functions of `Option` and `Result` (ADR 0139, 0140).
- No check of a body without an instance: the body of a function of a made type
  is checked in each instance a call makes, whatever its requirements say, so a
  library of made types is validated by calling it. A requirement rejects a
  wrong call where it is written (see "Requirements").

## Expressions

### Operators, from tightest to loosest

| Precedence | Operators | Associativity |
|------------|-----------|---------------|
| 1 | calls `f(x)`, indexing `a[i]`, fields `s.f`, `?` (ADR 0046) | left |
| 2 | unary `-` `!` `*` (deref), `&`, `&mut`, `&raw const`, `&raw mut` | prefix |
| 3 | `as` | left |
| 4 | `*` `/` `%` | left |
| 5 | `+` `-` | left |
| 6 | `<<` `>>` | left |
| 7 | `&` | left |
| 8 | `^` | left |
| 9 | `\|` | left |
| 10 | `==` `!=` `<` `<=` `>` `>=` | cannot be chained |
| 11 | `&&` | left |
| 12 | `\|\|` | left |
| 13 | `=` `+=` `-=` `*=` `/=` `%=` `&=` `\|=` `^=` `<<=` `>>=` | right |
| 14 | `return`, `break` and `comptime` with a value | cover the whole expression to their right |

So `flags & MASK == 0` means `(flags & MASK) == 0`, `*p.x` means `*(p.x)`,
`-f()?` means `-(f()?)`, and `a < b < c` is an error. The label of a `break`
comes first and is no operand: `break 'a x` is a `break` of `'a` with the value
`x`, and `break 'a -1` the value `-1`. In the head of a `for`, `..` is looser
than every operator in the table (see "Control flow").

### Typing

- Both operands of an arithmetic, bitwise or comparison operator have the
  same type; nothing converts implicitly (ADR 0008), with four exceptions:
  where a `*const T` is expected, a `*mut T` with the same `T` and
  volatility is accepted, since it only loses permission to write (ADR
  0024); where a `&T` is expected, a `&mut T` with the same `T` is accepted
  for the same reason (ADR 0105, see "References"); where a slice is
  expected, a pointer to an array of its elements is accepted, with the
  array's length (ADR 0031, see "Slices"); and where a `&[T]` or a `&mut [T]`
  is expected, a reference to an array of its elements is accepted, with the
  array's length (ADR 0108, see "Slices behind references").
  These apply wherever an expected type is known, such as a `let`, an
  argument (including an `assert` message), an assignment, `return`,
  `break` values, struct fields, payload values, array elements, `if`
  branches, `match` arms, the tail of a block and the operand of
  `comptime`. Only the outermost pointer or reference converts, volatility
  never changes, and comparisons accept a `*mut T` and a `*const T` in either
  order.
- A literal takes the type expected where it appears; with no expected type
  it is an error. In `x + 1` the `1` takes the type of `x`. A literal
  operand of `as` takes the target type, `usize` for a pointer target, or
  the struct's integer type for a bit-field struct target (ADR 0017,
  0059). An array literal takes its element type from the expected
  type or from its first element with a type of its own.
- A variant named by the expected type, `.V` or `.V(args)`, takes its enum
  where a literal takes its type, from the same expected type: the
  initializer of a `let`, a constant or a static, the right side of an
  assignment, an argument, a payload value, a struct literal's field, an
  array element and a repeat operand, `return`'s value, the tail of a
  function or a block, `comptime`'s operand, the branches of an `if`, the
  arms of a `match` and the values of `break` where these have an expected
  type, and otherwise from a sibling: an earlier `if` branch, `match` arm
  or `break` of the same loop, another array element, the other operand of
  a binary operator. Unlike a literal, it takes nothing from `as` (ADR
  0044, see "Enums").
- `+ - * / %` and unary `-` need integers; unary `-` needs a signed one.
- `& | ^ !` work on integers (bitwise) and `bool` (logical, without
  short-circuit).
- `&& ||` work on `bool` and short-circuit.
- `== !=` work on integers, thin pointers, `bool` and enums without
  payloads (two values of one enum type); `< <= > >=` on integers and thin
  pointers. Slices and enums with payloads cannot be compared, and enums
  without payloads only with `== !=` (ADR 0035, 0039). References cannot be
  compared at all (`ty::invalid-operand`, see "References").
- A literal is never an enum: `m == 3` is `ty::mismatched-types`.
- A value may be at most 2147483647 bytes, half the address space.

### Integer semantics (ADR 0007)

- `+ - *` and unary `-` wrap around, in every build.
- Shift amounts may have any integer type and are masked to the width of
  the shifted value (`x << n` is `x << (n % bits)`). An amount known at
  compile time that is out of range is an error (see below). `>>` is
  arithmetic on signed values.
- `/` and `%` truncate toward zero; the remainder has the sign of the
  dividend. A zero divisor calls the panic function (a divisor known at
  compile time to be zero is a compile-time error). For signed types,
  `MIN / -1` is `MIN` and `MIN % -1` is `0`.

Known issue, not in Erebos: with `-O` on riscv32 with the M extension,
LLVM's RISC-V backend (seen in 22.1 and in 23.1.3, and from plain C with
clang) can drop the high word of an `i64` product. It needs two or more
`i64` multiplications by a large constant such as `-(2^k - 1)`, with `k`
from 34 to 60, in one basic block; the emitted IR is valid and has no
`nsw`, `nuw` or `inbounds`, and `-O0` is correct. Until LLVM fixes it, the
result of such a program built with `-O` may differ from the same program
built without it, and from `comptime`. See `docs/open-findings.md`.

### Checks on values known at compile time (ADR 0032, 0039)

An expression is **known at compile time** when it is built only from
literals, `const` items, variants of enums without payloads (ADR 0035),
written `E::V` or `.V` (ADR 0044), `comptime` expressions, `size_of`,
`align_of`, `offset_of`, unary `-` and `!`, binary operators, `as` and
parentheses. So `Mode::Run as u32` is known; an `if` or a `match` is not.
Aggregates are never known, and neither is any value of an enum with
payloads, not even a variant without payload such as `Msg::Nop`, nor a
constant or `comptime` value of its type (ADR 0039): so every arm of a
`match` on one is checked. Nothing that reads memory is known: not `*p`,
even through a constant pointer (it may be a device register), not a read
of a static or of a register, not `&raw`. A pointer made from an integer
is known by its address; a constant pointing into a static is not known,
since its address exists only after linking. A bit-field struct is a
scalar but its values are not known either (ADR 0059): not a literal of
one, a constant or `comptime` value of its type, `0x83 as Lcr`, a field
read from one, nor an integer made from one with `as`.

These are errors when the operand is known, not only when it is a literal:

| Check | Code |
|-------|------|
| a shift amount outside 0 to the width of the shifted type minus 1, taken with its own type's sign (a negative amount is out of range) | `ty::shift-out-of-range` |
| a divisor of `/` or `%` that is zero | `ty::division-by-zero` |
| an array index not below the array's length, a register array's or a cluster array's included; a bound of a range of an array (`a[x..y]`) past the length, or the start after the end when both are known | `ty::index-out-of-bounds` |
| a value written to a bit field, by a literal or an assignment (not a compound assignment), that does not fit in the field's bits | `ty::field-value-out-of-range` |
| the variant of a `while` or a `loop` (`decreases e`, ADR 0154), when it is known at all: it never changes, so it allows one iteration at most (see "Loop variants") | `ty::known-variant` |

The compound assignments (`<<=`, `>>=`, `/=`, `%=`) are checked too. When
the operand is not a literal, the diagnostic shows its value
(`BITS is 32`). A known operand whose own computation fails, such as
`A / ZERO` in `x / (A / ZERO)`, reports that failure, once, and nothing
about the outer operation.

The branch not taken of an `if comptime` is no case of what follows: it is no
code of its instance, so that neither these rules nor type checking covers it
(see "`if comptime`"). And an `if comptime` is no more known than any `if` is:
`x / if comptime true { 0 } else { 1 }` is accepted, and calls the panic
function when it runs.

Code that cannot run under a condition known at compile time is not
checked by these rules (type checking still covers it):

- the branch an `if` never takes;
- the right operand of `&&` when the left one is known `false`, and of
  `||` when it is known `true`;
- the body of a `while` whose condition is known `false`;
- the body of a `for` whose bounds are both known and whose start is not below
  its end (`for i: u32 in 5..5`): the step and the body are not checked, as a
  `while` with a known `false` condition. The variable of a `for` is never known,
  even when both bounds are: `x / i` in `for i: u32 in 0..3` is accepted, and so
  is an index `a[i]`, which keeps its check at run time;
- the variant of a `while` whose condition is known `false` (`decreases e`, ADR
  0154): it is not checked by these rules, nor by `ty::known-variant`, as the
  body is not;
- the message of an `assert` whose condition is known `true`;
- the arms a `match` whose scrutinee is known never takes (ADR 0037): it
  runs at most one arm, and only that one is checked. When no arm matches,
  which only an enum value that is no variant can cause, such as a
  constant of the enum's type holding one, no arm is checked, and the
  `match` panics where it runs. The scrutinee of an enum with payloads is
  never known, so this never applies to it.

```
const BITS: u32 = 32;
let mask: u32 = if BITS < 32 { (1 << BITS) - 1 } else { 0xFFFF_FFFF };
```

These checks run when a body is lowered to MIR, after type checking, for
every body that type checks (functions, and the initializers of constants
and statics, `comptime` expressions and blocks) and reaches no failed
value (see "Failed lengths and alignments"), whatever errors other bodies
have; `--emit=typeck` stops before them. A body in which they fail is not
run at compile time: an evaluation that needs it reports nothing more.

### Conversions with `as` (ADR 0019)

- Between integers: widening sign-extends a signed source and zero-extends
  an unsigned one; narrowing keeps the low bits; same width reinterprets.
- `bool` converts to integers (`true` is 1); nothing converts to `bool`
  (write `x != 0`).
- An enum without payloads converts to any integer type, as its integer
  type would (ADR 0035). Nothing converts to an enum, not even the enum
  itself: decode an integer with a `match`. An enum converts neither to
  `bool` nor to a pointer.
- An enum with payloads converts to nothing (ADR 0039): its variant is
  read with a `match`.
- A bit-field struct converts to any integer type, as its integer type
  would, and an integer type converts to it only from its own: `0x83 as
  Lcr` and `x as Lcr` with `x: u8` (ADR 0059). A literal operand takes
  that integer type. Reserved bits keep what the integer holds. From
  another integer type, from itself (`l as Lcr`), from `bool` or an enum,
  or to `bool`, a pointer, an enum or another bit-field struct, it is
  `ty::invalid-cast`: narrow or widen first, as `x as u8 as Lcr`. See
  "Bit-field structs".
- Thin pointers convert only to and from `usize`; pointer-to-pointer casts
  may change mutability, volatility and pointee. Casts involving slices
  follow the table in "Slices".
- A reference converts to a raw pointer only, and nothing converts to a
  reference (see "References"). A reference to a slice casts as the slice of
  its mutability does, and a reference to an array as the pointer to it does
  (see "Slices behind references").
- Structs and arrays do not convert.
- Nothing converts to `!`: no value of that type exists (ADR 0034).

### Pointers

- `*p` reads or, as an assignment target, writes through `p`. Writing needs
  `*mut`. `*r` does the same through a reference, and writing needs `&mut`
  (see "References").
- **An access through a raw pointer is an unsafe operation** (ADR 0119): `*p`,
  `p[i]`, `(*p).f`, `(*s)[i]` and a range of `*s` that is read, written or
  borrowed, through a thin pointer, a slice, a volatile pointer or a pointer to
  a peripheral type, needs an `unsafe` block (see "`unsafe`"). Computing an
  address does not: `&raw const p[i]`, a cast, a comparison, `slice(p, n)` and
  `len(s)` are safe, and so is `*r` through a reference.
- A thin pointer is a plain address (`p as usize` is its address); a slice
  is an address and a length. Converting an integer to a pointer does not
  make it valid to dereference; alignment, existence and permissions are
  not checked (ADR 0019). Address 0 is an ordinary address.
- A pointer to a peripheral type, `u: *mut Uart`, reaches one device:
  `(*u).thr` is a register (see "Peripherals"), and `u[i]`, or `&raw mut
  u[i]`, is `ty::peripheral-index`, since a peripheral type has no size,
  so no stride; another device of the same type is reached through a
  pointer to it. A cluster array is indexed at its entry, where its step
  is known: `(*u).ctx[i]`, not through a pointer to its element.

### Volatile accesses (ADR 0013, 0023, 0039, 0058)

An access is volatile when it goes through a volatile pointer, and when
it reaches a register of a peripheral, from the peripheral or through a
pointer to its peripheral type, which is written without `volatile` (see
"Peripherals"). A register access is one volatile load or store of the
register's width, with the guarantee below, and needs none of the checks
below: a register is a `u8`, a `u16` or a `u32`. Device registers are
declared as peripherals; volatile pointers stay for memory shared with a
device that is not a register (a DMA buffer, a frame buffer, memory
another core writes) and for addresses known only at run time (ADR 0013,
amended by 0058).

Through a volatile pointer, every access is to a scalar (an integer,
`bool`, enum without payloads, bit-field struct or thin pointer; such an
enum or struct is accessed as its integer type, ADR 0035, 0059) and is
**exactly one load or store of the scalar's width**, never split, merged,
removed or reordered relative to other volatile accesses, register
accesses included. Volatility carries through fields and indexing:
`(*regs).chan[i].status` is one access of `status`'s width. `x += 1` is
one load and one store, not atomic. Otherwise the program is rejected:

- a whole struct, array or enum with payloads, or a slice stored in
  memory, cannot be accessed through a volatile pointer; through a
  volatile slice, `(*s)[i]` is one access of the element. An enum with
  payloads has no fields, so a volatile pointer to one reaches nothing;
- `u64` and `i64`, and enums without payloads and bit-field structs on
  them, cannot, since neither target makes a 64-bit access in one bus
  access (on ARMv7-M, `ldrd` and `strd` are one instruction that makes
  two): use two `u32` halves in the order the device needs; an enum,
  which nothing converts to, needs an integer type of at most 32 bits, and
  so does a bit-field struct, which only its integer converts to
  (`ty::volatile-too-wide`);
- a field reached through a packed struct cannot be, if its type needs
  alignment, a bit-field struct on `u16` or `u32` included.

A field of a bit-field struct is read through a volatile pointer with one
load of the whole value, and written with one load and one store of it:
`(*p).dlab = true` is a read-modify-write, not atomic. Whether other
fields are written with a neutral value is a matter of write effects (see
"Peripherals").

An access through a **volatile reference** (`&volatile T`, `&mut volatile T`,
see "Volatile references") is volatile in the same way, with the same guarantee
and the same errors: `(*r).len` is one access of its width and `*r` of a struct
is `ty::volatile-aggregate`. A place reached through a reference to a
peripheral type is volatile only at its registers, as through a pointer to one.

Volatile accesses are not ordered against ordinary ones, and the compiler
emits no fence of its own. Handing memory to a device (DMA), or reading
memory a device wrote, is written with the fences of `core::arch` (ADR
0081, see "`core`"): a driver that fills a descriptor with ordinary writes
and then rings a doorbell calls `core::arch::fence()` between them,

```
DESCRIPTORS[0] = Descriptor { addr: buf, len: 64, flags: 1 };
core::arch::fence();
DEVICE.doorbell = 1;
```

and one that reads the buffer after a "done" status calls it between the two
reads. `compiler_fence()` stops the compiler from moving accesses across it
and emits no instruction; `fence()` also orders the accesses in the
hardware (`fence iorw, iorw` on riscv32, `dmb sy` on thumbv7m). Both are
`asm` (see "Inline assembly") and run at run time only.

### Control flow

- `if cond { ... } else { ... }` is an expression; `cond` must be `bool`.
  Both branches have the same type; without `else`, the `if` has type `()`.
- `if comptime cond { ... } else { ... }`, with `comptime` right after `if`,
  checks and compiles only the branch that `cond`, computed at compile time,
  selects in each instance (ADR 0143, see "`if comptime`"). Its type is that of
  the branch taken. Without `else` it has type `()`, and it is
  `ty::if-without-else` where another value is expected, whatever `cond` is.
- `match value { pattern => expr, ... }` runs the first arm whose pattern
  matches; see "`match`".
- `while cond { ... }` has type `()`, even with a constant `true`. It may carry
  a variant, `while cond decreases e { ... }` (ADR 0154, see "Loop variants").
- `loop { ... }` runs until `break`. Its type is that of its `break` values,
  or `!` if it has no `break`. `break value` is only allowed in `loop`. It may
  carry a variant too, `loop decreases e { ... }`.
- `for NAME: TYPE in START..END { ... }` counts over a range of integers and has
  type `()` (ADR 0152, see "`for`").
- `continue` jumps to the next iteration; `break` and `continue` refer to
  the innermost loop, or to the loop whose label they name (see "Loop labels").
  A `break` whose value is a reference is not allowed out of a `critical` block
  (see "`critical` blocks").
- `critical { ... }` runs its block with interrupts masked and has the
  block's value and type; see "Interrupts".
- `unsafe { ... }` is a block that may hold unsafe operations, with the
  block's value and type; see "`unsafe`".
- `return` or `return value` leaves the function.
- `break`, `continue` and `return` have type `!`.
- `e?` gives the value of an `Option` or a `Result`, or returns its
  `.None` or `.Err(x)` from the function; see "The `?` operator".

### `for` (ADR 0152)

```
for NAME: TYPE in START..END {
    BODY
}
```

A counting loop over a half-open range of integers, whose end follows from its
form: the bounds are fixed when it starts, the variable cannot be written, and
the step cannot be skipped or wrap.

- **The form.** `for` is a keyword; `in` is a word recognized only there. `NAME`
  is an identifier, never `_`. `: TYPE` is required, as on every `let` (ADR
  0008): `for i in a..b` is `parser::unexpected-token` at `in`, with a help that
  shows `for i: u32 in a..b`. A `for` may carry a label (see "Loop labels"). It is
  block-like and has type `()`: as a statement it needs no `;`.
- **The range.** `START..END` runs from `START` up to but not including `END`,
  and both bounds are required. `..` is looser than every operator and than
  `as`, as in an index: `for i: u32 in a + 1..n as u32` is `(a + 1)..(n as
  u32)`. Each bound is read as the condition of a `while` is, so a `{` ends it
  and a struct literal or a block in a bound needs parentheses. All of these are
  `parser::unexpected-token`, with a help: `..=` (a range in a `for` is half-open;
  write `a..b + 1` to include `b`, or use a `while` to reach the largest value of
  the type); a bound left out, `a..`, `..b` or `..`; anything after `in` that is
  no range, as in `for x: u8 in s {` or `for i: u32 in n {` (a `for` takes a
  range; to walk a slice `s`, write `for i: usize in 0..len(s)`); and a second
  `..`, as in `a..b..c`. The range is no expression (see "Sub-slices").
- **Scope.** `NAME` is in scope in the body only: the bounds see the names around
  the `for`, so in `for n: u32 in 0..n` the bound is the outer `n`. A `let` of
  the body may shadow `NAME`. A `break` or `continue` in a bound names the loop
  around the `for`, and a bound that has none is `resolve::outside-loop`.
- **Types.** `TYPE` is an integer type: `u8`, `u16`, `u32`, `u64`, `usize`,
  `i8`, `i16`, `i32`, `i64` or `isize`; any other is `ty::for-variable-type`, at
  the type, and the bounds then report nothing more. In a generic function it is
  checked in each instance. `START` and `END` are checked against `TYPE`, and a
  literal takes it: a value of another type is `ty::mismatched-types`, with no
  conversion, and `for i: u8 in 0..300` is `ty::literal-out-of-range`.
- **Meaning.** A `for` means exactly this block, where `next` and `end` are
  variables no code can name, and `<` is signed or unsigned as `TYPE` is:

  ```
  {
      let mut next: TYPE = START;
      let end: TYPE = END;
      while next < end {
          let NAME: TYPE = next;
          next = next + 1;
          BODY
      }
  }
  ```

  So `START` and then `END` run once, in that order (ADR 0018), before the first
  iteration, and a body that assigns what `END` read changes nothing: `end`
  holds a copy. When `START >= END` the body never runs. The step comes before
  the body, so `continue` goes on with the next value and no path through the
  body skips it. As `next < end` before the step, `next + 1` never wraps: the
  loop runs `END - START` times when that is positive, and `END` may be the
  largest value of `TYPE`, which `NAME` never takes (`for i: u8 in 0..255` runs
  255 times), unless the body leaves the loop with `break`, `return` or `?`, or
  never reaches its end. A range that includes the largest value, a count
  down and a step other than 1 are written with a `while`.
- **The variable.** `NAME` is a variable without `mut`, a new one in each
  iteration: assigning it is `ty::assign-immutable`, `&mut NAME` is
  `ty::mut-borrow-of-immutable` and `&raw mut NAME` is
  `ty::address-of-immutable`. Its value may be copied, borrowed with `&` for the
  iteration and shadowed. It is never known at compile time (see "Checks on
  values known at compile time"), and an index by it keeps its check at run
  time even when the bounds show it in range.
- **`break` and `continue`.** `break` leaves the loop. `break value` is
  `resolve::break-value-in-for`, as it is `resolve::break-value-in-while` in a
  `while`: a `for` has no value.
- **At compile time** a `for` runs as the MIR of the block above, so each of its
  statements and terminators counts against the step limit, as those of a
  `while` do (`eval::step-limit`), even when the loop is known to end: `for i:
  u64 in 0..1 << 40` ends and is still stopped by the limit. Inside a `comptime`
  expression or block, and inside the argument of a `comptime` parameter, a
  `for` there is a loop that a `break` or `continue` in it may leave, and its
  variable may be read, as for a `while` and a `let`.
- **In the compiler**, `--emit=ast`, `--emit=hir` and `--emit=typeck` show a
  `for` as a node of its own, with `NAME` among the locals; MIR, validation, the
  analyses, the evaluator and code generation see the loop of the block above,
  with no new construct.

### Loop labels (ADR 0153)

```
'outer: for r: usize in 0..rows {
    for c: usize in 0..cols {
        if grid[r][c] == key { break 'outer; }
    }
}
```

- **The form.** A label (see "Lexical structure") followed by `:` stands before
  `loop`, `while` or `for`, and before nothing else: `'a: { ... }`, `'a: if ...`
  and a label before any other expression, or without `:`, are
  `parser::unexpected-token`, with a help that a label names a `loop`, `while`
  or `for`. The labelled loop starts at its label, and ends a statement without
  `;` as the loop does. There are no labelled blocks.
- **`break` and `continue`.** `break 'name`, `break 'name value` and `continue
  'name` name the loop that has the label `'name`; without a label they name the
  innermost loop, as before. The label comes first after the keyword: `break 'a
  x` is a `break` of `'a` with the value `x`. `return` takes no label.
- **Which loop.** A label names its loop inside the loop's body. A `while`'s
  condition and a `for`'s bounds are outside its body, as they are for an
  unlabelled `break`: a label used there names an enclosing loop of that name.
  A label that no enclosing loop has is `resolve::unknown-label`, at the label
  (a `break 'a` or `continue 'a` with no loop around it at all too, not
  `resolve::outside-loop`). A `comptime` expression or block starts with no enclosing
  loops: the label of a loop
  outside is unknown inside, and a loop inside may take the same label as one
  outside. A loop whose label an enclosing loop already has is
  `resolve::duplicate-label`, at the inner label with the outer one shown; there
  is no shadowing. Loops side by side, and in different functions, may have the
  same label.
- **What it does.** `break 'a` leaves the loop `'a` and every loop and
  `critical` block between them, each `critical` block restoring the interrupt
  state it saved (ADR 0086, see "`critical` blocks"). `continue 'a` goes on with
  the next iteration of `'a` (for a `for`, with its next value) in the same way.
- **Values.** `break 'a value` is allowed when `'a` is a `loop`. When `'a` is a
  `while` or a `for` it is `resolve::break-value-in-while` or
  `resolve::break-value-in-for`: the check is against the loop the label names,
  not the innermost one, and the diagnostic has a second label at that loop. The
  type of a `loop` is that of all its `break` values, those from inside inner
  loops included, and it is `!` only when no `break` names it. A `break` whose
  value is a reference is `ty::reference-position` when it leaves a `critical`
  block, labelled or not.
- **Nothing at run time.** A label costs nothing: HIR resolves it to the loop's
  id, which every `break` and `continue` already carried, and nothing after HIR
  changes. The `hir` and `typeck` dumps do not show labels; `--emit=ast` does.

### Loop variants (ADR 0154)

```
while i < n decreases n - i {
    i = i + 2;
}

loop decreases hi - lo {
    // binary search, with lo <= hi at the start of every iteration
}
```

A variant is the argument that a loop ends, written down and checked at run
time: an unsigned integer that every iteration makes smaller. A loop with a
variant ends or calls the panic function, and never hangs silently.

- **The form.** `decreases VARIANT` follows the condition of a `while` and
  stands right after `loop`; a label comes first, as always: `'search: loop
  decreases hi - lo { .. }`. `decreases` is a word recognized only in these two
  places (see "Lexical structure"); elsewhere it is a name. `VARIANT` is read as
  the condition of a `while` is, so a struct literal in it needs parentheses,
  and a `{` right after `decreases` is `parser::unexpected-token` ("expected a
  loop variant"): a block as the variant needs parentheses too. A loop has one
  variant: a second `decreases`, or a `,` after the variant (`decreases a, b`),
  is `parser::unexpected-token` at it, "expected `{`". A variant may be a
  variable named `decreases`: `while x decreases decreases {` is accepted. A
  `for` takes no variant: `decreases` after its range is
  `parser::unexpected-token`, with a help that a `for` always ends. A `while` or
  a `loop` without `decreases` is unchanged, and nothing requires one.
- **Types.** `VARIANT` is checked with no expected type, and its type must be
  `u8`, `u16`, `u32`, `u64` or `usize`; any other type (a signed integer,
  `bool`, a pointer, an enum, a bit-field struct, `!`, `()`) is
  `ty::variant-type`, at the variant, with a help that a signed value that
  cannot be negative converts with `as`. A literal alone, `decreases 10`, is
  `ty::untyped-literal` (ADR 0008). Any expression of such a type will do,
  calls and reads through pointers or of statics included, and in a generic
  function the check is made in each instance. The variant is an operand of the
  loop like its condition: `*p` in it needs `unsafe`, and a value moved in it
  is moved from there on, in the next iteration too.
- **Meaning.** A `while` with a variant means exactly this block, where
  `first`, `last` and `now` are variables no code can name, and `T` is the
  variant's type:

  ```
  {
      let mut first: bool = true;
      let mut last: T = 0;
      while COND {
          let now: T = VARIANT;
          if !first && !(now < last) {
              // the panic function, with `PanicReason::LoopVariant`,
              // located at `decreases`
          }
          last = now;
          first = false;
          BODY
      }
  }
  ```

  and a `loop` with a variant means the same with `loop` in place of `while
  COND`. `<` is unsigned, and the check wraps nothing and uses no `nsw` or `nuw`
  (ADR 0007). So, in each iteration `COND`, then `VARIANT`, then `BODY` run
  (ADR 0018), and `VARIANT` runs once per iteration that starts and never when
  `COND` is `false`: in `while i < n decreases n - i`, `n - i` is never
  evaluated with `i > n`, where it would wrap. The compiler removes the check of
  a loop it proves, which changes nothing of this meaning (see "Proved loop
  variants").
- **A `loop` has no condition to guard its variant.** `VARIANT` runs at the
  start of every iteration of a `loop`, the one whose body then leaves with
  `break` included, so it must still be smaller there: `loop decreases n - i {
  if i >= n { break; } i = i + 2; }` with `n` odd reaches `i = n + 1`, where `n
  - i` wraps, and calls the panic function although the `break` would have ended
  the loop. A variant that is meaningful only under a test belongs on a `while`
  with that test as its condition. A binary search `loop decreases hi - lo` that
  keeps `lo <= hi` at the start of every iteration is safe.
- **What is compared.** The variant of each iteration is compared with that of
  the iteration before it; the first iteration compares nothing. An iteration
  starts only with a variant strictly below the one before, or the panic function
  is called, so a first variant `v` lets at most `v + 1` iterations start. Each
  time the loop is entered it starts afresh: a loop with a variant inside another
  loop compares nothing in its first iteration of each entry, and a value of an
  earlier entry is never compared.
- **`continue`, `break`, `return` and `?`.** `continue` goes to the test of
  `COND`, as it does without a variant, and so reaches the variant of the next
  iteration: no path skips the check, and `continue` has no rule of its own.
  `break`, `return` and `?` leave the loop with no check: the variant of the last
  iteration is compared with nothing after it, so a body may make the next
  variant larger and then leave. A `break` or `continue` in `VARIANT` names the
  loop around this one, and this loop's own label is not visible there, as in
  `COND` (see "Loop labels").
- **The type of the loop** does not change: a `while` is `()`, and a `loop` is
  the type of its `break` values, or `!` without a `break`, in which case it ends
  only by calling the panic function. A variant bounds the number of iterations
  of its loop, not the time one takes: a body that calls a function that never
  returns, or holds a `loop` without a variant, still hangs.
- **The panic.** A failed check calls the panic function with `reason` set to
  `PanicReason::LoopVariant`, located at the word `decreases`, with an empty
  `message` (see "Panic information"). At compile time it is `eval::panic`, with
  the cause "loop variant did not decrease", at `decreases`; the statements of the
  check count against the step limit (`eval::step-limit`) like all others, and
  the compiler removes no check from code that runs at compile time.
- **Known at compile time.** A `VARIANT` known at compile time (see "Checks on
  values known at compile time") never changes, and allows one iteration at most:
  it is `ty::known-variant`, at the variant, even where the loop may leave in its
  first iteration, as `loop decreases LIMIT { ..; break x; }` does. A `comptime`
  parameter is a constant of its instance, so `decreases N` is reported in the
  instance. It is not reported where those rules do not check: in a `while`
  whose condition is known `false`, and in the code they leave out. A variant
  that is not known but never changes (`decreases n` with `n` never assigned) is
  found at run time.
- **In the compiler**, `--emit=ast` and `--emit=hir` show the variant as part of
  the `while` or `loop` node; MIR has the blocks of
  the block above with `first`, `last` and `now` as unnamed locals, and its check
  is a `panic(loop variant did not decrease)` terminator. Validation, the
  analyses, the evaluator and code generation see an ordinary loop and an
  ordinary check. The compiler removes the check it proves, and reports which
  (ADR 0155 and 0156, see "Proved loop variants" below).

### Proved loop variants (ADR 0155, 0156)

This section is about what this compiler does, and no part of the language: a
program means what "Loop variants" says whether or not a check is removed, and
no program is accepted or rejected because of a proof.

```
while t > 0 decreases t { t -= 1; }          // proved: its check is removed
while i < n decreases n - i { i += 2; }      // not proved: its check stays
```

- **What a proof does.** A check is **proved** when no iteration can fail it. The
  compiler removes a proved check from the program, at `-O0` and at `-O`
  alike: the loop has no comparison, no branch and no call of the panic function
  for it. A check it does not prove stays as ADR 0154 builds it, and still ends
  the loop or calls the panic function. A variant that the proof would show to
  never decrease is no error either, and its check stays: a later compiler may
  prove more without breaking a program.
- **Where it runs.** On the MIR of the whole program, after the analyses of the
  program (shared statics, recursion, moves and borrows, see "Shared statics")
  and before the code is made, for `erebos build` and for every stage from `mir`
  on. So those analyses see the program with all its checks, and their errors
  never depend on a proof. What comes after the removal sees the program without
  the proved checks: `--emit=mir` and `--emit=llvm-ir` show it, and the stack
  bound (see "The stack bound"), which runs after code generation, measures it (a
  function that loses its last check no longer reaches the panic function, and
  its bound may fall). `typeck` and the stages before it know nothing of the
  proof. The proof reads only MIR, which is the same at both optimization
  levels, so the same checks are removed at both and on both targets. A variant
  in a `comptime` expression or constant is not looked at, and a function that
  compile time calls is: but the evaluator runs it before the removal, so code
  run at compile time keeps every check, and its step count (`eval::step-limit`)
  does not change.
- **What it follows.** The proof takes two iterations in a row, along every path
  the body can take from the start of one to the start of the next, and shows
  that the variant of the second, `V'`, is below that of the first, `V`. It
  follows locals of an unsigned integer type or `bool` whose address is never
  taken (no `&`, `&mut` or `&raw` of the local, inside the loop or outside it).
  A value it knows is a constant, the value a local had at the start of the
  iteration, the length of a slice local that the loop does not assign, a sum or
  a difference of such values (which wrap, as always), `a / k` and `a >> k` for
  a constant `k`, and `a % b`; a copy, and a cast between unsigned integers of
  one width, keep the value. A local that the whole function writes once, with a
  constant, before the loop on every path to it, has that constant. The
  conditions of `if` and `while` that compare two known values tell the path
  they hold, as a lower and an upper bound of a value, and a `match` on a known
  integer tells the arm `_` that the value is none of the cases; a branch that
  the bounds show to be impossible is not followed. A call, an `asm` and a `critical`
  block change the locals they write, and no other.
- **The rules.** `V'` is below `V` when one of these holds, with `c` and `k`
  constants, `lo` and `hi` the bounds the path gave:

  | Rule | `V'` is | and |
  |------|---------|-----|
  | D1 | any known value | `hi(V') < lo(V)` |
  | D2 | `V - c` | `lo(V) >= c`, or `hi(V') < 2^w - c + lo(V)` (`w`: the width) |
  | D3 | `V / k`, `k >= 2` | `lo(V) >= 1` |
  | D4 | `V - V / k - 1`, `k >= 2` | `lo(V) >= 1` |
  | D5 | `V - V / k`, `k >= 2` | `lo(V) >= k` |
  | D6 | `a % V` | |

  D1 is a path that sets a counter low (`n = 0`, or `n - 1` under `n > 0`), D2 a
  countdown or a step by a constant, D3 a variant that is divided, D4 and D5 the
  two halves of a binary search (`hi = mid`, `lo = mid + 1`, and `lo = mid` under
  `hi - lo > 1`), and D6 Euclid's algorithm.
- **Proved**, for any `n`, `t` and `s`: `while t > 0 decreases t { t -= 1; }`; the
  same under `!ready() && t > 0`; `loop decreases t { if t == 0 { break; } t -=
  1; }`; `while i < len(s) decreases len(s) - i { i += 1; }`; `while i < 64
  decreases 64 - i { i += 4; }`; `while n > 0 decreases n { n /= 10; }`; a binary
  search with `mid = lo + (hi - lo) / 2`; `while b != 0 decreases b { let r = a %
  b; a = b; b = r; }`.
- **Not proved**, because it can fail: `while i < n decreases n - i { i += 2; }`
  (`n = 2^32 - 1` makes `i` go from `n - 1` to 0), and `loop
  decreases n - i { i += 1; }` (nothing says `i < n`). **Not proved, although it
  cannot fail**: what needs a value the proof does not follow (a field, a read
  through a pointer or of a static, a product, a widening cast, a step read from
  memory, `lo + hi` in `(lo + hi) / 2`, which may wrap, a divisor or a shift
  amount that is a variable, quotients and remainders nested past a size cap),
  or a fact that no branch of the two iterations tests. An `assert` states what
  the proof does not know, at the price of its own check: `assert(i < n);`
  before `i += 1` proves the second loop. A loop over a cursor behind a `&mut`
  keeps its check, since a field is not followed.
- **The limit.** The proof follows every path to its end, and past 4096 states
  (a block and what is known there) it gives up and the check stays. The limit
  bounds the compiler's time.
- **The report.** `erebos build file.ers --emit=variants` prints a line for each
  loop variant that MIR has in a function that is not `comptime`, `core`'s left
  out as in the other dumps, and nothing for a program with no variant, for a
  variant in a `comptime` expression, or for one in code that MIR building finds
  unreachable (a shortened example: the line of `down(5)`, a second instance of
  `down`, is omitted):

  ```console
  $ erebos build variants_report.ers --emit=variants
  variants_report.ers:11:21: timing.wait: proved
  variants_report.ers:20:21: Timer.run: checked: not shown to decrease
  variants_report.ers:26:17: down(3): proved
  variants_report.ers:31:17: twice: proved
  variants_report.ers:32:10: twice: checked: not shown to decrease
  ```

  A line gives the file, the line and the column (counted in bytes from 1) of the
  word `decreases`, as the panic function is told them, then the function by its
  symbol, as `--emit=mir` writes it (a generic function has a line for each
  instance), and the verdict: `proved` (the check is removed), or `checked:` and
  the reason it stays. The lines are in the order of the functions in MIR, then
  of the words `decreases`. The reasons, where the first that holds is the one
  printed:

  | Reason | Meaning |
  |--------|---------|
  | `too many paths` | the proof reached its limit |
  | `the variant's value is not known` | on some path, the variant of the first of the two iterations is a call, a read of memory, or arithmetic the proof does not follow |
  | `not shown to decrease` | on some path, no rule shows `V'` below `V`: the loop may be wrong, or right for a reason the proof does not see |

  The stage runs after the analyses of the whole program, fails with their
  diagnostics, and needs no `memory` block; `-O` and `--target` change nothing
  in it but what they change in MIR. `erebos build` prints nothing about it: a
  check that stays is no fault. The text of the verdicts is for people and may
  change with the proof.
- **What guards it.** A wrong proof removes a check in silence, and the loop
  then hangs. `tests/variants.rs` generates loops over `u8` variables, asks
  `--emit=variants` which are proved, and runs each proved one on a model of the
  loop from every starting value of two of the variables and some of the third,
  looking for a second iteration whose variant is not below the first's (see
  CONTRIBUTING.md).

### Evaluation order (ADR 0018)

Operands, arguments, payload values, array elements and struct literal
fields run left to right, in the order written; `&&`/`||` may skip their
right side, and `assert` runs its message only when the condition is false
(ADR 0031). In an assignment the value runs before the place. In an
assignment to a bit field, `l.f = v`, the value and its check run first,
then the place, then the read of the whole value, then the write; in `l.f
op= v` the check of the new field value comes after the read (ADR 0059,
see "Bit-field structs"). In `base[index]`, the base runs before the
index, and the bounds check before the access; so it is for the index of a
register array or a cluster array (ADR 0064). In a method call `x.f(a, b)`
the receiver runs first and its borrow is taken there, then `a` and `b`, so
the receiver is a place in use while they run (ADR 0114, see "Functions of a
type and methods"). A `match` runs its
scrutinee once, before any arm, and its patterns run no code (ADR 0037,
0040). A read through a pointer, a read of a static (ADR 0030) and a read
of a register (ADR 0058) happen exactly where they are written. A value
that is not a place, used as the base of indexing or a field, is read
where it is written too: in `({ x })[{ x[0] = 9; 0 }]` the block reads `x`
before the index changes it. `e?` runs `e` where it is written, and when
it returns from the function, nothing after it runs: in `f(a()?, b())`,
`b()` does not run when `a()` fails (ADR 0046). In `asm`, the operands and
the places of the outputs run left to right before the code, and the outputs
are stored after it, left to right (ADR 0079, see "Inline assembly").

## `unsafe` (ADR 0119)

Erebos checks moves, linear values, references and borrows, and shared statics.
Each check holds for what it can see, and each ends at a few operations whose
correctness the program vouches for. `unsafe` marks them, so that a function's
text shows whether it relies on the checks or steps outside them, and a review
starts from a search for `unsafe`.

```
// Writes `n` bytes of `c` from `dest`.
// Safety: `dest` points to `n` bytes the caller may write.
pub unsafe fn fill(dest: *mut u8, c: u8, n: usize) {
    let mut i: usize = 0;
    while i < n {
        // Sound: `i < n`, and the caller vouches for `n` bytes at `dest`.
        unsafe { dest[i] = c; }
        i += 1;
    }
}

fn clear(buf: &mut [u8; 8]) {
    // Sound: `buf` is 8 bytes, and 8 are written.
    unsafe { fill(&raw mut (*buf)[0], 0, 8); }
}
```

### The unsafe operations

An **unsafe operation** is one of five. Each is allowed only directly inside an
`unsafe` block; anywhere else it is `ty::unsafe-required`, one error per
operation, at the operation, whose message names it and whose label says what
it does:

1. **An access through a raw pointer.** Reading, writing or borrowing (`&`,
   `&mut`) a place reached through a raw pointer: `*p`, `p[i]`, `(*p).f`,
   `(*s)[i]` and a range of `*s`, through a thin pointer, a slice, a volatile
   pointer or a pointer to a peripheral type (`(*u).thr`), and a method call
   whose receiver borrows such a place. The message says "reading", "writing",
   "reading and writing" (`+=`) or "borrowing" "through a raw pointer", and the
   label "this dereferences a raw pointer". A place reached through a
   reference is not one: `*r`, `r.f` and `r[i]` are safe.
2. **`asm`**, except the body of a `#[naked]` function (see "Naked
   functions"). The label is "this `asm`".
3. **A call to a function whose body the compiler does not check**: an
   `extern fn`, whatever its signature (a reference parameter included), or a
   `#[naked]` function. The labels are "this calls an `extern fn`" and "this
   calls a naked function".
4. **A read, write or borrow of an `extern static`** or `extern static mut`, or
   of a part of one (`c_pair.b = 5` is one write, at `c_pair`). The label is
   "this reads an `extern static`", or "writes" or "borrows"; the message says
   "reading and writing" for `+=`. An operand of an `asm` is touched as its
   kind says: `in` and `const` read, `out` and `lateout` write, `inout` both.
5. **A call to an `unsafe fn`**, as a free function, a function of a type or a
   method (`x.f()`), at run time or at compile time, an `#[export]` one
   included. The label is "this calls `unsafe fn PATH`". A function that is
   several of these (`#[naked] unsafe fn`) is one error, as an `unsafe fn`.

An expression that is two unsafe operations gives two errors: `*f_extern()`
with a raw result is a call and a dereference. The error of a call points at
the call, or at the method's name for `x.f()`; the error of an access at the
dereference (`(*pair)` with its parentheses) or at the whole index `p[i]`.

**What is not unsafe**, because none of it reads or writes memory the program
has not proven it may: `&raw const` and `&raw mut` of any place, one through a
raw pointer and an `extern static` included (the offset of `&raw const p[i]`
wraps and has no `inbounds`, as arithmetic does); casts between pointers and
integers and from references to raw pointers; comparing pointers; `slice(p, n)`
and `len(s)`; a `static mut`, which the checks of "Shared statics" cover;
peripherals and their registers (ADR 0058); a `sym` operand, also of a naked
function or an `extern fn`, which names a symbol and calls nothing; and a call
to an `#[export]` function that is neither `unsafe` nor `#[naked]`. Returning
`&*p`, which "Returning a reference" allows, borrows through a raw pointer and
needs `unsafe`; its rules are unchanged. `unsafe { &raw const c_count }`, a
block that holds only `&raw` of an `extern static`, is `ty::unused-unsafe`.

### `unsafe { }`

```
let x: u32 = unsafe { *p };
unsafe {
    (*regs).ctrl = 1;
}
```

`unsafe` followed by a block is an expression, typed and evaluated as the
block is. As a statement it needs no `;`, as `critical` does not, and as an
arm of a `match` it needs no `,`. It may hold `return`, `break` and
`continue`, and may be nested in, or hold, `critical`, `loop` and any other
block. It allows unsafe operations and **changes nothing else**: every check of
the language (types, moves, linear values, the borrow check, shared statics,
`critical`) holds inside it as outside, a reference may leave it, and it
generates the same MIR as a plain block. Like any block it is a value, not a
place: `unsafe { *p } = 1;` is `parser::unexpected-token`, `(unsafe { *p }) =
1` is `ty::not-assignable`, and `unsafe { *p = 1; }` is the form that writes.
`unsafe` followed by anything else in an expression is
`parser::misplaced-unsafe`.

- **Every `unsafe` block is used.** A block is used when an unsafe operation is
  directly inside it: inside it and not inside an `unsafe` block nested in it.
  A block that is not used is `ty::unused-unsafe`, at its `unsafe` keyword,
  with the label "nothing in it needs `unsafe`"; a nested one gets a second
  label, "inside this `unsafe` block", at the block around it. Two nested
  blocks with no operation are two errors. There are no warnings in the
  compiler: the error keeps every `unsafe` in a program a mark of something
  real. In a generic function, a block is used when **one of the function's
  instances** uses it, and is `ty::unused-unsafe` only when none does, reported
  once with no note of an instance (see "`unsafe` in generic bodies" under "Types
  as values and generic functions"); a generic function with no instance reports
  nothing, except in the types of a function of a made type that a query
  computes, whose blocks are checked as any are (ADR 0148).
- **With `if comptime`** (ADR 0143), the check looks at the branches taken: an
  operation in a branch not taken needs no `unsafe` and uses none. A block is
  `ty::unused-unsafe` only if nothing that is checked uses it **and every branch
  of every `if comptime` inside it is taken** (in a generic function, each by
  some instance): where one is not, an operation in it might use the block.
  - "Inside" is lexical, at any depth, through nested `unsafe` blocks too: a
    branch that nothing takes keeps every block around it from being reported.
  - A branch written in a body of its own inside the block, as in an array
    length (`[u8; { if comptime C { 1 } else { 2 } }]`), is not one of the
    block's: that body is checked with no block around it (below), so nothing in
    the branch could use this one. The `unsafe` blocks written in that body have
    it.
  - An `if comptime` without `else` has one branch, which is not taken when the
    condition is false. A condition that failed takes neither branch.
  - A block that is itself in a branch not taken, by every instance, is not
    looked at.
  - The rule is the same in a function that is not generic, whose one instance
    takes one branch of each `if comptime`. So with `const OFF: bool = false;`,
    `unsafe { if comptime OFF { *p } else { 0 } }` is accepted.
- **Coverage is lexical.** An operation is covered by the `unsafe` blocks
  around it in the source, wherever it is evaluated. The operand of
  `comptime(..)`, an `asm` `const` operand included, is an expression of the
  body it is written in, typed with it and evaluated from it, so it is checked
  once, under the blocks around it.
- **The same in every body.** The rule applies to each body on its own, with
  no `unsafe` block around it: a function, an instance of a generic function
  (which has the operations of its own types, so `*p` is unsafe in `first(*const
  u8, p)` and not in `first(&u8, p)`), a function of a type, a handler, the
  entry and panic functions, and every body that runs at compile time (a
  `const` or `static` initializer, a `comptime` block or item, an enum's
  discriminant, a bit-field struct's bits and defaults, an array's length, a
  repeat count, `#[align]`, a value of the `memory` block, a register's offset,
  a peripheral's address). At compile time the evaluator still checks every
  access it makes and stops on one it cannot make (`eval::invalid-access`,
  `eval::extern-call` and the others); `unsafe` is required there too, so that
  a function means the same at both times.
- **Expressions already in error.** An operation whose operand or callee has an
  erroneous type (an error was already reported for it) counts as unsafe when
  deciding whether a block is used, and is never reported as
  `ty::unsafe-required`: an error is not followed by others it caused. The
  value written by an assignment is not an operand of the write: in `*p = e`
  with `e` in error, the write is still reported outside a block.

### `unsafe fn`

`unsafe fn` declares a function whose callers must uphold a condition the
compiler does not check; a call to it is unsafe operation 5. The keyword goes
after `pub` and before `fn`: `pub unsafe fn`, `#[export] pub unsafe fn`.
It is allowed on a function with a body, at module level or in an `impl`,
`#[export]` and `#[naked]` functions included (a C caller is not affected; an
Erebos caller needs `unsafe`).

- **The body is not an `unsafe` block.** An unsafe operation inside an `unsafe
  fn` needs its own `unsafe` block, and the help of its `ty::unsafe-required`
  says so. The two meanings stay apart: `unsafe fn` is a contract with the
  caller, `unsafe { }` the place where the body relies on its own reasoning.
- An `unsafe fn` whose body has no unsafe operation is not an error: its
  contract may be about state the compiler does not see.
- A generic function may be an `unsafe fn`, and is so in every instance: it is
  written on the declaration, so a call to any instance, as a function or a
  method, is unsafe operation 5, and no form makes a function's `unsafe` depend
  on a `comptime` parameter.
- Elsewhere `unsafe` is `parser::misplaced-unsafe`, with a help per case:
  before `extern fn` (every call to one is already unsafe), `entry fn`, `panic
  fn` and `interrupt fn` (no Erebos code calls them, so no caller can uphold a
  contract), `impl` (the keyword goes on each function), and any item that is
  not a function. `unsafe fn f();` with no body is
  `parser::unexpected-token`, as `fn f();` is.
- In `core`, `memcpy`, `memmove`, `memset` and the twelve `__aeabi_mem*`
  functions are `unsafe fn`, and so is `enable_interrupts` (see "`core`" and
  "Enabling, waiting and testing").

### Naked functions

The body of a `#[naked]` function stays exactly one `asm` expression, with no
`unsafe` block around it: a block there is `ty::naked-body`, with a help saying
that `#[naked]` is the mark. The mark is at the calls instead: a call to a
naked function from Erebos code is unsafe operation 3, as a call to an `extern
fn` is, since in both the compiler checks nothing of what the callee does.

### The convention for `enable_interrupts`

`core::arch::enable_interrupts()` is an `unsafe fn` whose contract is that it
is not called inside a `critical` block or an `interrupt fn`, directly or
through callers: inside one it would unmask interrupts while the check of
shared statics still treats the rest of the block, or the handler, as masked.
Nothing rejects such a call. The convention in `core`, the boards and the
tests is that it is called in an `unsafe` block only from the entry function,
outside every `critical` block in it; any other function that calls it is an
`unsafe fn` with the same contract, which its callers carry up to the entry
function. It is checked when a change is reviewed. In `core` and the boards,
each `unsafe fn` says its contract in a comment above it (`Safety: ...`) and
each `unsafe` block is preceded by a comment saying why it is sound; the test
programs are not under that rule.

### What `unsafe` is not

`unsafe` changes no other check and nothing after type checking sees it: MIR
building lowers an `unsafe` block as a block, and the analyses, the evaluator
and code generation do not change. There are no unsafe attributes, no `unsafe`
on types or `impl` blocks, no `extern fn` declared safe, and no check of
`enable_interrupts` against `critical` and handlers. Generic bodies are
checked per instance (see "Types as values and generic functions"); function
pointers come with their milestone, and a pointer to an `unsafe` function will
say so in its type.

## Inline assembly (ADR 0079, 0082)

Some instructions have no expression in the language: a control register
(`csrr`, `mrs`), `wfi`, a fence, a semihosting request. `asm` is an
expression that copies a template of assembly into the program, with
operands that carry values in and out of registers:

```
let mut cause: u32 = 0;
unsafe { asm("csrr {}, mcause", out(reg) cause, options(nomem, nostack)); }

let mut x: u32 = 5;
unsafe {
    asm("add {x}, {x}, {y}", x = inout(reg) x, y = in(reg) 3 as u32,
        options(pure, nomem, nostack));
}

unsafe { asm("wfi", options(nomem, nostack)); }
```

**An `asm` is an unsafe operation** (ADR 0119): it can write any register or
any memory, which the compiler cannot check, so it is written in an `unsafe`
block (see "`unsafe`"). The one exception is the body of a `#[naked]` function
(see "Naked functions"). The examples below leave the block out where they show
only the syntax of `asm`.

The template is assembly for one target, so a program that holds `asm`
builds for the targets whose instructions it uses (the tests say it with `//
targets:`, see "Targets"); `core::arch` has the portable wrappers (see
"`core`").

### Syntax

```
asm_expr  = "asm" "(" STRING { "," STRING } { "," operand }
            [ "," "options" "(" option { "," option } [","] ")" ] [","] ")"
operand   = [ NAME "=" ] ( "in" "(" where ")" expr
                         | ( "out" | "lateout" ) "(" where ")" out_place
                         | "inout" "(" where ")" expr [ "=>" out_place ]
                         | "sym" ( path | "entry" )
                         | "const" expr )
          | "clobber_abi" "(" STRING ")"
where     = "reg" | STRING
out_place = place | "_"
option    = "pure" | "nomem" | "readonly" | "nostack"
          | "preserves_flags" | "noreturn"
```

- `asm` starts an expression, which is a statement with a `;` (`asm(...);`)
  or the tail of a block. Its type is `()`, or `!` with the option
  `noreturn`. A trailing comma is allowed after the last argument.
  `options(...)` must be the last argument: an operand after it is
  `parser::unexpected-token`.
- The **templates** are the string literals first in the parentheses (see
  "Lexical structure"). They are joined with line breaks into one template,
  so `asm("nop", "nop")` is two instructions. A template holds ASCII bytes
  from `0x01` to `0x7F`; a byte outside them, written with `\xNN` or `\0`, is
  `ty::asm-template`. The compiler does not read the instructions: the
  template is copied into the object with the placeholders replaced, and a
  `$` or any other character is written as it is.
- The **operands** come in three groups, in this order: operands without a
  name, then named operands, then operands with an explicit register and
  `clobber_abi`, which have no name and no number. An operand out of its
  group, or a name on an operand with an explicit register or on
  `clobber_abi`, is `parser::unexpected-token`. A name is an identifier
  followed by `=`; `in`, `out` and the other words of `asm` are valid names.
- The words `in`, `out`, `lateout`, `inout`, `sym`, `clobber_abi`,
  `options`, `reg` and the option names are recognized only in these
  positions; elsewhere they are ordinary names.

### Operands

| Operand | Meaning |
|---------|---------|
| `in(where) e` | passes the value of `e` in a register |
| `out(where) p` | stores into the place `p`, or nowhere with `_`, what the register holds when the code ends |
| `lateout(where) p` | as `out`, with a register an input may also use, since it is written only after every input is read |
| `inout(where) e` | passes `e` and stores the register back into `e`, which must be a place, or into the place after `=>` (`inout(reg) x => y`, `inout(reg) x => _`) |
| `sym path` | the symbol of a function, an external function, a static or an external static (see "Symbols"); the item counts as used, so it is kept in the object. Any other item is `ty::asm-sym`, and so is a generic function, a type function or a compile-time function, which have no symbol in the object; a name that names nothing is `resolve::unknown-name` |
| `sym entry` | the symbol of the entry function, whatever its module and name (ADR 0083): `entry` is a keyword, so no path means it, and nothing follows it (`sym entry::x` is `parser::unexpected-token`). Allowed in any `asm`, also of a program and in a naked function; it is a jump the template writes, so `resolve::call-entry` does not apply |
| `const e` | a value of any integer type, `u64` and `i64` included, computed at compile time (ADR 0027) and written in decimal, with a `-` when negative. A run-time variable is `ty::not-comptime` |
| `clobber_abi("C")` | every register a call of a C function may change is overwritten (see "Registers") |

- `where` is `reg`, which lets the compiler choose a general-purpose
  register, or a string naming one register (see "Registers").
- The **type** of an `in`, `out`, `lateout` or `inout` operand is an integer
  of at most 32 bits (`usize` and `isize` included) or a thin raw pointer
  (to a sized type, not a slice). Anything else (`u64`, `bool`, an enum, a
  bit-field struct, an array, a struct, a pointer to a slice) is
  `ty::asm-operand-type`; convert with `as`. The two sides of an `inout ...
  =>` have one type. An output cannot go to a bit field of a bit-field
  struct, which has no place in memory (`ty::asm-operand-type`): write it to
  a variable first. There is no expected type, so a literal needs `as`
  (`in(reg) 3 as u32`, `const 0x100 as u32`).
- The place of an `out`, `lateout` or `inout` follows the rules of an
  assignment (`ty::assign-immutable`, `ty::write-through-const`,
  `ty::not-assignable`), so a local it writes is `let mut`; the expression of
  an `inout` without `=>` must be a place, or it is `ty::not-assignable`.
- **Widths.** An input narrower than 32 bits fills its register extended by
  its signedness: zeros above a `u8` or `u16`, copies of the sign bit above an
  `i8` or `i16`. An output narrower than 32 bits takes the low bits of its
  register.
- **Evaluation order (ADR 0018).** The operand expressions and the output
  places (their indices, with their checks, and the calls in them) are
  evaluated left to right before the code runs; a check that fails there
  calls the panic function and the code does not run. After the code the
  outputs are stored left to right, so of two outputs to one place the right
  one stays. The place of an `inout` without `=>` is evaluated once: read
  before the code and written after it, so `inout(reg) A[f()]` calls `f` and
  checks the index once.

### Placeholders

`{}` takes the next operand of the first group (those without a name or a
register), `{N}` the `N`-th of them, counting from 0, and `{name}` the
named one; `{{` and `}}` are the braces. A placeholder may appear any number
of times. It becomes the register the compiler chose for the operand, the
symbol of a `sym`, or the value of a `const`. Nothing else goes between the
braces: `{0:x}` and `{ }` are no placeholders. An operand with an explicit
register cannot be placed, since the template writes the register itself
(naming a register in braces is a placeholder that names no operand, whose
help says so), and every other operand must appear at least once. The
mistakes are `ty::asm-template`: a placeholder naming no operand, an unused
operand, an unmatched brace, a `{}` or `{N}` past the last operand without a
name, two operands with one name, and a byte outside `0x01` to `0x7F`. The
label is on the placeholder, through the escapes of the literal, or on the
operand.

### Registers

A string names one register, by the architecture's name or the ABI's.
`ty::asm-register` reports an unknown name, listing the target's, and a
register the compiler keeps for itself:

| | riscv32 | thumbv7m |
|-|---------|----------|
| Names | `x0` to `x31`, `zero`, `ra`, `sp`, `gp`, `tp`, `t0` to `t6`, `s0` (`fp`) to `s11`, `a0` to `a7` | `r0` to `r15`, `sb` (`r9`), `sl` (`r10`), `fp` (`r11`), `ip` (`r12`), `sp` (`r13`), `lr` (`r14`), `pc` (`r15`) |
| Reserved | `x0` (`zero`), `x2` (`sp`), `x3` (`gp`), `x4` (`tp`), `x8` (`s0`, `fp`), `x9` (`s1`, LLVM's base pointer) | `r6` (LLVM's base pointer), `r7` (the frame pointer in Thumb code), `r13` (`sp`), `r15` (`pc`) |
| `clobber_abi("C")` | `ra`, `t0` to `t6`, `a0` to `a7` | `r0` to `r3`, `r12`, `lr`, and the condition flags |

Two names of one register are the same register, so `a0` and `x10` conflict.
Also `ty::asm-register`: one register named twice among the inputs, or twice
among the outputs; a register named by an `in` and by a plain `out`, which
promises a register no input uses (write `inout`, or `lateout` when the output
may reuse the input's register); and an output on `reg`, `lateout(reg)` or
`inout(reg)` beside `clobber_abi`, since the compiler could choose a register
the call overwrites (an `in(reg)` is fine). A register that `clobber_abi`
covers may also be an explicit operand: as an output it is that output, not
a clobber; as an input only, its value is lost when the code ends, as with
`inout(...) e => _`. The registers the code does not list must be as it
found them, the stack pointer balanced.

### Meaning and options

The code is copied into the object as written. Without options, an `asm`
expression:

- runs every time it is evaluated, in program order relative to calls,
  volatile accesses (ADR 0023) and other `asm` expressions;
- may read and write any memory the program can reach, so it is a compiler
  fence: no access to statics or memory reached through pointers moves across
  it;
- may push to the stack, so the compiler aligns the stack pointer as the C ABI
  wants before it;
- may change the condition flags (the ARM ones; riscv32 has none).

The code must not jump out of the template unless `noreturn` says so; breaking
a promise is not defined, and the compiler cannot see it. The compiler may
copy the template, by inlining or by unrolling a loop, so labels inside it
must be local (`1:` and `1b`, `1f`).

| Option | Promise | Effect |
|--------|---------|--------|
| `nomem` | reads and writes no memory | memory accesses may move across it; not a compiler fence |
| `readonly` | reads memory, writes none | writes may not move across it, reads may |
| `pure` | has no effect but its outputs, which depend only on its inputs and, with `readonly`, memory | may be removed when its outputs are unused, or evaluated once for equal inputs; needs `nomem` or `readonly` and an output |
| `nostack` | does not touch the stack | the stack is not aligned for it; without it, the function that holds the `asm` needs `#[stack(N)]` (see "The stack bound") |
| `preserves_flags` | leaves the condition flags as they were | no effect on riscv32, nor beside `clobber_abi("C")`, which covers the flags |
| `noreturn` | never ends | the expression has type `!`; no output operands |

Options that contradict each other or the operands (`nomem` with `readonly`,
`pure` without an output or without `nomem` or `readonly`, `noreturn` with
an output, `out(reg) _` and `inout ... => _` counting as outputs), an option
given twice, `clobber_abi` given twice, and an ABI other than `"C"` (the
only one that exists, ADR 0006) are `ty::asm-options`. Modifiers in
placeholders (`{0:x}`), `inlateout` and ABIs other than C do not exist.

### Naked functions

```
#[export]
#[naked]
#[stack(24)]
fn __aeabi_uldivmod() {
    asm(
        "push {{r4, lr}}",
        "sub sp, sp, #16",
        "add r4, sp, #8",
        "str r4, [sp]",
        "bl {div}",
        "ldrd r2, r3, [sp, #8]",
        "add sp, sp, #16",
        "pop {{r4, pc}}",
        div = sym crate::builtins::__erebos_udivmoddi4,
        options(noreturn),
    );
}
```

`#[naked]` makes a function with **no code of the compiler's**: no prologue,
no epilogue, no stack frame. Its body is exactly one `asm` expression, as a
statement or as the tail of the block, with `noreturn` and only `sym` and
`const` operands, and does everything, returning included
(`ty::naked-body` for a body that is not that: another statement or item, no
`asm`, no `noreturn`, an `in`, `out`, `inout` or `clobber_abi`). The
parameters and the return type say how C calls it, by the C ABI of the target,
and the template finds the arguments where the ABI puts them; the body
cannot name a parameter, and a run-time variable in a `const` operand is
`ty::not-comptime`. The `asm` of the body needs no `unsafe` block, and an
`unsafe` block around it is `ty::naked-body`, whose help says that `#[naked]`
is the mark (ADR 0119). **A call to a naked function from Erebos code is an
unsafe operation**, as a call to an `extern fn` is, since the compiler checks
nothing of what the callee does: it is written in an `unsafe` block. Calls
that are not Erebos calls are unchanged: the ones LLVM generates
(`__aeabi_uldivmod`), the hardware's jump to `_start`, and a `sym` operand of
another `asm`, which is no call. A naked function is called like any other
(from an `unsafe` block) and is the one
way to write a function with a convention no signature has. `#[naked]` goes on
a function with a body, and combines with `#[export]`; on an `extern fn`,
the entry function, the panic function, an interrupt handler or any other
item it is
`resolve::misplaced-attribute`, and twice
`resolve::duplicate-attribute`. LLVM gets the function with the `naked` and
`noinline` attributes. LLVM measures no frame for it, so a naked function that
code running on the target reaches needs `#[stack(N)]`, with `N` all the stack
its assembly takes (`analysis::missing-stack` otherwise, see "The stack
bound").

### At compile time, and errors of the assembler

`asm` cannot run at compile time: an evaluation that reaches one, a call of a
naked function and of `core::arch`'s fences included, is `eval::asm`, with
the `asm` as the first label (inside `core`'s file for the fences). A
function that holds `asm` is still type checked and can be called at run
time. The rule of `unsafe` holds at compile time too: an `asm` written in a
`comptime` block or a `const` initializer needs its `unsafe` block, and
`eval::asm` is what the evaluation then reports (ADR 0119).

The compiler checks operands, registers, types and placeholders; LLVM's
assembler reads the instructions when the object is built, so `--emit=typeck`,
`mir` and `llvm-ir` accept a template that the build rejects. An instruction
the assembler rejects (an unknown mnemonic, a register that does not exist, an
immediate out of range) is `codegen::asm`, at the `asm` expression, with the
assembler's message and the position in the template. Each `asm` is reported
once however many copies the optimizer made, in the order of the source, and
the compiler exits with an error and no object. Some errors exist only in the
whole object: a non-local label defined twice by inlining, an instruction that
fails only with the registers chosen, or more `reg` operands than there are
free registers. When the compiler cannot tell which `asm` LLVM rejected, it
reports `codegen::asm` without a label, with LLVM's message and a help that
says so. An error that is not about inline assembly stays `codegen::llvm`
(ADR 0082). A template that makes LLVM abort the process instead of
reporting (LLVM's `report_fatal_error`) is outside this: it ends the
compiler.

## Modules and paths (ADR 0049)

```
mod uart;                  // the items of uart.ers

mod regs {                 // the items between the braces
    pub const BASE: usize = 0x1000_0000;
}

fn base() -> usize {
    regs::BASE
}
```

**Modules.**

- `mod name { ... }` declares an **inline module**, holding the items
  between the braces, and `mod name;` a **file module**, holding the items
  of its own file. A module is an item of the module that declares it, its
  **parent**. The root file is the **root module**, and the modules form a
  tree under it.
- **Files.** In the root file, `mod uart;` reads `uart.ers` in the root
  file's directory. In any other file, `dir/uart.ers`, `mod regs;` reads
  `dir/uart/regs.ers`: the children of a file module live in a directory
  named after it. An inline module adds its name to that directory: in
  the root file, `mod a { mod b; }` reads `a/b.ers`. There is no `mod.ers`
  and no attribute choosing another path, so each module has exactly one
  file.
- Every directory and file name on that path must be the module's name
  exactly, also on file systems that ignore case: `mod Uart;` does not
  read `uart.ers`, nor `mod timer { mod regs; }` `Timer/regs.ers`. A file
  that is missing, whose name differs only in case, or that cannot be
  read, and a `mod` in the root file whose file would be the root file
  itself (`mod main;` in `main.ers`), are `resolve::module-file`, at the
  declaration, naming the path tried. Such a module is then empty, and
  the other errors of name resolution are still reported, so a use of its
  items is reported too.
- **File names.** Files are named relative to the root file's directory,
  with `/` between directories (`uart/regs.ers`), and the root file by its
  file name, however the command line wrote its path; on a file system
  that ignores case, as its directory lists it (`erebos build MAIN.ERS`
  names `main.ers`). Diagnostics and panic locations (see "Panic
  information") therefore do not depend on the directory the compiler
  runs in. The files of `core` are named `rt/core.ers` and
  `rt/builtins.ers`, so a module of the root module may not be named `rt`
  (`resolve::reserved-name`, ADR 0056), which would let a program file
  have one of their names; a module elsewhere, or a `use`, may.
- **Order.** Files are numbered in the order their `mod` declarations are
  met, depth first, starting from the root file; the files of `core` come
  after every file of the program. Diagnostics, sorted by file and offset,
  and dumps follow that order. A diagnostic may point into several files,
  each shown under its own name.
- Every kind of item may appear in any module, `comptime` blocks, modules,
  `use` declarations and the `memory` block included, and the entry and
  panic functions may be in any module. A `mod` inside a function body is
  `parser::local-mod`, as an `impl` is `parser::local-impl`. No attribute
  applies to a module (`resolve::misplaced-attribute`).
- Module files are read even when a file has syntax errors, so that the
  syntax errors of every file are reported; any of them stops the
  compilation before names are resolved.

**Namespaces.**

- Each module has **one namespace**, holding its items, its child modules
  and the names its `use` declarations bring in. Two of these with one
  name are `resolve::duplicate-item`. The same name in two modules names
  two items. Peripheral types and peripherals are items like any other
  (ADR 0058): a peripheral type named like a struct of its module, or a
  peripheral named like its own type, is `resolve::duplicate-item`.
  The names of a peripheral type's entries (registers, register arrays and
  clusters) belong to it, as field names to their struct. So do the names of
  the functions of a type, written in its `impl` blocks (see "Functions of a
  type and methods"): the namespace of the module does not hold them, and a
  type has a namespace of its own for them, shared with an enum's variants.
- The **built-in names**, the types `bool`, the integer types, `Option`
  and `Result`, and the functions `assert`, `len`, `slice`, `end`,
  `compile_error`, the queries on types (`is_copy`, `is_integer`, ..., see
  "Queries on types") and those on fields and functions (`has_field`, `has_fn`,
  ..., see "Queries on fields and functions"), are seen from every module, as
  single names, and no item, module or `use` may take one
  (`resolve::duplicate-type`,
  `resolve::reserved-name`); a function
  of a type may, as it is named only after `T::` or `x.`. Nor may
  any take `core`, the name by which every module names the module `core`
  (ADR 0052).
- A **single name**, such as `x` or `Config`, is looked up among the
  locals (in a body), then in the namespace of the module where it is
  written. It is **never looked up in a parent**: a child module writes
  `super::x`, or brings the name in with `use super::x;`. When a name is
  found nowhere but a module around the current one has it, the error's
  help writes the path to it.

**Paths.** A path is names separated by `::`: `uart::init`,
`uart::Mode::Run`, `crate::uart::regs::BASE`.

- Its first segment is one of:
  - `crate`: the root of the module tree the path is written in, the root
    module (inside `core`, the root of `core`);
  - `super`: the parent of the current module, and `super::super` its
    parent's parent; `super` appears only at the start of a path, and
    `a::super` and `crate::super` are `parser::unexpected-token`;
  - `core`: the root of `core`, from any module (see "`core`");
  - any other name: looked up in the namespace of the current module, or
    as a built-in name, never among locals.
- Each following segment is looked up in the namespace of the module
  named so far. When the path so far names an enum, the next segment is
  one of its variants, or one of its functions, and ends the path:
  `uart::Mode::Run`, `uart::Mode::Write(3, 4)`, `uart::Mode::parse(3)`. When
  it names a struct, a bit-field struct or a peripheral type, the next segment
  is one of its functions and ends the path: `uart::Uart16550::new()` (see
  "Functions of a type and methods"). `Self` is a first segment too, inside an
  `impl`, and names its type.
- Each segment must be visible from the module the path is written in
  (see "Visibility").
- Paths go wherever an item is named: types (`uart::Config`,
  `Option(uart::Config)`, `*const uart::regs::Block`, `*mut
  uart::Uart16550`), constants, statics, peripherals (`uart::UART0.thr`),
  calls (also of a function of a type, `uart::Config::new()`), struct literals
  (`uart::Config { baud: 115_200 }`), variants and patterns
  (`uart::Mode::Run`), and the type operand of `size_of`, `align_of` and
  `offset_of`. Locals, fields and the names declarations give are single
  names.
- `crate`, `super`, `self`, `Self`, `impl`, `mod`, `use` and `pub` are
  keywords; `core` is a reserved name.

The errors of a path say in which module each name was looked up ("not
found in module `uart`"):

| Path | Error |
|------|-------|
| a last segment that names nothing | the code of its position: `resolve::unknown-type` for a type or a struct literal, `resolve::unknown-function` for a callee, `resolve::unknown-name` for a value or a pattern, `resolve::unknown-variant` after an enum |
| a last segment that names an item of another kind, such as a constant as a type | the code of its position, labelled with what the item is ("a constant, not a type"); in a pattern, `resolve::not-a-constant` |
| a segment followed by `::` that names nothing | `resolve::unknown-path` |
| a segment followed by `::` that names neither a module, an enum nor a type with functions: a constant, a variant or a function of a type (`Mode::Run::x`, `Ring::new::x`), a built-in type or function (`u8::MAX`), `Option` or `Result` without the arguments that make the type (`Option::None`; write `Option(u32)::None`) | `resolve::not-an-enum` |
| a module where a type, a value, a function, a struct or, in a pattern, a constant or a variant is expected (`let x: uart`, `uart()`, `uart { }`) | `resolve::misused-module` |
| `super` in the root module, or `super::super` one level below it | `resolve::super-at-root` |

**Names in diagnostics and dumps.** An item outside the root module is
shown by its path from the root, `uart::init`, `uart::Config`,
`core::PanicInfo`, in diagnostics and in the `hir` and `typeck` dumps;
items of the root module keep their own names, so one-file programs show
what they showed before modules. A function of a type is shown by the path of
its type and its name, `uart::Config::new`, and `Config::new` for a type of
the root module. The `mir` and `llvm-ir` dumps name functions and statics by
their symbols, `uart.init`, `uart.Config.new` (see "Symbols").

## `use` (ADR 0049, 0050)

```
use uart::putc;
use uart::regs::BASE as UART_BASE;
use crate::timer::{init, Tick, regs::CONTROL,};
pub use regs::Block;
```

- `use path;` brings the item or module the path names into the
  namespace of the module of the `use`, under the path's last name; `use
  path as name;` under `name`. Braces after `::` list several paths from
  one prefix, each with an optional `as`, with a trailing comma allowed.
  The paths between braces are names separated by `::`: braces do not
  nest, and `crate`, `super` or nothing between them is
  `parser::unexpected-token`.
- A `use` path resolves as every path does, from the module of the `use`:
  from its namespace, `crate`, `super` or `core`, each segment visible
  there. It may go through a name another `use` brought in. `use`
  declarations, like items, apply whatever their order and their files.
- A path made only of `crate`, `super` or `core`, as `use crate;` or `use
  super as parent;`, brings in no name and is `parser::unexpected-token`.
  A `use` inside a function body is `parser::local-use`.
- A `use` names an item or a module, never a variant
  (`resolve::use-variant`): bring in the enum and write `E::V`, or `.V`
  where the type is known (ADR 0044). A built-in name is no item either:
  `use u8 as byte;` and `use u8;` are `resolve::unknown-path`, the second
  reported once, and the built-in names are seen from every module
  already. A last segment that names nothing is
  `resolve::unknown-path` too.
- A `use` names no function of a type either (`resolve::use-type-function`,
  ADR 0113): `use ring::Ring::new;` would make a bare `new()` hide the type the
  call is about. Bring in the type, `use ring::Ring;`, and write `Ring::new()`.
  `self` and `Self` name no item, and start no `use` path that resolves
  (`resolve::unknown-path` for `self`, `resolve::unknown-self` for `Self`).
- The name a `use` brings in is in its module's one namespace: no item,
  module or other `use` of that module may have it
  (`resolve::duplicate-item`), and it cannot be a reserved name or a
  built-in type's name.
- A `use` whose target can only be found through itself, as `use b::x;`
  in module `a` with `use a::x;` in module `b`, or `use x;` where nothing
  else is named `x`, is `resolve::use-cycle`, reported once, at the first
  `use` of the cycle in file order, then offset, naming the others.
- Once a `use` is reported in error, the uses of the name it brings in
  report nothing more.
- There are **no glob imports** (`use uart::*`) and **no prelude**: every
  name a module uses is written in that module or in the `use` that
  brings it in, and an item of `core` is written `core::x` or brought in
  with `use`.
- A `use` is private unless declared `pub`: `pub use` makes the name it
  brings in a `pub` name of its module, so that a module can offer items
  of its private children (see "Visibility").
- No attribute applies to a `use` (`resolve::misplaced-attribute`), and a
  `use` gives nothing a symbol.

## Visibility (ADR 0050, 0054)

```
pub struct Config {
    pub baud: u32,
    divisor: u16,
}

pub fn config(baud: u32) -> Config {
    Config { baud: baud, divisor: (48_000_000 / (16 * baud)) as u16 }
}
```

**Items.**

- An item, module or `use` is **private** unless declared `pub`. A
  private item is visible in the module that declares it and in that
  module's descendants; a `pub` item wherever its module is.
- `pub` comes after the attributes and before the item's keywords: `pub
  fn`, `pub unsafe fn`, `pub extern fn`, `pub static mut`, `pub extern static`, `pub
  struct`, `pub enum`, `pub const`, `pub peripheral`, `pub mod`, `pub
  use`, `pub panic fn`, `#[export] pub fn`, and before a function of an `impl`
  (below). On a `comptime` or `memory` block, which has no name, on an `impl`
  block, whose functions carry their own, and on the entry function, which
  nothing may call, it is `parser::misplaced-pub`. Before a field or a register it is
  allowed (below); before anything else, such as a variant, a parameter, a
  `let` or another `pub`, it is `parser::unexpected-token`.
- A path is usable where **each of its segments** is visible: a `pub` item
  inside a private module is usable only where that module is. Naming an
  item that is not visible is `resolve::private-item`, pointing at the use
  and at the declaration; the item is still resolved, so nothing else is
  reported about it. `core` follows the same rules: its private items are
  its own.
- An item is **reachable** from a module when some path written there
  would name it and be usable, through `pub use` names too: an enum of a
  private module offered with `pub use` is reachable wherever the
  `pub use` is. What writes no path to the item, `.V` and fields, is
  judged by reachability.
- **`pub use`** makes the name it brings in `pub`. The item it names,
  through any other `use`s, must itself be declared `pub`
  (`resolve::private-reexport`): re-exporting cannot widen what an item
  declared. Only the item's declaration counts: a `pub use` may offer a
  `pub` item through a name that a private `use` brought in.
- The compiler calls the entry and panic functions whatever their
  visibility.

**Fields.**

- A **field is private** unless declared `pub`: visible where a private
  item of the struct's module would be, in that module and its
  descendants. A `pub` field is visible wherever its struct is reachable.
- Where a field is not visible, **no place may name it**: reading or
  writing `c.divisor`, `&raw const c.divisor` and
  `offset_of(Config, divisor)` are `ty::private-field`. So is naming a
  `pub` field of a struct that is not reachable there, such as a value of
  a private type returned by a `pub fn`.
- A **struct literal** of a struct with a private field, outside that
  field's visibility, is `resolve::private-field`, whether it gives the
  field or leaves it out: a literal gives every field, so it cannot be
  completed there. The error names every private field, and
  `resolve::missing-fields` is not reported for that literal. Such a
  struct is built outside its module only by a function of that module.
  The exception is a bit-field struct (ADR 0059): `..` may leave out a
  field that is not visible, when it has a default or a write effect. A
  literal that names an invisible field, or leaves one out with neither,
  is still `resolve::private-field`.
- Visibility changes no layout: private fields are laid out, copied and
  passed like any other, and `size_of` counts them.
- **Registers** follow the rules of fields (ADR 0058, 0064): a register,
  a register array or a cluster is
  private to the module of its peripheral type unless declared `pub`
  (`pub read lsr: u8 at 5`), and a `pub` one is visible wherever its
  peripheral type is reachable, and only there. Where a register is not
  visible, no place may name it, through a peripheral or through a
  pointer (`ty::private-register`): a `pub` peripheral of a private
  peripheral type is reachable, but its `pub` registers are not seen
  through it, as the `pub` fields of a `pub static` of a private struct
  are not. A driver module can keep its registers private and offer
  functions.

**Functions of a type (ADR 0113, 0114).**

- A function of a type without `pub` is visible in the module that declares
  the type (the `impl`'s module) and its descendants, as a private item is. One
  with `pub` is visible wherever the type is reachable, and only there: a
  `pub` method of a type that is not reachable is not called through a value
  either, so `m::make().f()` is `ty::private-method` when `m`'s type is
  private, and a module keeps the operations of its private types to itself.
- `T::f` is usable where each segment is visible, `f` included (otherwise
  `resolve::private-item`, pointing at the use and at the function). A method
  named by `x.f()` is judged the same way and is `ty::private-method`, pointing
  at the call and at the function.
- Like other items, a function of a type is checked where it is named, never in
  signatures, and its visibility changes no symbol.

**Variants.**

- The variants of an enum, and their payloads, are visible wherever the
  enum is reachable, and only there. `uart::Mode::Run` checks `Mode` as
  every path checks its segments; `.Run` (ADR 0044), which does not write
  the enum, is `ty::private-variant`, in an expression or a pattern, where
  the enum it names is not reachable. So `set(.Run)` and `match get() {
  .Run => ... }` in another module are rejected when `Mode` is private,
  even if `set` and `get` are `pub`: only the module of a private enum,
  and its descendants, make its values or name its variants.
- Where an enum is not reachable, **only `_`** matches its values without
  naming a variant, as a whole arm or inside a payload (`.Some(_)`). A
  `let` pattern names no variant, but its type, always written, cannot
  name the enum there (ADR 0054); a `let` of a reachable type that holds
  the enum, such as a `pub` enum with a payload of it, still covers the
  enum's values inside.
- A `match` that leaves values unmatched is `ty::non-exhaustive-match`,
  with its witnesses as usual. When a shown witness names, at any depth, a
  variant of an enum that is not reachable from the module of the `match`
  (`uart::Mode::Run`, `.Some(uart::Mode::Run)`), the help says to cover
  them with `_`, which names no variant, and proposes nothing else, even
  when other witnesses could be written: one `_` arm covers them all.

**Types made by functions (ADR 0129, 0130).**

- A type made by a function has no name in a module: its module is the module
  of the function that makes it, and it is reachable wherever that function is
  visible (a `pub` function, also through a `pub use`; a private one in its
  module and descendants). Its fields, variants and functions follow the rules
  above with that module and that reachability, whatever way the type was named,
  a constant or a `comptime` parameter included. See "Types made by functions".

**What visibility is not.**

- It controls names, not memory: a private static may still be reached
  through a pointer the module hands out.
- It is checked where a name is used, never in signatures: a `pub fn` may
  take or return a private type. Outside the module the type cannot be
  named, so, with types always written (ADR 0008), such a value can only
  be passed on.
- It does not change symbols: a private function or static is still
  emitted, as an external symbol of the object file (see "Symbols").
- Evaluation at compile time is unaffected.

## Symbols (ADR 0051)

- The symbol of a **function with a body or a static** (`static`, `static
  mut`) is its **path joined by dots**: the names of the modules from the
  root of its tree down to it, then its own name. `fn init` in `uart` is
  `uart.init`; `static BASE` in `uart::regs` is `uart.regs.BASE`. The root
  module contributes no name, so **items of the root module have their own
  names** as symbols. The root of `core` contributes `core`.
- The symbol of a **function of a type** is the path of its type joined by
  dots, then its name, the type counting as the last module (ADR 0113): `push`
  of `Ring` in module `ring` is `ring.Ring.push`, and of a `Ring` of the root
  module `Ring.push`. A type and a module of one name cannot share a module's
  namespace (`resolve::duplicate-item`), so such a symbol never equals the
  symbol of an item, nor of another function of a type. `#[export]` does not
  apply to one (`resolve::misplaced-attribute`), so every function of a type
  has a path symbol, and `sym Ring::push` in an `asm` is that symbol.
- The symbol of an **instance of a generic function** is its function's symbol
  followed by the `comptime` arguments in parentheses, separated by commas
  with no space: `max(u32)`, `uart.fill(u8,16)`, `Buf.get(2)`. Such a symbol
  holds parentheses, commas, colons and spaces, and never equals another
  instance's; see "Types as values and generic functions" for how each
  argument is spelled. A generic function has no symbol of its own, so a `sym`
  operand cannot name it (`ty::asm-sym`), and `#[export]`, `extern`, `entry`,
  `interrupt` and `#[naked]` functions are never generic
  (`resolve::generic-fixed-symbol`).
- The symbol of a **function of a type made by a function** is the symbol of
  the function that makes the type, the type's arguments spelled in parentheses
  as above, a dot, its name, and its own arguments in parentheses if it has any:
  `ring.Ring(u8,64).push`, `Ring(u8,64).get(3)`, `Slot(ring::Ring(u8,4)).take`,
  and `Point3().new` for a function without parameters (ADR 0130). A made type
  as an argument is spelled by the function's full path and its arguments:
  `ring::Ring(u8,64)` (ADR 0129). `#[naked]` and `#[export]` do not apply to
  these functions (`resolve::misplaced-attribute`), since each instance has its
  own symbol.
- **`#[export]`** before a function with a body or a static gives it its
  **own name** as its symbol, whatever its module:

  ```
  #[export]
  pub fn uart_rx_ready() -> bool { ... }    // symbol `uart_rx_ready`
  ```

  On an item of the root module it changes nothing, and is allowed, so
  that an item can move between modules without changing its symbol. It
  takes no argument (`resolve::attribute-argument`), and given twice is
  `resolve::duplicate-attribute`. On any other item (`extern fn`,
  `extern static`, struct, enum, constant, peripheral type, peripheral,
  module, `use`, `comptime` block) it is `resolve::misplaced-attribute`.
- An **`extern fn` or `extern static`** always has its own name, in any
  module: it names a symbol defined outside the program.
- The entry and panic functions and the interrupt handlers follow the same
  rules (a handler `tick` in `timer` is `timer.tick`, or `tick` with
  `#[export]`). `sym entry` (see
  "Inline assembly") is the entry function's symbol, whatever it is, and
  it is how `core`'s `_start` jumps to it.
- A dot occurs in no Erebos or C identifier, so a path symbol never equals
  a plain name. C code names the root module's items and the exported
  ones; to call another function from C, mark it `#[export]`. Linker
  scripts and debuggers accept dots (`break 'uart.init'` in gdb).
- **Every symbol of the program is unique.** Two items with one symbol, in
  any modules, `core` included, are `resolve::duplicate-symbol`, pointing
  at both: a root `fn putc` and an `#[export] fn putc` in `uart`, or one
  `extern fn c_checksum` declared in two modules. The fix for the latter
  is to declare it once and bring it in with `use`; nothing checks that two
  declarations of one C function agree. Against a symbol of `core`, such
  as a root `fn memcpy`, the help names the function of `core` to call. Two
  items with one name in one module are `resolve::duplicate-item`, and are
  not reported again, nor is an item whose name starts with `__`, already
  `resolve::reserved-name`. A compile-time function and a type function have no
  symbol (ADR 0147) and take no part in this: a `comptime fn log` of the root
  module and an `extern fn log` of another module do not clash.
- **Reserved names.** LLVM gives symbols starting with `llvm.` a meaning
  of their own, so `llvm` is a reserved name in the root module for a module
  and for a struct, a bit-field struct, an enum and a peripheral type, whose
  functions would have such symbols (`resolve::reserved-name`, ADR 0113); a
  module or a type of another module, or any other root item, may be named
  `llvm`. `_start` stays reserved in every module, with or
  without `#[export]`, as a function, a `static`, an `extern fn` or an
  `extern static`, because `core::arch` defines it (ADR 0083): the program gets the one
  `resolve::reserved-name`, whose help says so, and not also a
  `resolve::duplicate-symbol` against an item of `core` it cannot name. So
  are names starting with `__` (ADR 0052).
- Symbols are not visibility: every function and static, private or not,
  is emitted as an external symbol of the object file (ADR 0030). Byte
  strings and other constant data keep private names, and bodies run only
  at compile time are not emitted.
- Peripheral types and peripherals have no symbol: nothing is emitted for
  them, and a peripheral's address appears in the code that uses it
  (ADR 0058).

## Memory maps (ADR 0057)

```
const KIB: usize = 1024;

memory {
    region FLASH { origin: 0x0800_0000, size: 64 * KIB }
    region RAM { origin: 0x2000_0000, size: 16 * KIB }
    region SRAM2 { origin: 0x2000_4000, size: 16 * KIB }

    code in FLASH;
    data in RAM;
    stack in RAM { size: 2 * KIB }
}
```

A `memory` block gives the board's memory as **regions**, ranges of
addresses with a name, and says in **placements** what each region holds.
The compiler checks it and generates the linker script from it.

**The block.**

- A `memory` block is an item, in any module, so that a module describing
  a board can hold it. A program has at most one: a second one anywhere in
  the program is `resolve::duplicate-memory`. To be built into an
  executable, or to print its linker script (see "Building"), a program
  needs one (`link::no-memory-map`); the other stages do not.
- Its grammar, where regions and placements come in any order:

  ```
  memory_block = "memory" "{" { region | placement } "}"
  region       = "region" NAME "{" "origin" ":" expr "," "size" ":" expr [","] "}"
  placement    = "code" "in" NAME ";"
               | "data" "in" NAME ";"
               | "stack" "in" NAME "{" "size" ":" expr [","] "}"
  ```

  A syntax error in it is a `parser::unexpected-token`.
- `memory` starts a block only where an item starts and `{` follows it;
  the words inside (`region`, `origin`, `size`, `code`, `data`, `stack`,
  `in`) are recognized only there. Elsewhere all of them are ordinary
  names, of variables, functions, modules or fields.
- Inside a function body, `memory {` followed by `region` and a name, or
  by `code`, `data` or `stack` and `in`, is `parser::local-memory`.
  Anything else after `memory {` there is a struct literal, as
  `memory { data: 1 }` for a struct named `memory`.
- Attributes do not apply to a `memory` block
  (`resolve::misplaced-attribute`, or `resolve::unknown-attribute` for an
  attribute that does not exist), nor does `pub` (`parser::misplaced-pub`):
  it has no name and describes the whole program.

**Regions.**

- `origin` and `size` are `usize` values computed at compile time, like
  array lengths (see "Compile-time execution"), in the scope of the module
  holding the block: they may name its private constants and call its
  functions. A region covers `[origin, origin + size)`.
- Region names belong to the block. They are not items: a constant of the
  same name is no conflict, a name in an expression of the block is looked
  up among items as anywhere else, and code cannot name a region
  (`resolve::unknown-name`). Two regions of one name are
  `resolve::duplicate-region`, and a region named `INCLUDE`, a command of
  the linker script language, is `resolve::reserved-name` (`include` is
  fine).
- A region nothing is placed in is allowed: it documents memory the
  program uses by address.

**Placements.** Each of `code`, `data` and `stack` is placed exactly once:
twice is `resolve::duplicate-placement`, never is
`resolve::missing-placement`, and a placement naming no region of the
block is `resolve::unknown-region`.

- `code in R;` puts in `R`, in this order, the reset entry `_start` (see
  "Startup and memory"), the code (`.text`), the read-only data
  (`.rodata`) and the initial values of `.data`. The reset entry starts at
  `R`'s origin (on thumbv7m, with the 16 words of a vector table first, so
  that `_start` is 64 bytes after it; more words with the chip's list, see
  "Targets"). The origin must be a multiple of the
  target's code alignment, 4 on riscv32 and 128 on thumbv7m, or of the
  table's power of two when the program's list needs more
  (`ty::misaligned-code`), and must be the address where the board starts
  at reset (it jumps there on riscv32, and reads the vector table there on
  thumbv7m), which the compiler cannot check. On QEMU `virt` run with
  `-bios none`, as the tests do, that is `0x8000_0000`, the start of its
  RAM; with QEMU's default firmware, OpenSBI, loaded there, such a program
  does not boot. On QEMU `mps2-an385` it is `0x0`. The 128 of thumbv7m is
  the alignment ARMv7-M requires of a vector table (`VTOR` holds multiples
  of 128), since the reset entry of that target starts with one (see
  "Targets").
- `data in R;` puts in `R` the run addresses of `.data`, then `.bss`.
  `R` may be the code's region, for a board that runs from RAM: the
  initial values of `.data` are then at its run addresses, and nothing
  else is set aside for them.
- `stack in R { size: E }` reserves `E` bytes for the stack at the
  **start** of `R`, below anything else `R` holds. Its start is `R`'s
  origin rounded up to the target's stack alignment, 16 on riscv32 and 8
  on thumbv7m, and `E` must be a multiple of it. The stack grows down, so
  one that overflows leaves its region below its origin, where many chips
  have no memory or memory that faults, instead of running over `.data` and
  `.bss`. Nothing detects the
  overflow at run time (a fault that stacking causes needs a stack of its
  own, which a later step may add, ADR 0085), but the compiler checks that the
  program's worst path fits in `E` bytes, and rejects the build otherwise (see
  "The stack bound"); on QEMU `virt`,
  where every region is part of one RAM, an overflow writes into the
  region below, if there is one. The stack cannot be in the code's region
  (`resolve::stack-with-code`), whose origin `_start` needs; a program on
  one region of RAM, as QEMU's, splits it in two.

**What is checked.** When names are resolved:

| Code | Case |
|------|------|
| `resolve::duplicate-memory` | a second `memory` block in the program |
| `resolve::duplicate-region` | two regions with one name |
| `resolve::unknown-region` | a placement names no region of the block |
| `resolve::duplicate-placement` | `code`, `data` or `stack` placed twice |
| `resolve::missing-placement` | `code`, `data` or `stack` not placed, reported at `memory`, once for each |
| `resolve::stack-with-code` | the stack placed in the code's region |
| `resolve::reserved-name` | a region named `INCLUDE` |

"Second" means later in the order of files, which are numbered depth
first (see "Modules and paths"), then of positions in a file: the error
points at the second block, region or placement, and labels the first.

Once the block's values are computed, during type checking, so whatever
stage `--emit` asks for after it:

| Code | Case |
|------|------|
| `ty::empty-region` | a region of size 0 |
| `ty::region-out-of-range` | a region whose end, `origin + size`, is above `0xFFFF_FFFF`, so that the address one past it, which the linker's end symbols hold, would not exist; the last byte of the address space cannot belong to a region |
| `ty::region-overlap` | two regions sharing an address; reported once per pair, at the later region, labeling the earlier |
| `ty::misaligned-code` | the code's region starting at an address that is not a multiple of the target's code alignment (4 on riscv32, 128 on thumbv7m), or, on thumbv7m with a list of the chip's interrupts, of the smallest power of two that holds its table when that is larger than 128 (see "Targets") |
| `ty::stack-size` | a stack of size 0, or not a multiple of the target's stack alignment (16 on riscv32, 8 on thumbv7m), or one that does not fit in its region once its start is rounded up |

These two read the target of the build (`--target`): a code origin of
`0x40` is an error only on thumbv7m, and a stack of 24 bytes only on
riscv32, and the message names the target's value. A stack size that is both
not a multiple of the alignment and too large is reported as not a
multiple. A value whose computation failed is reported once,
where it is written, with the errors of any compile-time evaluation or a
`ty::mismatched-types`, and the checks that need it are skipped: a region
whose origin failed overlaps nothing.

**The linker script.** `erebos build --emit=linker-script` prints the
script the compiler passes to `ld.lld`:

- `MEMORY` lists every region in source order under its own name, so that
  the script and the linker's messages read like the source.
- In the code's region: the reset entry, which is `_start` in an output
  section of its own, `.text.start`, so that only its own alignment counts
  and an object given with `--link` whose code is aligned to 64 cannot move
  it off the origin; on thumbv7m the words of the vector table (16, or more
  with the chip's list) come first, in `.vector_table`, which `KEEP` retains
  (ADR 0083, 0085, 0090). Then `.text`,
  `.rodata` and the initial values of `.data`.
- In the stack's region: a section `.stack` without contents, from
  `__stack_start` to `__stack_end`, the bounds of the stack. In the data's
  region: `.data`, then `.bss`. `.stack` comes before both, so that it is
  first in its region whether or not that region also holds the data.
- The rest is as before (ADR 0030): `.data` and `.bss` aligned to 4 and
  padded inside, the symbols of the startup loops, the small-data
  sections, the sections that are not loaded, and a link error for a
  section the script does not place.
- Two places depend on the target (ADR 0074): the script's first line,
  `OUTPUT_ARCH(riscv)` or `OUTPUT_ARCH(arm)`, and the section of the object's
  attributes that is not loaded, `.riscv.attributes` or `.ARM.attributes`.
  On thumbv7m the sections `.ARM.exidx*` and `.ARM.extab*`, the unwind
  tables that every function of an ARM object has, are discarded
  (`/DISCARD/`): nothing unwinds. Any other section the script does not name
  is still an error.

**Region overflow.** Only the linker knows how large the code is, so a
region too small for what it holds is found at link time: the compiler
reads `ld.lld`'s errors back and reports one `link::region-overflow` per
region, at the region's name in the source, naming the first section that
does not fit (the initial values of `.data` by that name, when the data
is elsewhere) and how many bytes the region lacks; its help lists what
the region holds, since the section that overflows is often not the one
to shrink. The linker's other errors are shown as `ld.lld` writes them,
after `error: linking failed:`, but for the sections it finds overlapping
when a region overflows: the regions being disjoint, sections overlap
only past the end of one, so those errors follow from the overflow and
are left out.

## Startup and memory (ADR 0030, 0057, 0083, 0085, 0086)

`_start` is the reset entry. It is written in Erebos, a private `#[export]`
`#[naked]` function of `core::arch` (see "`core`"), in `rt/arch/riscv32.ers`
and `rt/arch/armv7m.ers`: that is where to read it, since `--emit=llvm-ir`
leaves `core` out and so does not show it. The compiler names
`core::arch::_start` by path and puts it in the section `.text.start`, alone
at the origin of the code's region (see "Memory maps"; on thumbv7m the
words of a vector table come first, 16 or more, see "Targets"). It does, in order:

1. mask interrupts (`csrci mstatus, 8` on riscv32, `cpsid i` on thumbv7m,
   ADR 0086), so that the entry function starts masked on both targets, also
   when a program jumps back to `_start`, and no handler sees `.bss` and
   `.data` half done;
2. set the stack pointer to `__stack_end`, the end of the stack the
   `memory` block declares;
3. on riscv32 only, set `mtvec` to the trap entry (ADR 0085, see
   "Interrupts"), so that a trap from here on reaches a handler or the panic
   function and not address 0; on thumbv7m the core finds the table by
   itself;
4. fill `.bss` with zeros;
5. copy the initial values of `.data` from their load address to their
   run address; when the data shares the code's region the two are one,
   and each word is copied onto itself;
6. jump to the entry function, through `sym entry` (see "Inline assembly").

The entry function enables interrupts when it is ready, with
`core::arch::enable_interrupts()`, an `unsafe fn` (see "Interrupts" and
"Enabling, waiting and testing"). Nothing else runs
before it: there are no constructors and no order of initialization. The
loops work a word at a time between symbols the linker script defines
(`__bss_start`, `__bss_end`, `__data_start`, `__data_end`, `__data_load`),
test their bounds before the first word and do nothing when a range is
empty. `_start` takes
`__stack_end` from the script too, so the LLVM IR of a program is the same
whatever its board. The jump reaches the entry function wherever it is in
the address space: on riscv32 it is a `tail` (`auipc` and `jalr`, not a
`j`, which reaches only 1 MiB each way), on thumbv7m a `movw` and `movt`
into a register and `bx`.

A program cannot define `_start`, replace it or run code before it (see
"Symbols"). Code that must run early, such as raising a clock, runs first in
the entry function, after `.data` is copied.

Object files given with `--link` may use the small-data sections
(`.srodata`, `.sdata`, `.sbss`, as GCC emits by default and clang with
`-msmall-data-limit`): they are gathered with `.rodata`, `.data` and
`.bss`, and initialized likewise. A section the script does not place is a
link error, not data left uninitialized. No `__global_pointer$` is
defined, so nothing is addressed relative to `gp`.

## Targets (ADR 0073 to 0077, 0085, 0088, 0090)

`erebos build --target <name>` chooses the machine the program is built
for. There are two:

| | `riscv32imac-unknown-none-elf` (the default) | `thumbv7m-none-eabi` |
|-|---------------------------------------------|----------------------|
| Machine | RV32IMAC, little-endian | ARMv7-M, Thumb-2, as on the Cortex-M3, little-endian, no floating-point unit |
| LLVM | `riscv32-unknown-none-elf`, `generic-rv32`, `+m,+a,+c` | `thumbv7m-none-eabi`, `cortex-m3` |
| C ABI | the riscv32 one (ADR 0006, 0025) | the AAPCS, base standard (ADR 0075) |
| Pointers, `usize`, widest access | 32 bits | 32 bits |
| Stack alignment | 16 | 8 |
| Code alignment | 4 | 128, or more with the chip's list |
| 64-bit `/` and `%` | LLVM's | a call to `core` |

An unknown name is an error that lists the known ones: ``error: unknown
target `cortex-m3`; the targets are riscv32imac-unknown-none-elf,
thumbv7m-none-eabi``. Without the flag the target is riscv32, so a program
written for an ARM board and built without it gets the riscv32 checks and
code. The names say an instruction set and an ABI, not a board; the board is
the program's `memory` block and its peripherals. Only `erebos build` takes
the flag; `erebos svd` writes source that does not depend on the target.
Objects given with `--link` must be built for the same target, which
nothing checks before the linker. The language is the same on both: a
program that compiles for one has the same types, layouts and values on the
other; what differs is the machine code, the calling convention with C, the
reset entry and the memory map checks (`ty::misaligned-code`,
`ty::stack-size`, see "Memory maps"). The pointer width stays 32 bits on
every target, which `usize` and the layouts rely on.

**The vector table of thumbv7m (ADR 0074, 0083, 0085).** A Cortex-M does not
start at an address: at reset it reads two words at the address of its vector
table (`0x0` on `mps2-an385`), the initial stack pointer and the address of
the reset handler, whose bit 0 is set to mark Thumb code, and an exception
reads its handler from the word of its number. The reset entry is therefore
two sections at the origin of the code's region: `.vector_table` first, of
**16 words**, 64 bytes (more with the chip's interrupts, see below), and then
`.text.start`, which holds `_start` (ADR 0083), so `_start` is at the origin
plus 64 (without a list). The code's origin must be a multiple of 128 because of the table (of
more with the chip's interrupts, see below). `_start` is `core`'s, in Thumb
assembly
(see "Startup and memory"): it sets the stack pointer again (the processor
already loaded it, but a program that jumps back to `_start`, as a startup
test does, gets a fresh stack), zeroes `.bss`, copies `.data`, and jumps to
the entry function. The words are:

| Word | Holds |
|------|-------|
| 0 | `__stack_end` |
| 1 | `_start` |
| 2, 3, 4, 5, 6, 11, 12, 14, 15 | the handler at that `Vector` (`NMI`, `HardFault`, `MemManage`, `BusFault`, `UsageFault`, `SVCall`, `DebugMonitor`, `PendSV`, `SysTick`), or its default handler (see "Interrupts") |
| 7, 8, 9, 10, 13 | 0: reserved by the architecture, never read by the core |

The linker sets bit 0 of each handler's word, as it does for `_start`. The
compiler emits the table as module-level assembly, one `.word` per word: a
handler's is its function's symbol (`tick`, or `timer.tick` for a handler in
a module). It is in every executable; `--emit=llvm-ir` shows it, as `module
asm`, with the default handlers it names, only for a program that declares a
handler. A handler is a plain function of the C ABI: the core stacks `r0` to
`r3`, `r12`, `lr`, `pc` and `xPSR` on entry and returns with `bx lr`, and
relies on `CCR.STKALIGN` being 1, so that it aligns the stack to 8 (it is 1 at
reset on `mps2-an385` and on the Cortex-M3 from revision r2p0; `_start` does
not write it).

**The table with the chip's interrupts (ADR 0090).** A program with a list of
the chip's interrupts (an enum with `#[interrupts]`, see "Interrupts") has a
longer table. The list alone decides, whether or not a handler names a
variant and whichever module holds it:

| Program | Words of `.vector_table` |
|---------|--------------------------|
| without a list | 16 |
| with a list whose largest value is `m` | `16 + m + 1` |

`_start` follows the table, at the origin plus 4 bytes per word, and the
linker script is the same. `--emit=llvm-ir` shows the table, with its default
handlers, only for a program that declares a handler, whatever its list. A
list with no variant has no largest value and leaves the table at 16 words.
Words 0 to 15 are as above, and the words after them are:

| Word | Holds |
|------|-------|
| `16 + n`, where a variant has the value `n` | the handler at that variant, or its default handler |
| `16 + n`, where no variant has it (a hole) | the default handler of a word with no variant |

A hole holds a default handler, not 0, since a line in a hole can be read (a
list may be incomplete, and `nvic_pend` takes any number); the reserved words
7 to 10 and 13 stay 0. **Past the table's end nothing is checked**: a line above
the list's largest value, and any line in a program with no list, makes the core
read a word of `_start`'s code, since the compiler cannot see a number a program
computes. A list that failed one of its checks (`ty::interrupts-enum`, or
`ty::interrupt-number`) leaves the table at 16 words; the error is reported
already.

**The origin's alignment with a list.** ARMv7-M requires a vector table aligned
to a power of two at least as large as its size, and at least 128 bytes. The
code's origin of a program with a list must be a multiple of
`max(128, the smallest power of two that is at least 4 * words)`
(`ty::misaligned-code`):

| Largest value | Words | Bytes | Origin a multiple of |
|---------------|-------|-------|----------------------|
| no list | 16 | 64 | 128 |
| 15 | 32 | 128 | 128 |
| 16 | 33 | 132 | 256 |
| 61 | 78 | 312 | 512 |
| 239 | 256 | 1024 | 1024 |
| 495 | 512 | 2048 | 2048 |

`Target::code_align` stays 128 as the minimum. When the list is why an origin is
rejected, the message says "not a multiple of" the larger number and the help
names the list and gives its words and bytes; a program without a list, or
with a list of 15 or less, gets the message it always had. It applies whether
or not the program writes `VTOR`: the reset entry is the table a program would
point `VTOR` at. It is skipped where the list failed a check. On riscv32
nothing changes (the code alignment is 4).

**The trap table of riscv32 (ADR 0085).** A RISC-V core in machine mode jumps
to one address, `mtvec`, for every trap, which nothing sets at reset (0 on
QEMU `virt`). `_start` sets it to `core::arch::__erebos_trap` (see
"Interrupts"), in direct mode. The compiler generates the table that code
reads, `__erebos_trap_table`, a global object of **33 words**, 132 bytes, in
the section `.rodata.__erebos_trap_table`, which the linker script places with
`.rodata`: word `n` for the exception with `mcause` `n`, word `16 + n` for
the interrupt of cause `n` (`mcause` without bit 31), and word 32 for any
other cause, each the handler of the `Vector` with that value, or a default
handler. A cause that `Vector` has no variant for, and word 32, hold
`__erebos_unhandled_other`. As on thumbv7m, `--emit=llvm-ir` shows the table
only for a program that declares a handler.

**Calls and arithmetic.**

- Aggregates cross calls as the AAPCS says (see "Aggregates by value").
  Integers narrower than 32 bits and `bool` are extended, and `u64` and `i64`
  take an even and an odd register or 8 aligned bytes of the stack, as in C.
- `/` and `%` on `u64` and `i64` call `core`'s `__udivdi3`, `__umoddi3`,
  `__divdi3` and `__moddi3` on thumbv7m (ADR 0076), instead of an LLVM
  division: LLVM would call `__aeabi_uldivmod` and `__aeabi_ldivmod`, whose
  convention (the quotient in `r0` and `r1`, the remainder in `r2` and `r3`)
  no function with the C ABI has. The call is in `--emit=llvm-ir`, after the
  checks of the divisor, and costs `core`'s loop of 64 steps even for a
  constant divisor, which on riscv32 `-O` mostly expands inline. Divisions
  of 32 bits and fewer stay instructions on both targets (`udiv` and `sdiv`
  exist on ARMv7-M). Constant evaluation is the same on both.
- C code linked into a thumbv7m program divides 64-bit values: clang calls
  `__aeabi_uldivmod` and `__aeabi_ldivmod`, and `core` defines them (ADR
  0080), as naked functions of `core::arch` (see "Inline assembly") that
  take the dividend in `r0` and `r1` and the divisor in `r2` and `r3`, and
  return the quotient in `r0` and `r1` and the remainder in `r2` and `r3`,
  the remainder with the sign of the dividend. Each calls a function of
  `core::builtins` in Erebos that returns the quotient and stores the
  remainder through a pointer, reusing the loop of `__udivdi3`. Erebos code
  does not call them: it divides through the functions of ADR 0076, as
  above. A zero divisor gives what `core`'s loop gives (a quotient of all
  ones and the dividend as the remainder, before signs); C leaves it
  undefined, and the EABI's call of `__aeabi_ldiv0` is not made. On riscv32
  C code calls `core`'s four functions by their libgcc names, and
  `__aeabi_*` are not defined. A program of its own cannot define either
  name: names starting with `__` are reserved on every target
  (`resolve::reserved-name`).
- LLVM copies and fills memory on thumbv7m through the EABI's functions,
  which `core` defines (see "`core`").

**Tests on both targets (ADR 0077).** The tests run the e2e programs on QEMU
`virt` (`qemu-system-riscv32`) for riscv32 and on QEMU `mps2-an385`
(`qemu-system-arm`: a Cortex-M3 with 4 MiB of RAM at `0x0` and at
`0x2000_0000` and a CMSDK UART at `0x4000_4000`) for thumbv7m. A program
reaches its machine through `mod board;`: the harness supplies the file
`tests/boards/<target>.ers`, which holds the machine's `memory` block and
`print(s: &[u8])` (ADR 0117), `putc`, `exit` and `SCRATCH`; a program for a
real board writes its own the same way. The language has no conditional compilation, so a program that
needs one machine says it in a header, `// targets: <name>`, and runs only
there. A program that holds one target's assembly, or names an item of
`core::arch` specific to one target, lists only that target (ADR 0079,
amending 0077). On `mps2-an385` the board stops QEMU through semihosting,
with `unsafe { asm("bkpt 0xab", ...); }` in Erebos and no C file (the harness still links
a board's C file when a board has one). C files of the tests are compiled
with `clang --target=thumbv7m-none-eabi -mcpu=cortex-m3 -mfloat-abi=soft
-ffreestanding` for thumbv7m. The ui tests take `// target: <name>`, riscv32
by default. The harness runs QEMU with an event log that must stay empty bar
a few lines of a correct run, so a program that takes an exception on
purpose (a handler that runs, a fault that reaches the panic function)
declares it in its header, `// takes-exceptions: yes`, together with
`// expect-exit:`: the log is then reduced to guest errors, and the output
and the exit code carry the check (ADR 0088).

## Interrupts (ADR 0078, 0084 to 0091)

```
use core::arch::Vector;

static mut TICKS: u32 = 0;

interrupt fn tick() at Vector::SysTick {
    TICKS += 1;
}

interrupt fn crash() -> ! at Vector::HardFault {
    loop {}
}

entry fn main() -> ! {
    // ... set up SysTick ...
    unsafe { core::arch::enable_interrupts(); }
    loop {
        let ticks: u32 = critical { TICKS };
        if ticks >= 5 {
            break;
        }
        core::arch::wait_for_interrupt();
    }
    loop {}
}
```

A program runs in machine mode (ADR 0010) with **one priority level**
(ADR 0078): a maskable handler never preempts another, and preempts the thread
that runs the entry function anywhere outside a `critical` block. A program
that changes priorities, or enables interrupts inside a handler, leaves this
model, and nothing checks it. Sharing a `static mut` or a peripheral between a
handler and the thread needs a `critical` block around the thread's access, and
the compiler checks that rule over the call graph (see "Shared statics").

### Handlers (ADR 0084)

```
fn_decl = { attr } [ "pub" ] [ "entry" | "panic" | "interrupt" ] "fn" NAME
          "(" params ")" [ "->" type ] [ "at" path ] block
```

`interrupt fn name() at VECTOR { ... }` declares the handler of one vector of
the target. `at` follows the signature, and an `interrupt fn` requires it;
nothing else takes it (`parser::unexpected-token`, as for `extern interrupt
fn`). The vector is a **path to a variant of `core::arch::Vector`**, in full
or through `use`, resolved in the module of the handler like any path (see
"Modules and paths"); it is no expression, `at` takes no constant, and the
shorthand `.SysTick` does not apply. On thumbv7m the path may also name a
variant of the chip's list, an enum with `#[interrupts]` (see "The chip's
interrupts").

- A path that names nothing is `resolve::unknown-path` (or
  `resolve::unknown-variant` for a variant `Vector` does not have, such as
  the other target's); a path that names anything else, such as a variant of
  an enum without `#[interrupts]`, a struct, a function, a constant, a
  module or an enum itself, is `resolve::not-a-vector`. Its help names
  `#[interrupts]`.
- At most one handler per vector in a program, in any module. A vector is
  told by its enum and its variant, never by the name alone: a handler at
  `Vector::SysTick` and one at a variant called `SysTick` of the chip's list
  serve two vectors. Each further handler of a vector is one
  `resolve::duplicate-vector`, labelling it and the first, in the order of
  the functions' ids, which follows the source.
- A handler takes no parameters (`ty::interrupt-params`) and returns `()`
  (the default) or `!`; any other type is `ty::interrupt-return`, and so is
  `()` at a vector that must diverge (see below).
- It cannot be called, from Erebos or at compile time, constants and
  `comptime` blocks included: `resolve::call-interrupt`. A `sym` operand of
  `asm` may name it, since that gives only its address.
- It is a function of the C ABI with a symbol by the rules of "Symbols", so
  `#[export]`, `#[align(N)]` and `#[stack(N)]` apply. `#[naked]` does not
  (`resolve::misplaced-attribute`): no contract says what state a naked
  handler would find, and it differs on each target. `pub` is accepted, as
  on `entry fn`; since a handler cannot be called, it only decides who may
  name it in a `sym`.
- A handler is a root, as the entry and the panic function are: it is type
  checked, lowered and kept in the object whether or not anything names it.
- A handler sees nothing of the interrupted state: it can report and stop,
  not repair and resume. `interrupt` is a keyword, so no item, local or field
  can be named so (`erebos svd` renames it, ADR 0071). `core` declares no
  handler.

**The vectors.** `core::arch::Vector` is a public `enum Vector: u32`
declared in each file of `core::arch`, so it is specific to its target (see
"`core`"): on another target the path names nothing. Its value is what the
machine calls the event, so a program can compare it with `IPSR` or `mcause`.
The **kind** says whether masking stops the event. Maskable handlers are the
handler context of ADR 0078; each unmaskable one is a context of its own,
since masking does not delay it (on thumbv7m, `MemManage`, `BusFault`,
`UsageFault` and `SVCall` escalate to `HardFault` under `PRIMASK` rather than
wait).

On `thumbv7m-none-eabi` (`rt/arch/armv7m.ers`), the value is the exception
number, which is the word of the vector table:

| Variant | Value | Kind | A handler returns |
|---------|-------|------|-------------------|
| `NMI` | 2 | unmaskable | `()` or `!` |
| `HardFault` | 3 | unmaskable | `!` |
| `MemManage` | 4 | unmaskable | `!` |
| `BusFault` | 5 | unmaskable | `!` |
| `UsageFault` | 6 | unmaskable | `!` |
| `SVCall` | 11 | unmaskable | `()` or `!` |
| `DebugMonitor` | 12 | unmaskable | `!` |
| `PendSV` | 14 | maskable | `()` or `!` |
| `SysTick` | 15 | maskable | `()` or `!` |

On `riscv32imac-unknown-none-elf` (`rt/arch/riscv32.ers`), the value is
`mcause`: bit 31 is set for an interrupt and clear for an exception.

| Variant | Value | Kind | A handler returns |
|---------|-------|------|-------------------|
| `InstructionMisaligned` | 0 | unmaskable | `!` |
| `InstructionFault` | 1 | unmaskable | `!` |
| `IllegalInstruction` | 2 | unmaskable | `!` |
| `Breakpoint` | 3 | unmaskable | `!` |
| `LoadMisaligned` | 4 | unmaskable | `!` |
| `LoadFault` | 5 | unmaskable | `!` |
| `StoreMisaligned` | 6 | unmaskable | `!` |
| `StoreFault` | 7 | unmaskable | `!` |
| `EnvironmentCall` | 11 | unmaskable | `!` |
| `MachineSoftware` | `0x8000_0003` | maskable | `()` or `!` |
| `MachineTimer` | `0x8000_0007` | maskable | `()` or `!` |
| `MachineExternal` | `0x8000_000B` | maskable | `()` or `!` |

Reset has no variant: `_start` serves it, and a program cannot replace it. On
riscv32 the causes of the lower privilege modes and of paging cannot arise in
machine mode and have none either. The chip's interrupts are not in the enum:
they are the program's own list (see "The chip's interrupts").

**What a handler returns.** A handler must return `!` where returning would
run the instruction that trapped again, with nothing changed, since a handler
without parameters cannot see the frame to fix the cause: on thumbv7m
`HardFault`, `MemManage`, `BusFault`, `UsageFault` and `DebugMonitor`, and on
riscv32 every exception, `ecall` and `ebreak` included, since `mepc` points
at the instruction itself. Elsewhere `()` or `!`; so a handler at a variant of
the chip's list, which is maskable, returns `()` or `!`, whatever the
variant is called (a chip's line named `HardFault` is a line, not the fault).
The error (`ty::interrupt-return`) labels the return type, or the function's
name when it is omitted.

### The chip's interrupts (ADR 0089 to 0092)

The interrupts of a chip (its UARTs, timers and the rest) differ per chip, so
`core` cannot list them. The program declares them as an enum:

```
#[interrupts]
pub enum Interrupt: u32 {
    Uart0Rx = 0,
    Uart0Tx = 1,
}

interrupt fn transmitted() at Interrupt::Uart0Tx {
    // ...
}
```

`erebos svd` writes this enum from the SVD's `<interrupt>` elements (see
"Peripherals from SVD"), and a program with no SVD writes it by hand.

- **`#[interrupts]`** declares the enum the chip's list. It applies to an enum
  declared in the program (`core` declares none), takes no argument and is
  given once. On any other item it is `resolve::misplaced-attribute`, with an
  argument `resolve::attribute-argument`, and given twice
  `resolve::duplicate-attribute`; the help of `resolve::unknown-attribute`
  lists it. `interrupts` is no keyword: it stays a name for a function, a
  field or a local. It is accepted on every target, so that a generated
  module means the same everywhere.
- **At most one enum has it**, in any module, `pub` or not, as a program has
  one `memory` block: each further one is `resolve::duplicate-interrupts`,
  labelling its name and the first's, in the order of the enums' ids, which
  follows the source. With three lists the second and the third are each
  reported against the first. A handler at a variant of a further list reports
  nothing more, so that one mistake gives one error. A program with no such
  enum has no list, as every program did before M4.4.
- **The integer type is `u32` and no variant has a payload**
  (`ty::interrupts-enum`; one report at the enum's name for the type, one
  labelling each variant with a payload). The attribute changes nothing else:
  the variants are used as any variant, and `use`, visibility and `match`
  apply.
- **A variant's value is the number the chip's controller gives the
  interrupt**: the line of the NVIC on thumbv7m, the source of the PLIC on
  QEMU `virt`. A program converts it where it needs the number
  (`Interrupt::Uart0Tx as u32`).
- **A value of 496 or more is `ty::interrupt-number` on thumbv7m**, at the
  variant, whether or not a handler names it: the architecture has no such
  line (exception 511 is the last, and the first 16 are the system's). The
  limit is the architecture's, not a Cortex-M3's 240. It is not checked in a
  list that failed `ty::interrupts-enum`, and on riscv32 any `u32` value is
  accepted.

| Code | Case |
|------|------|
| `resolve::duplicate-interrupts` | a second enum with `#[interrupts]` in a program |
| `ty::interrupts-enum` | an enum with `#[interrupts]` whose integer type is not `u32`, or with a payload |
| `ty::interrupt-number` | on thumbv7m, a variant of the list with a value of 496 or more |
| `ty::interrupt-not-a-vector` | a handler at a variant of the list, on riscv32 |

**On thumbv7m the list's variants are vectors.** Line `n` of the NVIC is
exception `16 + n` and has a word of its own in the vector table (see
"Targets"), so a handler at `Interrupt::Uart0Tx` is a handler like SysTick's:
in the handler context of ADR 0078, maskable, returning `()` or `!`, and every
other rule of "Handlers" applies. `PRIMASK` masks every line and every line
resets to priority 0, so the one level holds. `--emit=typeck` and
`--emit=mir` write the vector of such a handler with its enum's path after
`at` (`at chip::Interrupt::SysTick`), and a `Vector`'s as before (`at
SysTick`).

**On riscv32 they are numbers for the program.** Every external interrupt
arrives at `MachineExternal`; what says which source raised it is a controller
outside the architecture (the PLIC on `virt`, other things on other chips,
and none on the ESP32-C3), at an address of the chip's. A handler at a
variant of the list is `ty::interrupt-not-a-vector`, whose help says the
interrupt arrives at `Vector::MachineExternal`; it is the type checker's
error, since lowering does not know the target. The table of "Targets" does
not change. The program's handler of `MachineExternal` asks the controller
(see "Enabling, waiting and testing").

### Vectors without a handler (ADR 0085)

A trap whose vector has no handler reaches a **default handler** that the
compiler generates: it calls the panic function, with the call a check makes
(see "Panic information"), and never returns. So a fault in a program without
handlers reaches the panic function on both targets, where it used to lock up
(thumbv7m) or jump to address 0 (riscv32).

- With a panic function that takes no parameter, one function serves every
  word, `__erebos_unhandled`, and no information is built.
- With `&core::PanicInfo`, one function per vector,
  `__erebos_unhandled_<variant>`, and `__erebos_unhandled_other` for the words
  of riscv32 that have no variant (a cause of `mcause` that `Vector` does not
  name, and word 32). On thumbv7m a variant of the chip's list without a
  handler has `__erebos_unhandled_irq_<variant>` (the `irq_` keeps it from
  `__erebos_unhandled_<variant>` of a `Vector` when a chip calls a line
  `SysTick`), and the words with no variant, the holes of a list, share
  `__erebos_unhandled_other` with the message `unknown`, which exists on
  thumbv7m only for a program whose list has a hole. A line's message is its
  bare variant name, so a chip's line called `SysTick` and an unhandled
  `Vector::SysTick` print the same; the panic function tells them apart
  through `IPSR` (`16 + n` for line `n`). Each passes read-only information of its own:
  `reason` is `PanicReason::UnhandledVector`, `message` is the variant's name
  as bytes (`b"HardFault"`, `b"IllegalInstruction"`, and `b"unknown"` for
  `__erebos_unhandled_other`), `file` is an empty slice, and `line` and
  `column` are 0.
  Only a vector left without a handler costs its information (28 bytes, the
  name and the small function); a program with a handler at every vector has
  none. With a list this grows with the list, about 50 bytes per line without
  a handler (about 3 KB for 62 lines and 12 KB for 240), however few lines
  the program uses; a program that must not pay declares its panic function
  without the parameter.

The panic function runs with what the trap left: `mstatus.MIE` clear on
riscv32 and, on thumbv7m, at the priority of the exception. It may read
`mcause`, `mepc`, `IPSR` or `HFSR` with `asm`. If it faults in turn: on
thumbv7m at `HardFault`'s level the core locks up; on riscv32 the trap entry
runs again on the same stack and reaches the panic function, whose guard spins
(see "Panic information"). Default handlers are **not contexts** of ADR 0078, maskable or
not, since they never return: nothing is left to race with.

### The trap entry of riscv32 (ADR 0085)

`mtvec` is direct: every trap enters one function, `core::arch::__erebos_trap`
(`rt/arch/riscv32.ers`), a private naked function with `#[align(4)]`, since
`mtvec` holds multiples of 4. It saves the 16 registers that the C ABI does
not preserve (`ra`, `t0` to `t6`, `a0` to `a7`) in 64 bytes of the stack of
the interrupted code, so that the stack stays aligned to 16 and the
interrupted code cannot tell it ran; reads `mcause`; looks the handler up in
`__erebos_trap_table` (see "Targets"); calls it with `jalr`; restores the
registers; and runs `mret`. There is no stack for traps. `mepc` and `mstatus`
are not saved: a trap clears `MIE`, so no maskable handler enters while one
runs, and an exception inside a handler never returns. A program that sets
`MIE` inside a handler leaves the model and saves them itself. A program that
writes `mtvec` with `asm` leaves the handlers and defaults behind.

### `critical` blocks (ADR 0078, 0086)

```
critical BLOCK
```

`critical` is a keyword. `critical { ... }` is an expression of the type and
value of its block, usable wherever an expression is, a `while` condition
included (`while !critical { DONE } {}`). As a statement it ends with its
block, like `if` and `loop`: no `;` is needed after it, its type must be `()`
or `!`, and `critical { X } + 1` as a statement is
`parser::unexpected-token`. A value of any type but a reference may leave it,
as from any block, and `break` and `continue` to a loop outside it, `return`
and `?` are allowed inside. A reference is not the value of the block, nor of a
`break` or a `return` that leaves it, because it must not outlive the
protection it was taken in (`ty::reference-position`, see "References to a
`static mut`").

- On entry it records whether maskable interrupts were enabled and masks them;
  on **every** way out of the block it puts back what it recorded: the end of
  the block, `break` and `continue` to a loop outside it, `return` and `?`.
  When a jump crosses several blocks they are left innermost first. A value
  that leaves (`return x`, `break x`, the block's own) is computed before the
  exit, so it is read under the mask. The call of the panic function by a
  check is not an exit: the panic function runs with interrupts as the block
  left them. A block whose end cannot be reached has no exit there.
- Blocks nest: an inner block finds interrupts masked and leaves them masked,
  and a block entered masked leaves them masked. In a handler, interrupts are
  masked already under the one level, and the block changes nothing.
- Entry and exit are compiler fences: no access to memory that other code can
  see (statics, memory reached through pointers) moves into or out of the
  block.
- It does not mask unmaskable events: faults, `NMI` and the rest of the
  unmaskable vectors run inside it.
- At compile time it runs its block as a block: there are no interrupts to
  mask, and the `asm` of `core::arch` is not reached (no `eval::asm`).
- It lowers to two statements of MIR, `critical_enter` and `critical_exit`,
  each with a hidden `u32` local, and then to calls of two private functions
  of `core::arch`, `__critical_enter` and `__critical_exit`, which the
  compiler names by path and no program can name (their `__`). On riscv32
  `__critical_enter` is `csrrci` on `mstatus` that clears `MIE`, returning
  8 or 0, and `__critical_exit` is `csrs mstatus` with that value; on
  thumbv7m, `mrs` of `PRIMASK` and `cpsid i`, and `msr primask`. At `-O0`
  each is a call; at `-O` LLVM inlines them to two or three instructions.
  `--emit=mir` shows the two statements and `--emit=llvm-ir` the calls, as
  declarations, since dumps leave `core` out.

### Enabling, waiting and testing (ADR 0086, 0091)

`_start` masks interrupts first (see "Startup and memory"), so the entry
function starts masked on both targets, and a program calls
`core::arch::enable_interrupts()` when what its handlers use is set up (see
"`core`" for the portable items). `enable_interrupts` is an `unsafe fn`
(ADR 0086, 0119): the call is written in an `unsafe` block, and its contract
is that it is not called inside a `critical` block or an `interrupt fn`,
directly or through any depth of callers. Inside one it would unmask
interrupts while the check of shared statics (see "Shared statics") still
treats the rest of the block, or the handler, as masked, and nothing rejects
the call. A function can establish the contract for itself only when nothing
calls it, so the convention of `core`, the boards and the tests is that
`enable_interrupts` is called in an `unsafe` block only from the entry
function, outside every `critical` block in it; any other function that calls
it is itself an `unsafe fn` with the same contract, which its callers carry up
to the entry function. The compiler does not check the convention; it is
checked when a change is reviewed. The other functions of `core::arch`
(`wait_for_interrupt`, `interrupts_enabled`, the fences and the `nvic_*`
functions) are safe to call. Each source of interrupts has its own
enable, which is the program's: `mie` on riscv32, the peripheral's control
register on thumbv7m (SysTick's `TICKINT`), and, for the chip's interrupts,
the controller's (see below). There is no function that masks:
that is `critical`. On thumbv7m `PRIMASK` turns `svc` into a `HardFault`, so a
program uses `svc` only after enabling interrupts and outside `critical`
blocks.

To wait for a handler without losing a wake-up, test and wait in one critical
section:

```
loop {
    critical {
        if DONE { break; }
        core::arch::wait_for_interrupt();
    }
}
```

`wfi` returns for an interrupt that is pending and enabled at its source even
while masked, and the handler runs when the block ends, before the next
test. Testing the flag outside the block and then waiting loses a wake-up
that comes between the two.

**The chip's interrupts on thumbv7m (ADR 0091).** The NVIC is part of ARMv7-M:
its registers are at the same addresses on every chip (`ISER` at
`0xE000_E100`, `ICER` at `0xE000_E180`, `ISPR` at `0xE000_E200`, `ICPR` at
`0xE000_E280`, 16 words each, one bit per line), and they are write-1
registers, so setting a bit touches only that line. `core::arch` has five
public functions for them, specific to this target (not portable, so the paths
name nothing on riscv32: `resolve::unknown-function`):

| Function | What it does |
|----------|--------------|
| `nvic_enable(irq: u32)` | a write of the line's bit to `ISER` |
| `nvic_disable(irq: u32)` | a write to `ICER`, then `dsb sy` and `isb sy`, so that no handler of the line starts once it returns |
| `nvic_pend(irq: u32)` | a write to `ISPR` |
| `nvic_unpend(irq: u32)` | a write to `ICPR` |
| `nvic_is_pending(irq: u32) -> bool` | a read of `ISPR`, testing the bit |

```
core::arch::nvic_enable(Interrupt::Uart0Tx as u32);
unsafe { core::arch::enable_interrupts(); }
```

- They take the number, the variant's value converted with `as u32`: `core`
  cannot name the program's enum, and a conversion is written (ADR 0008).
- **A number of 496 or more fails an `assert` in `core`**, reaching the panic
  function with the reason `AssertionFailed` and, as the check is in `core`,
  the file and line of `core`'s: no word holds the line, and the address would
  be another register of the System Control Space. The check is in the one
  private function that computes the word's address, so all five have it, and
  it runs before anything is written. `comptime` assertions in `core` check
  that function at lines 0, 31, 32 and 495 of each register, since the tests'
  machine has 32 lines (`ICTR` 0) and one above 31 is checked at compile time
  only.
- The four that write are compiler fences before the write and after it, as
  `enable_interrupts` is one: statics written before the call are in memory,
  and statics read after it are not read before. `nvic_disable`'s two barriers
  are for the hardware, between the write and the second fence.
- They may be called from any context. They set no priorities: every line
  stays at priority 0, the one level of ADR 0078, and a program that writes
  `IPR` leaves that model. They write through raw pointers, so a chip's own
  `NVIC` peripheral from SVD coexists with them.
- Neither the list nor the table is consulted: a number above the list's
  largest value compiles, and the core reads a word of `_start`'s code when the
  line fires (see "Targets").

**The chip's interrupts on riscv32 (ADR 0091).** `core::arch` adds nothing: the
PLIC is no part of RISC-V, and some chips have none. Its registers are in the
chip's module, as any peripheral's, and the program writes them. A source needs
a priority above 0 and its bit in the enable word of a context, with
`mie.MEIE` set in the core, which stays one line of `asm`. With one level, the
program gives every source the same priority and leaves the threshold 0; a trap
clears `MIE`, so the handler is not preempted.

```
const UART_SOURCE: u32 = Interrupt::Uart0 as u32;

entry fn main() -> ! {
    PLIC.priority[UART_SOURCE as usize] = 1;
    PLIC.enable[0].sources[0] = 1 << UART_SOURCE;
    PLIC.ctx[0].threshold = 0;
    unsafe {
        asm("csrs mie, {}", in(reg) 0x800 as u32, options(nostack, preserves_flags));
    }
    // In the entry function, outside every `critical` block.
    unsafe { core::arch::enable_interrupts(); }
    // ...
}

interrupt fn external() at Vector::MachineExternal {
    loop {
        let source: u32 = PLIC.ctx[0].claim;
        if source == 0 {
            break;
        }
        match source {
            UART_SOURCE => uart_interrupt(),
            _ => board::exit(3),
        }
        PLIC.ctx[0].claim = source;
    }
}
```

The program dispatches in the handler of `MachineExternal`: `claim` names a
source and takes it, 0 means none, and the number written back completes it;
the loop takes the sources that became pending while one was served. An
integer does not convert to an enum (ADR 0035), so the number is compared with
the list's values as integers, through constants as above (constants of an
integer type are patterns) or with `==`. A program without that handler
reaches the panic function with the name `MachineExternal`. The PLIC and its
dispatch are never in `core`; a board's module may have them.

### Shared statics (ADR 0078, 0093, 0115)

```
use core::arch::Vector;

static mut COUNT: u32 = 0;

fn bump() {
    COUNT += 1;                // error: reached outside `critical`
}

interrupt fn tick() at Vector::SysTick {
    COUNT = 0;
}

entry fn main() -> ! {
    bump();
    loop {}
}

panic fn on_panic() -> ! {
    loop {}
}
```

The compiler checks the rule of ADR 0078 on the MIR of the whole program, `core`
included, after it is built and before any dump of it: a `static mut` that the
thread and a handler both reach must be accessed in the thread only inside
`critical`, and one that an unmaskable handler reaches must be reached by no
other context. There is no attribute that silences it. Peripherals obey the
same rule, as devices (see "Peripherals in the rule" below); the text up to
there speaks of statics.

**Contexts.** The **thread context** starts at the entry function. The **handler
context** starts at every handler of a maskable vector: `Vector`'s maskable
variants, and the variants of the chip's list (ADR 0089). Each handler of an
unmaskable vector of `Vector` (`NMI`, `SVCall` and the faults, ADR 0084) is a
**context of its own**. A context reaches what its functions call, and what their checks may call.
`_start` is no context (it runs before the entry function, with interrupts masked,
and names no `static mut` and no peripheral), nor is a default handler (ADR 0085), a `comptime` body,
a function nothing calls, or one that only C or assembly calls.

**What is a call.** A call statement reaches its callee. A check that may fail
(a division by zero, an index out of bounds, an `assert`, a `match` on a value
that is no variant, a bit field written out of range) reaches the panic function,
from the context of the check and inside the block it is in.
Nothing else is an edge:

- `sym f` in `asm` gives an address to assembly, which the check does not see;
- an `extern fn` has no body to follow;
- the calls that code generation or LLVM inserts (`memcpy`, `__udivdi3`,
  `__aeabi_uldivmod`, `__critical_enter`) are not in MIR. The functions of `core`
  that they reach contain no check and name no `static mut` and no peripheral; a
  test fails if that stops being so.

**What names a static.** A **place** is a statement of a reachable block that holds
an operand naming a `static mut` or an `extern static mut`: a read, a write, a
compound assignment, `&raw const` or `&raw mut` of it, `&` or `&mut` of it or
of a part of it (ADR 0110), or a `sym` operand of `asm`, including the `asm`
of a naked function. A statement that names one static twice is one place. A
borrow names the static where it is taken; a use of the reference (`*r`,
`(*r)[i]`, passing `r` on) names none, because `critical` keeps every
reference inside the protection it was taken in (see "References to a `static
mut`"). A `static` (without `mut`) and a byte string are not checked. The
check does not read types: a static of size 0 is a static like any other. Code
after a `return` or a diverging call has no MIR and holds no places; the blocks of
`if false { ... }` are reachable and count.

**What does not name a static is compile time.** `const P: *mut u32 = &raw mut X;`,
a block `comptime { &raw mut X }` in a function, and the initializer of a `static`
holding `&raw mut X` run in no context; what a function gets from them is a raw
pointer, which the check does not follow (see below). `size_of` and `len` of a
static's type name nothing. A `let p: *mut u32 = &raw mut X;` in a function runs
at run time and is a place like any other.

**Inside and outside `critical`.** In each body, a place, a call or a check is
**outside** when some path reaches it with no `critical` block around it, and
**inside** otherwise. The walk follows control flow, not the text: an access after
a `break`, `continue`, `return` or `?` has left a block, or after its end, is
outside when the block was left. The call of the panic function by a check inside a
block stays inside: it is no exit (see "`critical` blocks"). In a handler context,
`critical` changes nothing and is not read.

**The rules.**

1. A static that the thread context and the handler context both reach: each
   place naming it, in the thread context, outside `critical`, is an error,
   `analysis::unprotected-static`. A place is unprotected when some path reaches it
   with no block around it, so it is enough to put the access, or one call on the
   path to it, in a `critical` block. A recursion entered inside a block is
   protected; it arises only in a program that the rule against recursion
   rejects, or in a cycle that rule does not see (through C or assembly; see
   "No recursion"), and the walk ends on it.
2. A static that a context of an unmaskable handler reaches, and any other
   context also reaches: each place naming it, in a function that unmaskable
   handler reaches, is an error, `analysis::unmaskable-static`. Being inside
   `critical` changes nothing, because no mask stops an unmaskable handler. A place
   that two unmaskable handlers reach is reported once, for the first in the order
   of the handlers in the program.
3. Two maskable handlers may share a static freely: they never preempt each other.
   A static reached from one context only is not shared.

A place can break both rules, and is then reported under both codes, rule 1 first.

**The error.** One error per place, with the message naming the static (written as
a path: `uart::COUNT`, `.` as `::`, ADR 0051) and, as labels:

- the place, as the primary label;
- one label for each call or check on the path from the context to the place,
  all of them and in their own files when the path crosses files, so that the call
  to protect is among them. The path is the shortest, and among equals the one the
  walk meets first. A path through `core` shows `core`'s own line;
- one place of the other context (rule 1: the handler context's first; rule 2: the
  thread's, else the maskable handlers', else the first other unmaskable
  handler's), with the name of the handler, and no path to it. When it is the same
  place, because a function both contexts call holds it, the primary label says
  so and there is no second one;
- a help: to put the access, or one call on the path to it, in a `critical`
  block (rule 1), or to give the handler a static of its own or reach this memory
  through a pointer from a `const` (rule 2).

The program of the first example, in `main.ers` and built for `thumbv7m-none-eabi`
(`--emit=mir`), is reported as:

```
analysis::unprotected-static

  × `COUNT` is reached outside `critical` in the thread context, and a handler reaches it too
    ╭─[main.ers:6:5]
  5 │ fn bump() {
  6 │     COUNT += 1;
    ·     ─────┬────
    ·          ╰── reached here, outside `critical`
  7 │ }
  8 │ 
  9 │ interrupt fn tick() at Vector::SysTick {
 10 │     COUNT = 0;
    ·     ────┬────
    ·         ╰── the handler `tick` reaches it here
 11 │ }
 12 │ 
 13 │ entry fn main() -> ! {
 14 │     bump();
    ·     ───┬──
    ·        ╰── called here, outside `critical`
 15 │     loop {}
    ╰────
  help: put the access, or one call on the path to it, in a `critical` block
```

**A panic function that names a static** is checked like any function. It reaches
the panic function from every check, so a `static mut` it names, shared with the
other contexts, needs its own `critical` block when a handler has a check too; and
when an unmaskable handler has one it cannot be protected, so a fault handler that
may fail a check reaches only what no other context names. A panic function in a
program with no handler is in no shared context.

**Peripherals in the rule (ADR 0115).** The two rules above hold for a
peripheral as they do for a `static mut`, with "peripheral" for "static". A
place is a statement of a reachable block that holds the peripheral's address:
a read, a write or a compound assignment of a register, of a field of one, of an
element of a register array, in a cluster or not; `&P` and `&mut P` and the
borrows of a cluster (ADR 0110); `&raw` of a peripheral or of a cluster; and a
method called on one (ADR 0114). A statement that names one peripheral twice is
one place; one that names a static and a peripheral, or two peripherals, is one
place for each. A **use** of a reference or of a pointer names nothing:
`(*u).thr = b` and `self.thr = b` through a parameter are no places, and the
place is where the reference was made. Peripherals come after statics in the
places of a statement.

The **whole peripheral** is the unit: a context that reaches one register of
`UART0` reaches `UART0`, and registers and clusters of one peripheral are not
told apart. Peripherals whose bytes meet are **one device**: a peripheral is
shared with a context when that context reaches it, or reaches another whose
range `[address, address + extent)` shares a byte with its own, as happens with
a peripheral `over` another (see "Peripherals over others"). A peripheral of
extent 0 has no byte and meets no other, wherever it lies; it is still shared
with a context that reaches it by its own name. The relation is not transitive:
with `B` over the first half of a device `A` and `C` over its second half, `B`
and `C` do not meet, and a context reaching `B` and another reaching `C` share
nothing unless one of them also reaches `A`. (The borrow check compares
peripherals' bytes with the same function, see "The borrow check".)

The errors are `analysis::unprotected-peripheral` (rule 1) and
`analysis::unmaskable-peripheral` (rule 2), one per place and per code, with the
labels of the errors for statics: the place, the calls on the path, and one place
of the other context. The title names the peripheral of the primary place. When
the other context never names it and reaches only peripherals that meet it, the
title says so, and the label of the other place names that peripheral and says
whose bytes it meets; when the other context reaches it by its own name, the title
says "reaches it too", even if the place chosen for the label is a meeting
peripheral's, and that label then names it. Among the places of the other
context, the choice is that of statics, by body, block and statement; within one
statement that names several of the peripherals, the first declared is chosen. The errors of peripherals follow those of statics for the same rule.
The help of rule 1 is "put the access, or one call on the path to it, in a
`critical` block, or leave the device to one context", that of rule 2 "leave the
device to this handler, or reach it through a pointer from a `const`". In
`main.ers` for riscv32, where `software` and `external` are the handlers of
`Vector::MachineSoftware` and `Vector::MachineExternal` and the first of them sets
`UART0` up, the thread's write after the queue is reported as:

```
analysis::unprotected-peripheral

  × `UART0` is reached outside `critical` in the thread context, and a handler reaches it too
    ╭─[main.ers:66:5]
 46 │         UART0.ier = Ier { .. };
    ·         ───────────┬──────────
    ·                    ╰── the handler `software` reaches it here
 47 │         READY = true;
 ...
 57 │ fn send(byte: u8) {
 58 │     critical {
 ...
 65 │     }
 66 │     UART0.ier.thri = true;
    ·     ──────────┬──────────
    ·               ╰── reached here, outside `critical`
 67 │ }
 ...
 73 │     send(b'x');
    ·     ─────┬────
    ·          ╰── called here, outside `critical`
    ╰────
  help: put the access, or one call on the path to it, in a `critical` block, or leave the device
        to one context
```

**Owning.** A context **owns** a peripheral, or a `static mut`, when it is the
only one that reaches it (and, for a peripheral, reaches none whose bytes meet
it). Ownership is not declared, is not a value and is checked by nothing of its
own: it is the name for what the rules leave alone, read off the call graph.
What one context owns needs nothing written, in the thread or in the handlers; a
UART that only handlers name is owned by the handler context, and the thread
that sends through it queues bytes in a `static mut` inside `critical` and raises
an interrupt (see `tests/e2e/uart_owned_riscv32/` and `uart_owned_armv7m/`).
What two contexts reach is **shared**, and the thread's access to it goes inside
`critical`. There is no token type, no peripheral taken once and no flag checked
at run time: the **handle** to a peripheral inside a context is a reference to
it or to a cluster of it (`&mut UART0`, `&mut PLIC.ctx[0]`), passed down as a
parameter or a receiver, and the borrow check makes its uses exclusive (see
"The borrow check"). A value that stands for a configured device is made by the
functions of the module that defines its type, whose private fields keep other
modules from making one; the language does not check that it is made once.
What a static holds is owned by the context that alone reaches the static; there
is no hand-off, so a value that the thread makes and a handler uses is shared
through a static, assigned whole in `critical` by the thread. Nothing moves out
of a static, a static of a linear type stays `ty::linear-static`, and a value
does not move from one context to another.

**When it runs.** The check needs a program without errors: a run with a type error
reports it first, and these only on the next run. `--emit=typeck` and the stages
before it stop before the check; `--emit=mir`, `--emit=variants`,
`--emit=linker-script`, `--emit=llvm-ir`, `--emit=stack` and `erebos build` pass
through it, and an error stops them with
no dump. MIR is the same at both optimization levels, so the verdict does not
depend on `-O`. The check changes no generated code: a program it accepts compiles
to what it did before. It sees the program with every check of the loop variants,
also those that the compiler then proves and removes (see "Proved loop
variants"), so its errors never depend on a proof.

**What it does not see.** Only a `static mut`, an `extern static mut` and a
peripheral named in the program are checked. A raw pointer to one (made at
compile time, or cast from an integer, `0x1000_0000 as *mut Uart16550`, at run
time or not), assembly and a call through an address are not followed, and there
are no function pointers yet. Code outside the program, C and assembly, is
unchecked. Two values standing for one configured device, made in one context,
are no error: the module that defines their type keeps that with private fields,
not the language. A reference is not
followed by this check: the borrow is the place, and what the reference is
used for is the business of the borrow check (see "The borrow check"). The
check does not accept an access before `enable_interrupts` or after the last
interrupt: those need `critical` too, which costs two or three instructions at
`-O`. It does not check priorities, nor a handler that enables interrupts,
which leave the one-level model (ADR 0078).

**The way out.** What the rule cannot express is written visibly, with the pointer
made at compile time, from a `const` and not one taken in a function. For a
peripheral it is `const CONSOLE: *mut Uart16550 = &raw mut UART0;` or a pointer
cast from the integer, used in every context; no code using it names `UART0`. For
a static:

```
use core::arch::Vector;

static mut COUNT: u32 = 0;
const RUNS: *mut volatile u32 = &raw mut COUNT as *mut volatile u32;

interrupt fn nonmaskable() at Vector::NMI {
    *RUNS += 1;
}

entry fn main() -> ! {
    loop {
        if *RUNS >= 1 {
            break;
        }
    }
    loop {}
}
```

No handler or function names `COUNT`, so nothing is shared as far as the check
goes; the program answers for the rest. An access through a plain pointer has
neither the fence of `critical` nor the guarantees of `volatile` (ADR 0023): a
loop `while *P == 0 {}` may read once, which is why the example is `volatile`. A
type that `volatile` does not apply to, such as an array, a struct or a `u64`, is
reached through a plain pointer, with `core::arch::compiler_fence` where the order
matters. Neither makes a read-modify-write or an access of several words atomic: the
example's `*RUNS += 1` is safe only because the handler is its one writer. A
pointer taken inside `critical` and used outside is free in the same way.

### No recursion (ADR 0120)

A function that runs on the target may not reach itself through calls: directly
(`f` calls `f`) or through others (`f` calls `g`, which calls `f`), of any
length. It is an error, `analysis::recursion`, so that the program's stack has a
bound. There is no annotation that allows it.

**What is checked.** The call graph of the code that runs on the target. An edge
is a call statement in a block that control can reach from the start of the
body that holds it, from that body to its callee; a method call (`x.f()`) is a
call, and a call inside `critical` is an edge like one outside it. Every body
the compiler builds for the target is a root, `core`'s included, whether or not
anything calls it: a recursive function that nothing calls, or that only C or
assembly calls (by its symbol or through `sym`), is an error too. The exception
is a function that compile time reaches (below): that C or assembly may call it
as well does not make this rule reject it (see "The stack bound" for what the
bound does there).

**Compile time is excepted.** A function that only compile time calls may
recurse; the evaluator limits the depth of nested calls and reports the error
when a call goes too deep (see "Compile-time execution"). The bodies that
compile time reaches are those called from the initializer of a `const`, of a
`static`, from an array length written without the `comptime` keyword
(`[u8; width(3)]`) and from a top-level `comptime { }` item, and from the
functions those call. The same function is rejected once code that runs on the
target calls it too. A type function, a compile-time function (`comptime fn`,
ADR 0147), the instances of either and a requirement (ADR 0149) are bodies that
compile time alone reaches as well: a compile-time function may recurse itself,
wherever it is called from, and so may an ordinary function that only such
bodies call.

**Instances.** Each instance of a generic function is a body of its own:
`max(u8)` and `max(u16)` are two nodes, an instance that calls itself is
`analysis::recursion` as any function is (the name of the instance, `count(1)`,
is in the message and the chain of the instance in its notes), and instances that
call each other with different arguments are a chain, finite by the depth limit
(see "Types as values and generic functions").

**The limit.** A `comptime` expression is never exempt, inside a function body
(`fn g() -> u32 { comptime power(2, 3) }`) or inside an array length
(`[u8; comptime width(3)]`), and so too one written in a compile-time body, a
constant's initializer, a compile-time function or a requirement. The evaluator
runs it and drops its body, so the program holds nothing the rule can read: a
recursive function that only such an expression calls has no caller and is a
root, and the error is reported for it.
This was decided with the user on 2026-11-16 (ADR 0120) and kept in M6.2
(ADR 0135): whether a function is compile-time only is a property of the bodies
that call it, not of the expressions the calls are written in, and a function
compiled for the target is in the executable whether or not it calls anything. A
recursive computation at compile time is written in a constant's initializer, a
type function or a compile-time function, and called or read from the
`comptime` expression. The argument of a
`comptime` parameter (see "Types as values and generic functions") is evaluated
as a `comptime` expression is, and exempts nothing either. The condition of
`#[copy(e)]`, the values of the variants and the arguments of the attributes of
a type made by a function are compile-time bodies, so what only they call may
recurse.

**What is not an edge.** A check that fails calls the panic function (a
division by zero, an index out of bounds, an `assert`); that call is no edge
here, though it is one for the shared statics (see "What is a call", above).
Otherwise a panic function that prints its message through a function that
reads a slice would be a cycle, since the read has a bounds check. A check that
fails inside the panic function does re-enter it; the guard of the panic
function stops that second entry (see "Panic information"). `sym` in `asm`, an
`extern fn` and the calls that code generation or LLVM inserts (`memcpy`,
`__aeabi_uldivmod`) are no edges here, so this rule does not see a cycle
through C or assembly; the stack bound rejects one with a `sym` operand among
the cycle's edges and counts one through C in the `extern fn`'s `#[stack(N)]`
(see "The stack bound"). Of a cycle of calls alone, which this rule lets pass
when compile time runs it, the stack bound reports an error only when one of
its parts reaches the cycle, whatever `sym` outside the cycle names one of its
functions: a `sym` operand in code that no part reaches leaves the program
accepted.

**The error.** One error for each strongly connected component of the graph that
holds a cycle (a function that calls itself is one of a single function). It
shows one cycle: it starts at the component's first function in the program's
order of bodies, and it is the shortest way back to it, each function's calls
taken in their order in its body. The message names the functions of the
cycle, in order, as paths (`ping::start`): "`fib` calls itself", "`even` and `odd`
call each other", and for three or more "`a`, `b` and `c` call each other in a
cycle". There is one label on each call of the cycle, at the whole call
expression, in its own file when the cycle crosses files ("`even` calls `odd`
here", "`fib` calls itself here"); a function that makes the next call more than
once is labelled on its first call only. A note gives the cycle in order, ending
where it started, and a help says to write the recursion as a loop. The errors
come in the order of their components' first functions, the same on every run.
Built as `main.ers` with `--emit=mir`, a program with two functions that call
each other, `even` and `odd`, is reported as:

```
analysis::recursion

  × `even` and `odd` call each other
   ╭─[main.ers:5:5]
 4 │     }
 5 │     odd(n - 1)
   ·     ─────┬────
   ·          ╰── `even` calls `odd` here
 6 │ }
   ╰────
    ╭─[main.ers:12:5]
 11 │     }
 12 │     even(n - 1)
    ·     ─────┬─────
    ·          ╰── `odd` calls `even` here
 13 │ }
    ╰────
  help: a function that runs on the target may not reach itself, so that its stack has a bound;
        write the recursion as a loop, keeping what it needs in a fixed-size array if it needs a
        stack

  the cycle: `even` → `odd` → `even`
```

**Writing a recursion as a loop.** Keep in variables what the calls kept in
their frames. The digit-printing idiom, which most recursions of the first
programs were, becomes a loop over a buffer: the digits are written from the
least significant to the end of a fixed-size array, then sent from the most
significant. The board modules of the tests offer it as `print_u32` and
`print_u64` (ADR 0120):

```
fn print_u32(n: u32) {
    let mut digits: [u8; 10] = [0; 10];
    let mut count: usize = 0;
    let mut rest: u32 = n;
    loop {
        digits[9 - count] = b'0' + (rest % 10) as u8;
        count += 1;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    let mut i: usize = 0;
    while i < count {
        putc(digits[10 - count + i]);
        i += 1;
    }
}
```

A walk that needs a stack of its own, such as one over a tree, keeps the
stack in a fixed-size array and an index into it.

### The stack bound (ADR 0121 to 0123, 0150)

A program declares the size of its stack in `memory` (see "Memory maps") and
has no other memory that grows. `erebos build` computes the **worst-case depth**
of that stack, in bytes, and rejects the program when the depth is more than
the declared size. Nothing turns the check off.

**When it runs.** On every `erebos build`, after code generation and before the
link, at the optimization level being built: the frames are those of the code
that is flashed, so a program may fit with `-O` and not without it, and each
build is checked at its own level. `--emit=stack` prints the report below;
`--emit=llvm-ir` and the stages before it do not run the bound. The stage reads
more than MIR: the frame sizes that code generation measured (ADR 0123 amends
the rule that analyses read only MIR for this one). The code that is flashed has
no check that the compiler proved and removed (see "Proved loop variants"), so a
function whose only check was a proved loop variant no longer reaches the panic
function, and the bound counts what is left.

**Frames.** A function's frame is what LLVM reports after register allocation. A
function with no frame, or that LLVM inlined everywhere, has a frame of 0; its
callees stay callees of the body. A function that LLVM made and the program does
not have (a specialized copy, an outlined sequence) is `codegen::llvm`, "LLVM
made the function `x`, which the stack bound does not know": the bound refuses
rather than guesses, and no program of the tests makes one. A function's
**cost** is its frame plus the `N` of its `#[stack(N)]`, and an `extern fn`'s
cost is its `N`.

**The graph.** A node for each function that runs on the target, with an edge to
what its reachable blocks use: a call (a method call included); a `critical`
block, to the two functions of `core` that enter and leave it; a check, to the
panic function; a `sym` operand that names a function, since assembly may call
what it names (the bound does not read templates); and the **inserted calls**,
the calls that code generation or LLVM adds, which no MIR shows (`memcpy`,
`memmove` and `memset` for aggregates, the 64-bit division, the `__aeabi_`
functions of thumbv7m). The bound assumes that every function may call each of
the `#[export]` functions of `core` other than `_start` (the **inserted
functions**), and adds an edge to each of them from every function except three
kinds: a naked function and an `extern fn`, which have no code of the compiler's
around them, and the inserted functions themselves and the functions they reach
through calls, `critical` blocks and `sym` operands (the **inserted closure**),
which are `core`'s code written to need no inserted call. An `extern fn` has no
other edges either: its `N` counts what it calls.

**Cycles.** The bound looks for cycles in this graph without its panic edges, in
each group of functions that reach each other. A group whose edges to each other
are all calls is a **cycle of calls**. ADR 0120 has rejected every one that code
running on the target reaches through calls (see "No recursion"). It lets pass a
recursion that only compile time runs, whose functions are compiled for the
target like any other. A function is **reached** when a part of the bound (see
"What preempts" below) reaches it, from the reset entry, a declared handler or
the panic function, along edges of any kind, the checks included; the report
writes `not reached` on the others. So (ADR 0150):

| Group with a cycle | Result |
|--------------------|--------|
| a cycle of calls that no part reaches | no error |
| a cycle of calls that a part reaches | `analysis::stack-cycle` |
| any other, which has a `sym` operand among its edges, reached or not | `analysis::stack-cycle` |

Only the edges between the functions of a group make it one kind or the other: a
`sym` operand outside it that names one of them matters only to whether the
group is reached. A part reaches a cycle of calls through a `sym` operand, since
assembly may call what it names, or from the panic function when compile time
calls that function too, which ADR 0120 then no longer counts as code that runs
on the target.

There is one error for each group. For a **cycle of calls** that is reached, it
shows the shortest cycle from the group's first function in the order of MIR,
with a label on each call. The message is "`fact` calls itself in code the stack
bound reaches, so the stack has no bound", "`even` and `odd` call each other in
code the stack bound reaches, so the stack has no bound" or, for three or more,
"`a`, `b` and `c` call each other in a cycle in code the stack bound reaches, so
the stack has no bound". One note gives the cycle and another how the bound
reaches its first function, by the shortest path from the start of a part, and a
help says to write the recursion as a loop or to keep the running program from
reaching it. The error carries no chain of instances. This program, whose
recursion a constant runs, is rejected because the entry function calls the
naked function that names it:

```
fn fact(n: u32) -> u32 {
    if n <= 1 { 1 } else { n * fact(n - 1) }
}

const F: u32 = fact(5);

#[naked]
#[stack(0)]
fn jump() {
    asm("j {}", sym fact, options(noreturn));
}

entry fn main() -> ! {
    unsafe { jump(); }
    loop {}
}
```

with the notes "the cycle: `fact` → `fact`" and "the stack bound reaches `fact`
through `_start` → `main` → `jump` → `fact`". Without the call of `jump` in
`main`, no part reaches `fact`, and the program builds.

For **any other group**, the cycle shown goes through the first edge between its
functions that is not a call (the functions in the order of MIR, and the edges
of each in the order of the graph), which is a `sym` operand: it is the shortest
cycle that holds that edge, written from its first function in the order of MIR.
It may be longer than another cycle of the group, such as one of calls alone.
The error has a label on each call or `sym` of that cycle and a note with the
cycle ("`ping` and `pong` reach each other through assembly, so the stack has no
bound", or "`spin` reaches itself through assembly, so the stack has no bound"),
for these two functions, called from the entry function:

```
#[naked]
#[stack(0)]
fn ping() {
    asm("j {}", sym pong, options(noreturn));
}

#[naked]
#[stack(0)]
fn pong() {
    asm("j {}", sym ping, options(noreturn));
}
```

Edges into the panic function are not followed for cycles: they are bounded by
the guard of the panic function (see "Panic information").

**Depth.** The depth of a function is its cost plus the largest depth among the
targets of its edges. The panic function is the exception: it runs its body once,
so a panic that happens while one is running (a check in the panic function, or
in what it calls) costs one more frame of the panic function and nothing more.

**What preempts.** Code that preempts runs on the same stack, under the one level
of ADR 0078. The worst case is the sum of four parts, `E` being what an
exception's entry takes (64 bytes on riscv32, the trap entry's save; 36 on
thumbv7m, the 32 bytes the core stacks and the 4 it may add to align the stack)
and `D_def` the depth of a default handler (its frame plus the panic function's):

| Part | Bytes |
|------|-------|
| thread | the depth of `_start`, which reaches the entry function through `sym` |
| maskable | the largest, over the maskable handlers `h` the program declares, of `E` plus the depth of `h`, and `E + D_def` too when a maskable word of the vector table has no handler: maskable handlers do not preempt each other |
| unmaskable | the sum, over the unmaskable handlers the program declares, of `E` plus the handler's depth, and `E + D_def` on thumbv7m when NMI has no handler: each can preempt any code once |
| faults | the sum of two terms: `E + D_def`, and `E` plus the default handlers' largest frame plus the panic function's frame (without its `N`). A fault can happen anywhere, once before a panic and once more inside the panic function, where the guard stops it |

The sum is pessimistic: the deepest points of the parts rarely meet, and
`critical` sections, which keep handlers out, are not used to lower it. Priorities
(after M6) would let it be lower.

**The report.** `erebos build --emit=stack` prints the worst case and the
declared size, each part with its bytes and its deepest path, and a line for
each function that runs on the target, `core`'s included, in the order of MIR.
Built as `main.ers` for riscv32 without `-O`, a program with a `Block` of 32
words passed by value:

```
memory {
    region ROM { origin: 0x8000_0000, size: 0x1_0000 }
    region RAM { origin: 0x8001_0000, size: 0x1_0000 }
    code in ROM;
    data in RAM;
    stack in RAM { size: 2048 }
}

struct Block {
    words: [u32; 32],
}

fn sum(block: Block) -> u32 {
    block.words[0] + block.words[31]
}

entry fn main() -> ! {
    let block: Block = Block { words: [1; 32] };
    let total: u32 = sum(block);
    loop {}
}

panic fn on_panic() -> ! {
    loop {}
}
```

gives (the lines of `core`'s other functions are left out at `...`):

```
worst case: 1360 bytes, 2048 declared
thread context: 752 bytes: `_start` (0) → `main` (544) → `sum` (0) → `__divdi3` (48, inserted) → `core::builtins::__erebos_udivmod64` (48) → `core::builtins::__erebos_udivmoddi4` (112)
maskable handler context: 272 bytes: exception entry (64) → default handler (0) → `on_panic` (0) → `__divdi3` (48, inserted) → `core::builtins::__erebos_udivmod64` (48) → `core::builtins::__erebos_udivmoddi4` (112)
unmaskable handler context: 0 bytes
fault context: 336 bytes: exception entry (64) → default handler (0) → `on_panic` (0) → `__divdi3` (48, inserted) → `core::builtins::__erebos_udivmod64` (48) → `core::builtins::__erebos_udivmoddi4` (112) + exception entry (64) → default handler (0) → `on_panic` (0)
bodies:
sum: frame 0, depth 208; calls inserted calls
main: frame 544, depth 752; calls sum, inserted calls
on_panic: frame 0, depth 208; calls inserted calls
...
core.arch.__erebos_trap: frame 0, stack 64, depth 64
_start: frame 0, stack 0, depth 752; calls core.arch.__erebos_trap, main
```

- A path names each function with its cost in parentheses, as a diagnostic names
  it (`::` between the parts of a path), `inserted` for a call the bound
  assumes, `exception entry` for `E` and `default handler` for the largest frame
  of the default handlers. Among the targets of a function's edges with the
  largest depth, the path takes the first in the order of its edges (statements
  in order, then the terminator, the inserted calls last); an edge whose
  target has depth 0 is never taken, so a path ends at the last function that
  costs something. Every order comes from MIR, so a program gives the same report
  on every run.
- A line of the `bodies:` list names the function by its symbol, with the dots of
  a path of `core` (`core.arch.__erebos_trap`), and gives its frame, its `stack`
  if it has `#[stack(N)]`, its depth, `not reached` when no part reaches it, and
  the functions its edges reach (`inserted calls` for the assumed ones). The
  depth of a function that no part reaches is computed all the same. It is a
  number, or one of two words. `depth unbounded` is the depth of a function that
  is in a cycle of calls that is no error, or reaches one, which only a function
  that no part reaches can be: no `#[stack(N)]` would give it a number.
  `depth unknown` is the depth of a function that reaches one that needs
  `#[stack(N)]` and has none. A function of which both hold is `unbounded`
  (ADR 0150).
- Without a `memory` block the line reads `worst case: N bytes`, with no
  comparison (`erebos build` has `link::no-memory-map` instead).
- When the bound reports an error (any code below, `analysis::stack-overflow`
  included), `--emit=stack` fails with those diagnostics and prints no report.

**The overflow.** With a stack of 1024 bytes, the same program is
`analysis::stack-overflow`, at the `stack` placement, with one note that has a
line for each part that is not 0:

```
analysis::stack-overflow

  × the stack may need 1360 bytes, more than the 1024 declared
   ╭─[main.ers:6:5]
 5 │     data in RAM;
 6 │     stack in RAM { size: 1024 }
   ·     ──────┬─────
   ·           ╰── 1024 bytes declared here
 7 │ }
   ╰────
  help: declare a stack of at least 1360 bytes, or make the deepest path need less

  the thread context needs 752 bytes: `_start` (0) → `main` (544) → `sum` (0) → `__divdi3` (48,
  inserted) → `core::builtins::__erebos_udivmod64` (48) → `core::builtins::__erebos_udivmoddi4`
  (112)
  the maskable handler context needs 272 bytes: ...
  the fault context needs 336 bytes: ...
```

The bound is a number the compiler can check, not the use of a particular run: a
program that fits builds, and one that may not is rejected before the link, with
the path that needs the most.

### `#[stack(N)]` (ADR 0122)

The compiler cannot measure the stack that three kinds of code use: a naked
function (no prologue, so LLVM reports a frame of 0 for whatever its assembly
pushes), an `asm` expression without `options(nostack)` (which may push below
the stack pointer), and an `extern fn` (code the compiler does not see).
The program says the number:

```
#[naked]
#[stack(64)]
fn __erebos_trap() -> ! { asm(...) }

#[stack(16)]
extern fn crc32(data: *const u8, len: usize) -> u32;
```

- It applies to every function: one with a body (plain, naked, the entry
  function, the panic function, a handler, a function of a type) and an `extern
  fn`. On any other item it is `resolve::misplaced-attribute`, given twice
  `resolve::duplicate-attribute`, without an argument
  `resolve::attribute-argument`. `N` is a `usize` computed at compile time as the
  argument of `#[align(N)]` is; any value is valid, 0 and one that is no multiple
  of the stack alignment included, and a failed computation is the error of that
  computation. On a function that only compile time runs it has no effect and no
  diagnostic. `--emit=mir` shows it on the line after `#[align(N)]`.
- **What `N` counts.** On a function with a body, the stack that the compiler does
  not measure, added to the frame LLVM measures: for a naked function all the
  stack its assembly takes below the stack pointer it was entered with, for a
  function with an `asm` without `nostack` the most that any one execution of
  those `asm` takes. An `asm` that is not `noreturn` leaves the stack pointer as
  it found it, so an `asm` in a loop takes the same bytes on each pass. A
  function that the assembly calls through a `sym` operand is not in `N`: it is a
  callee, with its own frame. On an `extern fn`, `N` is the whole depth of the
  external function, its frame and everything it calls, Erebos functions that it
  calls back included, since the compiler sees none of those calls. The report
  gives the depth of such an Erebos function, even when no part reaches it, which
  is the number to add to the C function's own. For one whose depth is
  `unbounded` it gives no number: if C runs its recursion, how deep that goes is
  part of `N` too, and nothing checks it (ADR 0150).
- **Where it is required.** On each function the bound reaches that is naked,
  that holds an `asm` expression without `nostack` in a block reachable from its
  start, or that is an `extern fn`: without it, `analysis::missing-stack`, one
  error for each function in the order of MIR, at the function, "the stack of
  `crc32` is not known: it is an `extern fn`" (or "it is naked", "it holds `asm`
  without `nostack`"), with a note that gives the path that reaches it and the
  help to declare `#[stack(N)]`. A function that nothing reaches needs nothing.
  With this error or `analysis::stack-cycle`, the worst case is not computed.
- **Not under `unsafe`.** `N` is the program's word, which nothing checks, as the
  signature of an `extern fn` is, and calling it already needs `unsafe`.
- **A cycle through C** (an `extern fn` that calls back the Erebos function that
  called it) is inside the `N` of the `extern fn`, which counts what it calls
  back. A restart, a jump to `_start` from C or from the template of an `asm`
  that names it as text, sets the stack pointer to `__stack_end` again, so what it
  runs is not on top of the call; the bound does not read it as an edge. The same
  goes for an Erebos function that only C calls: it is outside every part, and
  what it uses is inside the `N` of the `extern fn` through which the program
  enters that C code.

### What the stack bound does not cover

- A handler the program declares that raises its own vector again, the likeliest
  being a fault handler that faults: the trap entry runs again on the same stack,
  without end, and the guard does not stop it, since the fault enters the declared
  handler and not a default one. A fault handler should do nothing that can
  fault. Handlers of different priorities, or that enable interrupts, are outside
  the one level of ADR 0078 too.
- A wrong `#[stack(N)]` or a wrong declared stack size: the bound rests on them.
- A call through a function pointer: the language has none yet (ADR 0123 says
  that such a call will be an edge to every function of a compatible signature
  whose address is taken).
- A tighter number: the bound adds the parts, assumes the inserted calls from
  every function and counts a callee that LLVM inlined again at `-O`. The bound
  depends on LLVM's register allocation, so an LLVM upgrade may move it.

**What the tests check against the machine.** For every program of
`tests/e2e/`, on both targets at both levels, every call and every jump to
another function's symbol in `llvm-objdump -d` of the executable is an edge of the
report's lines, or leaves a function whose `#[stack(N)]` covers it. At `-O0` the
edge is the direct one of the caller's line; at `-O` it may be reached through
other lines, since inlining makes the calls of an inlined function appear in its
caller. The calls that C makes are inside the `extern fn`'s `N`, and a jump to
`_start` is a restart, so neither is compared; nor are the calls that the
compiler's default handlers (`__erebos_unhandled*`) make to the panic function,
since they are in no line of the report (the programs that fault exercise that
path at run time). A second oracle runs a program on
QEMU that fills the unused stack with a pattern, runs its deepest path while a
timer's handler preempts it, and counts how much of the pattern the path
overwrote: the number is at most the bound, and at least the 512 bytes of an
array on the path. A fault that reaches a default handler and the panic function
instead of a check is a second program.

## Peripherals (ADR 0058)

```
const UART_BASE: usize = 0x1000_0000;

peripheral Uart16550 {
    read rbr: u8 at 0x00,
    write thr: u8 at 0x00,
    read write ier: u8 at 0x01,
    read lsr: u8 at 0x05,
}

peripheral UART0: Uart16550 at UART_BASE;
peripheral UART1: Uart16550 at UART_BASE + 0x100;

fn putc(u: *mut Uart16550, byte: u8) {
    unsafe {
        while (*u).lsr & 0x20 == 0 {}
        (*u).thr = byte;
    }
}

fn hello() {
    UART0.ier |= 0x01;
    UART0.thr = b'h';
    putc(&raw mut UART1, b'i');
}
```

A **peripheral type**, `peripheral NAME { registers }`, describes a
device's registers, each at an offset, with a width and an access mode.
A **peripheral**, `peripheral NAME: TYPE at ADDRESS;`, is an instance of
a peripheral type at an address. Two instances of one design, as `UART0`
and `UART1`, are two peripherals of one type, and a driver taking a
pointer to the type serves both.

**The items.**

- Their grammar:

  ```
  peripheral_type = "peripheral" NAME "{" [ entry { "," entry } [ "," ] ] "}"
  entry           = register | cluster
  register        = [ "pub" ] access NAME ":" type "at" expr [ "step" expr ] [ read_effect ] [ "in" NAME ]
  cluster         = [ "pub" ] NAME ":" type "at" expr [ "step" expr ] [ "in" NAME ]
  access          = "read" | "write" | "read" "write"
  peripheral      = "peripheral" NAME ":" type "at" expr [ "over" path ] ";"
  ```

  A syntax error in either is a `parser::unexpected-token`.
- `peripheral` starts an item only where an item starts and a name follows
  it: a `{` after the name makes a peripheral type, a `:` a peripheral,
  and anything else is an error at that token. `read`, `write`, `at`,
  `step` and `over` are recognized only inside the items. An entry starts,
  after an optional `pub`, with a name followed by `:`, which makes it a
  cluster of that name (it may be named `read`), or otherwise with its
  access mode, which makes it a register whose name is the identifier
  just before `:`. So `read write: u8 at 0` is a `read` register named
  `write`, `read: Context at 0` a cluster named `read`, and `write read
  x: u8 at 0`, a `write` register named `read` with `x` where `:` should
  be, is an error. A register written without its access mode, `rbr: u8
  at 0`, is a cluster, and a cluster of a type that is no peripheral type
  is `resolve::not-a-peripheral-type`, whose help names the missing access
  mode when the type is one a register may have (see "Clusters"). After an
  entry's offset, `step` starts a step, then `read` a read effect (a
  register only; a cluster takes none) and `in` a group (below), in that
  order, and `clears`, `sets`, `toggles` and `modifies` are words only in
  an effect. After a peripheral's address, `over` and a path name the
  peripheral it is a view of. Elsewhere all of them are ordinary names, of
  variables, functions, fields or modules, and `read(x)` in a body is a
  call. A `step` is the word after the offset only when no `:` follows it,
  and so is `in`, so that a cluster named `step` or `in` after a missing
  comma is the next entry, and the comma is the error reported.
- Inside a function body, `peripheral` followed by a name is
  `parser::local-peripheral`, for either item: no expression starts with
  two names.
- Both are items, in any module, in its one namespace (see "Modules and
  paths"). A peripheral type is named like a struct, by a path, where a
  type is written; a peripheral like a static, where a value is. Both are
  private unless `pub`, and are brought in with `use`.
- Attributes do not apply to either (`resolve::misplaced-attribute`, or
  `resolve::unknown-attribute` for one that does not exist). Neither has
  a symbol or storage: nothing is emitted for them (see "Symbols").

**Registers.**

- A register's **access mode** comes before its name: `read` (it is
  read-only), `write` (write-only) or `read write`. There is no default:
  an entry without one is a cluster (see "Register arrays and clusters").
- Its **type** is `u8`, `u16` or `u32`, an unsigned integer as wide as
  the register; a bit-field struct (see "Bit-field structs") whose integer
  type is one of those; or an enum without payloads whose integer type is
  one of those (ADR 0060). Its width is that integer type's. Any other
  type, as a `u64` bit-field struct, an enum on `i8` or an enum with
  payloads, is `ty::register-type` (see "What is checked" below). An
  array of such a type is a register array (see "Register arrays"); a
  peripheral type, or an array of one, is `ty::register-type` too, its
  help saying that a cluster has no access mode.
- Its **offset**, after `at`, is a `usize` computed at compile time, like
  an array length (see "Compile-time execution"), in the scope of the
  module holding the peripheral type: it may name that module's private
  constants and call its functions.
- A register is private to the module of its peripheral type unless
  declared `pub`, as a field is (see "Visibility").
- Two entries of one type (registers, register arrays and clusters) cannot
  share a name (`resolve::duplicate-register`, at the second, labeling the
  first), whatever their modes: a `read` and a `write` register at one
  offset take two names, as `rbr` and `thr`. Entries of two types may
  share a name.
- A peripheral type may have no entry: `peripheral Empty {}`.

**Peripherals.**

- The type of a peripheral is a path naming a peripheral type. Another
  type (a struct, an enum, a built-in type, or a pointer, array or slice
  type, even a pointer to a peripheral type) is
  `resolve::not-a-peripheral-type`; a name that names nothing, or an item
  that is no type, stays `resolve::unknown-type`.
- Its **address**, after `at`, is a `usize` computed at compile time in
  the scope of its module, like an offset. It may be computed from
  another peripheral's, as `(&raw const UART0 as usize) + 0x100`.
- Its `over`, after the address, names another peripheral it is a second
  view of (see "Peripherals over others").
- Every offset and address is computed, and every peripheral type and
  peripheral checked, whether code uses them or not.

**Layout.**

- An entry's **elements** are its one register or cluster, or the `N`
  elements of an array, element `i` at `offset + i * step`. An element
  **occupies** `[start, start + size)`, `size` being a register's width or
  a cluster's extent; an array of 0 elements occupies nothing.
- A peripheral type's **extent** is the end of the last byte any of its
  entries occupies, `offset + width` for a register, wherever it is
  declared, and 0 for an empty type. It is computed exactly: a `u32` at
  `0xFFFF_FFFC` gives an extent of `0x1_0000_0000`, which no `usize` holds.
  Since an extent is only compared with `0x1_0000_0000`, it **saturates**
  above that, where nested arrays could pass 2⁶⁴, and a diagnostic shows
  such an extent as past 2³². Its **alignment** is the largest of its
  registers' widths and its clusters' alignments, and 1 for an empty type;
  every entry counts, an array of 0 elements too. `Uart16550` above has
  extent 6 and alignment 1.
- A peripheral covers `[address, address + extent)`; one of an empty type
  covers no byte.
- An entry's offset must be a multiple of its element's alignment, a
  register's width or a cluster type's alignment
  (`ty::misaligned-register`), and a peripheral's address a multiple of
  its type's alignment (`ty::misaligned-peripheral`), so that every
  register access is aligned, as its one instruction assumes (ADR 0019,
  0023). A step must be a multiple of it too (`ty::misaligned-step`).
- Two entries of one type may share no byte (`ty::register-overlap`),
  except when both are registers or register arrays, one `read` and the
  other `write`: a read can then only mean one of them and a write the
  other, as the 16550's `rbr` and `thr` at offset 0. A `read write`
  register shares bytes with no other, and a cluster, which has no access
  mode, with none. This applies to two entries in the same alternate
  group, or both in none (see "Alternate groups" below). A cluster
  element occupies its extent, the gaps between its registers included, so
  a register inside a cluster's range is an overlap even where the
  cluster has no register there. Entries whose elements occupy nothing
  take part in no overlap check, nor do those whose step is too small.
- Two peripherals may share no byte (`ty::peripheral-overlap`), and a
  peripheral must end at `0x1_0000_0000` or below
  (`ty::peripheral-out-of-range`): unlike a region, it needs no address
  one past its end, so its last byte may be the last of the address
  space. A peripheral that is `over` another is not checked for overlap
  with it (see "Peripherals over others").
- Peripherals are not checked against the regions of the `memory` block:
  one placed over a region is not detected, and writing its registers
  writes that memory.

**Accesses.** A register is reached from a peripheral, `UART0.thr`, or
through a pointer to a peripheral type, `(*u).thr`. Either is a place of
the register's type. A register of a peripheral is safe to touch; one reached
through a raw pointer needs an `unsafe` block, as any access through one
does (ADR 0119, see "`unsafe`"):

- **Each read is one volatile load of the register's width at its address,
  the device's plus its offset, and each write one volatile store**, with
  the guarantee of "Volatile accesses": never split, merged, widened,
  narrowed, duplicated, removed or reordered relative to other volatile
  accesses, those through volatile pointers included, and not ordered
  against ordinary accesses. Two reads of one register are two loads, and
  a read of `rbr` then a write of `thr`, at one address, happen in that
  order.
- Reading a `write` register is `ty::read-of-write-only`, and writing a
  `read` register `ty::write-to-read-only`. A read is any use of the
  register's value: an operand, an initializer, an argument, a condition,
  a `match` scrutinee, or an expression statement, as `UART0.lsr;`. A
  compound assignment, `UART0.ier |= 1`, reads then writes, one load then
  one store, not atomic: it needs `read write`, and on another mode is
  reported as the access that mode forbids.
- Through a `*const` pointer to a peripheral type, registers are read;
  writing one is `ty::write-through-const`, as through any `*const`
  pointer, and writing a `read` register through one reports both
  errors, each a fault of its own.
- A name that is no entry of the type is `ty::unknown-register`, whose
  help lists the entries visible there; an entry that is not visible
  there is `ty::private-register`. `u.thr`, with `u` a pointer, is
  `ty::no-fields`: dereference it first, `(*u).thr`; with `u` a reference it is
  `(*u).thr` (see "References to peripherals and clusters").
- `&raw` of a register is `ty::register-address`: the pointer would reach
  the register without its access mode. Pass the device instead, as
  `&raw mut UART0`.
- A peripheral, or `*u`, read, written or passed as a whole (`let x: u8 =
  UART0;`, `take(*u)`, `UART0 = 0`, `UART0 += 1`) is
  `ty::peripheral-by-value`, once: a device is reached one register at a
  time. Written whole through a `*const` pointer, `*c = 0` is that error
  alone. `UART0[0]` is `ty::cannot-index`.

**Register arrays and clusters (ADR 0064).** A device often repeats a
register, or a block of registers, at a fixed distance. With the PLIC of
QEMU's `virt`:

```
peripheral Plic {
    pub read write priority: [u32; 96] at 0x0000,
    pub read pending: [u32; 3] at 0x1000,
    pub enables: [PlicEnables; 2] at 0x2000 step 0x80,
    pub ctx: [PlicContext; 2] at 0x20_0000 step 0x1000,
}

peripheral PlicEnables {
    pub read write word: [u32; 3] at 0x00,
}

peripheral PlicContext {
    pub read write threshold: u32 at 0x00,
    pub read write claim: u32 at 0x04 read modifies,
}

peripheral PLIC: Plic at 0x0C00_0000;

fn route(c: *mut PlicContext, level: u32) {
    unsafe { (*c).threshold = level; }
}

fn setup(source: usize) {
    PLIC.priority[source] = 1;                 // one store at 0x0C00_0000 + 4 * source
    PLIC.enables[0].word[source / 32] |= 1 << (source as u32 % 32);
    route(&raw mut PLIC.ctx[1], 0);            // one driver for every context
    let claimed: u32 = PLIC.ctx[0].claim;      // one load
}
```

- A register whose type is an array, `[T; N]` with `T` a register type, is
  a **register array**: `N` registers of type `T`, the first at the
  register's offset and each next one `step` bytes further. `N` is an array
  length. `step`, after the offset, is a `usize` computed at compile time
  in the same scope; left out, it is the register's width. The distance
  need not be the width: `a: [u32; 4] at 0 step 8` is four registers 8
  bytes apart. Every element has the array's access mode, read effect and
  group, and is read and written as a register of type `T` declared with
  them.
- An array of arrays, `[[u32; 3]; 2]`, is no register type
  (`ty::register-type`, whose help names clusters): a register repeated in
  two dimensions is a register array in a cluster array, as `enables`
  above.
- An entry **without an access mode** is a **cluster**. Its type is a
  peripheral type, `PlicContext`, or an array of one, `[PlicContext; 2]`
  (a **cluster array**), and it places that type's registers at its
  offset. It may be `pub`, and be in an alternate group; it has no read
  effect of its own, its registers have theirs. The cluster's type is a
  type declared on its own, so a driver of `PlicContext` serves every
  context through a pointer to it, as it would a peripheral of that type.
  Clusters nest: a cluster's type may hold clusters.
- **A cluster array needs `step`** (`resolve::missing-step`): a peripheral
  type's extent grows when a register is added at its end, and a step taken
  from it would move every element but the first without a word changing at
  the cluster. A single cluster takes no `step`, and neither does a
  register that is no array (`resolve::misplaced-step`).
- Any other type of a cluster is `resolve::not-a-peripheral-type`, as for a
  peripheral, and is the entry's only error (not also a missing or
  misplaced step). When the type is one a register may have (`u8`, `u16`
  or `u32`, a bit-field struct or an enum without payloads on one of them,
  or an array of one), the entry is most likely a register written without
  its access mode, and the help says that a register starts with `read`,
  `write` or `read write`. A `u64`, a struct or a pointer type gets a help
  on what a cluster's type is.
- Only one array level is a cluster array: `[[Context; 2]; 2]` is
  `resolve::not-a-peripheral-type`.
- A peripheral type that contains itself through clusters, directly or
  through others, is `ty::infinite-size`, naming every type of the cycle,
  with a help of its own: the cycle is broken by removing a cluster, since
  a register cannot hold a pointer. Every type of the cycle has no layout
  and reaches a failed value (see "Failed values" below).
- **Steps.** The elements of one array may not overlap: a step smaller than
  the element's size is `ty::step-too-small`, whatever the length, as the
  declaration states the step. A step of 0 is therefore accepted only for
  elements of size 0, an empty cluster type. A step of 2 for a `u32` is
  both misaligned and too small, and both are reported: each is a fault of
  its own. Neither is a failed value: the type keeps its layout, so the
  bodies using it are still checked and built.

*Accesses to them.*

- **`P.a[i]`**, with `a` a register array, is the place of element `i`, a
  register of type `T`, read and written as above (access mode, read
  effect, group, fields); `i` is a `usize`. **`P.c.r`** and **`P.c[i].r`**,
  with `c` a cluster or a cluster array, are the register `r` of a
  cluster element, `PLIC.ctx[1].threshold`, and the same holds through a
  pointer, `(*u).ctx[1].threshold`. Visibility is checked at each step:
  `ctx` where `Plic`'s entries are visible, `threshold` where
  `PlicContext`'s are.
- **The index is checked.** One not below the array's length calls the
  panic function with the reason `IndexOutOfBounds`, located at the `[`
  (see "Panic information"); one known at compile time is
  `ty::index-out-of-bounds`. The index runs after the place it indexes
  and before the access, as for arrays: in `PLIC.ctx[i()].threshold =
  v()`, `v()` runs first (the value of an assignment runs before its
  place), then `i()`, the bounds check, and the store. There is no
  unchecked access to a register array. With `-O`, LLVM removes a check it
  proves redundant, as for `i & 3` indexing an array of 4.
- **The address** of element `i` is the peripheral's, plus the entry's
  offset, plus `i * step`, computed with wrapping `usize` arithmetic; a
  register's access through it is one volatile load or store, as any.
- **`&raw const P.c` and `&raw mut P.c[i]`** give a `*const PlicContext` or
  a `*mut PlicContext` to the element's address. Through a `*const`
  pointer, `&raw mut` of a cluster is `ty::address-of-immutable`, as for
  any place reached through one. `&raw` of a register array or of a cluster
  array taken whole, or of an element of a register array, is
  `ty::register-address`: no pointer type holds an array's step.
- **An entry that is an array is reached only through an index, and a
  cluster only through a register or `&raw`.** `P.a`, `P.c`, and a cluster
  array's element `P.c[i]`, read or written as a whole, are
  `ty::peripheral-by-value`, once. Indexing an entry that is no array, a
  single cluster `P.c[0]` or a register `P.r[0]`, is `ty::cannot-index`
  (a `write` register indexed is not also read). An index that is not a
  `usize` is `ty::mismatched-types`.
- Indexing a pointer to a peripheral type stays `ty::peripheral-index`: a
  cluster array is indexed at the entry, where its step is known.
- **At compile time**, a register access through any of these is
  `eval::volatile-access`. `&raw` of a cluster element in a constant, a
  static's initializer or a `comptime` block is a pointer made from an
  integer, as `&raw` of a peripheral is: `&raw const PLIC.ctx[1] as usize`
  is `0x0C20_1000`. An index out of bounds there is `eval::panic`.
- **`&P.c` and `&mut P.c[i]`** give a `&T` or a `&mut T` with `T` the cluster's
  type (see "References to peripherals and clusters"); `&P.cs` of a cluster
  array taken whole is `ty::register-address`, as `&raw` of it is.

**Registers with fields (ADR 0060).** With `WordLength` and `Lcr` as in
"Bit-field structs":

```
struct Lsr: u8 {
    pub data_ready: bool at 0,
    pub overrun: bool at 1 read clears,
    pub thr_empty: bool at 5,
}

peripheral Uart16550 {
    pub read rbr: u8 at 0x00 read modifies,
    pub write thr: u8 at 0x00,
    read write lcr: Lcr at 0x03,
    read lsr: Lsr at 0x05,
    read write dll: u8 at 0x00 in dlab,
    read write dlm: u8 at 0x01 in dlab,
}

peripheral UART0: Uart16550 at 0x1000_0000;

fn setup() {
    UART0.lcr = Lcr { word_length: .Eight, .. };   // one store
    UART0.lcr.dlab = true;                         // one load, one store
    UART0.dll = 0x80;
    UART0.lcr.dlab = false;
    let status: Lsr = UART0.lsr;                   // one load
    if status.overrun { }
}
```

- `UART0.lcr` read is one load, giving an `Lcr`; `UART0.lcr = v` is one
  store of `v`'s bits, reserved bits included. `UART0.lsr.data_ready`
  reads the register, one load, and gives the field. A register whose type
  is an enum is read and written whole; a value read that is no variant is
  defined (see "Enums").
- **A field assignment**, `UART0.lcr.dlab = true`, or a compound
  assignment to a field, is one load of the register, then one store, with
  nothing between them but the change of the field (and the neutral values
  of write effects, below): the value and its check run first, as for any
  bit field (see "Bit-field structs"). It is not atomic. It reads and
  writes, so it needs a `read write` register: on a `read` one it is
  `ty::write-to-read-only`, and on a `write` one `ty::read-of-write-only`,
  labeled as read by the field assignment. A field read from a `write`
  register is `ty::read-of-write-only` too.
- A field without an access mode is read and written as its register
  allows; one with a mode follows it too (below).
- `&raw` of a register's bit field is `ty::bit-field-address` alone.

**Field access modes (ADR 0065).** A bit field may be `read` (read-only) or
`write` (write-only) (see "Bit-field structs"):

```
struct Status: u32 {
    pub read busy: bool at 0,
    pub write start: bool at 1,
    pub mode: u8 at 4..=5 = 0,
    pub write clear: bool at 8 write 1 clears,
}

peripheral Device {
    read write status: Status at 0x0,
}

peripheral DEV: Device at 0x1000_0000;

fn go() {
    DEV.status.mode = 1;          // fine: one load, one store
    DEV.status.start = true;      // fine: a write-only field is written
    let b: bool = DEV.status.busy;                   // fine
    let mut s: Status = DEV.status;
    s.busy = true;                // fine: a local, modes mean nothing
}
```

- **In a volatile place, a register or a place reached through a volatile
  pointer, a field's mode is checked as a register's is.** A field
  assignment or a compound assignment to a `read` field is
  `ty::write-to-read-only`: `DEV.status.busy = true`. A read of a `write`
  field, `DEV.status.start`, or a compound assignment to one, is
  `ty::read-of-write-only`. A `write` field assigned with `=` and a `read`
  field read are never reported. In ordinary memory, a local or a static,
  modes mean nothing, as effects do not.
- **The register's own mode is checked too.** When both forbid the access
  with the same code, as a field assignment to a `read` field of a `read`
  register, it is one diagnostic labeling the register and the field: fixing
  one cause leaves the other, and its help says so. When they forbid it
  with different codes, each is reported: a field assignment to a `read`
  field of a `write` register is `ty::read-of-write-only` for the register
  (the assignment reads it) and `ty::write-to-read-only` for the field, and
  a compound assignment to a `write` field of a `read` register is
  `ty::write-to-read-only` for the register and `ty::read-of-write-only` for
  the field. A field assignment to a `write` field of a `write` register
  is still `ty::read-of-write-only` for the register, which reads itself to
  keep the other bits.
- A field assignment to another field keeps the bits of `read` and `write`
  fields without a write effect as read, as reserved bits are kept: the
  hardware ignores the write of a read-only field, and what a write-only
  field reads back is written back. **A field with a write effect gets the
  value that has no effect, whatever its mode**: `DEV.status.mode = 1`
  writes `clear` as 0.
- A whole read gives every field and a whole write writes every field: a
  literal may name a `read` field, and `..` gives it its default. A mode
  combines with effects without a check (a `read` field with a write
  effect, a `write` field with a read effect), and a field may have a mode
  its register lacks (a `write` field in a `read` register, which no access
  reaches): both are accepted and document the device.

**Write effects.** A field of a bit-field struct may declare what a write
does to it, after its bits and its read effect, if any:

```
write_effect = "write" INTEGER ( "clears" | "sets" | "toggles" )

struct Status: u32 {
    pub enable: bool at 0 = false,
    pub overrun: bool at 3 write 1 clears,
    pub done: bool at 4 write 1 clears,
}
```

`write 1 clears` is SVD's `oneToClear`, `write 0 sets` its `zeroToSet`, and
so on for the six combinations. The bit written is an integer literal of
value 0 or 1 (`write 0x1 clears` is `write 1 clears`); another value is
`parser::unexpected-token`. A field has at most one write effect, and no
default (`resolve::write-effect-default`).

- **In a field assignment to a volatile place, every other field with a
  write effect is written with the value that has no effect**: all zeros
  for `write 1 ...`, all ones for `write 0 ...`. A volatile place is a
  register, or a place reached through a volatile pointer. The assigned
  field gets the value assigned, even if it has an effect itself;
  reserved bits and fields without a write effect keep the value read.
  ```
  TIMER.status.enable = true;     // overrun and done written 0: unchanged
  TIMER.status.overrun = true;    // clears overrun alone
  let s: Status = TIMER.status;
  TIMER.status = s;               // clears every flag that was set
  ```
- Writing a whole value writes it as it is. A literal built with `..`
  gives every field with a write effect that it leaves out the value that
  has no effect, so it clears, sets or toggles nothing it does not name.
  This holds wherever the literal goes, a register or a local.
- A **compound assignment to a field with a write effect** in a volatile
  place is `ty::compound-write-effect`: it would write back every bit it
  read.
- In ordinary memory, a local or a static, effects mean nothing: a field
  assignment changes that field alone.

**Read effects.** A register, after its offset, or a field, after its
bits, may declare what a read does:

```
read_effect = "read" ( "clears" | "sets" | "modifies" )
```

`read clears` and `read sets` are SVD's `readAction` `clear` and `set`;
`read modifies` is any other change. For the compiler all three mean that
**a read has effects**. A register's reads have effects when it declares a
read effect, or when its type is a bit-field struct with a field that does;
so do reads through a volatile pointer of a place whose type is such a
struct. A field and a register each have at most one. Read effects mean
nothing in ordinary memory, and one on a `write` register is accepted as
documentation: the reads of a `write` register never count as having
effects.

- **Such a place is never read without the read being written**: a field
  assignment or a compound assignment to it, or to one of its fields
  (also a compound assignment to a whole register that declares the
  effect), is `ty::read-with-effects`. The program reads the register into
  a local, which shows the read, and writes what it means. Explicit reads
  are unchanged: each is one volatile load, so `UART0.lsr.thr_empty` reads
  the register, and its effects happen where it is written. A program
  polling it loses the error bits that read cleared; one that wants them
  reads `lsr` into a local.
- When several apply, each is reported: a field assignment to a `read`
  register whose reads have effects is `ty::write-to-read-only` and
  `ty::read-with-effects`, and a compound assignment to a write-effect
  field of a register whose reads have effects is
  `ty::compound-write-effect` and `ty::read-with-effects`. On a `write`
  register with a read effect, a field assignment is
  `ty::read-of-write-only` alone.

**Reset values.** A field's default (see "Bit-field structs") is its reset
value: `Fcr { enable: true, .. }` writes the register as it is after
reset but for `enable`, and for the fields with write effects, which have
no default and are written with the value that has no effect. A register's
reset value is not declared apart from its fields' defaults; an integer
register has none.

**Alternate groups (ADR 0061).** A register may name an **alternate
group** after its offset and its read effect: `read write dll: u8 at 0x00
in dlab`. The group's name is a label of the peripheral type, as SVD's
`alternateGroup`: it names no item, is not resolved, is in no namespace,
and may coincide with a register's name. A register without `in` is in no
group.

- **Two registers are checked for overlap only when they are in the same
  group, or both in none**, with the rule above. So `dll` may share bytes
  with `rbr` and `thr`, and two registers of `dlab` may not share one
  with each other. The help of `ty::register-overlap` names `in GROUP`.
- Accesses to a register in a group are checked and built as any other:
  the compiler does not know which mode the device is in, and setting DLAB
  before reaching `dll` is the program's business, as it is in C.
  Misalignment, the peripheral type's extent and its alignment count every
  register, grouped or not. A group where nothing overlaps only documents
  a mode.
- The `typeck` and `mir` dumps show a register's group and read effect.
- A cluster may be in a group too, after its offset and its step:
  `pub ctx: [Context; 2] at 0x100 step 0x40 in dlab`. It is checked for
  overlap against the entries of its group, or of none, like a register,
  with a cluster's mode being none (see "Layout").

**Peripherals over others (ADR 0066).** A peripheral may name, after its
address, the peripheral it overlaps, as SVD's `alternatePeripheral` does,
or as a cluster's type declared as a peripheral of its own over the device
that holds it:

```
peripheral APB_CTRL: ApbCtrl at 0x6002_6000;
peripheral RNG: Rng at 0x6002_6000 over APB_CTRL;

peripheral PLIC: Plic at 0x0C00_0000;
peripheral PLIC_M0: PlicContext at 0x0C20_0000 over PLIC;
```

- `over` names a peripheral by a path (see "Modules and paths"), resolved
  and checked for visibility as any path; it may name a peripheral
  declared later. A path naming nothing is `resolve::unknown-name` or
  `resolve::unknown-path`, a peripheral not visible
  `resolve::private-item`, a module `resolve::misused-module`, and a name
  of anything else (a constant, a struct, a peripheral type, a variant)
  `resolve::not-a-peripheral`. A peripheral naming itself is
  `resolve::over-itself`.
- **Two peripherals are not checked for overlap when one names the other,
  or both name the same one**: the second view and the first, and two
  alternative views of one device. Any other pair is checked as before, so
  with `C over B` and `B over A`, `C` is checked against `A`. A peripheral
  `over` another that it does not overlap is accepted: the word then
  documents a view.
- Nothing else changes: each peripheral's alignment and range are checked,
  and accesses are built as to any peripheral. The compiler does not know
  which view the device shows, as for alternate groups. An `over` written
  by mistake hides a real overlap with the peripheral it names.
- The help of `ty::peripheral-overlap` names `over` for a second view of a
  device. The `typeck` dump shows the peripheral named (`peripheral RNG:
  Rng at 0x60026000 over APB_CTRL covers ...`); the `mir` dump does not,
  since `over` changes no access.

**Pointers to peripheral types.** `&raw const UART0` and `&raw mut UART0`
give a `*const Uart16550` and a `*mut Uart16550`, through which a driver
serves any instance, as `putc` above does:

- A peripheral is not `mut`, and `&raw mut` of one is allowed: what may
  be written is its registers' business. `&raw mut *u` and `&raw const
  *u` give the pointer back.
- Accesses through such a pointer are volatile because they reach
  registers, so the pointer is written without `volatile`: `*mut volatile
  Uart16550` is `ty::volatile-peripheral`, wherever the type is written,
  and is then taken as `*mut Uart16550`, so that nothing more is reported
  where it is used.
- They are thin pointers like any other: a `*mut` one is accepted where a
  `*const` one is expected (see "Typing"), and they are compared, held in
  variables, fields, statics and `Option`, and passed by value.
- Pointer casts to and from them are allowed, as any pointer cast
  (ADR 0019): `0x1000_0000 as *mut Uart16550` makes one without a
  peripheral, through which registers are reached as through `&raw mut
  UART0`, and `&raw mut UART0 as *mut u8` reaches the device's memory
  without the registers' widths, access modes or volatility. The cast
  says so where it is written.
- Indexing one is `ty::peripheral-index` (see "Pointers").
- `slice(u, n)` of one is `ty::peripheral-by-value`, as `*mut [Uart16550]`
  written is: a peripheral type is no slice element. It is reported once,
  and `len` of the slice, or indexing it, adds no error.

**References to peripheral types.** `&UART0` and `&mut UART0` give a
`&Uart16550` and a `&mut Uart16550` (ADR 0110), through which a driver serves
any instance and the borrow check sees how it is lent (see "References to
peripherals and clusters"). A reference to a peripheral type is written
without `volatile` as a pointer to one is: `&volatile Uart16550` is
`ty::volatile-peripheral`, and is then taken as `&Uart16550`. The registers
reached through a reference are accessed volatile because of the type, written
only through a `&mut` (`ty::write-through-const` for a `&`), and the access
mode is checked as through a pointer. A borrow of a peripheral names it for
the check of shared statics, as a register access does (see "Shared statics").

**At compile time.**

- A register access is `eval::volatile-access`, as any volatile access
  is, through a pointer made from an integer too, and through a reference.
- `&raw const UART0` and `&raw mut UART0` are pointers made from an
  integer, the peripheral's address (ADR 0030): `&raw mut UART0 as usize
  == 0x1000_0000` holds in a `comptime` block, and a constant or a static
  may hold one, as `static CONSOLE: *mut Uart16550 = &raw mut UART0;`,
  emitted as that address. `&UART0` is that pointer under a reference (see
  "References"), and a constant or a static holds no reference.
- An offset or an address whose computation needs itself, as `peripheral
  A: T at &raw const A as usize;`, is `ty::cycle`, as any value computed
  at compile time. So is an offset whose computation names a pointer to
  its own peripheral type, as `read status: u32 at (0x4 as *mut Regs) as
  usize` in `Regs`, whichever of the offset and the type's layout is
  computed first, as for a struct's array length naming a pointer to the
  struct (see "Failed lengths and alignments").

**Failed values.** An entry's offset, a register's type in error, the
`step` and the length of a register array or a cluster array in error, a
cluster whose type reaches a failed value, and a peripheral's address are
failed values (see "Failed lengths and alignments"), each reported once,
where it is written:

- A register's type is in error when it is `!` (`ty::never-in-memory`,
  with a help of its own), `[T]` (`ty::unsized`), a type reaching a
  failed value, as a `[u8; N]` whose length failed, or no register type
  (`ty::register-type`). A type already in error is not also
  `ty::register-type`.
- A peripheral type with a failed offset, step, length or register type, a
  cluster that reaches a failed value, or one in a `ty::infinite-size`
  cycle, which has no layout, reaches a failed value, and so does a type
  containing a pointer to it; a peripheral whose type reaches one, or whose
  address failed, is erroneous. Code that names such a peripheral, or whose
  types reach such a peripheral type, is not built (see "Failed lengths and
  alignments"). A misaligned or too-small `step` is no failed value: the
  type keeps its layout.
- The checks of "Layout" that need a failed value are skipped: an entry
  whose offset, step, length or type failed takes part in no other check,
  and neither does an erroneous peripheral. A misaligned register, and a
  misaligned or out-of-range peripheral, still take part in the overlap
  checks.
- An offset or an address computed from an erroneous peripheral, as
  `(&raw const BROKEN as usize) + 0x100` with `BROKEN`'s address failed,
  fails in turn without an error of its own.

A register type that is no register type and mentions a peripheral type,
behind pointers or inside other types (`*mut B`, `B` itself, a struct
holding a `*mut B`), stays silent only when that type's failure is
explained by an error reported elsewhere, so that a program in error
always reports one:

- A peripheral type's failure is **explained** when it has an offset, a
  step or a length that failed, a cluster array without `step`, a cluster
  whose type is in error, is in a `ty::infinite-size` cycle (which is its
  explanation, whatever the other values are), or has a register type in
  error in itself (`!`, `[T]`, a type reaching a failed length or
  alignment) or that is no register type and mentions no peripheral type
  (`u64`, `bool`, `*mut u32`, a struct), or, transitively, a register whose
  type, no register type, reaches a type whose failure is explained. So
  `read write r: *mut A at 0` with `A` in a cluster cycle reports nothing
  more.
- A register type reaching a type whose failure is explained stays
  silent: with `peripheral B { read write s: u64 at 0 }`, `peripheral A {
  read write r: *mut B at 0 }` and `peripheral C { read write t: *mut A at
  0 }`, only the `u64` is reported, whatever the order of the
  declarations.
- One reaching only types whose failure nothing explains is
  `ty::register-type`: a pointer to its own type (`*mut Regs` in `Regs`)
  or that type itself, two types whose registers only point to each
  other, a pointer to a type whose only failures are such registers, a
  pointer to a peripheral type without failure, and a cycle through a
  struct. Each of these types still reaches a failed value.

**What is checked.** When names are resolved:

| Code | Case |
|------|------|
| `parser::local-peripheral` | a peripheral type or a peripheral inside a function body |
| `resolve::duplicate-register` | two entries with one name in a peripheral type |
| `resolve::not-a-peripheral-type` | the type of a peripheral, or of a cluster, names a type that is no peripheral type (a cluster's may be an array of one); the help of a cluster names the access mode when the type is a register's |
| `resolve::missing-step` | a cluster array without `step` |
| `resolve::misplaced-step` | `step` on a register or a cluster that is no array |
| `resolve::not-a-peripheral` | `over` naming something that is no peripheral |
| `resolve::over-itself` | a peripheral naming itself after `over` |
| `resolve::misplaced-attribute` | an attribute on a peripheral type or a peripheral |

A name of nothing after `over` is `resolve::unknown-name` or
`resolve::unknown-path`, and a peripheral not visible
`resolve::private-item`, as for any path. Names shared with other items of the module are `resolve::duplicate-item`
(see "Modules and paths").

Once the values are computed, during type checking, so whatever stage
`--emit` asks for after it, with a check that needs a failed value
skipped:

| Code | Case |
|------|------|
| `ty::register-type` | a register whose type is not `u8`, `u16` or `u32`, or a bit-field struct or an enum without payloads on one of them, or an array of such a type, at the type; an array of arrays, with a help naming clusters; a peripheral type or an array of one, with a help saying a cluster has no access mode |
| `ty::misaligned-register` | an entry's offset that is not a multiple of its element's alignment (a register's width, a cluster type's alignment), at the offset, labeling the type |
| `ty::misaligned-step` | a `step` that is not a multiple of the element's alignment, at the step |
| `ty::step-too-small` | a `step` smaller than the element's size, whatever the length, at the step |
| `ty::register-overlap` | two entries of one alternate group, or both of none, sharing a byte, unless both are registers or register arrays, one `read` and the other `write`; once per pair, at the later entry in the type, naming the first shared byte and labeling the earlier |
| `ty::infinite-size` | a peripheral type that contains itself through clusters, naming every type of the cycle |
| `ty::misaligned-peripheral` | a peripheral's address that is not a multiple of its type's alignment, at the address, labeling the type |
| `ty::peripheral-out-of-range` | a peripheral whose end, `address + extent`, is above `0x1_0000_0000` |
| `ty::peripheral-overlap` | two peripherals sharing a byte, unless one is `over` the other or both are `over` the same one; once per pair, at the later peripheral, labeling the earlier |

"Later" for peripherals is as for the `memory` block: in the order of
files, numbered depth first (see "Modules and paths"), then of positions
in a file. Ranges and offsets are shown in hexadecimal.

When code is type checked:

| Code | Case |
|------|------|
| `ty::peripheral-by-value` | a peripheral type where a value would have it (see "Types"), an array of one anywhere but as a cluster's type, or a peripheral, `*u`, register array, cluster or cluster array's element read, written or passed as a whole |
| `ty::volatile-peripheral` | `volatile` on a pointer or a reference to a peripheral type |
| `ty::peripheral-index` | indexing a pointer to a peripheral type |
| `ty::cannot-index` | an index of an entry that is no array (and of any value that is no array or pointer) |
| `ty::unknown-register` | a name that is no entry of the peripheral type |
| `ty::private-register` | an entry not visible where it is named |
| `ty::write-to-read-only` | a write, a compound assignment or a field assignment to a `read` register; a field assignment or a compound assignment to a `read` field in a volatile place |
| `ty::read-of-write-only` | a read, a compound assignment or a field assignment of a `write` register, or a field read from one; a read of a `write` field, or a compound assignment to one, in a volatile place |
| `ty::register-address` | `&raw`, `&` or `&mut` of a register, of a register array or a cluster array taken whole, of an element of a register array, or of a range of one; a method taking `&self` or `&mut self` called on a register (one taking `self` reads it) |
| `ty::bit-field-address` | `&raw`, `&` or `&mut` of a bit field, a register's too |
| `ty::read-with-effects` | a field assignment or a compound assignment to a place whose reads have effects, or to one of its fields |
| `ty::compound-write-effect` | a compound assignment to a field with a write effect in a volatile place |
| `ty::index-out-of-bounds` | an index known at compile time not below the length of a register array or a cluster array |

**The code.** A register reached from a peripheral is accessed at a
constant address, the peripheral's plus the register's offset, with no
symbol, storage or indirection for the peripheral; one reached through a
pointer, at the pointer plus the offset. An element of a register array or
a cluster array is at that address plus `i * step`, `i` being checked
against the length first (see "Register arrays and clusters"). Any code that
can name a peripheral reaches it, as with a `static mut`; which contexts reach
one is checked over the whole program (see "Shared statics").

## Peripherals from SVD (ADR 0070 to 0072, 0092)

```
erebos svd <input.svd> [-o <output.ers>]
```

`erebos svd` reads an SVD file, the XML vendors publish to describe a chip,
and writes an Erebos source file: a module the program declares, as `mod
esp32c3;`, kept with the program's sources and built as any other. **The
compiler never reads SVD**: `erebos build` depends on `.ers` files alone, so
a build is still a function of its sources, and a chip's peripherals can be
read, reviewed and edited as Erebos. The generator is the module `svd` of the
compiler's crate; it is no stage of the compiler, and `erebos build` never
runs it.

**The command.**

- `-o` names the output. Left out, it is in the input's directory, named
  after the input's file name without its last extension, made a module's
  name by the steps of "How names are converted" below, with the extension
  `.ers`: `esp32-c3.svd` gives `esp32_c3.ers`, `32bit.svd` `_32bit.ers`,
  `match.svd` `match_.ers`, `a.b.svd` `a_b.ers`, and a file without
  extension `plain` gives `plain.ers`. An input whose name leaves nothing
  for an identifier (`@@.svd`) is an error asking for `-o`.
- An existing output is replaced. An output that is the input (the same
  file, whatever the spelling of the path) is an error, reported before
  anything is read. **Nothing is written when an error is reported.**
- Warnings are printed to standard error and the module is written: the
  exit status is a failure for an error only. A bad command line (an option
  `svd` does not take, such as `-O`, or no input) exits with status 2.
- **The output is a function of the input's bytes and its file name**: no
  date, no directory, `\n` line endings, and an order fixed by the SVD file.
  Generating twice gives the same bytes, and a new version of a vendor's file
  shows as a diff of the generated module. The format (below) is the
  generator's, not the language's: it may change from one version of the
  compiler to the next, and a kept module is then generated again.
- The file must be UTF-8 (`svd::xml` otherwise, without a span). Elements are
  known by their local name, namespaces ignored; a DTD is refused.

**The header.** The module starts with three comment lines: the generator and
the input's file name, `Device: NAME, version V.` (without the version when
the device has none), and that edits are lost when it is generated again.
The device's `licenseText`, when it has one, follows as a comment, each line
with its white space at the end removed (and blank lines at either end of
the text dropped). Text of the SVD file in a comment has its line breaks and
other control characters replaced by spaces, so that it never leaves the
comment.

**The format.** Four spaces of indentation per module. Items and entries are
in the syntax of "Peripherals", every optional part in the grammar's order
(`step`, read effect, `in`; for a field its mode, bits, read effect, write
effect, default). Offsets, addresses and steps are in hexadecimal, `0x` then
upper-case digits, in groups of four from the right separated by `_` when
there are more than four (`0x6000_0000`, `0x20`; zero is `0x0`). Bit
positions are decimal, and so are integer defaults below 10 (hexadecimal
from 10, as offsets are). An element's `description` is a `//` comment above
each item it makes, its white space collapsed and the text wrapped at 79
columns (a word longer than a line is alone on its line); an item with a
comment is set apart from its neighbors by a blank line.

### Where items go, and how they are named (ADR 0071)

The module holds, in the order of the SVD file, **a module per peripheral
type**, then **the peripherals**, all `pub`. A peripheral type's module holds
the type, then, in the order of its registers, the bit-field struct of each
register that has fields and the enums of its fields, then **a module per
cluster type**, which holds the cluster's type and its registers' items in
the same way. A path from one generated module to another goes through
`super`, so the file works wherever the program declares it. The file ends with
**the chip's interrupts**, an enum, when the SVD has an `interrupt` (see "The
enum of the chip's interrupts" below).

**How names are converted.** An item is named from the `name` of one SVD
element, in these steps:

1. **The index.** An item that is one element of a repeated SVD element (a
   peripheral, register, cluster or field with `dim`, written one per
   index) has `%s`, or `[%s]`, replaced by its index as `dimIndex` writes
   it: `CH%s_CONF0` with index 2 is `CH2_CONF0`. Any other item (an array, or
   a type, module or enum shared by every index) has `[%s]` and `%s`
   removed: `PRIORITY[%s]` is `PRIORITY`.
2. **The characters.** Each character that is not an ASCII letter, digit or
   `_` is replaced by `_`; each run of `_` is made one, and `_` at either end
   removed.
3. **The case**, by the kind of item. **Pascal case** splits a name at `_`
   and writes each part with its first character upper and the rest lower
   (`RND_DATA` is `RndData`); **lower case** lowers every letter.
4. **A leading digit** gets a `_` before it.
5. **Names Erebos gives a meaning**: a name that is a keyword of the lexer,
   `core`, or a built-in type (`bool`, `u8` to `u64`, `i8` to `i64`,
   `usize`, `isize`, `Option`, `Result`) gets a `_` after it: `continue`
   is `continue_`. The keywords are the lexer's table itself. Words that are
   names by position only (`read`, `write`, `at`, `step`, `in`, `over`) stay
   as they are: `GPIO`'s `IN` is the register `in`.
6. **Names that meet.** Two items of one scope with one name after
   conversion: the later one, in the order the file is written, gets `_`
   after it, as many times as it takes. The scopes are the module (the file's
   modules and peripherals together, as the language has one namespace for
   them, and a module's type, structs and enums), a peripheral type's entries,
   a struct's fields and an enum's variants. Groups (`in dlab`) are labels
   in no scope.

| Item | Case | Example |
|---|---|---|
| peripheral | as in the SVD | `UART0`, `TIMG0` |
| peripheral type | Pascal case of the peripheral it is declared for | `Uart0` |
| its module | lower case of that peripheral | `uart0` |
| register, cluster, field | lower case | `rxfifo_rst`, `ch2_conf0` |
| register array, cluster array | lower case | `priority` |
| cluster type, and its module | Pascal case, lower case | `Ch`, `ch` |
| a register's bit-field struct | Pascal case of the register | `Conf0` |
| a field's enum | the struct's name, then Pascal case of the field | `LcrWls` |
| an enum's variant | Pascal case of the enumerated value | `Eight` |
| an alternate group | lower case | `in dlab` |
| the enum of the chip's interrupts | `Interrupt` | `Interrupt` |
| a variant of that enum | Pascal case of the interrupt | `Uart0Tx` for `UART0_TX` |

A register's struct that meets the peripheral type it is declared next to is
renamed, as the struct of `RTC_CNTL`'s register `RTC_CNTL` is `RtcCntl_`. A
peripheral type is shared by the peripherals derived from the one it is
named for. One SVD element repeated by a list or an array is one register
type, and one field repeated by `dim` is one enum.

Steps 2 and 4 change what the SVD wrote, and a name meeting another is
renamed: either is the warning `svd::renamed`, pointing at the `<name>` of
the element (at the register, for an alternate group), and labeling the other
item when two meet. Step 5 is not warned. A name with nothing left after
step 2 is the error `svd::invalid-name`, but for an enumerated value, which
is then no variant.

### What each construct becomes (ADR 0072)

| SVD | Erebos |
|---|---|
| `peripheral` | `peripheral NAME: TYPE at baseAddress;`, with a type of its own in a module |
| `dim` on a peripheral | one peripheral per index, `dimIncrement` apart, all of one type |
| `derivedFrom` on a peripheral | its base's registers and what the base states, then its own; one that states no `registers` and none of `size`, `access`, `resetValue`, `resetMask` shares its base's type |
| `alternatePeripheral` | `over` that peripheral; a list is `over` its first element |
| `register` | `access NAME: TYPE at addressOffset`, the type being the unsigned integer of its `size`, or its bit-field struct when it has fields |
| `dim` on a register, `[%s]` name | a register array, `step dimIncrement` written when it is not the register's width |
| `dim` on a register, `%s` name, or a `dimIndex` other than `0` to `dim - 1` | one register per index (`dimIndex` as `2-3`, `A-C` or `A,B,C`, or `0` to `dim - 1`), at `addressOffset + i * dimIncrement` |
| `alternateGroup` | `in` that group in lower case |
| `alternateRegister`, `alternateCluster` | `in` the entry's own name: a group of its own (the one it names is not looked up); a register with both is in the `alternateGroup` |
| `readAction` on a register or a field | `read clears` (`clear`), `read sets` (`set`), `read modifies` (`modify`, `modifyExternal`) |
| `cluster` | a cluster of a peripheral type of its own, in a module, its registers' offsets counted from it; `dim` with `[%s]` is a cluster array with its `step`, with `%s` one cluster per index |
| `field` | `NAME: TYPE at BITS`, bits from `bitOffset` and `bitWidth`, `lsb` and `msb`, or `bitRange` (the first of the three the field states), `at 3` for one bit and `at 0..=7` for more |
| `dim` on a field | one field per index, `dimIncrement` bits apart, sharing one enum |
| a field's type | its enum when it has one; otherwise `bool` for one bit, and the smallest of `u8`, `u16`, `u32`, `u64` that holds the bits |
| `modifiedWriteValues` (field's, or its register's) | the field's write effect: `oneToClear` is `write 1 clears`, and so for the six |
| `resetValue` and `resetMask` | the field's default: `true`, `false`, an integer or `.Variant`; none when it has a write effect, when the mask leaves one of its bits unknown, or when its enum has no variant of that value |
| `enumeratedValues` | an enum on the field's integer type, a variant per `enumeratedValue` that has a `value`, in the file's order |
| `enumeratedValues` with `derivedFrom` | the enum written for the set it names, when the merged values equal the base's and the integer type is the same; otherwise a set of its own |
| `interrupt` of a `peripheral` | a variant of the enum of the chip's interrupts, with `name` and `value` (see below) |

`size`, `access`, `resetValue` and `resetMask` are inherited from the device,
the peripheral and the clusters to their registers, as SVD has it, a register
stating its own over theirs; a `resetMask` stated nowhere covers every bit
of the register, and the bits of either above the register's size are not
read. A register without a `resetValue` at any level has no reset value,
and its fields no default; nothing is lost, so nothing is warned. A
register's **mode** is its `access`, inherited; when no element states one, it
is taken from its fields: `read` when there is at least one field and every
one is `read-only`, `write` when every one is `write-only` or `writeOnce`,
`read write` otherwise (a field that states no access counts for neither). A field's mode is written only where it differs from the
register's (`read-only` is `read`, `write-only` is `write`; `read-write`
takes no word).

**`derivedFrom`.** A name without `.` names an element of the same kind with
the same parent (a sibling peripheral, a register or cluster of the same
peripheral or cluster, a field of the same register); a set of enumerated
values is named by its own `name`, among the sets of every field of the same
register. A name with `.` is a path from the device
(`PERIPHERAL.REGISTER.FIELD`, through clusters by their names, and
`PERIPHERAL.REGISTER.FIELD.SET` for a set). The derived element is the base's children and what the
base states itself, then the derived element's own over them; what the base
inherits from its parents is not copied, the derived element inherits from
its own parents. A child of the derived element with the `name` of one of the
base's replaces it, where the base had it; the others are added after. A name
that finds nothing is `svd::unknown-reference`, and elements deriving from
each other `svd::derived-cycle`.

**Not read.** `addressUnitBits` and `width` (every offset counts bytes),
`addressBlock`, `groupName`, `headerStructName`, `prependToName`,
`appendToName`, `dataType` and `cpu` (so `deviceNumInterrupts` and
`nvicPrioBits` too). An `alternateRegister` or `alternateCluster`
naming nothing is no error.

### The enum of the chip's interrupts (ADR 0092)

The generated file ends, after the peripherals, with the list, in the syntax of
"The chip's interrupts" of "Interrupts":

```
#[interrupts]
pub enum Interrupt: u32 {
    // UART 0, receive.
    Uart0Rx = 0,

    // UART 0, transmit.
    Uart0Tx = 1,
}
```

- **What is read.** The `interrupt` elements of every `peripheral`, in the order
  of the file, each peripheral's own: a `derivedFrom` copies none (a derived
  peripheral without its own would only repeat its base's), and a `dim` on a
  peripheral repeats nothing, its `interrupt` being one, so a `%s` or `[%s]`
  is removed from its name. `name` and `value` are required
  (`svd::missing-element`, both reported when both are missing), and a value
  SVD's syntax does not allow (decimal, `0x`, `#` for binary) is
  `svd::invalid-number`. A name with nothing left after its characters are
  replaced is `svd::invalid-name`.
- **What is written.** The enum is named `Interrupt` and is the last item, so a
  peripheral of that name makes the enum `Interrupt_`, with `svd::renamed`.
  Its variants are in the order of their values, the file's order for equal
  ones, named by the steps above, with the element's `description` as a
  comment. Values are in decimal. `#[interrupts]` is always written, whatever
  `cpu` says, so that the module means the same on every target. A file with
  no `interrupt` writes no enum, and its output is as it was.
- **The same line or the same number, twice.** Names are compared after the
  conversion, so `UART_TX` and `UART__TX` are one name.

  | Case | Written | Warning |
  |------|---------|---------|
  | one converted name and one value, under several peripherals or not | one variant, with the first's description | none: vendors repeat a shared line under each peripheral that uses it |
  | two converted names with one value | the first in the file; the others are left out, named by a `// svd:` comment above the attribute | `svd::not-declared`, at the `name` of each left out |
  | one converted name with two values | both, the later one with `_` after it | `svd::renamed` |

- A value too large for `u32`, or at the target's limit, is not the
  generator's: it is written as it is and reported when the module is compiled
  (`ty::literal-out-of-range` for the first, `ty::interrupt-number` on thumbv7m
  for 496 and above).


### What has no declaration

What Erebos cannot declare is **declared as close as the language allows,
with a comment `// svd: ...` above the item saying what was left out, and
the warning `svd::not-declared` at the SVD element**. The whole file is
generated, and what it lost is shown both in the code and when it is
generated. A note that wraps repeats `// svd: ` on each line, so that a
search finds them all. They follow the item's description. Each case:

- **A register whose `size` is not 8, 16 or 32** is left out: no entry, no
  struct, only a block of comments with its description and why. (An array
  or a list of it too.)
- **`writeOnce` and `read-writeOnce`**, on a register or a field, are `write`
  and `read write`: that it can be written once is not declared.
- **A reset value that is not 0 on a register without fields**, and a
  **`modifiedWriteValues` other than `modify` on a register without
  fields**: there is no field to carry them. A register with fields has them
  carried by the fields.
- **`writeConstraint` and `protection`**, on a register, and `writeConstraint`
  on a field, at their own elements.
- **`modifiedWriteValues` `clear` and `set`** on a field, also when it is the
  register's that gives them: the field has no write effect (the language
  has none without a neutral value). A field assignment to another field of
  the register triggers it. An explicit `modify` is SVD's default, read as an
  absent one: no comment, no warning.
- **A reset value that is no variant of the field's enum**: the field has no
  default.
- **Two interrupts with one value** and different names: the first in the file
  is the variant, and the others are left out of the enum of the chip's
  interrupts, with a comment above `#[interrupts]` (see above).
- **An enumerated value with don't-care bits** (`#1x0`), **one whose value
  another variant has**, and **one whose name has nothing left after step 2**
  are left out of the enum, the comment standing where the variant would be.
  An enum left with no variant is not written, and the field is an integer.
  An `enumeratedValue` without a `name`, or only with `isDefault`, is no
  variant, and nothing is warned.
- **Two sets of enumerated values on one field**, or two of any `usage`: a
  field has one type, so it is an integer (`bool` for one bit), with the
  comment and the warning at the field, labeling each set.

**Values that are no SVD value.** An `access`, `readAction`,
`modifiedWriteValues` or `usage` whose value SVD does not define (the
GD32VF103's `access` `write`, the CH32V003's `read/clear`) is read as
absent, with the warning `svd::invalid-value` at it and a comment at the
item: the rules above apply as if the element were not there. So a field
with `access` `write` takes its register's mode, and a register with one,
when no parent states an access, the mode its fields imply. The generator
does not guess what the vendor meant. An `isDefault` that is not `true`,
`false`, `1` or `0` is warned too and read as `false`, without a comment.

**Peripherals that share bytes.** The generator computes the extent of each
peripheral type as the compiler does, and examines the peripherals in the
order of the file. Let `S` be the earlier peripherals a peripheral `P` shares
a byte with. When `S` is empty, `P` has no `over`. Otherwise, the
candidates are the peripherals of the file other than `P` such that every
peripheral of `S` is the candidate or is written `over` it; when there is
one, `P` is written `over` **the first candidate in the order of the file**,
with the comment `// svd: the SVD does not say that it is over ...: found from
the bytes it shares with ...`, and no warning. A candidate need not share a
byte with `P`. When no candidate exists, as a peripheral covering two that do
not overlap each other, **`P` is written without `over`**, the warning
`svd::overlap` names the peripherals of `S`, and the generated module does
not compile: the compiler reports `ty::peripheral-overlap` there, as it
would for the same peripherals written by hand. An `over` the SVD states
(`alternatePeripheral`) is written as it is, and looks for no bytes. In the
ESP32-C3's file `APB_CTRL` comes first, so `RNG` is `over APB_CTRL`.

**What the generator does not check.** It does not repeat the compiler's
checks, but for the extents `over` needs: a field past its register's bits,
two fields sharing a bit, a misaligned offset, a step smaller than its
register, two registers at one offset or an address at or past 2³² generate
without an error, and are reported when the generated module is compiled,
at the generated code.

**Limits.** A hostile file must not overflow the stack or fill the memory, so
the reader limits: elements stand at most 32 levels deep (the peripheral
being 1; real files reach 6); at most 32 elements wait on a `derivedFrom` at
once; `derivedFrom` copies at most 262 144 elements in all; and a list (the
elements of a `dim` that is not an array, and a `dimIndex`) has at most
65 536 indices. The first three are `svd::too-large`, the last
`svd::invalid-dim`. A file of `n` equal names gets an output of `n²` bytes,
as step 6 of the names asks for ("as many times as it takes"), which no limit
here bounds. A peripheral that shares bytes with many earlier ones (a list of
`n` at one address) names the first 8 in its `// svd:` comment and in the
labels of `svd::overlap`, and then "and N more", so that its output stays
linear in `n`; finding them still compares every pair, in time quadratic in
the number of peripherals (at most 65 536 for a list).

### An example

`tests/e2e/svd_virt/virt.svd` describes the devices of QEMU `virt` the e2e
program of that directory uses, and `virt.ers` is what `erebos svd` writes
from it, kept so that its changes are reviewed (a test requires that the two
agree). The 16550's line control register, in the SVD:

```
<register>
  <name>LCR</name>
  <description>Line control: the format of a word and the divisor latch.</description>
  <addressOffset>0x3</addressOffset>
  <resetValue>0x0</resetValue>
  <fields>
    <field>
      <name>WLS</name>
      <description>Word length.</description>
      <bitRange>[1:0]</bitRange>
      <enumeratedValues>
        <enumeratedValue><name>FIVE</name><description>5 bits.</description><value>0</value></enumeratedValue>
        <!-- SIX, SEVEN -->
        <enumeratedValue><name>EIGHT</name><description>8 bits.</description><value>3</value></enumeratedValue>
      </enumeratedValues>
    </field>
    <field>
      <name>DLAB</name>
      <description>Divisor latch access: DLL and DLM replace RBR, THR and IER.</description>
      <bitOffset>7</bitOffset>
      <bitWidth>1</bitWidth>
    </field>
  </fields>
</register>
```

and the module, where the device's `size` 32 and `access` `read-write` and
the peripheral's `size` 8 are inherited (the register's mode, `read write`,
is the device's):

```
pub mod uart0 {
    // The 16550 UART: the console of the machine.
    pub peripheral Uart0 {
        // Line control: the format of a word and the divisor latch.
        pub read write lcr: Lcr at 0x3,
        // ...
    }

    pub struct Lcr: u8 {
        // Word length.
        pub wls: LcrWls at 0..=1 = .Five,

        // Divisor latch access: DLL and DLM replace RBR, THR and IER.
        pub dlab: bool at 7 = false,
    }

    pub enum LcrWls: u8 {
        // 5 bits.
        Five = 0,

        // 8 bits.
        Eight = 3,
    }
}
```

(The file has the four variants and two more fields.) The PLIC's `PRIORITY[%s]`
is a register array, `CTX[%s]` a cluster array with its own module, and
`PLIC_M0`, which the SVD does not say is over `PLIC`, is found from the bytes
it shares:

```
pub mod plic {
    pub peripheral Plic {
        // The priority of each source; QEMU keeps 3 bits.
        pub read write priority: [u32; 96] at 0x0,
        // ...
        // One context of hart 0: machine mode, then supervisor mode.
        pub ctx: [ctx::Ctx; 2] at 0x20_0000 step 0x1000,
    }

    pub mod ctx {
        // One context of hart 0: machine mode, then supervisor mode.
        pub peripheral Ctx {
            // The lowest priority the context takes.
            pub read write threshold: u32 at 0x0,
            // ...
        }
    }
}

// The machine mode context of the PLIC alone: a second view of bytes PLIC
// covers.
// svd: the SVD does not say that it is over `PLIC`: found from the bytes it
// svd: shares with `PLIC`.
pub peripheral PLIC_M0: plic_m0::PlicM0 at 0xC20_0000 over PLIC;
```

The program declares the module with `mod virt;`, brings in `virt::uart0::Lcr`
and writes `UART0.lcr = Lcr { wls: .Eight, .. };`, the `..` taking the defaults
the reset value gave.

## `core` (ADR 0020, 0052)

`core` is a module tree written in Erebos and shipped inside the
compiler: its root is `rt/core.ers`, whose `mod builtins;` is
`rt/builtins.ers`, found as any file module is. Its files are embedded in
the compiler binary, and compiled and checked with every program.

- A path in any module of the program may start with `core`:
  `core::PanicInfo`, `use core::PanicReason;`. `core` is a reserved name:
  no item, module or `use` of the program may take it
  (`resolve::reserved-name`). Inside `core`, `crate` is the root of `core`,
  and nothing names the program.
- `core` holds:
  - `PanicInfo` and `PanicReason`, `pub` in its root (see "Panic
    information");
  - `Option` and `Result`, `pub fn`s in its root that make the enums of
    those names (ADR 0139, see "`Option` and `Result`"). They are the only
    items with these names: every module sees them as the built-in names
    `Option` and `Result`, and they may also be named by
    a path, `core::Option(u8)`, or a `use` with another name, `use core::Result
    as R;`, which means the same function. `use core::Option;`, with the name
    it has, is `resolve::duplicate-type`. No diagnostic is ever found in their
    bodies, and none labels `rt/core.ers`: the compiler makes their types
    itself, from their definitions, and finds the variants `?` uses in them;
  - the **runtime support functions**, in its private module
    `core::builtins`: `memcpy`, `memmove` and `memset`, which LLVM calls
    for large copies and fills, `pub` and offered from the root with
    `pub use`, so that a program calls `core::memcpy`; the twelve
    functions of the ARM EABI, which LLVM calls instead of those three on
    `thumbv7m-none-eabi` (ADR 0074); and the 64-bit division functions,
    `__udivdi3`, `__umoddi3`, `__divdi3` and `__moddi3`, private, since
    programs write `/` and `%`.
  - `memcpy`, `memmove`, `memset` and the twelve EABI functions are
    **`unsafe fn`** (ADR 0119, see "`unsafe`"): each writes through pointers
    it cannot check, so a call from Erebos needs an `unsafe` block, and C and
    the code LLVM generates call them as before. They are the only functions
    of `core` that take a raw pointer; every other function of `core` has a
    safe signature, with its `asm` and its accesses inside `unsafe` blocks.
  - The EABI functions are `__aeabi_memcpy`, `__aeabi_memmove`,
    `__aeabi_memset` and `__aeabi_memclr`, each also with the suffixes `4`
    and `8`, which promise a destination (and a source) aligned to 4 or
    8 bytes. Each calls `memcpy`, `memmove` or `memset` and ignores the
    promise, and none returns a value. `__aeabi_memcpy` and
    `__aeabi_memmove` take `(dest: *mut u8, src: *const u8, n: usize)`,
    `__aeabi_memclr` takes `(dest: *mut u8, n: usize)`, and `__aeabi_memset`
    takes `(dest: *mut u8, n: usize, c: i32)`: its length comes before the
    value, not after as in `memset`, and only the low byte of `c` is
    stored. They are private, and exist on
    every target: on riscv32 nothing calls them, and they cost a few
    hundred bytes, as the other support functions do where they are unused.
  - The division functions are called by LLVM on riscv32, where it does not
    expand a division by a constant, and by C code linked into a riscv32
    program; on thumbv7m code generation calls them itself (see
    "Targets"). They never divide 64-bit values themselves: all four go
    through `__erebos_udivmod64` to the restoring loop,
    `__erebos_udivmoddi4`.
  - The functions `__erebos_udivmoddi4(n: u64, d: u64, rem: &mut u64) ->
    u64` and `__erebos_divmoddi4(n: i64, d: i64, rem: &mut i64) -> i64`
    return the quotient and store the remainder. They are `pub` inside the
    private `builtins`, so that `core::arch` names them in `sym` operands and
    programs cannot, and they are not `#[export]` (their symbols are
    `core.builtins.__erebos_udivmoddi4` and
    `core.builtins.__erebos_divmoddi4`). They are what `__aeabi_uldivmod` and
    `__aeabi_ldivmod` call (see below).

  Each support function is `#[export]`, so that its symbol is the name
  LLVM calls (see "Symbols"); their private helpers are not
  (`core.builtins.__erebos_udivmod64`). The compiler marks every function
  of `core` `no-builtins`, so that LLVM does not turn their loops back into
  calls to them.
- **`core::arch`** (ADR 0080, 0081, 0084 to 0086, 0091) is the part of `core` that needs an
  instruction of the target, written with `asm` (see "Inline assembly"). It
  is a public module whose file is chosen by the build's target, not by the
  rule of ADR 0049:

  | Target | File of `core::arch` |
  |--------|----------------------|
  | `riscv32imac-unknown-none-elf` | `rt/arch/riscv32.ers` |
  | `thumbv7m-none-eabi` | `rt/arch/armv7m.ers` |

  Both files are embedded in the compiler, a build reads only its own
  target's, and diagnostics name it by that path. The files have no modules
  of their own, and `core::arch` follows every other rule of `core`: private
  items are private. A **portable item** is declared in every file with the
  same kind, name, signature and meaning, so a program that uses only portable
  items builds for every target; every other item is **specific** to its
  target, and a program that names one builds only for it: on another target
  the path names nothing, and the error is the one of any missing item
  (`resolve::unknown-function` for a call), not a message that it exists
  elsewhere. A test
  builds a program that calls every portable item on every target, at both
  optimization levels.

  The portable items are:

  - `pub fn compiler_fence()`: emits no instruction. No access to memory that
    other code can see (statics, memory reached through pointers), ordinary
    or volatile, moves across it in the generated code. It orders nothing in
    the hardware, which is enough for code and a handler on one core.
  - `pub fn fence()`: a compiler fence and a hardware fence. Every access to
    memory or to a device before it, ordinary or volatile, is observed by
    every other observer (a device, a DMA engine, another bus master) before
    any access after it. It is `fence iorw, iorw` on riscv32 and `dmb sy` on
    thumbv7m. It orders; it does not wait for a write to reach a device, nor
    make a cache coherent (neither target of the tests has a data cache).
  - `pub unsafe fn enable_interrupts()`: lets maskable handlers run (`csrsi
    mstatus, 8` on riscv32, `cpsie i` on thumbv7m). A compiler fence. Each
    source of interrupts has its own enable, which is the program's (ADR
    0086). An `unsafe fn` (ADR 0119): the call needs an `unsafe` block, and
    its contract is that the caller is not inside a `critical` block or an
    `interrupt fn`, directly or through callers (see "Enabling, waiting and
    testing").
  - `pub fn wait_for_interrupt()`: runs `wfi`, a compiler fence too. It may
    return for no reason, so it belongs in a loop.
  - `pub fn interrupts_enabled() -> bool`: the mask state and nothing else:
    `mstatus.MIE` on riscv32; on thumbv7m, that `PRIMASK` and `IPSR` are 0, so
    that a handler finds it false on both targets. It says nothing of whether
    a source is enabled.

  `_start` masks interrupts as its first instruction (`csrci mstatus, 8`,
  `cpsid i`), so the entry function starts with `interrupts_enabled()` false
  (ADR 0086).

  Each is an `asm` in an `unsafe` block, with `options(nostack,
  preserves_flags)` and no option about memory; the function is safe to call
  (`enable_interrupts` excepted), and calling any of them at compile time is
  `eval::asm`. Finer
  fences (`fence w,o`, `dmb st`, `dsb`, `isb`) are not portable: a program
  that needs one writes its `asm`, and `core::arch` may gain target-specific
  ones with the step that needs them. See "Volatile accesses" for the hand-off
  of memory to a device.

  Specific to thumbv7m, private and `#[export]`: the naked functions
  `__aeabi_uldivmod` and `__aeabi_ldivmod` (see "Targets"). Each file begins
  with the comment lines `// portable: <declaration>` that list its portable
  items.

  Specific to each target, and not portable:

  - `pub enum Vector: u32`, the vectors that an `interrupt fn` serves, with
    different variants in each file (ADR 0084, see "Interrupts"). It is not in
    the list of portable items, and the compiler knows it by the path
    `core::arch::Vector`, with the list it keeps in `src/target.rs`, which a
    test compares with each file.
  - on thumbv7m, the five public functions for the NVIC, `nvic_enable`,
    `nvic_disable`, `nvic_pend`, `nvic_unpend` (each takes `irq: u32`) and
    `nvic_is_pending(irq: u32) -> bool`, with a private function that computes
    a register's word for a line and four private constants for the registers'
    addresses (ADR 0091, see "Interrupts"). They are not in the files' list of
    portable items, and on riscv32 the paths name nothing.
  - the private `__critical_enter() -> u32` and `__critical_exit(was: u32)`
    that a `critical` block calls (ADR 0086), which the compiler names by
    path.
  - on riscv32, the private naked `#[align(4)]` function `__erebos_trap`, the
    trap entry that `_start` writes to `mtvec` (ADR 0085, see "Interrupts").

  Every file also defines the reset entry, the private `#[export]` `#[naked]`
  function `_start` (ADR 0083, see "Startup and memory"). It is in no list of
  portable items: it exists on every target, but no program can name it, and
  only the compiler does, by the path `core::arch::_start`, to put it in the
  section `.text.start`. A file of `core::arch` without it is a bug of the
  compiler, not a diagnostic.
- `assert`, `len`, `slice`, `end`, `compile_error`, the queries on types and
  those on fields and functions are not in `core`: they stay built-in names,
  seen from every module. So are `Option` and `Result` by their plain names,
  though the two functions that make their types are in `core`.
- A program item whose symbol is one of `core`'s, such as a root `fn
  memcpy` or an `#[export] fn memset` in any module, is
  `resolve::duplicate-symbol`, whose help names the function of `core` to
  call; an item named with `__` is `resolve::reserved-name`.
- `core` has no entry or panic function. Every program includes all of
  it, the functions the program does not call too, and the `core::arch` file
  of its target.
- The `--emit` dumps leave `core` out (see "Building"). An error reported
  in a file of `core` is a compiler bug, except `eval::asm` for a compile-time
  call of a function of `core::arch`, whose first label is the `asm` inside
  the target's file.

## Panic information (ADR 0053, 0116)

```
use core::{PanicInfo, PanicReason};

panic fn on_panic(info: &PanicInfo) -> ! {
    let reason: &[u8] = match info.reason {
        PanicReason::DivisionByZero => &b"division by zero",
        PanicReason::IndexOutOfBounds => &b"index out of bounds",
        PanicReason::AssertionFailed => &b"assertion failed",
        PanicReason::NoVariant => &b"enum value is no variant",
        PanicReason::FieldOutOfRange => &b"value does not fit its field",
        PanicReason::UnhandledVector => &b"vector not handled",
        PanicReason::LoopVariant => &b"loop variant did not decrease",
    };
    print(reason);
    print(&b" at ");
    print(&*info.file);
    print(&b":");
    print_u32(info.line);
    loop {}
}
```

**The panic function's parameter.**

- The panic function takes no parameter, or one of exactly the type
  `&core::PanicInfo`, however the path to it is written. Any other parameter
  list is `ty::panic-param`: two parameters, a `&mut` or `&volatile`
  reference, a `*const core::PanicInfo` (no longer accepted), `PanicInfo` by
  value, or a reference to another struct, even one named `PanicInfo`. The
  parameter is a reference like any other, so it may not be `mut`
  (`ty::reference-position`), and its fields are reached as through any
  reference, `info.line`. It is passed as a pointer, as references are, so
  the ABI is the one of a `*const`.
- **Without the parameter, no panic information is built or emitted**: a
  program pays nothing for what its handler ignores. The message of an
  `assert` is still evaluated when the assertion fails, and dropped.
- The compiler's checks call the panic function directly. It may still be
  called explicitly, with the arguments its signature asks for: a caller
  of a handler with the parameter builds the `PanicInfo` itself. Code that
  panics on purpose writes `assert(false, msg)`, and the compiler fills in
  the information.

**`core::PanicInfo` and `core::PanicReason`.**

```
pub struct PanicInfo {
    pub file: *const [u8],
    pub line: u32,
    pub column: u32,
    pub reason: PanicReason,
    pub message: *const [u8],
}

pub enum PanicReason: u8 {
    DivisionByZero = 0,
    IndexOutOfBounds = 1,
    AssertionFailed = 2,
    NoVariant = 3,
    FieldOutOfRange = 4,
    UnhandledVector = 5,
    LoopVariant = 6,
}
```

`PanicInfo` takes 28 bytes, aligned to 4: `file` at offset 0, `line` at
8, `column` at 12, `reason` at 16 and `message` at 20. A `comptime` block
in `core` asserts this layout, and `tests/layout` checks it against
clang's.

- **`file`** is the name of the source file holding the check, as
  diagnostics name it (see "Modules and paths"): relative to the root
  file's directory, with `/` between directories (`main.ers`,
  `uart/regs.ers`), and `rt/core.ers` or `rt/builtins.ers` in `core`. It
  depends neither on the directory the compiler runs in nor on how the
  command line wrote the root file's path, so builds stay reproducible. For
  `UnhandledVector` it names no file: it is an empty slice.
- **`line`** and **`column`** locate the first byte of the token that
  performs the check, both counted from 1, the column in bytes (the
  character, in ASCII sources), so that nested checks, as in `a[i][j]` or
  `a / b / c`, each have their own. Parentheses change nothing: `(a / b)`
  is located at its `/`. For `UnhandledVector` they are 0: a trap locates
  nothing in the source, and it is the one case that is not counted from 1.

  | Reason | Checked by | Located at |
  |--------|------------|------------|
  | `DivisionByZero` | `a / b`, `a % b`, `a /= b`, `a %= b` (ADR 0007) | the operator |
  | `IndexOutOfBounds` | `a[i]`, `(*s)[i]` (ADR 0021, 0031), `P.a[i]` and `P.c[i]` with `a` a register array and `c` a cluster array (ADR 0064) | the `[` |
  | `AssertionFailed` | `assert(c)`, `assert(c, msg)` (ADR 0029, 0031) | `assert` |
  | `NoVariant` | a `match` without a catch-all arm (ADR 0036, 0042) | `match` |
  | `NoVariant` | `e?` (ADR 0046) | the `?` |
  | `FieldOutOfRange` | a value written to a bit field that does not fit its bits, by a literal, an assignment or a compound assignment (ADR 0059) | the field's name |
  | `UnhandledVector` | a trap whose vector has no handler, through a default handler (ADR 0085, see "Interrupts") | nowhere: empty file, line and column 0 |
  | `LoopVariant` | the variant of a `while` or a `loop` that is not below that of the iteration before (ADR 0154, see "Loop variants"); not where the compiler proves the variant decreases and removes the check (ADR 0155) | the word `decreases` |

- **`reason`** is the cause of the check.
- **`message`** is the message of `assert(c, msg)`, computed only when the
  assertion fails (see "Messages in `assert`"); for every other check, and
  for an `assert` without one, it is an empty slice, whose address is
  unspecified. For `UnhandledVector` it is the name of the vector as bytes
  (`b"HardFault"`, `b"MachineTimer"`), or `b"unknown"` for a cause of
  riscv32 that `Vector` has no variant for.
- The two fields `file` and `message` are `*const [u8]`, as a reference is
  never a field (ADR 0094, 0116); a handler passes one where a `&[u8]` is
  wanted as `&*info.file` or `&*info.message`. Where a field is an empty
  slice, the reference made from it reads zero bytes, so its address is never
  used.

**Where the information lives.**

- For every check but an `assert` with a message, every field is known at
  compile time, and the `PanicInfo` is **read-only data** the compiler
  emits, one per check (LLVM may merge identical ones); the call passes
  its address. A default handler (see "Interrupts") passes one of its own for
  each vector it serves, built the same way. The file names are byte strings, one per file: the name of
  every file of the program and of `core` is emitted, and `-O` removes
  those no check uses.
- An `assert` with a message builds its `PanicInfo` in the frame of the
  failing function, on the failing path only, once the message is
  computed, and passes its address. The panic function never returns, so
  the pointer stays valid while it runs.
- The handler must not write through `info`, which is a `&` reference
  (`ty::write-through-const`): it points at read-only memory or into another
  function's frame. Both are valid while the handler runs, since the panic
  function never returns, so a reference to them is sound.
- The call a check makes is not followed by the analyses (ADR 0111, 0116): the
  reference it passes is to the check's own `PanicInfo`, never to a static or
  a peripheral, so the handler holds no borrow of anything the caller lent. A
  call written by name, as `on_panic(&INFO)` with `INFO` a static, is followed
  as any call.
- Each check costs about 28 bytes of read-only data when the handler
  takes the parameter, and nothing when it does not.

**A second panic stops (ADR 0121).** The compiler starts the panic function
with a **guard**: it reads a flag, `__erebos_panicking`, a byte in `.bss` that
it defines, and when the flag is set it spins in a loop of one branch, with
interrupts as they are; otherwise it sets the flag and the body runs as
written. Both accesses are volatile. So the panic function runs its body at
most once, whichever way it was entered (a check, a default handler or an
explicit call): a check that fails inside the body, or in what it calls, a
fault in the body (see "Vectors without a handler"), or an explicit call from
the body, does not run it again; it spins. The body cannot report the second
panic, since it never learns of it. A handler that interrupts the spin still
runs. On riscv32 a trap clears `MIE`, so a second panic reached through a
fault spins with interrupts masked, which nothing but a reset ends; one
reached through a check in code that runs with interrupts enabled does not. The
compiler marks the panic function `noinline`, so that one copy of it exists,
with one guard and one frame. `--emit=llvm-ir` shows the flag and the guard,
and `--emit=mir` neither. The stack bound counts a second entry as the panic
function's own frame and nothing more (see "The stack bound"). There is no
hook for what a second panic does other than spin (a reset, a breakpoint).

**At compile time** nothing changes: a failed check fails the evaluation
with `eval::panic` and its cause, or `eval::assertion-failed` for an
`assert` (see "Compile-time execution"); the panic function's body never
runs there, and no `PanicInfo` is read.

A new kind of check adds a variant to `PanicReason`, as the loop variant did
(ADR 0154); a handler that matches the reason without a catch-all arm, as
above, then fails to compile until it handles it.

## Building

```
erebos build program.ers [-o program.elf] [-O] [--link file.o]... [--target <name>]
                         [--emit=<stage>]
```

`program.ers` is the root file: the files of its modules are read from its
directory, and every file is named relative to it (see "Modules and
paths"). `-O` enables LLVM optimizations. `--link` adds an object file
defining `extern fn`s and `extern static`s; it may be repeated. `--target`
names the machine to build for, `riscv32imac-unknown-none-elf` (the default)
or `thumbv7m-none-eabi` (see "Targets"); it may be given once, and it needs
a name. `--emit` prints a compiler stage instead: `tokens`, `ast`, `hir`,
`typeck`, `mir`, `variants`, `linker-script`, `llvm-ir` or `stack`, those of the
chosen target.

- Building an executable and `linker-script` need the program's `memory`
  block (`link::no-memory-map`, see "Memory maps"); the other stages do
  not. `linker-script` prints the script `ld.lld` is given.
- `stack` prints the report of the stack bound (see "The stack bound"): it
  compiles the program to an object in memory, writes no file, and fails with
  the bound's diagnostics instead of printing when the bound finds an error. It
  follows the level, `-O` or not, as `llvm-ir` does, and needs no `memory`
  block.
- `variants` prints the report of the loop variants that the compiler proves
  (ADR 0156, see "Proved loop variants"): a line for each, with the verdict. It
  runs after the analyses of the whole program, as `mir` does, and needs no
  `memory` block. `mir` and the stages after it show the program without the
  checks that were proved.
- `tokens` and `ast` show the root file alone, before any module file is
  read; the later stages show the whole program.
- The dumps leave `core` out: `mir` and `llvm-ir` show a function of `core`
  the program calls as a declaration (`extern fn memcpy(...)`,
  `declare ptr @memcpy`), and the others not at all. `stack` is the exception:
  its report lists `core`'s functions, since the paths go through them.
- `typeck` and `mir` show a handler as `interrupt fn name() -> () at
  SysTick`, and `mir` shows `critical_enter _n` and `critical_exit _n` for a
  `critical` block, and `#[align(N)]` and `#[stack(N)]` on the lines before a
  function that has them. `llvm-ir` shows the vector table, as `module asm`, and the default
  handlers with their information only for a program that declares a handler
  (ADR 0085); every executable has them.
- `hir` and `typeck` show the items outside the root module by their
  paths, and `mir` and `llvm-ir` show functions and statics by their
  symbols (see "Symbols"); the `hir` dump starts with the module tree. A
  function of a type is shown by its type's path and its name
  (`ring::Ring::push`), and `typeck` shows a method call as `method
  ring::Ring::push (&mut self)` and marks the base of a field, an index or a
  method call that is a reference with `, dereferenced`.
- `typeck` and `mir` start with the `memory` block, as written but with
  its values computed and its placements in the order `code`, `data`,
  `stack`, then every struct's layout, every bit-field struct (see below)
  and every enum with its integer type and the values of its variants, an
  enum with payloads also with the offset of each payload value, its size
  and its alignment, then each `Option(T)` and `Result(T, E)` used, sorted
  by name, and list the bodies run at compile time as `comptime fn`, named
  by path, a variant's value as `comptime fn Mode::Run`, the values of the
  `memory` block as `comptime fn origin`, `size` and `stack_size`, a
  register's offset as `comptime fn offset`, a peripheral's address as
  `comptime fn address`, a bit position of a bit field as `comptime fn
  bits` and a bit field's default as `comptime fn default`.
- Both list each peripheral type, by path, with its entries' types and
  offsets, its extent and its alignment, and each peripheral with its type
  and address (see "Peripherals"). `typeck` lists them between the
  `memory` block and the structs, with each entry's visibility and mode
  and the range each peripheral covers; `mir` lists them after the enums
  and before the statics, numbering the entries as the projections that
  reach them name them (`(*_1).1`). Each entry also shows its alternate
  group; `typeck` shows a register's read effect too, in the order of the
  syntax (`read wide: u32 at 0x4 read clears in ctrl`), while `mir` shows
  only the group, after the offset (`3 dll: u8 at 0x0 in dlab`). An entry
  that is an array shows its type with its length and its step: `typeck`
  after the offset, with the step in force (the width by default), as in
  `pub read write priority: [u32; 96] at 0x0 step 0x4`, and `mir` before
  it, as in `0 priority: [u32; 96] step 0x4 at 0x0`; a cluster shows no
  mode (`pub ctx: [PlicContext; 2] at 0x200000 step 0x1000`). A type
  whose extent passes 2³² shows `extent past 2³²` in `typeck`. A
  peripheral `over` another shows it in `typeck` after the address (`peripheral
  RNG: Rng at 0x60026000 over APB_CTRL covers [...)`), and not in `mir`.
- Both list each bit-field struct, after the structs and before the enums:
  `typeck` as `struct Lcr: u8 { dlab: bool at 7 = false, ... }`, with each
  field's mode (`read busy: bool at 0`), type, bits, effects and default
  (the variant's path for an enum); `mir` with each field's mode and type,
  an enum's shown as its integer, and its bits, as `struct Lcr: u8 { dlab:
  bool at 7 }`, without defaults or effects. A bit field access is labeled
  `bit field NAME` in `typeck`, and a literal `struct Lcr` or `struct Lcr
  ..` when it ends with `..`.

```
erebos svd <input.svd> [-o <output.ers>]
```

writes the Erebos module of an SVD file, and no executable (see "Peripherals
from SVD"). It exits with status 1 for an error of the generator and 2 for a
bad command line, as `build` does.

See `CONTRIBUTING.md` for setup and running on QEMU.

## Diagnostics

Every error has a stable code, shown with the message.

| Code | Meaning |
|------|---------|
| `lexer::unexpected-character` | a character that starts no token |
| `lexer::unterminated-comment` | `/*` without its `*/` |
| `lexer::empty-int` | base prefix without digits (`0x`) |
| `lexer::invalid-digit` | digit not valid in the literal's base |
| `lexer::leading-zero` | decimal literal starting with `0` (use `0o`) |
| `lexer::int-too-large` | literal does not fit in 64 bits |
| `lexer::invalid-byte` | malformed byte literal, or a character or escape not allowed in a byte literal, byte string or string literal |
| `lexer::unterminated-byte` | byte literal without closing `'` |
| `lexer::unterminated-byte-string` | `b"` or `"` without its closing `"` on the same line |
| `parser::unexpected-token` | a token where it cannot appear, such as `_` as a name or a value, `pub` before a variant, or a `use` of a path made only of `crate`, `super` or `core`; in a bit-field struct, a field without `at`, half-open bits (`at 0..1`), a second effect of a kind, an effect word that is none, `write 2 clears`; in an ordinary struct, `at` or `=` after a field's type; a `..` that is not last in a literal; `..=` or `..` alone in an index; in a peripheral type, an entry that starts with neither an access mode nor a name followed by `:`, a `step` without its value or after the read effect or the group, a read effect on a cluster, `over` without a path or after the `;`; `read write` on a bit field, or a mode after its name; in `asm`, a missing template, a word that is no operand or option, a missing `,` or `)`, an empty `options()`, an operand out of its group or after `options(...)`, a name on an operand with an explicit register or on `clobber_abi`; an `interrupt fn` without `at`, `at` on any other function, `extern interrupt fn`, a shorthand or an integer after `at`; a statement that starts with a `critical` block and goes on with an operator; an attribute before an expression that is not a made type, a field or a variant after a function inside a made type (ADR 0129, 0130); `::` after a method call, a parenthesized expression, an index, `.V(..)`, a literal or a block, `Option(u32)::None::x`, a call followed by `::` in a pattern, and a name without arguments after a call in a type, `Pair(u8, u16)::First` (ADR 0140); `comptime` where an item starts before anything but `fn` or `{`, or in an `impl` or a made type before anything but `fn` or `{`, and `unsafe comptime fn` (ADR 0147); `where` with no requirement before the `{` or the `;` (ADR 0149) |
| `parser::unclosed-block` | `{` without its `}` |
| `parser::let-without-type` | `let` without `: Type`, also in a pattern |
| `parser::chained-comparison` | `a < b < c` |
| `parser::local-const` | `const` inside a function body |
| `parser::local-static` | `static` or `extern static` inside a function body |
| `parser::local-mod` | `mod` inside a function body |
| `parser::local-use` | `use` inside a function body |
| `parser::local-impl` | `impl` inside a function body |
| `parser::local-memory` | a `memory` block inside a function body: `memory {` followed by `region` and a name, or by `code`, `data` or `stack` and `in` |
| `parser::local-peripheral` | a peripheral type or a peripheral inside a function body: `peripheral` followed by a name |
| `parser::misplaced-pub` | `pub` on a `comptime` block, a `memory` block, an `impl` block or the entry function |
| `parser::misplaced-unsafe` | `unsafe` before anything but `fn` with a body (`extern fn`, the entry, panic or interrupt function, an `impl` block, any other item), or in an expression and not followed by `{` (ADR 0119); `unsafe comptime fn` is `parser::unexpected-token` instead (ADR 0147) |
| `parser::impl-item` | an item other than a function with a body inside an `impl` or inside a made type (ADR 0130): a constant, a struct, an `extern fn`, the entry or panic function, an interrupt handler, a static, a module, a `use`, a `comptime` block, a `memory` block, a peripheral item or another `impl` |
| `parser::misplaced-self` | a receiver (`self`, `mut self`, `&self`, `&mut self`) that is not the first parameter of a function in an `impl`, or is in a function that is not in one |
| `parser::enum-without-type` | an enum without `: Type` |
| `parser::variant-without-value` | a variant without `= value` |
| `parser::empty-payload` | a variant written `V()`, a payload without types |
| `parser::string-outside-asm` | a string literal anywhere but where `asm` takes one (a template, the name of a register or of an ABI); use `b"..."` for bytes |
| `resolve::module-file` | the file of `mod name;` does not exist, cannot be read, has a name that differs in case, or is the root file |
| `resolve::unknown-name` | a name, or a path's last segment, that names no value where one is expected, also in a pattern; an enum's or struct's name alone; a name only a module around the current one has; the path of a `sym` operand that names nothing; in the members of a made type, a variable of the function (ADR 0129) |
| `resolve::unknown-type` | a type, or the struct of a literal, whose name or last path segment names nothing or an item of another kind; a variable in the arguments of `Option` or `Result`, as in `Option(x)` in a type position or before `::` in an expression (they are read as types); `Self::V(..)` in a type position naming a variant of a made enum (ADR 0140) |
| `resolve::unknown-path` | a path segment followed by `::` that names nothing; a `use` whose last segment names nothing, or that names a built-in name |
| `resolve::misused-module` | a module where a type, a value, a function, a struct or, in a pattern, a constant or a variant is expected |
| `resolve::super-at-root` | `super` in the root module, or `super::super` one level below it |
| `resolve::type-argument-count` | `Option` or `Result` with the wrong number of type arguments, as `Option`, `Option()` or `Result(u32)`, written with any spelling (`core::Result(u8)`, a name that a `use` gives, ADR 0139), or parentheses after a type that takes none, as `u32(u8)` |
| `resolve::unknown-function` | call to a function that does not exist, or to an item that is not a function; `T::f` where the struct, bit-field struct or peripheral type `T`, or the enum `T` (which has no variant `f` either), has no function `f` |
| `resolve::impl-type` | `impl` of a name that is not a struct, bit-field struct, enum or peripheral type declared in the module of the `impl`: a built-in type, `Option`, a type brought in with `use`, a constant, a static, a peripheral, a function or a module; a name that names nothing is `resolve::unknown-type` |
| `resolve::unknown-self` | `Self` outside an `impl`, or `self` in a function of a type without a receiver or in a function that is not in an `impl`; `Self` followed by `::` or used as a literal in the members of a made type (ADR 0129) |
| `resolve::use-type-function` | a `use` naming a function of a type (`use ring::Ring::new;`) |
| `resolve::not-a-function` | call to a variable |
| `resolve::call-entry` | call to the entry function |
| `resolve::call-interrupt` | call to an `interrupt fn`, from a function or at compile time |
| `resolve::not-a-vector` | the path after `at` of an `interrupt fn` names something other than a variant of `core::arch::Vector` or of an enum with `#[interrupts]`: a variant of another enum, a struct, a function, a constant, a static, an enum, a module or a peripheral |
| `resolve::duplicate-vector` | a second `interrupt fn` at one vector (an enum and a variant); once per extra handler, labelling the first |
| `resolve::duplicate-interrupts` | a second enum with `#[interrupts]` in a program; once per extra enum, labelling the first |
| `resolve::duplicate-item` | two items, modules or `use` names with one name in one module; two functions of one type with one name, in one `impl` or in two, or a function and a variant of one enum; the same inside a made type (ADR 0130) |
| `resolve::duplicate-symbol` | two items of the program, `core` included, with one symbol |
| `resolve::duplicate-type` | any item, module or `use` name named like a built-in type: `bool`, an integer type, `Option` or `Result`; `use core::Option;` and `use core::Result;` included (ADR 0139) |
| `resolve::use-variant` | a `use` naming an enum variant |
| `resolve::use-cycle` | `use` declarations that can only be resolved through themselves |
| `resolve::private-item` | naming an item that is not visible here |
| `resolve::private-reexport` | `pub use` of an item that is not `pub` |
| `resolve::private-field` | a struct literal of a struct with a field that is not visible here, unless `..` leaves it out and it has a default or a write effect; for a literal `A { .. }` through a constant or a `comptime` parameter of type `type` (ADR 0130), type checking reports it |
| `resolve::duplicate-param` | two parameters with one name; a parameter of a function written inside a made type named as a `comptime` parameter of the function that makes the type (ADR 0130) |
| `resolve::mut-extern-param` | a `mut` parameter in an `extern fn` |
| `resolve::generic-fixed-symbol` | a `comptime` parameter on `entry`, an `interrupt fn`, the `panic fn`, an `#[export]` function, an `extern fn` or a `#[naked]` function, which the target, C or assembly call by their symbols (ADR 0126) |
| `resolve::where-not-generic` | `where` on a function that is not generic: one with no `comptime` parameter that is not written in a made type, an `extern fn` among them; reported at `where` (ADR 0149) |
| `resolve::made-type-position` | a `struct { }` or `enum: T { }` expression that is not the final expression of the body of a function whose return type is written `type`: one in a nested block, an `if`, a `let`, a `return`, a constant, a function that returns another type or an alias of `type`, or a second one in a function (ADR 0129) |
| `resolve::made-type-parameter` | a parameter, a receiver included, that is not `comptime` in a function that makes a type (ADR 0129) |
| `resolve::duplicate-field` | a field declared, or given in a literal, twice; in a literal through a type value (ADR 0130), type checking reports the second |
| `resolve::unknown-field` | a struct literal names a field the struct does not have; in a literal through a type value (ADR 0130), type checking reports it |
| `resolve::missing-fields` | a struct literal leaves fields out; its help offers `..` when every field left out of a bit-field struct has a default or a write effect; in a literal through a type value (ADR 0130), type checking reports it |
| `resolve::missing-default` | `..` in a literal that leaves out a visible field without a default or a write effect, or `..` in a literal of an ordinary struct, also in one through a type value, which type checking reports (ADR 0130) |
| `resolve::bit-struct-type` | a bit-field struct whose type after `:` is not `u8`, `u16`, `u32` or `u64` |
| `resolve::empty-bit-struct` | a bit-field struct without fields |
| `resolve::write-effect-default` | a default on a field with a write effect |
| `resolve::enum-type` | an enum whose type after `:` is not an integer type |
| `resolve::duplicate-variant` | two variants with one name |
| `resolve::empty-enum` | an enum without variants |
| `resolve::unknown-variant` | `E::V` where `E` has no variant `V`; a path followed by patterns in parentheses that names no variant |
| `resolve::not-an-enum` | `X::V` where `X` names neither a module, an enum nor a type with functions (a struct, bit-field struct or peripheral type): a constant, a variant or function (`Mode::Run::x`, `Ring::new::x`), a built-in type or function, or `Option` or `Result` without the arguments that make the type (`Option::None`), whose help shows `Option(T)::None` and `.None` (ADR 0140); a path through a constant or a `comptime` parameter in a type position now takes a call (`x: P::First()`), and keeps this code without one |
| `resolve::member-name` | the argument of a query on the fields or functions of a type, `has_field` or `has_fn` say, where the name goes that is not one identifier: a longer path, a literal, a name in parentheses or any other expression (ADR 0148) |
| `resolve::not-a-constant` | a name or path in a pattern that is not a constant: a local variable, parameter, static, peripheral, function, struct or enum |
| `resolve::duplicate-binding` | one name bound twice in one pattern, or in one alternative of an or-pattern |
| `resolve::inconsistent-binding` | a name not bound by every alternative of an or-pattern, or bound with `let mut` by only some |
| `resolve::reserved-name` | an item, module or `use` named `_start`, `core`, with a name starting with `__`, or like a built-in function (`assert`, `len`, `slice`, `end`, `compile_error`, or a query on types: `is_copy`, `is_integer`, `is_signed`, `is_pointer`, `is_reference`, `is_array`, `is_slice`, `is_struct`, `is_enum`, or a query on fields and functions: `has_field`, `field_type`, `has_fn`, `is_generic_fn`, `fn_params`, `fn_param`, `fn_return`); a module of the root module named `llvm` or `rt`, or a struct, bit-field struct, enum or peripheral type of the root module named `llvm`; a function of a type named `_start` or with a name starting with `__`; a region named `INCLUDE` |
| `resolve::unknown-attribute` | an attribute that does not exist |
| `resolve::misplaced-attribute` | an attribute on an item it does not apply to, as `#[packed]` or `#[align(N)]` on a bit-field struct, `#[align(N)]` on an `extern fn`, `#[stack(N)]` on anything but a function, or `#[naked]` on an `extern fn`, the entry function, the panic function, an interrupt handler or anything but a function with a body, `#[interrupts]` on anything but an enum, `#[copy]` on a bit-field struct, an enum without payloads or anything but a struct or an enum, or `#[linear]` on anything but a struct that is not a bit-field struct (an enum included); any attribute on an `impl` block; `#[export]` on a function of a type; `#[naked]` or `#[export]` on a function written inside a made type, and `#[interrupts]` on a made enum (ADR 0129, 0130); `#[export]`, `#[naked]`, `#[align(N)]` and `#[stack(N)]` on a compile-time function (ADR 0147) |
| `resolve::attribute-argument` | an attribute with a missing or extra argument |
| `resolve::duplicate-attribute` | an attribute given twice |
| `resolve::conflicting-attributes` | `#[packed]` with `#[align(N)]`, or `#[copy]` or `#[copy(e)]` with `#[linear]`, whatever `e` is |
| `resolve::missing-entry`, `resolve::multiple-entries` | not exactly one `entry fn` in the program |
| `resolve::missing-panic`, `resolve::multiple-panics` | not exactly one `panic fn` in the program |
| `resolve::duplicate-memory` | a second `memory` block in the program |
| `resolve::duplicate-region` | two regions with one name in a `memory` block |
| `resolve::unknown-region` | a placement names no region of its `memory` block |
| `resolve::duplicate-placement` | `code`, `data` or `stack` placed twice |
| `resolve::missing-placement` | `code`, `data` or `stack` not placed |
| `resolve::stack-with-code` | the stack placed in the code's region |
| `resolve::duplicate-register` | two entries (registers, register arrays or clusters) with one name in a peripheral type |
| `resolve::not-a-peripheral-type` | the type of a peripheral, or of a cluster, names a type that is no peripheral type (a cluster's may be an array of one); the help of a cluster names the access mode when the type is a register's |
| `resolve::missing-step` | a cluster array without `step` |
| `resolve::misplaced-step` | `step` on a register or a cluster that is no array |
| `resolve::not-a-peripheral` | `over` naming something that is no peripheral |
| `resolve::over-itself` | a peripheral naming itself after `over` |
| `resolve::outside-loop` | `break`/`continue` outside a loop |
| `resolve::break-value-in-while` | `break value` in a `while` |
| `resolve::break-value-in-for` | `break value` in a `for` |
| `resolve::unknown-label` | `break 'a` or `continue 'a` where no enclosing loop has the label `'a`; a `comptime` expression or block starts with no enclosing loops, so the label of a loop outside it is unknown inside it |
| `resolve::duplicate-label` | a loop whose label an enclosing loop already has |
| `resolve::return-in-comptime` | `return` or `?` in code run at compile time on its own: a `comptime` expression or block, the initializer of a constant or static, a variant's value, an array length, a repeat count, an `#[align(N)]` argument, a value of a `memory` block, a register's offset, a peripheral's address or a requirement |
| `ty::mismatched-types` | a value of the wrong type, a `&T` where a `&mut T` is expected, a reference to an array that does not convert (another element type, a `&[T; N]` for a `&mut [T]`, a raw slice for a reference), a volatile reference where one that is not is expected and the other way (neither converts to the other, with a help), a method called on a volatile place with `&self` or `&mut self`, which no receiver takes (with a help), a bound of a range that is not a `usize`, a reference given to `slice`, an `assert` message that is not a `&[u8]` or does not convert to one (with a help naming `&b"..."`, `&p` or `&*msg` when it is a raw slice or a pointer to an array of `u8`), a `.V` where the expected type, or the position's type, is not an enum, a condition of `#[copy]` or of an `if comptime`, or a requirement, that is not a `bool`, an argument of a query on types, or the first of a query on fields and functions, that is not a type, or a third argument of `fn_param` that is not a `usize` |
| `ty::untyped-literal` | a literal or array literal with no expected type |
| `ty::untyped-variant` | a `.V` with no expected type, as a `match` scrutinee, the operand of `as` or `?`, or an expression statement |
| `ty::unknown-variant` | a `.V` where the expected enum, or the position's enum, has no variant of that name; `A::V` through a constant or a `comptime` parameter of type `type` (ADR 0130) where the type is no enum, or has no variant of that name, or only a function (which is not a value); `A::V` or `A::V(..)` through a call (`Option(u8)::Missing`, ADR 0140) |
| `ty::literal-out-of-range` | literal does not fit its type |
| `ty::invalid-operand` | operator applied to a type it does not accept, such as a comparison of slices, of references or of enums with payloads, or any operator on bit-field structs |
| `ty::negate-unsigned` | unary `-` on an unsigned value |
| `ty::shift-out-of-range` | shift amount known at compile time outside 0 to the width minus 1 |
| `ty::division-by-zero` | divisor known at compile time to be zero |
| `ty::invalid-cast` | `as` between types that do not convert, a slice cast the table refuses, any cast to `!`, to an enum or to a reference, or from an enum with payloads; a reference to anything but a raw pointer; to a bit-field struct from anything but its integer type (itself included), or from one to anything but an integer type |
| `ty::pointer-cast-width` | thin pointer cast to or from an integer type other than `usize` |
| `ty::deref-non-pointer` | `*` on a value that is not a pointer or a reference |
| `ty::cannot-index` | indexing a value that is not an array or a pointer, a register or a single cluster included, or a reference whose referent is none; a range of a value without the length of an array or a slice (a thin pointer, a pointer to an array, an integer, or a reference whose referent is none) |
| `ty::index-out-of-bounds` | index known at compile time not below the array's length, a register array's or a cluster array's included; a bound of a range of an array known at compile time past the length, or a known start after a known end |
| `ty::slice-pointer-index` | indexing a slice pointer directly (`s[i]`, `s[a..b]`); write `(*s)[i]` |
| `ty::no-fields` | field access on a value with neither fields nor registers, or on a reference to one |
| `ty::unknown-field` | field access to a field the struct does not have |
| `ty::private-field` | a place or `offset_of` naming a field that is not visible here |
| `ty::unknown-method` | `x.f()` where the type of `x`, or what it refers to, has no function `f`; a field called, a raw pointer (never followed), `x.len()` on a slice or an array; `A::f(..)` through a constant or a `comptime` parameter of type `type` (ADR 0130) whose type has no function or variant `f`, or none at all (`u8`, a pointer) |
| `ty::not-a-method` | `x.f()` where `f` is a function of the type without a receiver |
| `ty::private-method` | `x.f()` or `A::f(..)` through a type value (ADR 0130) where `f` is not visible here, a `pub` `f` of a type that is not reachable here included |
| `ty::private-variant` | `.V`, or `A::V` through a type value (ADR 0130), naming a variant of an enum that is not reachable here |
| `ty::not-a-struct` | a struct literal `A { .. }` through a constant or a `comptime` parameter of type `type` (ADR 0130) whose type is not a struct: an enum, a bit-field struct, an integer, a pointer, `type` |
| `ty::write-through-const` | assignment through a `*const` pointer or a `&` reference |
| `ty::not-assignable` | assignment to something that is not a place, or to part of a temporary; an `inout` operand of `asm` without `=>` whose expression is not a place |
| `ty::for-variable-type` | the variable of a `for` with a type that is not an integer type |
| `ty::variant-type` | the variant of a `while` or a `loop` (`decreases e`, ADR 0154) with a type other than `u8`, `u16`, `u32`, `u64` or `usize` |
| `ty::known-variant` | the variant of a `while` or a `loop` (`decreases e`, ADR 0154) known at compile time, in code that is checked: it never changes, so it allows one iteration at most |
| `ty::assign-immutable` | assignment to a variable without `mut`, a `static`, an `extern static` without `mut`, or a byte string |
| `ty::not-a-place` | `&raw` of a value that is not a place, or of a constant or any element, range or field of it |
| `ty::address-of-immutable` | `&raw mut` of a place that cannot be written, one through a `&` reference included |
| `ty::mut-borrow-of-immutable` | `&mut` of a place that cannot be written (a variable or parameter without `mut`, a `static`, an `extern static` without `mut`, a byte string, a place through a `&` reference or a `*const` pointer), of a value that is not a place, or of a part of one (`&mut f().x`, `&mut f()[1..3]`) |
| `ty::reference-position` | a reference type written as the type of a field, a payload value, an array or slice element, a type argument, a layout query operand, a `static`, `extern static` or `const`, a pointee or a referent (`&&T`), or of a `mut` parameter or `let mut`, once per type at the outermost reference, so a reference below the top of a return type (`-> Option(&T)`, `-> &&T`, `-> [&T; 2]`, `-> *const &T`) is reported at the inner one; an expression that makes an array of references, `&`, `&mut` or `&raw` of a reference, the value of a `critical` block, the value of a `break` that leaves a `critical` block, the value of a `return` inside one, a `comptime` expression of a reference type, or `&` of a call that returns a reference (a reference to a reference), at the innermost; a type written with a `comptime` parameter whose value, in an instance, is a reference where none may be (a field or payload `x: T`, `[T; 2]`, `*const T`, `Option(T)`, `size_of(T)`, a `mut` parameter or `let mut` of `T`), at the type written with it, with the chain of the instance (ADR 0132) |
| `ty::reference-return` | a function that declares a reference return type (`&T`, `&mut T`, `&[T]`, `&mut [T]`, volatile forms), `extern fn` and `#[export]` included, against its reference parameters (`&self` and `&mut self` among them; parameters that are not references count for nothing): two or more of them; a `&mut` result with one `&` parameter; a `&mut` or volatile result with none; at the return type, with a label at each reference parameter (ADR 0118) |
| `ty::packed-field-address` | `&raw`, `&` or `&mut` of a possibly misaligned place inside a packed struct |
| `ty::volatile-too-wide` | volatile access wider than the target's widest access, a bit-field struct on `u64` included |
| `ty::volatile-aggregate` | volatile access to a whole struct, array or enum with payloads, or to a slice stored in memory |
| `ty::volatile-packed-field` | volatile access to a possibly misaligned place inside a packed struct, a bit-field struct on `u16` or `u32` included |
| `ty::too-large` | a value larger than half the address space |
| `ty::infinite-size` | structs and enums that contain themselves, directly, through each other or through `Option` and `Result`, a made struct or enum that holds itself by value included (ADR 0129); peripheral types that contain themselves through clusters |
| `ty::unsized` | `[T]` where a size is needed, or `*s` or a range of an array or a slice read or written whole |
| `ty::copy-field-not-copy` | a field of a `#[copy]` struct, or a payload value of a `#[copy]` enum, whose type is not copy; for `#[copy(e)]`, only when `e` is true, and for a made type in each instance whose condition is true (ADR 0131) |
| `ty::non-copy-constant` | a `const` whose type is not copy, or a `comptime` expression of a type that is not copy; a static's initializer is neither |
| `ty::non-copy-repeat` | `[v; N]` with `v` of a type that is not copy, whatever `N` is, unless `v` is a variant written without payload values |
| `ty::move-out-of-place` | a value of a type that is not copy read whole from an array element (of a temporary's array too, `f().items[i]`), a place through a pointer or a reference (`*p`, `p[i]`, `(*p).f`, `(*s)[i]`, `*r`, `(*r).f`) or a static, or bound by a `match` on such a place; a field of a temporary (`f().x`), and a place that is only named (a discarded place, a `match` scrutinee), are not one |
| `ty::non-copy-binding-in-or-pattern` | a binding of a type that is not copy inside an or-pattern nested in a payload; the alternatives of an arm are not nested |
| `ty::linear-static` | a `static` or `extern static` whose type is linear, at its type: a `#[linear]` struct, or a struct, an enum with payloads, `Option` or `Result` that holds one; a pointer to one is not |
| `ty::linear-array` | an array or a slice of a linear type, once per type: at the type where it is written (field, payload value, parameter, return type, `let`, static, type argument, pointee, layout query, cast), or at the array literal, repeat expression or `slice(p, n)` that makes a type no one wrote; a nested array is reported at the innermost. Which place is first where one is in a branch of an `if comptime` is under "Where a linear value may not be held" |
| `ty::linear-through-pointer` | an assignment of a value of a linear type to a place reached through a pointer or a reference (`*p`, `p[i]`, `(*p).f`, `(*s)[i]`, `*r`); a copy field written through one is not |
| `ty::end-type` | `end(e)` with `e` of a type that is not a `#[linear]` struct: a scalar, a pointer, a struct that is not marked, an `Option` or a `Result` that holds a linear value |
| `ty::end-private-field` | `end(e)` of a `#[linear]` struct with a field that is not visible where `end` is written (ADR 0050); the first such field is labeled |
| `ty::never-in-memory` | `!` as a pointee, slice element, field (also a field of a made type whose `comptime T` is `!`), array element, register type, the type of a static, `extern static`, `const` or `comptime` value (not that of a `comptime` operand whose check reported a `compile_error`, ADR 0144), a layout query operand, the referent of a reference, or under `&raw`, `&` or `&mut`; not as a payload type of any enum, nor as an argument of `Option` or `Result` (ADR 0138) |
| `ty::type-in-memory` | `type` as the type of a field, an array or slice element, a payload, a pointee or referent, a type argument of `Option` or `Result`, a register, a bit field, a `static` or `extern static`, the operand of `size_of`, `align_of` or `offset_of`, or the target of `as`; several types in an array literal; a type computed at compile time that is `type`, written in such a position |
| `ty::type-depth` | a type made at compile time, by a type function, a constant or an instance, that nests more than 64 levels, reported at the expression that makes it, with the type then `{error}` and nothing more reported about it; a type made by a function counts 1 plus the depth of its type arguments, and is reported at its `struct` or `enum` keyword, with the chain of its instance (ADR 0128, 0129) |
| `ty::type-size` | a type made at compile time, by a type function, a constant or an instance, written with more than 1024 names in full (a leaf is 1, a pointer, reference, array, slice or `Option` is 1 plus its operand, a `Result` 1 plus both), reported at the expression that makes it, with the type then `{error}` and nothing more reported about it; a type too deep as well is `ty::type-depth` only; a type made by a function counts 1 plus the sizes of its type arguments, and is reported at its `struct` or `enum` keyword, with the chain of its instance (ADR 0133, 0129) |
| `ty::type-at-run-time` | a parameter of type `type` that is not `comptime`, in any function, and in an instance whose type argument is `type` (`id(type, u8)`, ADR 0126); in a body compiled for the target, a variable of type `type`, a call of a type function, a call of a query on types (`is_copy`, `is_integer`, ...) or on fields and functions (`has_field`, `fn_params`, ...), a comparison of types and any other value of type `type`, outside a place required at compile time |
| `ty::comptime-fn-at-run-time` | a call of a function declared `comptime fn` whose return type is not `type`, in a body compiled for the target, outside a place required at compile time, written as a call, through a type or as a method call (ADR 0147) |
| `ty::not-a-type` | a type position naming a constant of a type other than `type`, a function or a static, or a call of a function that does not return `type`; an operand of a pointer, array, slice or reference type, or of `Option` or `Result`, that is not a type; `&volatile e` and `&mut volatile e` with `e` not a type; a call through a path (`Pair(u8, u16)::Count()`, `P::First()`, `Self::First()`) of a function that does not return `type`, or of a variant, in a type position or before `::` in an expression (ADR 0140) |
| `ty::invalid-align` | `#[align(N)]` on a struct, static or function with `N` not a power of two, too large or below the natural alignment; for a made struct, in its instance, when the struct is laid out and not when it is made (ADR 0129) |
| `ty::aligned-in-packed` | a packed struct containing a type with `#[align(N)]`, at any depth, such as an enum with such a payload |
| `ty::not-comptime` | a run-time variable where a compile-time value is required, in a `const` operand of `asm`, in the argument of a `comptime` parameter and in a requirement (a run-time parameter) too; `return`, `?`, and a `break` or `continue` that leaves the argument of a `comptime` parameter, outside the branches not taken of an `if comptime`; a variable in the arguments of a type function before `::` or of `P::First(x)` (`Ring(u8, n)::new(0)`, ADR 0140) |
| `ty::comptime-parameter-type` | a `comptime` parameter whose type, as it is denoted and however it is written, is not `type`, an integer type, `bool` or an enum without payloads, found at a call that would make an instance, which then makes none; reported at the parameter, with the chain of the call as notes; not reported when the type breaks a rule of position, which has its own code (`ty::unsized`, `ty::reference-position`, ...), nor for a function that no call names (ADR 0126, 0136) |
| `ty::requirement-not-met` | a call of a generic function whose `comptime` arguments make one of its requirements `false`, reported at each call that asks, with the instance it would name, the requirement as written, without its comments and with each run of white space one space, and a note with its place; no instance is made. A requirement that fails has no such report (ADR 0149) |
| `ty::instantiation-depth` | an instance more than 64 calls from a function that is not generic, by its shortest chain, reported at the last call of that chain, with one note per level of the chain, only for the first such instance on a chain: one made past an instance that is reported is not; an instance that a compile-time evaluation forces keeps its own diagnostics (ADR 0028, 0126, 0142) |
| `ty::too-many-instances` | a program that makes more than 10,000 instances of generic functions (ADR 0126), or more than 100,000 signatures of them, counted apart (ADR 0146); reported once with no label, naming the function with the most of what passed its limit. Of the two limits, the first one reached is reported, alone |
| `ty::cycle` | an item or variant whose value or layout needs itself, a condition of an `if comptime` that needs the check of its own body, a condition of `#[copy]` that needs whether its own type is copy, directly or through other types (reported once, at the condition written first), a bit-field struct whose bits (positions, field types, the variants of an enum field type) need themselves, or a default that needs its own value, including a `match` that needs the values of an enum (a variant pattern, `E::V` or `.V`, or a constant pattern at a position of its type, or no arm on it) in a function that runs while one of them is computed; a path through a call that needs the members of the type whose members are being computed (`W(T)::First()` in a field of `W`, a path through a constant to the struct itself, a `First` that asks `size_of(D)` for a field of `D`) and a return type that names its own function (ADR 0140); a `field_type`, `fn_param` or `fn_return` of a made type in its own members (ADR 0148); a requirement that needs the verdict on the requirements it is part of, for the same arguments (ADR 0149) |
| `ty::duplicate-discriminant` | two variants of an enum with one value |
| `ty::match-type` | a `match` on a type other than an integer, `bool` or enum, a bit-field struct included |
| `ty::constant-pattern-type` | a constant pattern of a type other than an integer, `bool` or an enum without payloads |
| `ty::wrong-payload-count` | a variant, written `E::V`, `.V` or `A::V` through a type value (ADR 0130), built or matched with a number of values other than its payload's, or one without payload written with parentheses |
| `ty::non-exhaustive-match` | a `match` whose arms leave values unmatched; a variant without a value (a payload of type `!`) is never one of them, and no witness names it (ADR 0138) |
| `ty::unreachable-pattern` | an arm, or an alternative, that matches no value the patterns before it leave; never an alternative that names a variant without a value (ADR 0138) |
| `ty::try-operand` | `?` on a value that is neither an `Option` nor a `Result`, that is, a type made by `core::Option` or `core::Result`: an enum of the program or one made by another function, with the variants of those, is not (ADR 0139) |
| `ty::try-return` | `?` in a function whose return type is not an `Option` (for an `Option` operand), or a `Result` with the operand's error type, `!` included (for a `Result` operand); a return type made by another function than the operand's (ADR 0139) |
| `ty::if-without-else` | `if` without `else` where a value is expected; an `if comptime` whatever its condition, unless the condition failed (ADR 0143) |
| `ty::compile-error` | a `compile_error` in code that is checked (ADR 0144) |
| `ty::compile-error-message` | an argument of `compile_error` other than a borrowed byte string literal, `&b"..."` (ADR 0144) |
| `ty::wrong-arg-count` | call with the wrong number of arguments |
| `ty::param-type` | parameter of type `()` or `!`, also one whose type is computed to be `!` in its instance (`fn log(comptime E: type, e: E)` with `E = !`, ADR 0138) |
| `ty::special-fn-params` | entry function with parameters |
| `ty::panic-param` | a panic function whose parameters are not none or one `&core::PanicInfo` |
| `ty::entry-returns`, `ty::panic-returns` | entry or panic function that can return |
| `ty::interrupt-params` | an `interrupt fn` with parameters |
| `ty::interrupt-return` | an `interrupt fn` returning a type other than `()` or `!`, or returning `()` at a vector that must diverge |
| `ty::interrupt-not-a-vector` | an `interrupt fn` at a variant of the chip's list, on a target where the chip's interrupts are no vectors (riscv32) |
| `ty::interrupts-enum` | an enum with `#[interrupts]` whose integer type is not `u32`, or with a payload |
| `ty::interrupt-number` | on thumbv7m, a variant of the chip's list with a value of 496 or more |
| `ty::empty-region` | a region of size 0 |
| `ty::region-out-of-range` | a region whose end is above `0xFFFF_FFFF` |
| `ty::region-overlap` | two regions sharing an address |
| `ty::misaligned-code` | the code's region starting at an address that is not a multiple of the target's code alignment (4 on riscv32, 128 on thumbv7m), or on thumbv7m of the power of two that holds the table of the chip's list, when larger |
| `ty::stack-size` | a stack of size 0, not a multiple of the target's stack alignment (16 on riscv32, 8 on thumbv7m), or that does not fit in its region |
| `ty::register-type` | a register whose type is not `u8`, `u16` or `u32`, or a bit-field struct or an enum without payloads on one of them, or an array of such a type; an array of arrays, a peripheral type or an array of one |
| `ty::misaligned-register` | an entry's offset that is not a multiple of its element's alignment |
| `ty::misaligned-step` | a `step` that is not a multiple of the element's alignment |
| `ty::step-too-small` | a `step` smaller than the element's size |
| `ty::register-overlap` | two entries of one alternate group, or both of none, sharing a byte, unless both are registers or register arrays, one `read` and the other `write` |
| `ty::misaligned-peripheral` | a peripheral's address that is not a multiple of its type's alignment |
| `ty::peripheral-out-of-range` | a peripheral whose end is above `0x1_0000_0000` |
| `ty::peripheral-overlap` | two peripherals sharing a byte, unless one is `over` the other or both are `over` the same one |
| `ty::peripheral-by-value` | a peripheral type where a value would have it, an array of one anywhere but as a cluster's type, or a peripheral, `*u`, register array, cluster or cluster array's element read, written or passed as a whole |
| `ty::volatile-peripheral` | `volatile` on a pointer or a reference to a peripheral type |
| `ty::peripheral-index` | indexing a pointer to a peripheral type |
| `ty::unknown-register` | a name that is no entry of the peripheral type |
| `ty::private-register` | an entry that is not visible here |
| `ty::write-to-read-only` | a write, a compound assignment or a field assignment to a `read` register; a field assignment or a compound assignment to a `read` field in a volatile place |
| `ty::read-of-write-only` | a read, a compound assignment or a field assignment of a `write` register, or a field read from one; a read of a `write` field, or a compound assignment to one, in a volatile place |
| `ty::register-address` | `&raw`, `&` or `&mut` of a register, of a register array or a cluster array taken whole, of an element of a register array, or of a range of one; a method taking `&self` or `&mut self` called on a register (one taking `self` reads it) |
| `ty::bit-field-address` | `&raw`, `&` or `&mut` of a bit field, a register's too |
| `ty::read-with-effects` | a field assignment or a compound assignment to a place whose reads have effects, or to one of its fields |
| `ty::compound-write-effect` | a compound assignment to a field with a write effect in a volatile place |
| `ty::bit-field-type` | a bit field whose type is not `bool`, `u8`, `u16`, `u32`, `u64` or an enum without payloads on one of these four |
| `ty::reversed-bit-range` | bits written `at a..=b` with `a > b` |
| `ty::bit-field-outside` | a bit field reaching past the last bit of its struct's integer type |
| `ty::bit-field-width` | a `bool` field of more than one bit, an integer field wider than its type or than its enum's integer type, or an enum variant that does not fit in its field |
| `ty::bit-field-overlap` | two bit fields sharing a bit; once per pair, at the later field |
| `ty::bit-field-offset` | `offset_of` of a bit field |
| `ty::field-value-out-of-range` | a value, known at compile time, written to a bit field by a literal or an assignment, or a default, that does not fit in the field's bits |
| `ty::asm-template` | in the template of an `asm`: a placeholder naming no operand, an unused operand, an explicit register named in the template, an unmatched brace, a `{}` or `{N}` past the last operand without a name, two operands with one name, a byte outside `0x01` to `0x7F` |
| `ty::asm-register` | an unknown or reserved register in an `asm` operand; one named twice among the inputs or among the outputs, or by an `in` and an `out`; an output on `reg` beside `clobber_abi` |
| `ty::asm-operand-type` | an operand of `asm` that is not an integer of at most 32 bits or a thin pointer, an output into a bit field, the two sides of an `inout ... =>` of different types |
| `ty::asm-sym` | `sym` naming something other than a function or a static: a constant, a struct, a module, an enum, a variant, a peripheral; a generic function, which has no symbol of its own; a compile-time function or a type function, which has none in the object (ADR 0147) |
| `ty::asm-options` | options of `asm` that contradict each other or the operands (`nomem` with `readonly`; `pure` without an output or without `nomem` or `readonly`; `noreturn` with an output), an option or `clobber_abi` given twice, an ABI other than `"C"` |
| `ty::naked-body` | the body of a `#[naked]` function that is not exactly one `asm` expression with `noreturn` and only `sym` and `const` operands; an `unsafe` block around the `asm` is one of these cases, whose help says that `#[naked]` is the mark (ADR 0119) |
| `ty::unsafe-required` | an unsafe operation outside an `unsafe` block: a read, write or borrow of a place reached through a raw pointer, an `asm` outside a naked body, a call to an `extern fn`, to a `#[naked]` function or to an `unsafe fn` (to any instance of a generic one), or a read, write or borrow of an `extern static`; one error per operation, at the operation, in the body of an `unsafe fn` and in code run at compile time too, where the help says that the body of an `unsafe fn` is not an `unsafe` block; in an instance of a generic function, reported in the generic body with the chain of the instance, and in a type that a query computes of a function of a made type, with the chain of its signature (ADR 0119, 0127, 0148, see "`unsafe`") |
| `ty::unused-unsafe` | an `unsafe` block with no unsafe operation directly inside it, not inside an `unsafe` block nested in it; at its `unsafe`, and for a nested block with a label at the block around it (ADR 0119). In a generic function, a block that no checked instance uses (a type, length or `comptime` expression computed inside an instance is part of the function), once and with no note of an instance; not for the blocks of a function that is never instantiated, other than those in a type of it that a query computes (`fn_param`, `fn_return`), which is checked in its signature with no instance (ADR 0148); nor, when an instance of it was never checked (`ty::instantiation-depth`), for its blocks, nor, after `ty::too-many-instances`, for any block of a generic function (ADR 0127). A block that holds an `if comptime` is reported only if every branch of every `if comptime` inside it is taken, in a generic function each by some instance (ADR 0143, see "`unsafe { }`") |
| `eval::panic` | compile-time code reached the panic function: a zero divisor, an index or a range out of bounds, an enum value that is no variant in a `match` that no arm matches or under `?`, a value that does not fit the bit field it is written to, a loop variant that did not decrease, an explicit call |
| `eval::assertion-failed` | `assert` with a false condition at compile time, with its message if it has one |
| `eval::member-query` | compile-time code asked, with `field_type`, for the type of a field for which `has_field` is false there; or, with `is_generic_fn`, `fn_params`, `fn_param` or `fn_return`, about a function for which `has_fn` is false there; or, with `fn_param`, for a parameter past the last; or, with `fn_params`, `fn_param` or `fn_return`, about a function with `comptime` parameters of its own (ADR 0148) |
| `eval::step-limit` | compile-time code ran more than 10,000,000 steps |
| `eval::call-depth` | compile-time code nested more than 256 calls |
| `eval::nesting-depth` | compile-time evaluations nested more than 256 deep: one that needs others, which need others, to a height of more than 256 (a chain of 257 constants, or a chain that never ends and makes no instance, such as the type of a `comptime` parameter that calls the function again with a new argument); reported once for each position, with one label at the evaluation where the chain begins or, for a chain that repeats positions, at the first position that repeats, no instance and no chain; left out when the chain is `ty::instantiation-depth`, which says more (ADR 0141) |
| `eval::asm` | compile-time code reached an `asm` expression: directly, through a call, or a naked function, `core::arch`'s fences included |
| `eval::volatile-access` | a volatile access at compile time, through a volatile pointer or to a register |
| `eval::extern-call` | a call to an `extern fn` at compile time |
| `eval::invalid-access` | reading or writing through a pointer made from an integer, or outside an object |
| `eval::static-mut` | reading or writing a `static mut` at compile time |
| `eval::extern-static` | reading or writing an `extern static` at compile time |
| `eval::read-only-write` | writing to a `static` or a byte string at compile time |
| `eval::pointer-to-int` | a pointer into an object converted to an integer, its bytes read as one, or only some of them copied or overwritten |
| `eval::pointer-compare` | comparing pointers whose run-time answer is not known at compile time |
| `eval::dangling-pointer` | comparing or accessing through a pointer to a variable of a call that has returned |
| `eval::uninit-read` | reading bytes never written, such as padding |
| `eval::pointer-escapes` | a compile-time result holding a pointer into the evaluation's own memory |
| `eval::pointer-out-of-bounds` | a compile-time result holding a pointer outside its object and not one past its end, or a slice not inside its object |
| `analysis::use-after-move` | a place read, moved, assigned a part of, borrowed or whose address is taken, after the value in it, in a part of it or in a place that contains it was moved, on some path from the move and with no assignment to it since, in a loop's next iteration too; each move that reaches the use is a label; once a use is reported, a later use that does not itself move is not reported again, while one that is a move makes its own move and so is reported after it; only named variables and parameters are followed, not temporaries (ADR 0097, 0099) |
| `analysis::borrow-conflict` | an access to a place while a borrow of an overlapping place is in use, with a borrow in use as long as what holds the reference, or a reference made through it, is used later: a read, a `&` borrow, a `&raw const` or a conversion of a `&mut` to a `&`, or of a reference to an array to a `&[T]`, while a `&mut` borrow is in use; a write (an assignment, a call's result, an `asm` output, a `sym` operand naming a `static mut`, `&raw mut`), a move, an `end` or a `&mut` borrow (a `&mut` lent to a call, or a `&mut [T; N]` converted to a `&mut [T]`, too) while a `&` or a `&mut` borrow is in use; two arguments of one call are held until it returns, so `f(&mut x, &x)` and `f(&mut x, x.a)` are errors and `f(x.a, &mut x)` and `x = f(&x)` are not; two different fields do not overlap, two elements of an array or a slice always do, and so does a sub-slice with every element and sub-slice of its base; a place through a raw pointer is not followed; one error per access, at the access, labeling each borrow in conflict and one later use that keeps it in use, or the use in the next iteration of the loop when it comes only round one, with a help to end the borrow first; the analysis runs only on a body with no use after a move, and the analysis of linearity runs on the same bodies; a borrow held through the result of a call, a function that returns a reference, gets one more label at that call (ADR 0106, 0107, 0118) |
| `analysis::borrow-conflict-in-call` | a call during which a borrow of a `static mut`, an `extern static mut`, a `static` or a peripheral is in use, whose callee, or a function the callee reaches through calls, has an access to an overlapping place that conflicts with it; the panic function that a check calls is not followed (ADR 0111) |
| `analysis::returned-borrow` | a function that returns a reference whose value may hold a borrow of a local (a variable, a parameter that is not a reference, `self` by value, a temporary such as `&f()`, `&Config { .. }` or `&CONST`, whatever the `let`s, copies, reborrows and calls it passed through), of a `static mut` or `extern static mut`, or of a peripheral or a cluster of one; one error per borrow and `return`, at the borrow, with a label where the value is returned and a help by case; a borrow through a reference parameter, of a `static` without `mut` or of a byte string, and a reference made through a raw pointer, are accepted (ADR 0118) |
| `analysis::linear-not-consumed` | a linear value still held where the function returns (a `return`, the end of the body, a `?` that returns), by a variable, a parameter or a temporary: a variable never moved, a parameter, the result of a call that is discarded, a literal that is discarded, a value consumed on some paths only, a `.Some(_)` or `_` arm that leaves a payload held, a value that comes round a loop (`let t: Transfer = start(1);` or `start(1);` in a loop) before it is consumed, or a value written over a place that holds one of the same origin (two parts of one call's result); or a linear field still held when its struct is ended by `end`; one error per value, at the call, the literal or the function (a parameter) where it came in, naming the place that holds it, with a label at each return it reaches, and where it was moved to that place; paths that do not return owe nothing (ADR 0102, 0103) |
| `analysis::linear-overwritten` | a write to a place that holds a linear value, or a part of it, made elsewhere: `t = start(2);` over the `t` of `start(1)`, `s.h = v` over a held field; at the write, labeling where the value it would overwrite came in; a copy field written is no overwrite; a value already reported as not consumed is not reported again; the analysis runs only on a body with no use after a move (ADR 0102, 0103) |
| `analysis::unprotected-static` | a place in the thread context, outside `critical`, naming a `static mut` or `extern static mut` that the handler context also reaches (ADR 0078, 0093) |
| `analysis::unmaskable-static` | a place in the context of an unmaskable handler, naming a `static mut` or `extern static mut` that another context also reaches; being inside `critical` changes nothing (ADR 0078, 0093) |
| `analysis::unprotected-peripheral` | a place in the thread context, outside `critical`, naming a peripheral that the handler context also reaches, by its own name or by one whose bytes meet it (ADR 0115) |
| `analysis::unmaskable-peripheral` | a place in the context of an unmaskable handler, naming a peripheral that another context also reaches, by its own name or by one whose bytes meet it; being inside `critical` changes nothing (ADR 0115) |
| `analysis::recursion` | a cycle in the call graph of the code that runs on the target: a function that reaches itself through calls, directly or through others, in a body the compiler builds for the target that compile time does not alone reach; one error per strongly connected component, naming the functions of one cycle, with a label on each call of it and the cycle in a note; a check that calls the panic function is no call here; a function that only a constant, a static, an array length (written without the `comptime` keyword), a top-level `comptime { }` item, a type function, a compile-time function or a requirement calls is exempt, as a compile-time function is itself; one that only a `comptime` expression calls is not, wherever the expression is written (ADR 0120, 0147, 0149) |
| `analysis::stack-overflow` | the worst-case stack of the program is more than the stack `memory` declares; found by `erebos build` and `--emit=stack`, after code generation, at the `stack` placement, with the bytes of each context and its deepest path in a note; not reported with one of the next two (ADR 0123) |
| `analysis::missing-stack` | a function the stack bound reaches that is naked, holds an `asm` without `nostack`, or is an `extern fn`, and has no `#[stack(N)]`; one error per function, with the path that reaches it in a note (ADR 0122, 0123) |
| `analysis::stack-cycle` | a cycle in the stack bound's graph without its checks: one with a `sym` operand among its edges, or a cycle of calls alone that a part of the bound reaches (one that no part reaches is no error); one error per group of functions that reach each other, with a label on each call or `sym` of the cycle shown and the cycle in a note. The cycle shown is the shortest one through the group's first `sym` operand; for a cycle of calls it is the shortest from its first function, and a second note says how the bound reaches it, with a help (ADR 0123, 0150) |
| `codegen::asm` | an instruction LLVM's assembler rejects, at the `asm` expression with the assembler's message, or without a label when the error exists only in the whole object (a non-local label defined twice by inlining, no register left for the operands) |
| `codegen::llvm` | LLVM rejected the target, or reported an error that is not about inline assembly; an environment problem; or LLVM made a function the program does not have (a specialized copy, an outlined sequence), which the stack bound cannot place (ADR 0123) |
| `link::no-memory-map` | building an executable, or printing its linker script, for a program without a `memory` block |
| `link::region-overflow` | what is placed in a region does not fit in it, found by the linker |

**Diagnostics of `erebos svd`.** The generator reports through the same
diagnostics, with spans into the SVD file. A diagnostic has a severity, an
error or a **warning**: an error stops the generation and nothing is written;
a warning is shown and the module is written. **Only the generator emits
warnings**; the compiler reports errors alone. The codes of the generator are
below, the four warnings marked.

| Code | Meaning |
|------|---------|
| `svd::xml` | a file that is not well-formed XML, with a DTD, or not UTF-8 (without a span, then) |
| `svd::not-svd` | a root element other than `device`, or no `peripherals` |
| `svd::missing-element` | an element SVD requires and no parent supplies: the device's `name`, a peripheral's `name` or `baseAddress`, a register's `name`, `addressOffset` or `size`, a cluster's `name` or `addressOffset`, a field's `name` or bits, an enumerated value with neither `value` nor `isDefault`, an interrupt's `name` or `value` |
| `svd::invalid-number` | a number SVD's syntax does not allow (decimal, `0x`, `#` for binary), one that does not fit where 32 bits are needed (64 for an interrupt's value), a `bitRange` that is not `[msb:lsb]`, a `bitWidth` of 0, an `msb` below the `lsb` |
| `svd::invalid-dim` | a `dim` of 0 or without `dimIncrement`, a `dimIndex` that is no list or range, goes down or has another length than `dim`, a `[%s]` or `%s` missing from a repeated name, a list of more than 65 536 indices |
| `svd::unknown-reference` | a `derivedFrom` naming no element of its kind, or an `alternatePeripheral` naming no peripheral |
| `svd::derived-cycle` | elements deriving from each other |
| `svd::too-large` | a file that passes a limit of the reader: elements more than 32 levels deep (nested or through `derivedFrom`), more than 32 elements waiting on a `derivedFrom`, or more than 262 144 elements copied by `derivedFrom` |
| `svd::invalid-name` | a name with nothing left after its characters are replaced, an empty one included, an interrupt's included; not for an enumerated value |
| `svd::renamed` (warning) | an item renamed because its SVD name has characters no identifier has or starts with a digit, or because another of its scope has its name |
| `svd::not-declared` (warning) | an SVD construct the generated item does not declare: a register of a size other than 8, 16 or 32, `writeOnce`, a reset value or `modifiedWriteValues` on a register without fields, `writeConstraint`, `protection`, `modifiedWriteValues` `clear` or `set`, a reset value that is no variant, an enumerated value with don't-care bits, a duplicate value or no name, two sets on a field, an interrupt left out because another name has its value |
| `svd::invalid-value` (warning) | an `access`, `readAction`, `modifiedWriteValues`, `usage` or `isDefault` whose value SVD does not define, read as absent (as `false` for `isDefault`) |
| `svd::overlap` (warning) | a peripheral sharing bytes with earlier ones that one `over` cannot name |
