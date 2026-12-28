//! Fixed catalog of candidate descriptors. Candidate text is decoded on demand.
#[cfg(feature = "compact-stream")]
use crate::compact_lexicon::{
    access::Stream,
    stream::{ConversionError, StreamCompact},
};
use crate::{
    compact_lexicon::{access::Slice, Lexicon, Scratch},
    demand::Edges,
    numeric::{Number, Style},
};
#[cfg(feature = "compact-stream")]
use ime_dict::read_at::{ReadAt, ReadControl};

mod catalog;

const COUNT: usize = 12;
const SCAN: usize = 128;
const NORMAL: u32 = u32::MAX;
const HIRAGANA: u32 = NORMAL - 1;
const KATAKANA: u32 = NORMAL - 2;
const ARABIC: u32 = NORMAL - 3;
const KANJI: u32 = NORMAL - 4;

/// Origin of a generated candidate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Family {
    /// The ordinary contextual winner.
    Contextual,
    /// A lexical analysis from a complete reading match.
    Exact,
    /// The original composed text, or its kana variant.
    Literal,
    /// A bounded numeric rule.
    Rule,
}

/// Immutable request context. Use the whole reading or a selected clause.
#[derive(Clone, Copy)]
pub struct Query<'a, L> {
    /// Existing dictionary.
    pub model: L,
    /// Composed input span.
    pub reading: &'a str,
    /// Contextual presentation for that span.
    pub contextual: &'a str,
    /// Connections to unchanged context outside the span.
    pub edges: Edges,
}

impl<'a, L> Query<'a, L> {
    fn context(&self) -> Query<'a, ()> {
        Query {
            model: (),
            reading: self.reading,
            contextual: self.contextual,
            edges: self.edges,
        }
    }
}

/// Bounded descriptors for at most one selection. No candidate text is retained.
pub struct Catalog {
    tokens: [u32; COUNT],
    /// A hash of each candidate's text: different hashes, different texts.
    marks: [u32; COUNT],
    length: usize,
    /// A fixed candidate or analysis limit was reached.
    pub limited: bool,
}

impl Catalog {
    /// Empty catalog.
    pub const fn new() -> Self {
        Self {
            tokens: [NORMAL; COUNT],
            marks: [0; COUNT],
            length: 0,
            limited: false,
        }
    }

    /// Retained distinct candidates.
    pub const fn len(&self) -> usize {
        self.length
    }

    /// Whether the catalog has no candidates.
    pub const fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// Candidate family at this zero-based position.
    pub fn family(&self, index: usize) -> Option<Family> {
        Some(match *self.tokens.get(..self.length)?.get(index)? {
            NORMAL => Family::Contextual,
            HIRAGANA | KATAKANA => Family::Literal,
            ARABIC | KANJI => Family::Rule,
            _ => Family::Exact,
        })
    }

    /// Builds the fixed order. Both text buffers are reusable scratch. Ranking
    /// includes neighboring connections, and dedup compares actual UTF-8 bytes.
    pub fn build(
        &mut self,
        query: Query<'_, impl Lexicon>,
        scratch: &mut Scratch,
        text: &mut [u8],
        comparison: &mut [u8],
    ) {
        self.build_mode::<true, _>(query, scratch, text, comparison);
    }

    /// Builds a profile with numeric rules enabled or compiled out.
    pub fn build_mode<const RULES: bool, L: Lexicon>(
        &mut self,
        query: Query<'_, L>,
        scratch: &mut Scratch,
        text: &mut [u8],
        comparison: &mut [u8],
    ) {
        self.build_slice::<RULES>(
            &mut Slice(query.model),
            query.context(),
            scratch,
            text,
            comparison,
        )
        .expect("slice access cannot fail");
    }

    /// Builds a catalog using a resumable dictionary. The previous catalog
    /// survives cancellation or failure before the new order is published.
    #[cfg(feature = "compact-stream")]
    pub async fn build_stream<const RULES: bool>(
        &mut self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        query: Query<'_, ()>,
        scratch: &mut Scratch,
        text: &mut [u8],
        comparison: &mut [u8],
        control: ReadControl<'_>,
    ) -> Result<(), ConversionError> {
        let mut staging = Self::new();
        staging
            .build_stream_access::<RULES>(
                &mut Stream { dict, control },
                query,
                scratch,
                text,
                comparison,
            )
            .await?;
        *self = staging;
        Ok(())
    }

    /// Replays one selected descriptor. The caller must pass the same query as build.
    pub fn render<'a>(
        &self,
        index: usize,
        query: Query<'_, impl Lexicon>,
        scratch: &mut Scratch,
        destination: &'a mut [u8],
    ) -> Option<&'a str> {
        self.render_mode::<true, _>(index, query, scratch, destination)
    }

    /// Replays a descriptor from the same rule profile and query as build.
    pub fn render_mode<'a, const RULES: bool, L: Lexicon>(
        &self,
        index: usize,
        query: Query<'_, L>,
        scratch: &mut Scratch,
        destination: &'a mut [u8],
    ) -> Option<&'a str> {
        self.render_slice::<RULES>(
            &mut Slice(query.model),
            index,
            query.context(),
            scratch,
            destination,
        )
        .expect("slice access cannot fail")
    }

    /// Renders one streamed descriptor from the same media and query used to
    /// build the catalog. The caller must discard output on error.
    #[cfg(feature = "compact-stream")]
    pub async fn render_stream<'a, const RULES: bool>(
        &self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        index: usize,
        query: Query<'_, ()>,
        scratch: &mut Scratch,
        destination: &'a mut [u8],
        control: ReadControl<'_>,
    ) -> Result<Option<&'a str>, ConversionError> {
        self.render_stream_access::<RULES>(
            &mut Stream { dict, control },
            index,
            query,
            scratch,
            destination,
        )
        .await
    }
}

impl Default for Catalog {
    fn default() -> Self {
        Self::new()
    }
}

#[inline(never)]
fn describe_special<'a, const RULES: bool>(
    token: u32,
    query: Query<'_, ()>,
    number: Option<&Number>,
    output: &'a mut [u8],
) -> Option<&'a str> {
    let length = match token {
        NORMAL => {
            output
                .get_mut(..query.contextual.len())?
                .copy_from_slice(query.contextual.as_bytes());
            query.contextual.len()
        }
        HIRAGANA | KATAKANA => {
            let mut n = 0;
            for c in query.reading.chars() {
                let rendered = match (token, c) {
                    (HIRAGANA, 'ァ'..='ヶ') => char::from_u32(c as u32 - 0x60)?,
                    (KATAKANA, 'ぁ'..='ゖ') => char::from_u32(c as u32 + 0x60)?,
                    _ => c,
                };
                let end = n + rendered.len_utf8();
                rendered.encode_utf8(output.get_mut(n..end)?);
                n = end;
            }
            n
        }
        ARABIC | KANJI => {
            if !RULES {
                return None;
            }
            return number?.render(
                if token == ARABIC {
                    Style::Arabic
                } else {
                    Style::Kanji
                },
                output,
            );
        }
        _ => return None,
    };
    core::str::from_utf8(&output[..length]).ok()
}
