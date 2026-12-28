//! Internal adapter for the common slice and resumable conversion code.

use core::ops::Range;

use super::{Analysis, Lexicon, Scratch};
use crate::context::Degraded;

macro_rules! direct {
    ($call:expr) => {
        $call
    };
}
pub(crate) use direct;

#[cfg(feature = "compact-stream")]
macro_rules! suspended {
    ($call:expr) => {
        $call.await
    };
}
#[cfg(feature = "compact-stream")]
pub(crate) use suspended;

macro_rules! access {
    ($trait:ident, $error:ty $(, $async:ident)?) => {
        pub(crate) trait $trait {
            fn raw_cost(&self) -> i16;
            fn max_reading(&self) -> usize;
            fn check(&mut self) -> Result<(), $error>;
            $($async)? fn prefix_ids(
                &mut self, reading: &str, scratch: &mut Scratch,
            ) -> Result<(Range<u32>, bool), $error>;
            $($async)? fn exact_ids(
                &mut self, reading: &str, scratch: &mut Scratch,
            ) -> Result<Range<u32>, $error>;
            $($async)? fn analysis(&mut self, id: u32) -> Result<Option<Analysis>, $error>;
            $($async)? fn transition(&mut self, right: u16, left: u16) -> Result<Option<i16>, $error>;
            $($async)? fn surface(
                &mut self, id: u32, scratch: &mut Scratch, out: &mut [u8],
            ) -> Result<Option<usize>, $error>;
        }
    };
}
access!(SliceAccess, Degraded);

pub(crate) struct Slice<L>(pub L);

impl<L: Lexicon> SliceAccess for Slice<L> {
    fn raw_cost(&self) -> i16 {
        self.0.raw_cost()
    }

    fn max_reading(&self) -> usize {
        self.0.max_reading()
    }

    fn check(&mut self) -> Result<(), Degraded> {
        Ok(())
    }

    fn prefix_ids(
        &mut self,
        reading: &str,
        scratch: &mut Scratch,
    ) -> Result<(Range<u32>, bool), Degraded> {
        Ok(self.0.prefix_ids(reading, scratch))
    }

    fn exact_ids(&mut self, reading: &str, scratch: &mut Scratch) -> Result<Range<u32>, Degraded> {
        Ok(self.0.exact_ids(reading, scratch))
    }

    fn analysis(&mut self, id: u32) -> Result<Option<Analysis>, Degraded> {
        Ok(self.0.analysis(id))
    }

    fn transition(&mut self, right: u16, left: u16) -> Result<Option<i16>, Degraded> {
        Ok(self.0.transition(right, left))
    }

    fn surface(
        &mut self,
        id: u32,
        scratch: &mut Scratch,
        out: &mut [u8],
    ) -> Result<Option<usize>, Degraded> {
        Ok(self.0.surface(id, scratch, out))
    }
}

#[cfg(feature = "compact-stream")]
mod streaming {
    use super::*;
    use crate::compact_lexicon::stream::{ConversionError, StreamCompact};
    use ime_dict::read_at::{ReadAt, ReadControl};

    access!(StreamAccess, ConversionError, async);

    pub(crate) struct Stream<'a, 'cache, 'control, S> {
        pub dict: &'a mut StreamCompact<'cache, S>,
        pub control: ReadControl<'control>,
    }

    impl<S: ReadAt> StreamAccess for Stream<'_, '_, '_, S> {
        fn raw_cost(&self) -> i16 {
            crate::demand::RAW_COST
        }

        fn max_reading(&self) -> usize {
            self.dict.max_reading()
        }

        fn check(&mut self) -> Result<(), ConversionError> {
            Ok(self.dict.check(self.control)?)
        }

        async fn prefix_ids(
            &mut self,
            reading: &str,
            scratch: &mut Scratch,
        ) -> Result<(Range<u32>, bool), ConversionError> {
            Ok(self.dict.prefix_ids(reading, scratch, self.control).await?)
        }

        async fn exact_ids(
            &mut self,
            reading: &str,
            scratch: &mut Scratch,
        ) -> Result<Range<u32>, ConversionError> {
            Ok(self.prefix_ids(reading, scratch).await?.0)
        }

        async fn analysis(&mut self, id: u32) -> Result<Option<Analysis>, ConversionError> {
            Ok(self.dict.analysis(id, self.control).await?)
        }

        async fn transition(
            &mut self,
            right: u16,
            left: u16,
        ) -> Result<Option<i16>, ConversionError> {
            Ok(self.dict.transition(right, left, self.control).await?)
        }

        async fn surface(
            &mut self,
            id: u32,
            scratch: &mut Scratch,
            out: &mut [u8],
        ) -> Result<Option<usize>, ConversionError> {
            Ok(self.dict.surface(id, scratch, out, self.control).await?)
        }
    }
}
#[cfg(feature = "compact-stream")]
pub(crate) use streaming::{Stream, StreamAccess};
