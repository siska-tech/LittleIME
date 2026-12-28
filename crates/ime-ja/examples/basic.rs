//! Type "nihongo", convert it and commit the first candidate.
//!
//! `cargo run -p ime-ja --example basic`
use ime_core::{InputAction, InputMode};
use ime_dict::Dict;
use ime_ja::session::Session;

fn main() {
    // Every byte of the dictionary is checked here, before it is used.
    let dict = Dict::open(include_bytes!("../../../dictionaries/ja-mini.bin")).unwrap();
    let mut session = Session::<1024>::new(&dict, InputMode::Hiragana);

    for key in "nihongo".chars() {
        session.handle(InputAction::InsertScalar(key)).unwrap();
    }
    assert_eq!(session.pending(), "にほんご");

    session.handle(InputAction::Convert).unwrap();
    session.handle(InputAction::Commit).unwrap();
    assert_eq!(session.output(), "日本語");
    println!("{}", session.output());
}
