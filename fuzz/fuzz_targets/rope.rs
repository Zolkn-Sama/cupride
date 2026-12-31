//! Rope : une suite d'éditions arbitraires donne le même texte que la référence
//! (`StringBuffer`), et les invariants de l'arbre tiennent après chaque opération.
#![no_main]

use arbitrary::Arbitrary;
use cupride_text::{Rope, StringBuffer, TextBuffer};
use libfuzzer_sys::fuzz_target;

#[derive(Arbitrary, Debug)]
enum Op {
    Insert { offset: usize, text: String },
    Remove { start: usize, end: usize },
    Slice { start: usize, end: usize },
    ByteToLine(usize),
    LineToByte(usize),
}

#[derive(Arbitrary, Debug)]
struct Input {
    initial: String,
    ops: Vec<Op>,
}

fuzz_target!(|input: Input| {
    let mut rope = Rope::from_text(&input.initial);
    let mut reference = StringBuffer::from_text(&input.initial);
    for op in input.ops {
        match op {
            Op::Insert { offset, text } => {
                assert_eq!(rope.insert(offset, &text), reference.insert(offset, &text));
            }
            Op::Remove { start, end } => {
                assert_eq!(rope.remove(start..end), reference.remove(start..end));
            }
            Op::Slice { start, end } => {
                assert_eq!(rope.slice(start..end), reference.slice(start..end));
            }
            Op::ByteToLine(offset) => {
                assert_eq!(rope.byte_to_line(offset), reference.byte_to_line(offset));
            }
            Op::LineToByte(line) => {
                assert_eq!(rope.line_to_byte(line), reference.line_to_byte(line));
            }
        }
        if let Err(e) = rope.check_invariants() {
            panic!("invariant de la rope violé : {e}");
        }
        assert_eq!(rope.len_bytes(), reference.len_bytes());
        assert_eq!(rope.len_lines(), reference.len_lines());
    }
    let len = reference.len_bytes();
    assert_eq!(rope.slice(0..len), reference.slice(0..len));
});
