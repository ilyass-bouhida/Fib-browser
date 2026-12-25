//! The word keys that the system's edit control does not have.
//!
//! Ctrl+Backspace in an edit control deletes nothing: the system turns the
//! chord into the character U+007F, and the control puts it in the text as
//! a box. Each edit of Nea (the field, the fields of Settings) gets the two
//! chords that a person expects there: Ctrl+Backspace deletes back to the
//! start of the word, Ctrl+Delete deletes on to the start of the next one.
//! A selection goes first, as with Backspace alone. The delete goes through
//! `EM_REPLACESEL`, so Ctrl+Z brings the text back and the parent gets its
//! `EN_CHANGE`.

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        UI::{
            Controls::{EM_GETSEL, EM_REPLACESEL, EM_SETSEL},
            Input::KeyboardAndMouse::{GetKeyState, VK_BACK, VK_CONTROL, VK_DELETE, VK_MENU},
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::{
                ES_READONLY, GWL_STYLE, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, SendMessageW, WM_CHAR,
                WM_KEYDOWN,
            },
        },
    },
    core::w,
};

/// The character that Ctrl+Backspace types.
const DELETE_CHAR: usize = 0x7F;
const SUBCLASS_ID: usize = 0x454B;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Mark,
}

/// A UTF-16 unit as a part of a word, a blank or a punctuation mark. Half
/// of a surrogate pair is a part of a word: a delete never cuts a pair.
fn class(unit: u16) -> Class {
    match char::from_u32(u32::from(unit)) {
        Some(c) if c.is_whitespace() => Class::Space,
        Some(c) if c.is_ascii_punctuation() && c != '_' => Class::Mark,
        _ => Class::Word,
    }
}

/// Where Ctrl+Backspace deletes back to from `caret` (UTF-16 units): over
/// the blanks before the caret, then over one word or one run of marks.
pub fn word_start(text: &[u16], caret: usize) -> usize {
    let mut at = caret.min(text.len());
    while at > 0 && class(text[at - 1]) == Class::Space {
        at -= 1;
    }
    if at > 0 {
        let run = class(text[at - 1]);
        while at > 0 && class(text[at - 1]) == run {
            at -= 1;
        }
    }
    at
}

/// Where Ctrl+Delete deletes on to from `caret`: over one word or one run
/// of marks, then over the blanks after it.
pub fn word_end(text: &[u16], caret: usize) -> usize {
    let mut at = caret.min(text.len());
    if at < text.len() && class(text[at]) != Class::Space {
        let run = class(text[at]);
        while at < text.len() && class(text[at]) == run {
            at += 1;
        }
    }
    while at < text.len() && class(text[at]) == Class::Space {
        at += 1;
    }
    at
}

/// What Ctrl+Backspace deletes with (`from`, `to`) selected. A selection
/// goes alone, as with Backspace. `completed`: a selection that ends at the
/// end of the text is a completion that the field put after the typed text,
/// and the word before it goes with it: one chord deletes what was typed.
pub fn back_range(text: &[u16], from: usize, to: usize, completed: bool) -> (usize, usize) {
    if from == to || (completed && to == text.len()) { (word_start(text, from), to) } else { (from, to) }
}

/// What Ctrl+Delete deletes with (`from`, `to`) selected.
pub fn forward_range(text: &[u16], from: usize, to: usize) -> (usize, usize) {
    if from == to { (from, word_end(text, from)) } else { (from, to) }
}

/// The word keys of an edit control. Some: the message is done.
/// `completed`: refer to `back_range`.
///
/// # Safety
/// `edit` is an edit control of this thread.
pub unsafe fn handle(edit: HWND, msg: u32, wparam: WPARAM, completed: bool) -> Option<LRESULT> {
    match msg {
        // With or without the chord: the box is never text.
        WM_CHAR if wparam.0 == DELETE_CHAR => Some(LRESULT(0)),
        WM_KEYDOWN if wparam.0 == usize::from(VK_BACK.0) || wparam.0 == usize::from(VK_DELETE.0) => unsafe {
            // AltGr is Ctrl+Alt: not this chord.
            if GetKeyState(i32::from(VK_CONTROL.0)) >= 0 || GetKeyState(i32::from(VK_MENU.0)) < 0 {
                return None;
            }
            if GetWindowLongW(edit, GWL_STYLE) as u32 & ES_READONLY as u32 != 0 {
                return Some(LRESULT(0));
            }
            let (mut from, mut to) = (0u32, 0u32);
            SendMessageW(
                edit,
                EM_GETSEL,
                Some(WPARAM(&mut from as *mut u32 as usize)),
                Some(LPARAM(&mut to as *mut u32 as isize)),
            );
            let mut text = vec![0u16; GetWindowTextLengthW(edit).max(0) as usize + 1];
            let len = GetWindowTextW(edit, &mut text).max(0) as usize;
            text.truncate(len);
            let selected = (from as usize, to as usize);
            let (from, to) = if wparam.0 == usize::from(VK_BACK.0) {
                back_range(&text, selected.0, selected.1, completed)
            } else {
                forward_range(&text, selected.0, selected.1)
            };
            if from == to {
                return Some(LRESULT(0));
            }
            if (from, to) != selected {
                SendMessageW(edit, EM_SETSEL, Some(WPARAM(from)), Some(LPARAM(to as isize)));
            }
            // wParam 1: the delete can be undone.
            SendMessageW(edit, EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(w!("").as_ptr() as isize)));
            Some(LRESULT(0))
        },
        _ => None,
    }
}

/// Gives an edit control that has no window procedure of ours the word keys.
pub fn attach(edit: HWND) {
    unsafe {
        let _ = SetWindowSubclass(edit, Some(edit_proc), SUBCLASS_ID, 0);
    }
}

unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match handle(hwnd, msg, wparam, false) {
            Some(done) => done,
            None => DefSubclassProc(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/edit_keys.rs"]
#[rustfmt::skip]
mod tests;
