//! Browser adapter for the supported LIDC v1 engine.
//! ABI v2 retains output until acknowledgement.

use ime_core::InputAction;
use ime_ja::session::{Candidate, CandidateText};
use std::cell::RefCell;

#[cfg(all(feature = "contextual-probe", target_arch = "wasm32"))]
mod contextual_probe;
mod ownership;
pub use ownership::*;
use ownership::{apply, with_dictionary, with_session, Sess};

/// Browser ABI version.
pub const ABI: u32 = 2;

thread_local! {
    static OUTBUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Return the raw browser ABI version.
#[no_mangle]
pub extern "C" fn abi_version() -> u32 {
    ABI
}
fn action_from(u: u8) -> Option<InputAction> {
    Some(match u {
        1 => InputAction::Backspace,
        2 => InputAction::Delete,
        3 => InputAction::MoveLeft,
        4 => InputAction::MoveRight,
        5 => InputAction::Convert,
        6 => InputAction::NextCandidate,
        7 => InputAction::PreviousCandidate,
        8 => InputAction::ExpandSegment,
        9 => InputAction::ShrinkSegment,
        10 => InputAction::Commit,
        11 => InputAction::Cancel,
        12 => InputAction::SwitchLanguage,
        _ => return None,
    })
}

/// Apply an enumerated action. `0` ok, `-1` unknown action, `-2` bad session,
/// `-3` engine refused the action in the current state.
#[no_mangle]
pub extern "C" fn session_action(sess_id: i32, action: u8) -> i32 {
    let Some(a) = action_from(action) else {
        return -1;
    };
    apply(sess_id, a)
}

/// Insert one Unicode scalar. `0` ok, `-2` bad session, `-3` engine refused.
#[no_mangle]
pub extern "C" fn session_insert(sess_id: i32, codepoint: u32) -> i32 {
    let Some(c) = char::from_u32(codepoint) else {
        return -1;
    };
    apply(sess_id, InputAction::InsertScalar(c))
}

fn json_escape_into(s: &str, out: &mut Vec<u8>) {
    for c in s.chars() {
        match c {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\r' => out.extend_from_slice(b"\\r"),
            '\t' => out.extend_from_slice(b"\\t"),
            c if (c as u32) < 0x20 => {
                out.extend_from_slice(format!("\\u{:04x}", c as u32).as_bytes());
            }
            c => {
                let mut b = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            }
        }
    }
}

fn json_str(s: &str) -> String {
    let mut v = Vec::with_capacity(s.len() + 2);
    v.push(b'"');
    json_escape_into(s, &mut v);
    v.push(b'"');
    String::from_utf8(v).unwrap_or_else(|_| "\"\"".into())
}

/// Read a non-destructive snapshot and its pending transaction.
#[no_mangle]
pub extern "C" fn session_state(sess_id: i32) -> i32 {
    let json = match with_session(sess_id, |tracked| {
        let s = &mut tracked.session;
        let mut out = String::from("{");
        out.push_str(&format!("\"state\":{},", s.state() as u32));
        out.push_str(&format!("\"mode\":{},", s.mode() as u32));
        out.push_str(&format!("\"caret\":{},", s.caret()));
        out.push_str(&format!("\"selected\":{},", s.selected()));
        out.push_str(&format!("\"pending\":{},", json_str(s.pending())));
        out.push_str(&format!("\"output\":{},", json_str(s.output())));
        out.push_str(&format!("\"commitId\":{},", tracked.commit));
        out.push_str(&format!("\"hasPreedit\":{},", s.has_preedit()));
        out.push_str("\"candidates\":[");
        // Snapshot the Copy candidate tags first so the immutable borrow from
        // `s.candidates()` is released before we `&mut` borrow for rendering.
        let snapshot: Vec<Candidate> = s.candidates().to_vec();
        for (i, cand) in snapshot.iter().enumerate() {
            let (kind, exact) = match cand {
                Candidate::DictExact { .. } => ("exact", 1u8),
                Candidate::DictPrefix { .. } => ("prefix", 1u8),
                Candidate::RawKana => ("kana", 0u8),
                Candidate::Katakana => ("katakana", 0u8),
                Candidate::Direct => ("direct", 0u8),
            };
            let text = render(s, i);
            if i > 0 {
                out.push(',');
            }
            out.push_str(&format!(
                "{{\"text\":{},\"kind\":\"{kind}\",\"exact\":{exact}}}",
                json_str(&text)
            ));
        }
        out.push_str("]}");
        out
    }) {
        Some(j) => j,
        None => "{\"error\":\"bad-session\"}".to_string(),
    };
    OUTBUF.with(|b| {
        let mut b = b.borrow_mut();
        b.clear();
        b.extend_from_slice(json.as_bytes());
        b.len() as i32
    })
}

/// Render candidate `i`'s text (surface for split/prefix candidates).
fn render(s: &mut Sess, i: usize) -> String {
    let mut scratch = ime_core::Utf8Buf::<256>::new();
    match s.candidate_text(i, &mut scratch) {
        Some(CandidateText::Full(t)) => t.to_string(),
        Some(CandidateText::Split { surface, .. }) => surface.to_string(),
        None => String::new(),
    }
}

/// Write a dictionary stats JSON to the out-buffer; returns byte length.
#[no_mangle]
pub extern "C" fn dict_stats(dict_id: i32) -> i32 {
    let json = with_dictionary(dict_id, |d| format!(
        "{{\"version\":{},\"entryCount\":{},\"dictId\":{},\"totalBytes\":{},\"indexBytes\":{},\"poolBytes\":{},\"posBytes\":{}}}",
        d.version(), d.entry_count(), d.dict_id(), d.size_bytes(),
        d.index_bytes(), d.pool_bytes(), d.pos_bytes(),
    ))
        .unwrap_or_else(|| "{\"error\":\"bad-dict\"}".to_string());
    OUTBUF.with(|b| {
        let mut b = b.borrow_mut();
        b.clear();
        b.extend_from_slice(json.as_bytes());
        b.len() as i32
    })
}

/// Current out-buffer byte offset.
#[no_mangle]
pub extern "C" fn out_ptr() -> u32 {
    OUTBUF.with(|b| b.borrow().as_ptr() as u32)
}

/// Current out-buffer byte length.
#[no_mangle]
pub extern "C" fn out_len() -> u32 {
    OUTBUF.with(|b| b.borrow().len() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_dict() -> Vec<u8> {
        let entries = vec![
            ime_builder::Entry {
                reading: "にほん".into(),
                surface: "日本".into(),
                freq: 1000,
                pos: "名詞".into(),
            },
            ime_builder::Entry {
                reading: "にほん".into(),
                surface: "二本".into(),
                freq: 500,
                pos: "名詞".into(),
            },
        ];
        ime_builder::build_vec(&entries).unwrap()
    }

    fn read_out_json() -> String {
        let len = out_len() as usize;
        let ptr = out_ptr() as usize;
        // In native tests the Vec data is process memory; copy via slice.
        let s = OUTBUF.with(|b| String::from_utf8(b.borrow().clone()).unwrap());
        assert_eq!(len, s.len());
        let _ = ptr;
        s
    }

    #[test]
    fn abi_and_session_roundtrip() {
        assert_eq!(abi_version(), 2);
        let bytes = tiny_dict();
        let d = dict_load_bytes(&bytes);
        assert!(d > 0);
        assert_eq!(dict_entry_count(d), 2);
        let s = session_new(d, 0);
        assert!(s > 0);
        for c in "nihon".chars() {
            assert_eq!(session_insert(s, c as u32), 0);
        }
        assert_eq!(session_action(s, 5), 0); // Convert
        let n = session_state(s);
        assert!(n > 0);
        let json = read_out_json();
        assert!(json.contains("日本"), "{json}");
        assert!(json.contains("\"candidates\":[{"));
        assert_eq!(session_action(s, 10), 0); // Commit
        let first = read_after(session_state(s));
        assert_eq!(first, read_after(session_state(s)));
        let commit = with_session(s, |t| t.commit).unwrap();
        assert_ne!(commit, 0);
        assert_eq!(session_free(s), -5);
        assert_eq!(session_ack(s, commit.wrapping_add(1)), -3);
        assert_eq!(session_ack(s, commit), 0);
        assert_eq!(session_ack(s, commit), -3);
        assert_eq!(session_free(s), 0);
        assert_eq!(session_free(s), -2);
        assert_eq!(dict_free(d), 0);
    }

    #[test]
    fn bad_session_and_dict_are_graceful() {
        assert_eq!(dict_load_bytes(b"not a dictionary"), -2);
        assert_eq!(session_new(999, 0), -2);
        assert_eq!(session_action(999, 5), -2);
        assert!(read_after(session_state(999)).contains("bad-session"));
        assert!(read_after(dict_stats(999)).contains("bad-dict"));
    }

    fn read_after(n: i32) -> String {
        assert!(n > 0);
        OUTBUF.with(|b| String::from_utf8(b.borrow().clone()).unwrap())
    }

    #[test]
    fn dict_stats_json_shape() {
        let bytes = tiny_dict();
        let d = dict_load_bytes(&bytes);
        assert!(read_after(dict_stats(d)).contains("\"entryCount\":2"));
    }
}
