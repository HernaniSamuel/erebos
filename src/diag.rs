//! Compiler diagnostics, rendered with `miette`.
//!
//! Layers push [`Diagnostic`]s into a [`Diagnostics`] sink and keep going
//! where they can, so one run reports as many errors as possible.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use miette::{
    GraphicalReportHandler, GraphicalTheme, LabeledSpan, MietteError, MietteSpanContents,
    SourceCode, SourceSpan, SpanContents,
};

use crate::span::{FileId, SourceFile, SourceMap, Span};

/// How serious a diagnostic is. Only an error stops a run; a warning is
/// reported and the run goes on (ADR 0070).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    /// Stable identifier, e.g. `parser::expected-token`.
    pub code: &'static str,
    pub severity: Severity,
    pub message: String,
    /// The first label is the primary one.
    pub labels: Vec<Label>,
    pub help: Option<Box<str>>,
    /// Facts about the error that are no advice, in the order they were
    /// added, each on its own line after the help.
    pub notes: Vec<String>,
    /// Where the diagnostic comes from in a generic function, if it does
    /// (ADR 0126). Boxed, so that a diagnostic stays small: most have none.
    pub chained: Option<Box<Chained>>,
}

/// The instance of a generic function a diagnostic was found in, and the call
/// it is reported at, if any: what the final pass of [`Diagnostics::into_vec`]
/// gives it the notes of a chain for (ADR 0126).
#[derive(Clone, Debug, Default)]
pub struct Chained {
    /// The symbol of the instance; the notes of its chain are added.
    pub instance: Option<String>,
    /// For a diagnostic reported in a generic function at the call that
    /// would make an instance, that call: the last level of its chain.
    pub through: Option<Span>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Label {
    pub span: Span,
    pub message: String,
}

impl Diagnostic {
    pub fn error(code: &'static str, message: impl Into<String>) -> Self {
        Diagnostic::new(Severity::Error, code, message)
    }

    pub fn warning(code: &'static str, message: impl Into<String>) -> Self {
        Diagnostic::new(Severity::Warning, code, message)
    }

    fn new(severity: Severity, code: &'static str, message: impl Into<String>) -> Self {
        Diagnostic {
            code,
            severity,
            message: message.into(),
            labels: Vec::new(),
            help: None,
            notes: Vec::new(),
            chained: None,
        }
    }

    pub fn label(mut self, span: Span, message: impl Into<String>) -> Self {
        self.labels.push(Label {
            span,
            message: message.into(),
        });
        self
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into().into_boxed_str());
        self
    }

    /// Adds a note after the ones already there.
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    /// Says that the diagnostic was found in the instance whose symbol is
    /// `symbol` (ADR 0126). A symbol that names no instance of a generic
    /// function, as a plain function's, has no chain and changes nothing.
    pub fn in_instance(mut self, symbol: impl Into<String>) -> Self {
        self.chained.get_or_insert_with(Box::default).instance = Some(symbol.into());
        self
    }

    /// Says that the diagnostic belongs to no instance although it is written
    /// in a generic function's code, so that `Diagnostics::tag` leaves it
    /// alone and it gets no chain: one found in whichever instance happened to
    /// reach a limit, which no instance is named for (ADR 0129).
    pub fn unchained(mut self) -> Self {
        self.chained.get_or_insert_with(Box::default);
        self
    }

    /// Says that the diagnostic is reported in a generic function at the call
    /// at `call`, which would make an instance: `note` names that call, and
    /// the call is the last level of the chain of the diagnostic (ADR 0126).
    pub fn through(mut self, call: Span, note: impl Into<String>) -> Self {
        self.chained.get_or_insert_with(Box::default).through = Some(call);
        self.notes.push(note.into());
        self
    }

    /// Whether the diagnostic belongs to an instance already: a pass that
    /// finds the diagnostics of an instance leaves it alone.
    pub fn has_chain(&self) -> bool {
        self.chained.is_some()
    }

    /// The symbol of the instance the diagnostic was found in, if it says.
    pub fn instance(&self) -> Option<&str> {
        self.chained.as_ref()?.instance.as_deref()
    }

    /// The call the diagnostic is reported at, if it is one that would make
    /// an instance.
    pub fn through_call(&self) -> Option<Span> {
        self.chained.as_ref()?.through
    }
}

/// The chain of calls that made an instance of a generic function (ADR 0126).
#[derive(Clone, Debug)]
pub struct Chain {
    /// One note per level, innermost first: ``in `max(bool)`, called at
    /// main.ers:12:18``.
    notes: Vec<Arc<str>>,
    /// The call sites of the levels, outermost first.
    sites: Vec<Span>,
}

impl Chain {
    pub fn new(notes: Vec<Arc<str>>, sites: Vec<Span>) -> Self {
        Chain { notes, sites }
    }
}

/// The chain of every instance, by symbol. Chains exist only once nothing is
/// left to check, and the diagnostics of an instance are found before, so they
/// wait in [`Diagnostics`] for the final pass (ADR 0126).
#[derive(Clone, Debug, Default)]
pub struct Chains {
    by_symbol: HashMap<String, Chain>,
}

impl Chains {
    pub fn insert(&mut self, symbol: String, chain: Chain) {
        self.by_symbol.insert(symbol, chain);
    }
}

/// Adds `byte`, of a message that the program wrote, to `text` as
/// diagnostics show it: printable ASCII as it is, any other byte as `\xNN`
/// (ADR 0031, 0144).
pub fn push_message_byte(text: &mut String, byte: u8) {
    match byte {
        b' '..=b'~' => text.push(char::from(byte)),
        byte => text.push_str(&format!("\\x{byte:02x}")),
    }
}

/// Orders two lists of call sites, outermost first, by file in the order the
/// compiler numbers files, then by offset; a list that is a prefix of the
/// other comes first (ADR 0126).
pub fn cmp_sites(a: &[Span], b: &[Span]) -> Ordering {
    let key = |site: &Span| (site.file, site.lo);
    a.iter().map(key).cmp(b.iter().map(key))
}

#[derive(Default, Debug)]
pub struct Diagnostics {
    list: Vec<Diagnostic>,
    /// The chains of the instances, once known (ADR 0126).
    chains: Option<Chains>,
    /// The diagnostics of the list that are candidates for a report made
    /// once, by their number in it ([`Diagnostics::push_candidate`]).
    candidates: HashMap<usize, Candidate>,
}

/// What a candidate is one of, and where it comes among the others.
#[derive(Clone, Copy, Debug)]
struct Candidate {
    report: usize,
    rank: (u8, usize),
}

impl Diagnostics {
    pub fn push(&mut self, diag: Diagnostic) {
        self.list.push(diag);
    }

    /// Pushes `diag` as one candidate for the report numbered `report` among
    /// those of its code: a report to be shown once, for which a place that
    /// comes earlier may be found after a later one, since the order that
    /// layers run in depends on what is needed first. Of the candidates for
    /// one report, the final pass keeps the one of the least `rank`. Until
    /// then each counts as any diagnostic does.
    pub fn push_candidate(&mut self, diag: Diagnostic, report: usize, rank: (u8, usize)) {
        let candidate = Candidate { report, rank };
        self.candidates.insert(self.list.len(), candidate);
        self.list.push(diag);
    }

    /// Whether any diagnostic is an error; warnings do not count.
    pub fn has_errors(&self) -> bool {
        self.list
            .iter()
            .any(|diag| diag.severity == Severity::Error)
    }

    /// The number of diagnostics, errors and warnings both.
    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Drops the diagnostics after the first `len`: what a lookup that is
    /// only a probe reported.
    pub fn truncate(&mut self, len: usize) {
        self.list.truncate(len);
        self.candidates.retain(|&at, _| at < len);
    }

    /// Gives `help` to the diagnostics after the first `from`, in place of
    /// the one they have: what a lookup reported, for a caller that knows
    /// more about why than the lookup does.
    pub fn set_help_from(&mut self, from: usize, help: &str) {
        for diag in &mut self.list[from..] {
            diag.help = Some(help.into());
        }
    }

    pub fn append(&mut self, other: Diagnostics) {
        let before = self.list.len();
        let moved = other.candidates.into_iter();
        self.candidates
            .extend(moved.map(|(at, candidate)| (before + at, candidate)));
        self.list.extend(other.list);
        if other.chains.is_some() {
            self.chains = other.chains;
        }
    }

    /// Makes `chains` the chains of the instances, for the final pass of
    /// [`Diagnostics::into_vec`] (ADR 0126).
    pub fn set_chains(&mut self, chains: Chains) {
        self.chains = Some(chains);
    }

    /// Says that the diagnostics from number `from` on whose primary label
    /// lies within `within` and that belong to no instance yet were found in
    /// the instance with the symbol `symbol` (ADR 0126): what the checking of
    /// one instance of a generic function found, which it reports in the
    /// function's code.
    pub fn tag(&mut self, from: usize, within: Span, symbol: &str) {
        for diag in &mut self.list[from..] {
            let inside = diag.labels.first().is_some_and(|label| {
                label.span.file == within.file
                    && label.span.lo >= within.lo
                    && label.span.hi <= within.hi
            });
            if inside && !diag.has_chain() {
                diag.chained.get_or_insert_with(Box::default).instance = Some(symbol.to_owned());
            }
        }
    }

    /// The diagnostics as they are shown (ADR 0028, 0126): the final pass.
    /// It adds to each diagnostic of an instance the notes of the instance's
    /// chain; it removes a diagnostic that another instance found alike (same
    /// code, message and labels), keeping the one whose chain comes first;
    /// and it orders them by the position of their primary label, unlabeled
    /// ones last. Diagnostics of non-generic code at one position keep their
    /// order of emission; those of instances come after them, ordered by
    /// chain, then by message. Layers run on demand, so the order of
    /// emission depends on the schedule; this order does not. Last, of the
    /// candidates for one report ([`Diagnostics::push_candidate`]) it keeps
    /// the one of the least rank, and of those of that rank the first in this
    /// order.
    pub fn into_vec(self) -> Vec<Diagnostic> {
        let chains = self.chains.unwrap_or_default();
        let mut entries: Vec<Entry> = Vec::new();
        let mut kept: HashMap<(&'static str, bool, String, Vec<Label>), usize> = HashMap::new();
        for (at, mut diag) in self.list.into_iter().enumerate() {
            let candidate = self.candidates.get(&at).copied();
            let chain = (diag.instance()).and_then(|symbol| chains.by_symbol.get(symbol));
            if chain.is_none() && diag.through_call().is_none() {
                entries.push(Entry {
                    diag,
                    sites: None,
                    candidate,
                });
                continue;
            }
            let mut sites = Vec::new();
            if let Some(chain) = chain {
                diag.notes
                    .extend(chain.notes.iter().map(|note| note.to_string()));
                sites.extend(chain.sites.iter().copied());
            }
            sites.extend(diag.through_call());
            let same = (
                diag.code,
                diag.severity == Severity::Error,
                diag.message.clone(),
                diag.labels.clone(),
            );
            let entry = Entry {
                diag,
                sites: Some(sites),
                candidate,
            };
            match kept.get(&same) {
                Some(&first) => {
                    let sites = entry.sites.as_deref().unwrap_or_default();
                    let first_sites = entries[first].sites.as_deref().unwrap_or_default();
                    if cmp_sites(sites, first_sites) == Ordering::Less {
                        entries[first] = entry;
                    }
                }
                None => {
                    kept.insert(same, entries.len());
                    entries.push(entry);
                }
            }
        }
        let at = |diag: &Diagnostic| {
            let at = (diag.labels.first()).map(|label| (label.span.file, label.span.lo));
            (at.is_none(), at)
        };
        entries.sort_by(|a, b| {
            at(&a.diag)
                .cmp(&at(&b.diag))
                .then(a.sites.is_some().cmp(&b.sites.is_some()))
                .then_with(|| match (&a.sites, &b.sites) {
                    (Some(x), Some(y)) => cmp_sites(x, y)
                        .then_with(|| a.diag.message.cmp(&b.diag.message))
                        .then_with(|| cmp_rest(&a.diag, &b.diag)),
                    _ => Ordering::Equal,
                })
        });
        // The least rank of the candidates for each report that has some; the
        // first of that rank takes it, and no other is shown.
        let mut least: HashMap<(&'static str, usize), Option<(u8, usize)>> = HashMap::new();
        for entry in &entries {
            if let Some(Candidate { report, rank }) = entry.candidate {
                let least = least.entry((entry.diag.code, report)).or_default();
                *least = Some(least.map_or(rank, |least| least.min(rank)));
            }
        }
        entries.retain(|entry| {
            let Some(Candidate { report, rank }) = entry.candidate else {
                return true;
            };
            (least.get_mut(&(entry.diag.code, report)))
                .is_some_and(|least| least.take_if(|least| *least == rank).is_some())
        });
        entries.into_iter().map(|entry| entry.diag).collect()
    }
}

/// A diagnostic in the final pass of [`Diagnostics::into_vec`].
struct Entry {
    diag: Diagnostic,
    /// If it is an instance's, its chain's call sites, outermost first.
    sites: Option<Vec<Span>>,
    candidate: Option<Candidate>,
}

/// What orders two diagnostics of instances with the same chain and message,
/// so that no tie falls back to the order of emission, which follows the
/// schedule (ADR 0126): the other labels (file, offset, end, message), then the
/// code, the help and the notes.
fn cmp_rest(a: &Diagnostic, b: &Diagnostic) -> Ordering {
    let labels = |d: &Diagnostic| {
        (d.labels.iter().skip(1))
            .map(|l| (l.span.file, l.span.lo, l.span.hi, l.message.clone()))
            .collect::<Vec<_>>()
    };
    labels(a)
        .cmp(&labels(b))
        .then_with(|| a.code.cmp(b.code))
        .then_with(|| a.help.cmp(&b.help))
        .then_with(|| a.notes.cmp(&b.notes))
}

/// Renders diagnostics as text. `color: false` gives stable output for tests.
pub fn render(diags: &[Diagnostic], sources: &SourceMap, color: bool) -> String {
    let mut out = String::new();
    for diag in diags {
        let theme = if color {
            GraphicalTheme::unicode()
        } else {
            GraphicalTheme::unicode_nocolor()
        };
        let mut handler = GraphicalReportHandler::new_themed(theme).with_width(100);
        // `miette` has no note; its footer, shown after the help, is the
        // nearest thing, and is set per diagnostic, one note per line.
        if !diag.notes.is_empty() {
            handler = handler.with_footer(diag.notes.join(
                "
",
            ));
        }
        let report = WithSource {
            diag,
            files: Files::new(diag, sources),
        };
        handler
            .render_report(&mut out, &report)
            .expect("writing to a String cannot fail");
    }
    out
}

/// The files a diagnostic's labels point into, as one source for `miette`,
/// which takes one per diagnostic: each file sits at an offset of its own,
/// one byte past the end of the one before, and a span is read, with its
/// lines, columns and name, from the file it falls in. A span over two
/// files reads nothing, so `miette` never joins the labels of two files
/// into one snippet; each file gets its own, under its name. `miette`
/// shows snippets by offset, so the file of the primary label comes
/// first, then the others in the order of their ids.
struct Files<'a> {
    /// Each file with its offset.
    files: Vec<(FileId, usize, &'a SourceFile)>,
}

impl<'a> Files<'a> {
    fn new(diag: &Diagnostic, sources: &'a SourceMap) -> Self {
        let primary = diag.labels.first().map(|l| l.span.file);
        let mut ids: Vec<FileId> = diag.labels.iter().map(|l| l.span.file).collect();
        ids.sort_by_key(|&id| (Some(id) != primary, id));
        ids.dedup();
        let mut start = 0;
        let files = ids
            .into_iter()
            .map(|id| {
                let file = sources.file(id);
                let entry = (id, start, file);
                start += file.text.len() + 1;
                entry
            })
            .collect();
        Files { files }
    }

    fn span(&self, span: Span) -> SourceSpan {
        let start = self
            .files
            .iter()
            .find(|(id, ..)| *id == span.file)
            .map(|&(_, start, _)| start)
            .expect("every label's file is among the files");
        (start + span.lo as usize, (span.hi - span.lo) as usize).into()
    }
}

impl SourceCode for Files<'_> {
    fn read_span<'b>(
        &'b self,
        span: &SourceSpan,
        context_lines_before: usize,
        context_lines_after: usize,
    ) -> Result<Box<dyn SpanContents<'b> + 'b>, MietteError> {
        let (start, file) = self
            .files
            .iter()
            .map(|&(_, start, file)| (start, file))
            .find(|&(start, file)| {
                span.offset() >= start && span.offset() + span.len() <= start + file.text.len()
            })
            .ok_or(MietteError::OutOfBounds)?;
        let local = SourceSpan::from((span.offset() - start, span.len()));
        let contents =
            file.text
                .as_str()
                .read_span(&local, context_lines_before, context_lines_after)?;
        Ok(Box::new(MietteSpanContents::new_named(
            file.name.clone(),
            contents.data(),
            (start + contents.span().offset(), contents.span().len()).into(),
            contents.line(),
            contents.column(),
            contents.line_count(),
        )))
    }
}

/// Attaches source text to a diagnostic for `miette` rendering.
struct WithSource<'a> {
    diag: &'a Diagnostic,
    files: Files<'a>,
}

impl fmt::Debug for WithSource<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.diag, f)
    }
}

impl fmt::Display for WithSource<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.diag.message)
    }
}

impl std::error::Error for WithSource<'_> {}

impl miette::Diagnostic for WithSource<'_> {
    fn code<'a>(&'a self) -> Option<Box<dyn fmt::Display + 'a>> {
        Some(Box::new(self.diag.code))
    }

    /// `miette` draws a warning with its own glyph (and color).
    fn severity(&self) -> Option<miette::Severity> {
        Some(match self.diag.severity {
            Severity::Error => miette::Severity::Error,
            Severity::Warning => miette::Severity::Warning,
        })
    }

    fn help<'a>(&'a self) -> Option<Box<dyn fmt::Display + 'a>> {
        self.diag
            .help
            .as_ref()
            .map(|h| Box::new(h) as Box<dyn fmt::Display>)
    }

    fn source_code(&self) -> Option<&dyn miette::SourceCode> {
        (!self.files.files.is_empty()).then_some(&self.files as &dyn miette::SourceCode)
    }

    fn labels(&self) -> Option<Box<dyn Iterator<Item = LabeledSpan> + '_>> {
        if self.diag.labels.is_empty() {
            return None;
        }
        let labels = self.diag.labels.iter().enumerate().map(|(i, l)| {
            let text = (!l.message.is_empty()).then(|| l.message.clone());
            let span = self.files.span(l.span);
            if i == 0 {
                LabeledSpan::new_primary_with_span(text, span)
            } else {
                LabeledSpan::new_with_span(text, span)
            }
        });
        Some(Box::new(labels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_come_out_in_source_order() {
        let mut sources = SourceMap::default();
        let file = sources.add("test.ers", "fn main() {}\n");
        let mut diags = Diagnostics::default();
        diags.push(Diagnostic::error("test::unlabeled", "no position"));
        diags.push(Diagnostic::error("test::late", "late").label(Span::new(file, 9, 10), ""));
        diags.push(Diagnostic::error("test::early", "early").label(Span::new(file, 3, 7), ""));
        diags.push(Diagnostic::error("test::early-too", "same").label(Span::new(file, 3, 4), ""));
        let codes: Vec<_> = diags.into_vec().iter().map(|d| d.code).collect();
        assert_eq!(
            codes,
            [
                "test::early",
                "test::early-too",
                "test::late",
                "test::unlabeled"
            ]
        );
    }

    /// Of the candidates for one report, the one of the least rank is shown,
    /// whatever order they were pushed in, and of two of that rank the first
    /// by position; every candidate counts until the final pass, and those of
    /// another report or of another code are apart.
    #[test]
    fn one_candidate_of_a_report_is_shown() {
        let mut sources = SourceMap::default();
        let file = sources.add("test.ers", "fn main() {}\n");
        let diag =
            |code, at: usize| Diagnostic::error(code, "once").label(Span::new(file, at, 12), "");
        let candidates = [
            ("test::a", 0, (1, 0), 1),
            ("test::a", 0, (0, 7), 5),
            ("test::a", 0, (0, 3), 9),
            ("test::a", 0, (0, 3), 8),
            ("test::a", 1, (2, 0), 2),
            ("test::b", 0, (2, 0), 3),
            ("test::probe", 0, (0, 0), 7),
        ];
        let reversed: Vec<_> = candidates.iter().rev().copied().collect();
        for order in [candidates.to_vec(), reversed] {
            let mut diags = Diagnostics::default();
            diags.push(diag("test::other", 0));
            // They move with the list, and go with what is dropped from it:
            // what is kept of the probe would take the later `test::probe`
            // for a candidate, and drop it.
            let mut other = Diagnostics::default();
            for (code, report, rank, at) in order {
                other.push_candidate(diag(code, at), report, rank);
            }
            let kept = other.len();
            other.push_candidate(diag("test::probe", 4), 0, (1, 0));
            other.truncate(kept);
            diags.append(other);
            diags.push(diag("test::probe", 6));
            assert_eq!(diags.len(), 2 + candidates.len());
            let shown: Vec<_> = (diags.into_vec().iter())
                .map(|d| (d.code, d.labels[0].span.lo))
                .collect();
            assert_eq!(
                shown,
                [
                    ("test::other", 0),
                    ("test::a", 2),
                    ("test::b", 3),
                    ("test::probe", 6),
                    ("test::probe", 7),
                    ("test::a", 8),
                ]
            );
        }
    }

    #[test]
    fn renders_code_message_label_and_help() {
        let mut sources = SourceMap::default();
        let file = sources.add("test.ers", "fn main() {}\n");
        let diag = Diagnostic::error("test::example", "something is wrong")
            .label(Span::new(file, 3, 7), "here")
            .help("try something else");

        let out = render(&[diag], &sources, false);

        assert!(out.contains("test::example"), "{out}");
        assert!(out.contains("something is wrong"), "{out}");
        assert!(out.contains("here"), "{out}");
        assert!(out.contains("try something else"), "{out}");
        assert!(out.contains("test.ers:1:4"), "{out}");
    }

    /// A note is shown after the help, and only on the diagnostic that has one.
    #[test]
    fn a_note_is_shown_after_the_help_of_its_own_diagnostic() {
        let mut sources = SourceMap::default();
        let file = sources.add(
            "test.ers",
            "fn main() {}
",
        );
        let with = Diagnostic::error("test::example", "something is wrong")
            .label(Span::new(file, 3, 7), "here")
            .help("try something else")
            .note("the cycle: a -> b");
        let without =
            Diagnostic::error("test::other", "another").label(Span::new(file, 3, 7), "here");

        let out = render(&[with, without], &sources, false);

        let help = out.find("try something else").expect(&out);
        let note = out.find("the cycle: a -> b").expect(&out);
        assert!(note > help, "{out}");
        assert_eq!(out.matches("the cycle").count(), 1, "{out}");
    }

    /// Notes are shown in the order they were added, one per line, after
    /// the help.
    #[test]
    fn several_notes_are_shown_in_order_one_per_line_after_the_help() {
        let mut sources = SourceMap::default();
        let file = sources.add(
            "test.ers",
            "fn main() {}
",
        );
        let diag = Diagnostic::error("test::example", "something is wrong")
            .label(Span::new(file, 3, 7), "here")
            .help("try something else")
            .note("first note")
            .note("second note");
        assert_eq!(diag.notes, ["first note", "second note"]);

        let out = render(&[diag], &sources, false);

        let help = out.find("try something else").expect(&out);
        let first = out.find("first note").expect(&out);
        let second = out.find("second note").expect(&out);
        assert!(help < first && first < second, "{out}");
        let lines: Vec<_> = out.lines().collect();
        let on = |text: &str| lines.iter().position(|l| l.contains(text)).unwrap();
        assert_eq!(on("second note"), on("first note") + 1, "{out}");
        assert_eq!(out.matches("first note").count(), 1, "{out}");
    }

    /// A file with 30 bytes and the chains of two instances, `f(1)` called
    /// at byte 20 and `f(2)` called at byte 10 (ADR 0126).
    fn two_instances() -> (Span, Span, Span, Chains) {
        let mut sources = SourceMap::default();
        let file = sources.add("test.ers", "0123456789012345678901234567890");
        let (error, first, second) = (
            Span::new(file, 1, 2),
            Span::new(file, 20, 21),
            Span::new(file, 10, 11),
        );
        let mut chains = Chains::default();
        let note = |text: &str| -> Arc<str> { Arc::from(text) };
        chains.insert(
            "f(1)".to_owned(),
            Chain::new(vec![note("in `f(1)`, called at 20")], vec![first]),
        );
        chains.insert(
            "f(2)".to_owned(),
            Chain::new(vec![note("in `f(2)`, called at 10")], vec![second]),
        );
        (error, first, second, chains)
    }

    /// The final pass adds the notes of the chain of the instance a
    /// diagnostic was found in, after the notes it has.
    #[test]
    fn the_final_pass_adds_the_notes_of_the_chain() {
        let (error, _, _, chains) = two_instances();
        let mut diags = Diagnostics::default();
        diags.set_chains(chains);
        diags.push(
            Diagnostic::error("test::a", "wrong")
                .label(error, "here")
                .note("its own note")
                .in_instance("f(1)"),
        );
        // Another symbol has no chain and nothing is added.
        diags.push(
            Diagnostic::error("test::b", "wrong too")
                .label(error, "here")
                .in_instance("g"),
        );

        let found = diags.into_vec();

        // The one without a chain comes first at a position.
        assert!(found[0].notes.is_empty());
        assert_eq!(found[1].notes, ["its own note", "in `f(1)`, called at 20"]);
    }

    /// Two instances that find the same diagnostic report it once, with the
    /// chain that comes first, whichever was found first.
    #[test]
    fn the_same_diagnostic_of_two_instances_is_reported_once_with_the_first_chain() {
        for flipped in [false, true] {
            let (error, _, _, chains) = two_instances();
            let mut diags = Diagnostics::default();
            diags.set_chains(chains);
            let mut found = vec![
                Diagnostic::error("test::a", "wrong")
                    .label(error, "here")
                    .in_instance("f(1)"),
                Diagnostic::error("test::a", "wrong")
                    .label(error, "here")
                    .in_instance("f(2)"),
            ];
            if flipped {
                found.reverse();
            }
            for diag in found {
                diags.push(diag);
            }

            let found = diags.into_vec();

            assert_eq!(found.len(), 1);
            assert_eq!(found[0].notes, ["in `f(2)`, called at 10"]);
        }
    }

    /// Diagnostics that differ in message or label are kept, and ones of no
    /// instance are never merged.
    #[test]
    fn only_identical_diagnostics_of_instances_are_merged() {
        let (error, first, _, chains) = two_instances();
        let mut diags = Diagnostics::default();
        diags.set_chains(chains);
        for message in ["wrong", "wrong"] {
            diags.push(Diagnostic::error("test::plain", message).label(error, "here"));
        }
        diags.push(
            Diagnostic::error("test::a", "wrong")
                .label(error, "here")
                .in_instance("f(1)"),
        );
        diags.push(
            Diagnostic::error("test::a", "wrong")
                .label(error, "there")
                .in_instance("f(2)"),
        );
        diags.push(
            Diagnostic::error("test::a", "other")
                .label(error, "here")
                .in_instance("f(2)"),
        );
        // Identical to the first of them, though reported at a call: merged
        // with it, keeping the chain that comes first, which is the call's.
        diags.push(
            Diagnostic::error("test::a", "wrong")
                .label(error, "here")
                .through(first, "at the call"),
        );

        assert_eq!(diags.into_vec().len(), 5);
    }

    /// At one position the diagnostics of non-generic code keep their order of
    /// emission and come first; those of instances follow, ordered by chain,
    /// then by message, whatever order they were found in.
    #[test]
    fn at_one_position_instances_are_ordered_by_chain_then_message() {
        let (error, first, _, chains) = two_instances();
        for flipped in [false, true] {
            let mut diags = Diagnostics::default();
            diags.set_chains(chains.clone());
            let mut found = vec![
                // Chain `[20]`.
                Diagnostic::error("test::i", "a message that sorts first")
                    .label(error, "")
                    .in_instance("f(1)"),
                // Chain `[10]`, which comes first.
                Diagnostic::error("test::i", "z message that sorts last")
                    .label(error, "")
                    .in_instance("f(2)"),
                // Chain `[10]` too, from the same instance: by message.
                Diagnostic::error("test::i", "a message that sorts before the other")
                    .label(error, "")
                    .in_instance("f(2)"),
                // At a call: chain `[20]` as `f(1)`'s, by message.
                Diagnostic::error("test::i", "b call")
                    .label(error, "")
                    .through(first, "at the call"),
            ];
            if flipped {
                found.reverse();
            }
            diags.push(Diagnostic::error("test::plain", "plain 1").label(error, ""));
            for diag in found {
                diags.push(diag);
            }
            diags.push(Diagnostic::error("test::plain", "plain 2").label(error, ""));

            let messages: Vec<String> = diags.into_vec().into_iter().map(|d| d.message).collect();

            assert_eq!(
                messages,
                [
                    "plain 1",
                    "plain 2",
                    "a message that sorts before the other",
                    "z message that sorts last",
                    "a message that sorts first",
                    "b call",
                ]
            );
        }
    }

    /// Chains are compared call site by call site from the outermost, by file
    /// and offset; a chain that is a prefix of another comes first.
    #[test]
    fn call_sites_are_compared_from_the_outermost() {
        let mut sources = SourceMap::default();
        let a = sources.add("a.ers", "0123456789");
        let b = sources.add("b.ers", "0123456789");
        let at = |file, lo| Span::new(file, lo, lo + 1);
        assert_eq!(cmp_sites(&[at(a, 5)], &[at(b, 1)]), Ordering::Less);
        assert_eq!(
            cmp_sites(&[at(a, 2), at(a, 9)], &[at(a, 3)]),
            Ordering::Less
        );
        assert_eq!(
            cmp_sites(&[at(a, 2)], &[at(a, 2), at(a, 1)]),
            Ordering::Less
        );
        assert_eq!(cmp_sites(&[at(a, 2)], &[at(a, 2)]), Ordering::Equal);
    }

    /// `tag` marks the diagnostics from a point on that lie in a function's
    /// code and have no instance yet; `append` keeps the chains.
    #[test]
    fn tag_marks_what_lies_in_the_function_and_has_no_instance_yet() {
        let (error, _, _, chains) = two_instances();
        let mut sources = SourceMap::default();
        let file = sources.add("test.ers", "0123456789012345678901234567890");
        assert_eq!(file, error.file);
        let mut diags = Diagnostics::default();
        diags.push(Diagnostic::error("test::before", "x").label(error, ""));
        diags.push(Diagnostic::error("test::in", "x").label(error, ""));
        diags.push(Diagnostic::error("test::outside", "x").label(Span::new(file, 25, 26), ""));
        diags.push(
            Diagnostic::error("test::other", "x")
                .label(error, "")
                .in_instance("g"),
        );
        // Written in the function, but of no instance.
        diags.push(
            Diagnostic::error("test::unchained", "x")
                .label(error, "")
                .unchained(),
        );

        diags.tag(1, Span::new(file, 0, 10), "f(1)");

        let mut all = Diagnostics::default();
        let mut with_chains = Diagnostics::default();
        with_chains.set_chains(chains);
        all.append(diags);
        all.append(with_chains);
        let found = all.into_vec();
        let instance = |code: &str| {
            found
                .iter()
                .find(|d| d.code == code)
                .and_then(|d| d.instance().map(str::to_owned))
        };
        assert_eq!(instance("test::before"), None);
        assert_eq!(instance("test::in").as_deref(), Some("f(1)"));
        assert_eq!(instance("test::outside"), None);
        assert_eq!(instance("test::other").as_deref(), Some("g"));
        assert_eq!(instance("test::unchained"), None);
        // The chains arrived with `append`: the notes were added.
        let tagged = found.iter().find(|d| d.code == "test::in").unwrap();
        assert_eq!(tagged.notes, ["in `f(1)`, called at 20"]);
    }

    #[test]
    fn warnings_are_not_errors() {
        let mut diags = Diagnostics::default();
        diags.push(Diagnostic::warning("test::warn", "careful"));
        assert!(!diags.has_errors());
        assert_eq!(diags.len(), 1);
        assert!(!diags.is_empty());

        diags.push(Diagnostic::error("test::error", "wrong"));
        assert!(diags.has_errors());
        assert_eq!(diags.len(), 2);

        let mut only_errors = Diagnostics::default();
        only_errors.push(Diagnostic::error("test::error", "wrong"));
        assert!(only_errors.has_errors());
    }

    #[test]
    fn a_warning_renders_with_the_warning_glyph() {
        let mut sources = SourceMap::default();
        let file = sources.add("test.ers", "fn main() {}\n");
        let warning = Diagnostic::warning("test::example", "something is odd")
            .label(Span::new(file, 3, 7), "here")
            .help("try something else");
        let error = Diagnostic::error("test::example", "something is odd")
            .label(Span::new(file, 3, 7), "here");

        let out = render(&[warning], &sources, false);

        assert!(out.contains("test::example"), "{out}");
        assert!(out.contains("⚠ something is odd"), "{out}");
        assert!(!out.contains('×'), "{out}");
        assert!(out.contains("something is odd"), "{out}");
        assert!(out.contains("here"), "{out}");
        assert!(out.contains("try something else"), "{out}");
        assert!(out.contains("test.ers:1:4"), "{out}");
        let out = render(&[error], &sources, false);
        assert!(out.contains("× something is odd"), "{out}");
        assert!(!out.contains('⚠'), "{out}");
    }

    /// Each label is shown in its own file, with that file's lines, even
    /// where the lines of the two files would overlap.
    #[test]
    fn renders_labels_in_several_files() {
        let mut sources = SourceMap::default();
        let main = sources.add("main.ers", "fn main() {}\nfn other() {}\n");
        let module = sources.add("a/b.ers", "const X: u8 = 1;\n");
        let diag = Diagnostic::error("test::example", "two files")
            .label(Span::new(main, 16, 21), "used here")
            .label(Span::new(module, 6, 7), "declared here");

        let out = render(&[diag], &sources, false);

        assert!(out.contains("╭─[main.ers:2:4]"), "{out}");
        assert!(out.contains("╭─[a/b.ers:1:7]"), "{out}");
        assert!(out.contains(" 2 │ fn other() {}"), "{out}");
        assert!(out.contains(" 1 │ const X: u8 = 1;"), "{out}");
        let main_at = out.find("main.ers").unwrap();
        assert!(out.find("a/b.ers").unwrap() > main_at, "{out}");
    }

    /// The snippet of the primary label comes first, even when its file
    /// comes after another label's.
    #[test]
    fn renders_the_primary_file_first() {
        let mut sources = SourceMap::default();
        let main = sources.add(
            "main.ers",
            "fn main() {}
",
        );
        let module = sources.add(
            "m.ers",
            "const X: u8 = 1;
",
        );
        let diag = Diagnostic::error("test::example", "two files")
            .label(Span::new(module, 6, 7), "failed here")
            .label(Span::new(main, 3, 7), "called here");

        let out = render(&[diag], &sources, false);

        let module_at = out.find("╭─[m.ers:1:7]").expect(&out);
        assert!(
            out.find("╭─[main.ers:1:4]").expect(&out) > module_at,
            "{out}"
        );
    }
}
