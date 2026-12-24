//! Data files: their contents, and what is known about them before any page
//! is written.

use std::borrow::Cow;
use std::collections::BTreeMap;

use hotfoil_syntax::{MAX_SOURCE_BYTES, Span};
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::check::is_number;
use crate::report::Reporter;

/// A value in a data file.
#[derive(Clone, Debug)]
pub(crate) enum Data<'s> {
    /// Text, or a date or time as it was written.
    Text(Cow<'s, str>),
    /// A number as it was written, so that `4.50` stays `4.50`.
    Number(Cow<'s, str>),
    Bool(bool),
    List(Vec<Data<'s>>),
    Table(Table<'s>),
}

pub(crate) type Table<'s> = BTreeMap<Cow<'s, str>, Data<'s>>;

/// A set of kinds of value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Kinds(u8);

impl Kinds {
    pub(crate) const STRING: Self = Self(1);
    pub(crate) const URL: Self = Self(1 << 1);
    pub(crate) const NUMBER: Self = Self(1 << 2);
    pub(crate) const BOOL: Self = Self(1 << 3);
    pub(crate) const LIST: Self = Self(1 << 4);
    pub(crate) const TABLE: Self = Self(1 << 5);
    /// What can be written out as text.
    pub(crate) const TEXT: Self = Self::STRING.or(Self::URL).or(Self::NUMBER);

    pub(crate) const fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) const fn overlaps(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// For messages, such as `string` or `number or list`.
    pub(crate) fn name(self) -> String {
        let names = [
            // Text from a data file can be used as either.
            (Self::STRING, "string"),
            (Self::URL, "url"),
            (Self::NUMBER, "number"),
            (Self::BOOL, "bool"),
            (Self::LIST, "list"),
            (Self::TABLE, "table"),
        ];
        let names: Vec<_> = names
            .iter()
            .filter(|(kind, _)| self.overlaps(*kind))
            .filter(|(kind, _)| *kind != Self::URL || !self.overlaps(Self::STRING))
            .map(|(_, name)| *name)
            .collect();
        names.join(" or ")
    }
}

/// What a value can look like. The items of a list share one shape, so a field
/// is known if at least one item has it.
#[derive(Debug, Default)]
pub(crate) struct Shape<'s> {
    pub(crate) kinds: Kinds,
    pub(crate) fields: BTreeMap<Cow<'s, str>, Shape<'s>>,
    /// The items, if this can be a list with any in it.
    pub(crate) items: Option<Box<Shape<'s>>>,
}

impl<'s> Shape<'s> {
    pub(crate) fn of(data: &Data<'s>) -> Self {
        let mut shape = Self::default();
        shape.add(data);
        shape
    }

    /// Recursion is bounded, because the TOML parser limits nesting.
    fn add(&mut self, data: &Data<'s>) {
        self.kinds = self.kinds.or(data.kind());
        match data {
            Data::List(items) => {
                for item in items {
                    self.items.get_or_insert_default().add(item);
                }
            }
            Data::Table(table) => {
                for (key, value) in table {
                    if let Some(field) = self.fields.get_mut(key) {
                        field.add(value);
                    } else {
                        self.fields.insert(key.clone(), Shape::of(value));
                    }
                }
            }
            _ => {}
        }
    }
}

impl<'s> Data<'s> {
    pub(crate) fn kind(&self) -> Kinds {
        match self {
            Self::Text(_) => Kinds::STRING.or(Kinds::URL),
            Self::Number(_) => Kinds::NUMBER,
            Self::Bool(_) => Kinds::BOOL,
            Self::List(_) => Kinds::LIST,
            Self::Table(_) => Kinds::TABLE,
        }
    }

    fn read(value: Spanned<DeValue<'s>>, report: &mut Reporter) -> Self {
        let span = value.span();
        match value.into_inner() {
            DeValue::String(text) => Self::Text(text),
            DeValue::Boolean(on) => Self::Bool(on),
            DeValue::Datetime(date) => Self::Text(Cow::Owned(date.to_string())),
            DeValue::Integer(number) => {
                Self::number(number.as_str(), number.radix() == 10, span, report)
            }
            DeValue::Float(number) => Self::number(number.as_str(), true, span, report),
            DeValue::Array(items) => {
                Self::List(items.into_iter().map(|v| Self::read(v, report)).collect())
            }
            DeValue::Table(table) => Self::Table(read_table(table, report)),
        }
    }

    fn number(
        text: &str,
        decimal: bool,
        span: std::ops::Range<usize>,
        report: &mut Reporter,
    ) -> Self {
        let text = text.strip_prefix('+').unwrap_or(text);
        if !decimal || !is_number(text) {
            report
                .report(
                    to_span(span),
                    "this kind of number cannot be shown on a page",
                )
                .help("write it with digits only, or as text in quotes");
        }
        Self::Number(Cow::Owned(text.to_owned()))
    }
}

fn read_table<'s>(table: DeTable<'s>, report: &mut Reporter) -> Table<'s> {
    table
        .into_iter()
        .map(|(key, value)| (key.into_inner(), Data::read(value, report)))
        .collect()
}

/// A table and where its keys are.
pub(crate) struct ParsedTable<'s> {
    pub(crate) values: Table<'s>,
    pub(crate) keys: BTreeMap<Cow<'s, str>, Span>,
}

/// Parses TOML that starts at `offset` in its file. Returns `None` after
/// reporting that it is not valid.
pub(crate) fn parse_table<'s>(
    source: &'s str,
    offset: usize,
    report: &mut Reporter,
) -> Option<ParsedTable<'s>> {
    let mut inner = Reporter::default();
    let table = match DeTable::parse(source) {
        Ok(table) => table.into_inner(),
        Err(error) => {
            let span = error.span().unwrap_or_default();
            let at = to_span(span.start + offset..span.end + offset);
            report.report(at, error.message());
            return None;
        }
    };
    let mut keys = BTreeMap::new();
    let mut values = Table::new();
    for (key, value) in table {
        let span = key.span();
        let key = key.into_inner();
        keys.insert(key.clone(), to_span(span.start + offset..span.end + offset));
        values.insert(key, Data::read(value, &mut inner));
    }
    for problem in inner.finish() {
        let span = problem.span;
        let offset = offset as u32;
        let at = Span::new(span.start + offset, span.end + offset);
        let report = report.report(at, problem.message);
        if let Some(help) = problem.help {
            report.help(help);
        }
    }
    Some(ParsedTable { values, keys })
}

/// A parsed data file.
pub(crate) struct DataFile<'s> {
    pub(crate) path: &'s str,
    pub(crate) source: &'s str,
    pub(crate) values: Table<'s>,
    /// The shapes of `values`, by the same keys.
    pub(crate) shapes: BTreeMap<Cow<'s, str>, Shape<'s>>,
    /// Whether it could be read. If not, everything looks missing.
    pub(crate) parsed: bool,
    pub(crate) report: Reporter,
}

impl<'s> DataFile<'s> {
    pub(crate) fn new(path: &'s str, source: &'s str) -> Self {
        let mut report = Reporter::default();
        let table = if source.len() > MAX_SOURCE_BYTES {
            report.report(Span::new(0, 0), "data file is larger than 4 MiB");
            None
        } else {
            parse_table(source, 0, &mut report)
        };
        let parsed = table.is_some();
        let values = table.map(|table| table.values).unwrap_or_default();
        let shapes = values
            .iter()
            .map(|(key, value)| (key.clone(), Shape::of(value)))
            .collect();
        Self {
            path,
            source,
            values,
            shapes,
            parsed,
            report,
        }
    }
}

/// Offsets fit in `u32` because larger files are rejected before parsing.
fn to_span(range: std::ops::Range<usize>) -> Span {
    Span::new(range.start as u32, range.end as u32)
}
