//! Isolated contextual editor using the ABI 2 composer and commit registry.

use super::STATE;
use crate::{json_str, ownership, OUTBUF};
use ime_ja::context::{AgendaItem, Alternative, Alternatives, Boundary, Limits, Node, Workspace};
use ime_ja::context_model::Model;
use ime_ja::segments::{self, Resize, Segment};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write;

const LIMITS: Limits = Limits {
    scalars: 64,
    result_bytes: 4096,
    ..Limits::HOST
};

struct Scratch {
    nodes: Vec<Node>,
    boundaries: [Boundary; 65],
    path: [u16; 64],
    agenda: Vec<AgendaItem>,
    render: [u8; 4096],
    pool: Vec<u8>,
}

struct Selection {
    owner: i32,
    reading: String,
    segments: Vec<Segment>,
    surfaces: Vec<String>,
    alternatives: Vec<String>,
    stop: String,
}

impl Selection {
    fn candidate(&self, index: usize) -> Option<String> {
        match index {
            0 => Some(self.surfaces.concat()),
            1 => Some(self.reading.clone()),
            n => self.alternatives.get(n - 2).cloned(),
        }
    }

    fn snapshot(&self) -> String {
        let mut json = format!(
            "{{\"reading\":{},\"stop\":{},\"segments\":[",
            json_str(&self.reading),
            json_str(&self.stop)
        );
        for (index, (segment, surface)) in self.segments.iter().zip(&self.surfaces).enumerate() {
            if index != 0 {
                json.push(',');
            }
            write!(
                json,
                "{{\"end\":{},\"text\":{},\"locked\":{}}}",
                segment.end,
                json_str(surface),
                segment.locked
            )
            .expect("String write");
        }
        json.push_str("],\"candidates\":[");
        for (index, text) in std::iter::once(self.surfaces.concat())
            .chain([self.reading.clone()])
            .chain(self.alternatives.iter().cloned())
            .enumerate()
        {
            if index != 0 {
                json.push(',');
            }
            json.push_str(&json_str(&text));
        }
        json.push_str("]}");
        json
    }
}

struct Editor {
    scratch: Scratch,
    selections: BTreeMap<i32, Selection>,
}

thread_local! {
    static EDIT: RefCell<Option<Editor>> = const { RefCell::new(None) };
}

#[no_mangle]
pub extern "C" fn ce_init() {
    EDIT.with_borrow_mut(|editor| {
        editor.get_or_insert_with(|| Editor {
            scratch: Scratch {
                nodes: vec![Node::EMPTY; 8192],
                boundaries: [Boundary::EMPTY; 65],
                path: [0; 64],
                agenda: vec![AgendaItem::EMPTY; 16384],
                render: [0; 4096],
                pool: vec![0; 16384],
            },
            selections: BTreeMap::new(),
        });
    });
}

#[no_mangle]
pub extern "C" fn ce_seal(ticket: u32) -> i32 {
    STATE.with_borrow_mut(|state| {
        if ticket == 0 || state.ticket != ticket {
            return -1;
        }
        let Some(bytes) = state.copy_upload() else {
            return -1;
        };
        state.sealed = Some((ticket, bytes));
        0
    })
}

#[no_mangle]
pub extern "C" fn ce_prepare(ticket: u32) -> i32 {
    STATE.with_borrow_mut(|state| {
        if !state.sealed.as_ref().is_some_and(|(key, _)| *key == ticket) {
            return -1;
        }
        let (_, bytes) = state.sealed.take().expect("matching sealed ticket");
        let Some(asset) = state.compatible_asset(bytes) else {
            return -1;
        };
        state.prepared = Some((ticket, asset));
        0
    })
}

#[no_mangle]
pub extern "C" fn ce_publish(ticket: u32) -> i32 {
    STATE.with_borrow_mut(|state| {
        if !state
            .prepared
            .as_ref()
            .is_some_and(|(key, _)| *key == ticket)
        {
            return -1;
        }
        if !state.reading.is_empty()
            || ownership::blocks_context_publication(state.active.is_some())
        {
            return -5;
        }
        let (_, asset) = state.prepared.take().expect("matching prepared ticket");
        state.active = Some(asset);
        EDIT.with_borrow_mut(|edit| {
            if let Some(editor) = edit {
                editor.selections.clear();
            }
        });
        0
    })
}

fn snapshot(selection: &Selection) -> i32 {
    let json = selection.snapshot();
    OUTBUF.with_borrow_mut(|buffer| {
        buffer.clear();
        buffer.extend_from_slice(json.as_bytes());
        buffer.len() as i32
    })
}

fn with_editor(f: impl FnOnce(Model<'_>, &mut Editor) -> i32) -> i32 {
    STATE.with_borrow(|state| {
        let Some(active) = &state.active else {
            return -1;
        };
        EDIT.with_borrow_mut(|editor| {
            let Some(editor) = editor.as_mut() else {
                return -1;
            };
            f(active.model, editor)
        })
    })
}

fn reading(owner: i32) -> Option<String> {
    ownership::with_session(owner, |tracked| {
        if tracked.commit != 0 {
            return None;
        }
        tracked.session.contextual_reading().ok().map(str::to_owned)
    })
    .flatten()
}

#[no_mangle]
pub extern "C" fn ce_read(owner: i32) -> i32 {
    let Some(text) = reading(owner) else {
        return -1;
    };
    OUTBUF.with_borrow_mut(|buffer| {
        buffer.clear();
        buffer.extend_from_slice(text.as_bytes());
        text.len() as i32
    })
}

#[no_mangle]
pub extern "C" fn ce_preedit(owner: i32) -> i32 {
    ownership::with_session(owner, |tracked| {
        let session = &tracked.session;
        let (left, right) = session.pending().split_at(session.caret());
        OUTBUF.with_borrow_mut(|buffer| {
            buffer.clear();
            buffer.extend_from_slice(left.as_bytes());
            buffer.extend_from_slice(session.unsettled_romaji());
            buffer.extend_from_slice(right.as_bytes());
            buffer.len() as i32
        })
    })
    .unwrap_or(-1)
}

fn current(selection: &Selection, owner: i32) -> bool {
    selection.owner == owner
        && ownership::with_session(owner, |tracked| {
            tracked.commit == 0 && tracked.session.pending() == selection.reading
        })
        .unwrap_or(false)
}

#[no_mangle]
pub extern "C" fn ce_convert(owner: i32) -> i32 {
    with_editor(|model, editor| {
        let Some(reading) = reading(owner) else {
            return -1;
        };
        editor.selections.retain(|&id, s| current(s, id));
        let b = &mut editor.scratch;
        let mut ws = Workspace::new(&mut b.nodes, &mut b.boundaries, &mut b.path);
        let result = ws.convert(model, &reading, LIMITS);
        let mut segments = [Segment::default(); 64];
        let groups = result
            .cost
            .and_then(|_| segments::group(&ws, result.steps, model, &reading, &mut segments));
        let mut selection = Selection {
            owner,
            reading: reading.clone(),
            segments: Vec::new(),
            surfaces: Vec::new(),
            alternatives: Vec::new(),
            stop: "Deferred".to_owned(),
        };
        match groups {
            Ok(count) => {
                selection.segments.extend_from_slice(&segments[..count]);
                selection.surfaces.resize(count, String::new());
                let mut group = 0;
                for i in 0..result.steps {
                    let Some(piece) = ws.piece(i, model, &reading) else {
                        return -1;
                    };
                    selection.surfaces[group].push_str(piece.surface);
                    if piece.end == segments[group].end {
                        group += 1;
                    }
                }
            }
            Err(error) => {
                selection.stop = format!("{error:?}");
                selection.surfaces.push(reading);
            }
        }
        let size = snapshot(&selection);
        editor.selections.insert(owner, selection);
        size
    })
}

#[no_mangle]
pub extern "C" fn ce_more(owner: i32) -> i32 {
    with_editor(|model, editor| {
        let Some(s) = editor
            .selections
            .get_mut(&owner)
            .filter(|s| current(s, owner) && s.stop == "Deferred")
        else {
            return -1;
        };
        let b = &mut editor.scratch;
        let mut ws = Workspace::new(&mut b.nodes, &mut b.boundaries, &mut b.path);
        let mut items = [Alternative::default(); 5];
        ws.convert(model, &s.reading, LIMITS);
        let result = ws.alternatives(
            model,
            &s.reading,
            &mut Alternatives {
                agenda: &mut b.agenda,
                scratch: &mut b.render,
                pool: &mut b.pool,
                items: &mut items,
                work_limit: 100_000,
            },
        );
        let first = s.surfaces.concat();
        s.alternatives.extend(
            items[..result.count]
                .iter()
                .filter_map(|item| item.text(&b.pool))
                .filter(|&text| text != first && text != s.reading)
                .map(str::to_owned),
        );
        s.stop = format!("{:?}", result.stop);
        snapshot(s)
    })
}

#[no_mangle]
pub extern "C" fn ce_lock(owner: i32, index: usize) -> i32 {
    with_editor(|_, editor| {
        let Some(s) = editor
            .selections
            .get_mut(&owner)
            .filter(|s| current(s, owner))
        else {
            return -1;
        };
        let Some(segment) = s.segments.get_mut(index) else {
            return -1;
        };
        segment.locked = !segment.locked;
        snapshot(s)
    })
}

#[no_mangle]
pub extern "C" fn ce_resize(owner: i32, index: usize, expand: u32) -> i32 {
    with_editor(|model, editor| {
        let Some(s) = editor
            .selections
            .get_mut(&owner)
            .filter(|s| current(s, owner))
        else {
            return -1;
        };
        let b = &mut editor.scratch;
        let mut segments = s.segments.clone();
        let mut ws = Workspace::new(&mut b.nodes, &mut b.boundaries, &mut b.path);
        let direction = if expand == 0 {
            Resize::Shrink
        } else {
            Resize::Expand
        };
        let Ok(boundary) = segments::resize(
            &mut ws,
            model,
            &s.reading,
            &mut segments,
            index,
            direction,
            LIMITS,
        ) else {
            return -1;
        };
        let left = segments[index];
        let right = segments[index + 1];
        let pair = &s.reading[left.start..right.end];
        let mut surfaces = [String::new(), String::new()];
        let mut step = 0;
        while let Some(piece) = ws.piece(step, model, pair) {
            surfaces[usize::from(left.start + piece.start >= boundary)].push_str(piece.surface);
            step += 1;
        }
        if surfaces.iter().any(String::is_empty) {
            return -1;
        }
        s.segments = segments;
        for (target, replacement) in s.surfaces[index..=index + 1].iter_mut().zip(surfaces) {
            *target = replacement;
        }
        s.alternatives.clear();
        s.stop = "Edited".to_owned();
        snapshot(s)
    })
}

#[no_mangle]
pub extern "C" fn ce_commit(owner: i32, candidate: usize, prefix: usize) -> i32 {
    with_editor(|_, editor| {
        let Some(s) = editor.selections.get(&owner).filter(|s| current(s, owner)) else {
            return -1;
        };
        if candidate != 0 && s.segments.iter().any(|segment| segment.locked) {
            return -1;
        }
        let (end, text) = if prefix == 0 {
            let Some(text) = s.candidate(candidate) else {
                return -1;
            };
            (s.reading.len(), text)
        } else {
            let Some(segment) = s.segments.get(prefix - 1) else {
                return -1;
            };
            if candidate != 0 {
                return -1;
            }
            (segment.end, s.surfaces[..prefix].concat())
        };
        let rc = ownership::transaction(owner, |session| {
            session.commit_contextual(&s.reading, end, &text)
        });
        if rc == 0 {
            editor.selections.remove(&owner);
        }
        rc
    })
}

#[no_mangle]
pub extern "C" fn ce_clear(owner: i32) {
    EDIT.with_borrow_mut(|edit| {
        if let Some(editor) = edit {
            editor.selections.remove(&owner);
        }
    });
}

/// Commit the whole preedit in a selected kana script using the ABI 2 registry.
#[no_mangle]
pub extern "C" fn ce_commit_kana(owner: i32, katakana: u32) -> i32 {
    let Some(reading) = reading(owner).filter(|text| !text.is_empty() && katakana <= 1) else {
        return -1;
    };
    let surface: String = reading
        .chars()
        .map(|c| {
            if katakana == 1 {
                ime_ja::kana::to_katakana_char(c)
            } else if ('ァ'..='ヶ').contains(&c) {
                char::from_u32(u32::from(c) - 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect();
    let rc = ownership::transaction(owner, |session| {
        session.commit_contextual(&reading, reading.len(), &surface)
    });
    if rc == 0 {
        ce_clear(owner);
    }
    rc
}
