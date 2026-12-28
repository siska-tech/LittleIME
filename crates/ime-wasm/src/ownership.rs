//! Bounded ownership and transaction dispatch for the browser ABI.

use ime_core::{InputAction, InputMode, Utf8Buf};
use ime_dict::Dict;
use ime_ja::session::Session;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const MAX_DICTIONARY_BYTES: usize = 16 * 1024 * 1024;
const MAX_DICTIONARIES: usize = 4;
const MAX_SESSIONS: usize = 128;
const BAD_HANDLE: i32 = -2;
const REFUSED: i32 = -3;
const BUSY: i32 = -5;
const CAPACITY: i32 = -6;
const OUT: usize = 4096;

struct PinnedDict {
    view: Dict<'static>,
    _bytes: Vec<u8>,
}

impl PinnedDict {
    fn from_bytes(mut copy: Vec<u8>) -> Result<Rc<Self>, i32> {
        let pointer = copy.as_mut_ptr().cast_const();
        let length = copy.len();
        // SAFETY: this is initialized private storage that stays immutable.
        // Moving the Vec into the Rc does not move the allocation. A session
        // holds an Rc lease, and the view never escapes the registry.
        let bytes = unsafe { core::slice::from_raw_parts(pointer, length) };
        #[cfg(all(feature = "startup-probe", target_arch = "wasm32"))]
        unsafe {
            startup_mark(0)
        };
        let view = Dict::open(bytes).map_err(|_| BAD_HANDLE)?;
        #[cfg(all(feature = "startup-probe", target_arch = "wasm32"))]
        unsafe {
            startup_mark(1)
        };
        Ok(Rc::new(Self { view, _bytes: copy }))
    }

    fn session(self: &Rc<Self>, mode: InputMode) -> TrackedSession {
        // SAFETY: the Rc pins the view. The returned TrackedSession drops its
        // Session before its Rc lease, and lives only within the registry.
        let view = unsafe { &*core::ptr::addr_of!(self.view) };
        TrackedSession {
            session: Session::new(view, mode),
            commit: 0,
            _lease: Rc::clone(self),
        }
    }
}

pub(crate) type Sess = Session<'static, OUT>;

pub(crate) struct TrackedSession {
    pub(crate) session: Sess,
    pub(crate) commit: u32,
    _lease: Rc<PinnedDict>,
}

struct Registry {
    next: i32,
    dictionaries: [Option<(i32, Rc<PinnedDict>)>; MAX_DICTIONARIES],
    sessions: [Option<(i32, Box<TrackedSession>)>; MAX_SESSIONS],
}

impl Registry {
    fn new() -> Self {
        Self {
            next: 1,
            dictionaries: std::array::from_fn(|_| None),
            sessions: std::array::from_fn(|_| None),
        }
    }

    fn id(&mut self) -> Result<i32, i32> {
        let id = self.next;
        self.next = id.checked_add(1).ok_or(CAPACITY)?;
        Ok(id)
    }

    fn dictionary_index(&self, id: i32) -> Option<usize> {
        self.dictionaries
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|(key, _)| *key == id))
    }

    fn session_index(&self, id: i32) -> Option<usize> {
        self.sessions
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|(key, _)| *key == id))
    }
}

thread_local! {
    static TABLE: RefCell<Registry> = RefCell::new(Registry::new());
    static NEXT_COMMIT: Cell<u32> = const { Cell::new(1) };
}

#[cfg(all(feature = "startup-probe", target_arch = "wasm32"))]
#[link(wasm_import_module = "env")]
extern "C" {
    // Trusted benchmark host timestamps without reentry or memory mutation.
    fn startup_mark(phase: u32);
}

#[cfg(target_arch = "wasm32")]
mod upload {
    use super::*;
    const BAD_UPLOAD: i32 = -4;

    struct Upload {
        bytes: Vec<u8>,
        next: u32,
        ticket: u32,
    }

    thread_local! {
        static STAGING: RefCell<Upload> = const { RefCell::new(Upload {
            bytes: Vec::new(), next: 1, ticket: 0,
        }) };
    }

    /// Reserve one bounded synchronous upload. Zero means refusal.
    #[no_mangle]
    pub extern "C" fn ime_alloc(len: u32) -> u32 {
        STAGING.with(|slot| {
            let mut slot = slot.borrow_mut();
            slot.ticket = 0;
            let len = len as usize;
            if len == 0 || len > MAX_DICTIONARY_BYTES {
                return 0;
            }
            let additional = len.saturating_sub(slot.bytes.len());
            if slot.bytes.try_reserve_exact(additional).is_err() {
                return 0;
            }
            slot.bytes.resize(len, 0);
            slot.bytes.fill(0);
            let Some(next) = slot.next.checked_add(1) else {
                return 0;
            };
            slot.ticket = slot.next;
            slot.next = next;
            slot.bytes.as_mut_ptr() as u32
        })
    }

    /// Ticket for the current staged upload, or zero when no upload exists.
    #[no_mangle]
    pub extern "C" fn ime_upload_id() -> u32 {
        STAGING.with(|slot| slot.borrow().ticket)
    }

    fn uploaded(old: Option<i32>, ptr: u32, len: u32, ticket: u32) -> i32 {
        STAGING.with(|slot| {
            let mut slot = slot.borrow_mut();
            if ticket == 0
                || ticket != slot.ticket
                || ptr != slot.bytes.as_ptr() as u32
                || len as usize != slot.bytes.len()
            {
                return BAD_UPLOAD;
            }
            slot.ticket = 0;
            new_dictionary(old, || {
                #[cfg(feature = "startup-probe")]
                unsafe {
                    startup_mark(4)
                };
                let copy = copied(&slot.bytes);
                #[cfg(feature = "startup-probe")]
                unsafe {
                    startup_mark(5)
                };
                copy
            })
        })
    }

    /// Consume the current upload and register a validated dictionary.
    #[no_mangle]
    pub extern "C" fn dict_load(ptr: u32, len: u32, ticket: u32) -> i32 {
        uploaded(None, ptr, len, ticket)
    }

    /// Atomically replace an unused dictionary. Failure preserves the old one.
    #[no_mangle]
    pub extern "C" fn dict_replace(old: i32, ptr: u32, len: u32, ticket: u32) -> i32 {
        uploaded(Some(old), ptr, len, ticket)
    }
}

#[cfg(target_arch = "wasm32")]
pub use upload::{dict_load, dict_replace, ime_alloc, ime_upload_id};

fn copied(bytes: &[u8]) -> Result<Vec<u8>, i32> {
    if bytes.is_empty() || bytes.len() > MAX_DICTIONARY_BYTES {
        return Err(CAPACITY);
    }
    let mut copy = Vec::new();
    copy.try_reserve_exact(bytes.len()).map_err(|_| CAPACITY)?;
    copy.extend_from_slice(bytes);
    Ok(copy)
}

fn new_dictionary(old: Option<i32>, copy: impl FnOnce() -> Result<Vec<u8>, i32>) -> i32 {
    let result = TABLE.with(|table| {
        let mut table = table.borrow_mut();
        let index = if let Some(id) = old {
            let i = table.dictionary_index(id).ok_or(BAD_HANDLE)?;
            let (_, dict) = table.dictionaries[i].as_ref().ok_or(BAD_HANDLE)?;
            if Rc::strong_count(dict) != 1 {
                return Err(BUSY);
            }
            i
        } else {
            table
                .dictionaries
                .iter()
                .position(Option::is_none)
                .ok_or(CAPACITY)?
        };
        let dictionary = PinnedDict::from_bytes(copy()?)?;
        let id = table.id()?;
        table.dictionaries[index] = Some((id, dictionary));
        Ok(id)
    });
    result.unwrap_or_else(|code| code)
}

/// Register a validated dictionary from a Rust slice.
pub fn dict_load_bytes(bytes: &[u8]) -> i32 {
    new_dictionary(None, || copied(bytes))
}

pub(crate) fn with_dictionary<R>(id: i32, f: impl FnOnce(&Dict<'_>) -> R) -> Option<R> {
    TABLE.with(|table| {
        let table = table.borrow();
        let (_, dict) = table.dictionaries[table.dictionary_index(id)?].as_ref()?;
        Some(f(&dict.view))
    })
}

/// Entry count for a live dictionary, or zero.
#[no_mangle]
pub extern "C" fn dict_entry_count(id: i32) -> u32 {
    with_dictionary(id, |dict| dict.entry_count()).unwrap_or(0)
}

/// Content identity for a live dictionary, or zero.
#[no_mangle]
pub extern "C" fn dict_content_id(id: i32) -> u32 {
    with_dictionary(id, |dict| dict.dict_id()).unwrap_or(0)
}

/// Free an unused dictionary. Returns -5 while a session binds it.
#[no_mangle]
pub extern "C" fn dict_free(id: i32) -> i32 {
    TABLE.with(|table| {
        let mut table = table.borrow_mut();
        let Some(i) = table.dictionary_index(id) else {
            return BAD_HANDLE;
        };
        if table.dictionaries[i]
            .as_ref()
            .is_some_and(|(_, dict)| Rc::strong_count(dict) > 1)
        {
            return BUSY;
        }
        table.dictionaries[i] = None;
        0
    })
}

/// Open a bounded session. Its lease pins the validated dictionary.
#[no_mangle]
pub extern "C" fn session_new(id: i32, mode: u8) -> i32 {
    let mode = match mode {
        0 => InputMode::Hiragana,
        1 => InputMode::Katakana,
        2 => InputMode::Direct,
        _ => return REFUSED,
    };
    let result = TABLE.with(|table| {
        let mut table = table.borrow_mut();
        let index = table.dictionary_index(id).ok_or(BAD_HANDLE)?;
        let slot = table
            .sessions
            .iter()
            .position(Option::is_none)
            .ok_or(CAPACITY)?;
        let id = table.id()?;
        let (_, dict) = table.dictionaries[index].as_ref().ok_or(BAD_HANDLE)?;
        let session = Box::new(dict.session(mode));
        table.sessions[slot] = Some((id, session));
        Ok(id)
    });
    result.unwrap_or_else(|code| code)
}

/// Free a session only after preedit is resolved and commits acknowledged.
#[no_mangle]
pub extern "C" fn session_free(id: i32) -> i32 {
    TABLE.with(|table| {
        let mut table = table.borrow_mut();
        let Some(i) = table.session_index(id) else {
            return BAD_HANDLE;
        };
        if table.sessions[i]
            .as_ref()
            .is_some_and(|(_, s)| s.commit != 0 || s.session.has_preedit())
        {
            return BUSY;
        }
        table.sessions[i] = None;
        0
    })
}

pub(crate) fn with_session<R>(id: i32, f: impl FnOnce(&mut TrackedSession) -> R) -> Option<R> {
    TABLE.with(|table| {
        let mut table = table.borrow_mut();
        let i = table.session_index(id)?;
        let (_, session) = table.sessions[i].as_mut()?;
        Some(f(session))
    })
}

pub(crate) fn apply(id: i32, action: InputAction) -> i32 {
    transaction(id, |session| session.handle(action))
}

pub(crate) fn transaction(
    id: i32,
    edit: impl FnOnce(&mut Sess) -> Result<(), ime_core::Error>,
) -> i32 {
    with_session(id, |tracked| {
        if tracked.commit != 0 {
            return BUSY;
        }
        NEXT_COMMIT.with(|next| {
            let id = next.get();
            let Some(following) = id.checked_add(1) else {
                return CAPACITY;
            };
            let rc = if edit(&mut tracked.session).is_ok() {
                0
            } else {
                REFUSED
            };
            if !tracked.session.output().is_empty() {
                tracked.commit = id;
                next.set(following);
            }
            rc
        })
    })
    .unwrap_or(BAD_HANDLE)
}

#[cfg(all(feature = "contextual-edit", target_arch = "wasm32"))]
pub(crate) fn blocks_context_publication(replacement: bool) -> bool {
    TABLE.with_borrow(|table| {
        table.sessions.iter().flatten().any(|(_, session)| {
            session.commit != 0 || (replacement && session.session.has_preedit())
        })
    })
}

/// Explicit recovery abandonment. This never acknowledges delivery.
#[cfg(all(feature = "contextual-edit", target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn ce_abandon(id: i32, transaction: u32) -> i32 {
    TABLE.with_borrow_mut(|table| {
        let Some(index) = table.session_index(id) else {
            return BAD_HANDLE;
        };
        if !table.sessions[index]
            .as_ref()
            .is_some_and(|(_, session)| session.commit == transaction)
        {
            return REFUSED;
        }
        table.sessions[index] = None;
        0
    })
}

/// Acknowledge exactly one matching transaction after applying its text.
#[no_mangle]
pub extern "C" fn session_ack(id: i32, transaction: u32) -> i32 {
    with_session(id, |tracked| {
        if transaction == 0 || tracked.commit != transaction {
            return REFUSED;
        }
        let mut acknowledged = Utf8Buf::<OUT>::new();
        if tracked
            .session
            .drain_output_into(&mut acknowledged)
            .is_err()
        {
            return REFUSED;
        }
        tracked.commit = 0;
        0
    })
    .unwrap_or(BAD_HANDLE)
}
