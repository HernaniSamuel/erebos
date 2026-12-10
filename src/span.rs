//! Source files and byte spans into them. Every later layer refers to source
//! code only through [`Span`].

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(u32);

impl FileId {
    /// Its position among the files of the source map, which numbers them
    /// from 0 in the order they are added.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// A half-open byte range `lo..hi` inside one source file.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    pub file: FileId,
    pub lo: u32,
    pub hi: u32,
}

impl Span {
    pub fn new(file: FileId, lo: usize, hi: usize) -> Self {
        let lo = u32::try_from(lo).expect("source files are limited to 4 GiB");
        let hi = u32::try_from(hi).expect("source files are limited to 4 GiB");
        Span { file, lo, hi }
    }

    /// The smallest span covering both `self` and `other`.
    pub fn to(self, other: Span) -> Span {
        debug_assert_eq!(self.file, other.file);
        Span {
            file: self.file,
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
        }
    }

    pub fn range(self) -> std::ops::Range<usize> {
        self.lo as usize..self.hi as usize
    }
}

// Compact form keeps AST/HIR dumps readable.
impl fmt::Debug for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}..{}", self.lo, self.hi)
    }
}

pub struct SourceFile {
    pub name: String,
    pub text: String,
}

#[derive(Default)]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn add(&mut self, name: impl Into<String>, text: impl Into<String>) -> FileId {
        let id = FileId(u32::try_from(self.files.len()).expect("too many source files"));
        self.files.push(SourceFile {
            name: name.into(),
            text: text.into(),
        });
        id
    }

    pub fn file(&self, id: FileId) -> &SourceFile {
        &self.files[id.0 as usize]
    }

    /// The files, in the order of their ids.
    pub fn files(&self) -> impl Iterator<Item = &SourceFile> {
        self.files.iter()
    }

    pub fn snippet(&self, span: Span) -> &str {
        &self.file(span.file).text[span.range()]
    }

    /// Where the first byte of `span` is, as the panic function is told where
    /// a check is (ADR 0053): the name of its file, its line and its column,
    /// both counted from 1, the column in bytes.
    pub fn location(&self, span: Span) -> (&str, u32, u32) {
        let file = self.file(span.file);
        let bytes = file.text.as_bytes();
        let before = &bytes[..(span.lo as usize).min(bytes.len())];
        let line = before.iter().filter(|&&byte| byte == b'\n').count() as u32 + 1;
        let line_start = before
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(0, |at| at + 1);
        let column = (before.len() - line_start) as u32 + 1;
        (&file.name, line, column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_location_counts_lines_and_byte_columns_from_one() {
        let mut sources = SourceMap::default();
        let file = sources.add("main.ers", "ab\n\r\nx / y\nb\"é\" / z");
        let at = |lo| sources.location(Span::new(file, lo, lo));
        assert_eq!(at(0), ("main.ers", 1, 1));
        assert_eq!(at(2), ("main.ers", 1, 3));
        assert_eq!(at(3), ("main.ers", 2, 1));
        assert_eq!(at(7), ("main.ers", 3, 3));
        // `é` has two bytes, so the `/` after it is at column 7.
        assert_eq!(at(17), ("main.ers", 4, 7));
    }

    #[test]
    fn a_location_past_the_end_of_the_text_is_at_its_end() {
        let mut sources = SourceMap::default();
        let file = sources.add("main.ers", "ab\ncd");
        assert_eq!(
            sources.location(Span::new(file, 100, 100)),
            ("main.ers", 2, 3)
        );
    }
}
