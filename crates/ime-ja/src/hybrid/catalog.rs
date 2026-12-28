//! One catalog order for immediate and resumable dictionary access.
use super::*;
#[cfg(feature = "compact-stream")]
use crate::compact_lexicon::access::{suspended, StreamAccess};
use crate::{
    compact_lexicon::access::{direct, SliceAccess},
    context::Degraded,
};

/// FNV-1a.
fn mark(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193))
}

macro_rules! catalog {
    ($io:ident, $access:ident, $error:ty, $build:ident, $render:ident, $insert:ident, $describe:ident $(, $async:ident)?) => {
        impl Catalog {
            #[inline(never)]
            pub(super) $($async)? fn $build<const RULES: bool>(
                &mut self,
                model: &mut impl $access,
                query: Query<'_, ()>,
                scratch: &mut Scratch,
                text: &mut [u8],
                comparison: &mut [u8],
            ) -> Result<(), $error> {
                model.check()?;
                self.length = 0;
                self.limited = false;
                self.limited = false;
                let capacity = text.len().min(comparison.len());
                let (text, comparison) = (&mut text[..capacity], &mut comparison[..capacity]);
                let number = if RULES {
                    Number::parse(query.reading)
                } else {
                    None
                };
                let number = number.as_ref();
                $io!(self.$insert::<RULES>(model, NORMAL, query, number, scratch, text, comparison))?;
                let range = $io!(model.exact_ids(query.reading, scratch))?;
                self.limited |= range.len() > SCAN;
                let range = range.start..range.start + range.len().min(SCAN) as u32;
                // The lowest scores in one pass, without materializing the group. No
                // more than one is used per slot.
                let mut best = [(0i32, 0u32); COUNT];
                let mut found = 0;
                for id in range {
                    let Some(row) = $io!(model.analysis(id))? else { continue };
                    let Some(before) = $io!(model.transition(query.edges.before, row.left))? else { continue };
                    let Some(tail) = $io!(model.transition(row.right, query.edges.after))? else { continue };
                    let score = (i32::from(before) + i32::from(row.cost) + i32::from(tail), id);
                    let mut at = found.min(COUNT - 1);
                    if found < COUNT {
                        found += 1;
                    } else if best[at] < score {
                        continue;
                    }
                    while at > 0 && best[at - 1] > score {
                        best[at] = best[at - 1];
                        at -= 1;
                    }
                    best[at] = score;
                }
                // The first exact alternative precedes literal and numeric alternatives.
                for slot in 0..COUNT {
                    if slot == 1 {
                        let extras: &[u32] = if RULES {
                            &[ARABIC, HIRAGANA, KATAKANA, KANJI]
                        } else {
                            &[HIRAGANA, KATAKANA]
                        };
                        for &token in extras {
                            $io!(self.$insert::<RULES>(model, token, query, number, scratch, text, comparison))?;
                        }
                    }
                    let Some(&(_, token)) = best[..found].get(slot) else {
                        if slot > 0 {
                            break;
                        }
                        continue;
                    };
                    $io!(self.$insert::<RULES>(model, token, query, number, scratch, text, comparison))?;
                    if self.length == COUNT {
                        self.limited = true;
                        break;
                    }
                }
                model.check()
            }

            #[inline(never)]
            pub(super) $($async)? fn $render<'a, const RULES: bool>(
                &self,
                model: &mut impl $access,
                index: usize,
                query: Query<'_, ()>,
                scratch: &mut Scratch,
                destination: &'a mut [u8],
            ) -> Result<Option<&'a str>, $error> {
                model.check()?;
                let Some(&token) = self.tokens[..self.length].get(index) else {
                    return Ok(None);
                };
                let number = if RULES && matches!(token, ARABIC | KANJI) {
                    Number::parse(query.reading)
                } else {
                    None
                };
                $io!(Self::$describe::<RULES>(model, token, query, number.as_ref(), scratch, destination))
            }

            #[inline(never)]
            $($async)? fn $insert<const RULES: bool>(
                &mut self,
                model: &mut impl $access,
                token: u32,
                query: Query<'_, ()>,
                number: Option<&Number>,
                scratch: &mut Scratch,
                text: &mut [u8],
                comparison: &mut [u8],
            ) -> Result<(), $error> {
                if self.length == COUNT {
                    self.limited = true;
                    return Ok(());
                }
                let Some(now) = $io!(Self::$describe::<RULES>(model, token, query, number, scratch, text))? else {
                    return Ok(());
                };
                if now.is_empty() {
                    return Ok(());
                }
                // Only a text with the same hash is read again and compared.
                let mark = mark(now);
                for slot in 0..self.length {
                    if self.marks[slot] != mark {
                        continue;
                    }
                    let old = self.tokens[slot];
                    if $io!(Self::$describe::<RULES>(model, old, query, number, scratch, comparison))?
                        .is_some_and(|other| now == other)
                    {
                        return Ok(());
                    }
                }
                self.tokens[self.length] = token;
                self.marks[self.length] = mark;
                self.length += 1;
                Ok(())
            }

            #[inline(never)]
            $($async)? fn $describe<'a, const RULES: bool>(
                model: &mut impl $access,
                token: u32,
                query: Query<'_, ()>,
                number: Option<&Number>,
                scratch: &mut Scratch,
                output: &'a mut [u8],
            ) -> Result<Option<&'a str>, $error> {
                if matches!(token, NORMAL | HIRAGANA | KATAKANA | ARABIC | KANJI) {
                    return Ok(describe_special::<RULES>(token, query, number, output));
                }
                let Some(len) = $io!(model.surface(token, scratch, output))? else { return Ok(None) };
                Ok(core::str::from_utf8(&output[..len]).ok())
            }
        }
    };
}

catalog!(
    direct,
    SliceAccess,
    Degraded,
    build_slice,
    render_slice,
    insert_slice,
    describe_slice
);
#[cfg(feature = "compact-stream")]
catalog!(
    suspended,
    StreamAccess,
    ConversionError,
    build_stream_access,
    render_stream_access,
    insert_stream_access,
    describe_stream_access,
    async
);
