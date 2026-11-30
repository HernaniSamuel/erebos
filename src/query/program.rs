//! The MIR of the whole program, assembled from what was lowered: its
//! bodies in their order, what dumps leave out, the interrupt handlers and
//! the vector table.

use std::rc::Rc;

use crate::eval::ConstValue;
use crate::hir::{self, BitStructId, PeripheralId, PeripheralTypeId, StaticId};
use crate::mir::{self, BodyId, DefaultHandler, LeftOut, Mir, VectorTable, VectorWord};
use crate::target::{self, Arch};

use super::{Queries, State};

impl Queries<'_> {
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
        // An instance that the order leaves out, a body in a branch of an `if
        // comptime` that is not taken, has no body (ADR 0143).
        let mut numbers = vec![BodyId::NONE; self.fn_instances.len()];
        for (number, id) in order.iter().enumerate() {
            numbers[id.0 as usize] = BodyId(number as u32);
        }
        let entry = self.fn_body_id(self.hir.entry);
        let panic = self.fn_body_id(self.hir.panic);
        let reset = self.fn_body_id(self.hir.reset);
        let critical_enter = self.fn_body_id(self.hir.critical_enter);
        let critical_exit = self.fn_body_id(self.hir.critical_exit);
        // Each with the number it has until then.
        let (ids, bodies): (Vec<BodyId>, Vec<mir::Body>) = (self.bodies.0.into_iter().enumerate())
            .filter(|&(id, _)| numbers[id] != BodyId::NONE)
            .map(|(id, body)| match body {
                State::Done(Some(body)) => (BodyId(id as u32), Rc::unwrap_or_clone(body)),
                _ => unreachable!("every body of a well-typed program is built"),
            })
            .unzip();
        // The `#[export]` functions of `core` (`runtime`, with a symbol that
        // is no path) but `_start` (ADR 0123).
        let inserted = (ids.iter().zip(&bodies))
            .filter(|&(&id, body)| body.runtime && !body.name.contains('.') && id != reset)
            .map(|(&id, _)| id)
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
    pub(super) fn make_vector_table(&mut self) -> VectorTable {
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
