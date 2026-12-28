//! Standalone, synchronous direct-reading benchmark beside the ABI 2 adapter.

use ime_core::Utf8Buf;
use ime_ja::context::{AgendaItem, Alternative, Alternatives, Boundary, Limits, Node, Workspace};
use ime_ja::context_model::Model;
use std::cell::RefCell;

#[cfg(feature = "contextual-edit")]
mod editor;

#[cfg(not(feature = "contextual-edit"))]
const CAP: usize = 16 * 1024 * 1024;
#[cfg(feature = "contextual-edit")]
const CAP: usize = 64 * 1024 * 1024;

struct Asset {
    model: Model<'static>,
    namespace: (u16, u32),
    _bytes: Vec<u8>,
}

impl Asset {
    fn from_upload(bytes: Vec<u8>) -> Option<Self> {
        // SAFETY: the Vec owns an initialized, private allocation. Moving it
        // leaves the allocation in place. The model stays inside this asset,
        // and synchronous dispatch never calls out to the host while borrowed.
        let storage = unsafe { core::slice::from_raw_parts(bytes.as_ptr(), bytes.len()) };
        let lex_len = u32::from_le_bytes(storage.get(..4)?.try_into().ok()?) as usize;
        let (lex, matrix) = storage.get(4..)?.split_at_checked(lex_len)?;
        let model = Model::open(lex, matrix).ok()?;
        // Sparse profiles share the checked dense source and native IDs.
        if matrix.get(..4)? != b"CSM1" {
            return None;
        }
        if !cfg!(feature = "contextual-edit") && matrix.get(16..20)? != [0; 4] {
            return None;
        }
        let contexts = u16::from_le_bytes(matrix.get(4..6)?.try_into().ok()?);
        let source = u32::from_le_bytes(matrix.get(12..16)?.try_into().ok()?);
        Some(Self {
            model,
            namespace: (contexts, source),
            _bytes: bytes,
        })
    }
}

struct Buffers {
    nodes: [Node; 1024],
    boundaries: [Boundary; 65],
    path: [u16; 64],
    agenda: [AgendaItem; 512],
    scratch: [u8; 1024],
    pool: [u8; 2048],
    shown: [u8; 1024],
    items: [Alternative; 5],
}

thread_local! {
    static STATE: RefCell<State> = const { RefCell::new(State {
        upload: Vec::new(),
        active: None,
        #[cfg(feature = "contextual-edit")]
        prepared: None,
        #[cfg(feature = "contextual-edit")]
        sealed: None,
        reading: Utf8Buf::new(),
        buffers: Buffers {
            nodes: [Node::EMPTY; 1024],
            boundaries: [Boundary::EMPTY; 65],
            path: [0; 64],
            agenda: [AgendaItem::EMPTY; 512],
            scratch: [0; 1024],
            pool: [0; 2048],
            shown: [0; 1024],
            items: [Alternative { cost: 0, offset: 0, len: 0 }; 5],
        },
        cursor: None,
        sequence: 0,
        ticket: 0,
    }) };
}

struct State {
    upload: Vec<u8>,
    active: Option<Asset>,
    #[cfg(feature = "contextual-edit")]
    prepared: Option<(u32, Asset)>,
    #[cfg(feature = "contextual-edit")]
    sealed: Option<(u32, Vec<u8>)>,
    reading: Utf8Buf<1024>,
    buffers: Buffers,
    cursor: Option<usize>,
    sequence: u32,
    ticket: u32,
}

#[no_mangle]
pub extern "C" fn cx_reserve(bytes: usize) -> usize {
    STATE.with_borrow_mut(|state| {
        state.ticket = 0;
        #[cfg(feature = "contextual-edit")]
        {
            state.prepared = None;
            state.sealed = None;
        }
        if !(1..=CAP).contains(&bytes) {
            return 0;
        }
        if state
            .upload
            .try_reserve_exact(bytes.saturating_sub(state.upload.len()))
            .is_err()
        {
            return 0;
        }
        let Some(ticket) = state.sequence.checked_add(1) else {
            return 0;
        };
        state.sequence = ticket;
        state.ticket = ticket;
        state.upload.resize(bytes, 0);
        state.upload.fill(0);
        state.upload.as_mut_ptr() as usize
    })
}

#[no_mangle]
pub extern "C" fn cx_ticket() -> u32 {
    STATE.with_borrow(|state| state.ticket)
}

#[no_mangle]
pub extern "C" fn cx_activate(ticket: u32) -> i32 {
    STATE.with_borrow_mut(|state| {
        if ticket == 0 || ticket != state.ticket || !state.reading.is_empty() {
            return -1;
        }
        #[cfg(feature = "contextual-edit")]
        if crate::ownership::blocks_context_publication(true) {
            return -1;
        }
        let Some(asset) = state.validate_upload() else {
            return -1;
        };
        state.active = Some(asset);
        0
    })
}

impl State {
    fn validate_upload(&mut self) -> Option<Asset> {
        let copy = self.copy_upload()?;
        self.compatible_asset(copy)
    }

    fn copy_upload(&mut self) -> Option<Vec<u8>> {
        self.ticket = 0;
        // The host-visible staging buffer is independent of the active copy.
        let mut copy = Vec::new();
        copy.try_reserve_exact(self.upload.len()).ok()?;
        copy.extend_from_slice(&self.upload);
        Some(copy)
    }

    fn compatible_asset(&self, copy: Vec<u8>) -> Option<Asset> {
        let asset = Asset::from_upload(copy)?;
        if self
            .active
            .as_ref()
            .is_some_and(|a| a.namespace != asset.namespace)
        {
            return None;
        }
        Some(asset)
    }
}

#[no_mangle]
pub extern "C" fn cx_insert(value: u32) -> i32 {
    STATE.with_borrow_mut(|state| {
        let Some(scalar) = char::from_u32(value) else {
            return -1;
        };
        match state.reading.push_char(scalar) {
            Ok(()) => {
                state.cursor = None;
                0
            }
            Err(_) => -1,
        }
    })
}

#[no_mangle]
pub extern "C" fn cx_reset() {
    STATE.with_borrow_mut(|state| {
        state.reading.clear();
        state.cursor = None;
    });
}

#[no_mangle]
pub extern "C" fn cx_convert(additional: u32) -> i32 {
    STATE.with_borrow_mut(|state| {
        let Some(asset) = &state.active else {
            return -1;
        };
        let b = &mut state.buffers;
        let reading = state.reading.as_str();
        let mut work = Workspace::new(&mut b.nodes, &mut b.boundaries, &mut b.path);
        let status = work.convert(
            asset.model,
            reading,
            Limits {
                scalars: 64,
                result_bytes: 1024,
                ..Limits::HOST
            },
        );
        if additional == 0 {
            let result = work.render(asset.model, reading, &mut b.shown);
            let complete = result.is_some();
            let length = match result {
                Some(text) => text.len(),
                None => {
                    b.shown[..reading.len()].copy_from_slice(reading.as_bytes());
                    reading.len()
                }
            };
            state.cursor = Some(length);
            return if complete { 0 } else { -2 };
        }
        if !status.complete() {
            return -2;
        }
        let result = work.alternatives(
            asset.model,
            reading,
            &mut Alternatives {
                agenda: &mut b.agenda,
                scratch: &mut b.scratch,
                pool: &mut b.pool,
                items: &mut b.items,
                work_limit: 100_000,
            },
        );
        result.count as i32
    })
}

#[no_mangle]
pub extern "C" fn cx_output() -> usize {
    STATE.with_borrow(|state| state.buffers.shown.as_ptr() as usize)
}

#[no_mangle]
pub extern "C" fn cx_output_len() -> usize {
    STATE.with_borrow(|state| state.cursor.unwrap_or(0))
}
