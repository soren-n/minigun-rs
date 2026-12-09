//! Generators of characters and strings.

use std::rc::Rc;

use super::{
    COLLECTION_BOUND, Generator, count, draw_small_nat, sized_cardinality,
};
use crate::cardinality::Cardinality;
use crate::rng::Rng;
use crate::shrink;

/// The printable ASCII characters, in the order of Python's
/// `string.printable`: digits, letters, punctuation, then whitespace
/// (space, tab, newline, carriage return, vertical tab, form feed).
/// minigun-py's default alphabet.
pub const PRINTABLE: &str = "0123456789\
    abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ\
    !\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~ \t\n\r\x0b\x0c";

/// [`PRINTABLE`] and ten characters of two to four bytes in UTF-8: an
/// accented letter, a sharp s, a Greek and a Cyrillic letter, a combining
/// accent, the euro sign, a CJK ideograph, a zero-width space, a musical
/// symbol and a Gothic letter.
///
/// About one character in eleven is multi-byte: a third of the strings
/// [`strings`] draws hold one, and about half of those of eight
/// characters. Code that slices strings at byte indices, or counts bytes
/// as characters, fails on them.
pub const DEFAULT_ALPHABET: &str = "0123456789\
    abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ\
    !\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~ \t\n\r\x0b\x0c\
    \u{e9}\u{df}\u{3a9}\u{436}\u{301}\u{20ac}\u{4e2d}\u{200b}\
    \u{1d11e}\u{10348}";

/// The characters of an alphabet, checked non-empty.
fn alphabet_chars(name: &str, alphabet: &str) -> Rc<[char]> {
    let chars: Rc<[char]> = alphabet.chars().collect();
    assert!(!chars.is_empty(), "{name} requires a non-empty alphabet");
    chars
}

/// A generator of characters from `alphabet`, each position equally
/// likely, so a character listed twice is drawn twice as often. A
/// character shrinks toward the alphabet's first, through the characters
/// listed before its first occurrence; the cardinality counts distinct
/// characters.
///
/// # Panics
///
/// When the alphabet is empty.
#[must_use]
pub fn chars(alphabet: &str) -> Generator<char> {
    let alphabet = alphabet_chars("chars", alphabet);
    // The position of each character's first occurrence, so a repeated
    // character shrinks as its first and never to itself.
    let first: Rc<[usize]> = alphabet
        .iter()
        .map(|c| alphabet.iter().position(|d| d == c).expect("present"))
        .collect();
    let distinct = first.iter().enumerate().filter(|&(i, &f)| i == f).count();
    let size = u128::try_from(distinct).expect("a count fits");
    let last_pos = (alphabet.len() - 1) as u64;
    let alpha_for_map = Rc::clone(&alphabet);
    let to_char: Rc<dyn Fn(usize) -> char> =
        Rc::new(move |index| alpha_for_map[index]);
    Generator::with_pure_state(
        count(Some(size)),
        true,
        (alphabet, first, last_pos, to_char),
        |(_, first, last_pos, to_char), rng| {
            #[allow(clippy::cast_possible_truncation)]
            let index = first[rng.lemire(*last_pos) as usize];
            Some(shrink::map_rc(shrink::integer(0, index), to_char))
        },
        |(alphabet, _, last_pos, _), rng| {
            #[allow(clippy::cast_possible_truncation)]
            Some(alphabet[rng.lemire(*last_pos) as usize])
        },
    )
}

/// The first surrogate code point, which no `char` holds.
const SURROGATES_START: u32 = 0xd800;

/// The number of surrogate code points.
const SURROGATES: u32 = 0x800;

/// The index of `c` among the characters, surrogates skipped.
fn char_index(c: char) -> u32 {
    let code = u32::from(c);
    if code >= SURROGATES_START {
        code - SURROGATES
    } else {
        code
    }
}

/// The character at `index` among the characters, surrogates skipped.
#[cfg(test)]
fn char_at(index: u32) -> char {
    let code = if index >= SURROGATES_START {
        index + SURROGATES
    } else {
        index
    };
    char::from_u32(code).expect("an index below the character count")
}

/// A generator of characters `c` with `lower_bound <= c <= upper_bound`,
/// every character in the range equally likely; surrogates are not
/// characters and are skipped. A character shrinks toward `lower_bound`.
///
/// `char_range('\0', char::MAX)` draws from all of Unicode.
///
/// # Panics
///
/// When `lower_bound > upper_bound`.
#[must_use]
pub fn char_range(lower_bound: char, upper_bound: char) -> Generator<char> {
    assert!(
        lower_bound <= upper_bound,
        "char_range requires lower_bound <= upper_bound, got \
         {lower_bound:?} > {upper_bound:?}"
    );
    let (low, high) = (char_index(lower_bound), char_index(upper_bound));
    let span = u64::from(high - low);
    Generator::with_pure_state(
        count(Some(u128::from(high - low) + 1)),
        true,
        (low, span),
        |&(low, span), rng| {
            #[allow(clippy::cast_possible_truncation)]
            let index = low + rng.lemire(span) as u32;
            Some(shrink::char_from_index(low, index))
        },
        |&(low, span), rng| {
            Some(shrink::char_at_u64(u64::from(low) + rng.lemire(span)))
        },
    )
}

/// Stack buffer size for pre-sizing multi-byte UTF-8 strings without reallocs.
const DRAW_STRING_STACK_CHARS: usize = 128;

/// A string value of `lower_bound..=upper_bound` characters drawn from
/// `alphabet`, without constructing a shrink tree.
#[allow(clippy::cast_possible_truncation)]
fn draw_string_value(
    rng: &mut Rng,
    lower_bound: usize,
    upper_bound: usize,
    alphabet: &[char],
    all_ascii: bool,
) -> String {
    let length = rng.draw_int(lower_bound, upper_bound);
    let last_pos = (alphabet.len() - 1) as u64;
    if length == 0 {
        String::new()
    } else if all_ascii {
        let mut bytes = Vec::with_capacity(length);
        for _ in 0..length {
            bytes.push(alphabet[rng.lemire(last_pos) as usize] as u8);
        }
        String::from_utf8(bytes).expect("all_ascii guarantees valid UTF-8")
    } else if length <= DRAW_STRING_STACK_CHARS {
        let mut chars = ['\0'; DRAW_STRING_STACK_CHARS];
        let mut total_bytes = 0usize;
        for slot in &mut chars[..length] {
            let ch = alphabet[rng.lemire(last_pos) as usize];
            total_bytes += ch.len_utf8();
            *slot = ch;
        }
        let mut value = String::with_capacity(total_bytes);
        for &ch in &chars[..length] {
            value.push(ch);
        }
        value
    } else {
        let mut value = String::with_capacity(length);
        for _ in 0..length {
            value.push(alphabet[rng.lemire(last_pos) as usize]);
        }
        value
    }
}

/// A string of `lower_bound..=upper_bound` characters drawn from
/// `alphabet`, as minigun-py's `_draw_string`.
fn draw_string(
    rng: &mut Rng,
    lower_bound: usize,
    upper_bound: usize,
    alphabet: &[char],
    all_ascii: bool,
) -> shrink::Dissection<String> {
    let value =
        draw_string_value(rng, lower_bound, upper_bound, alphabet, all_ascii);
    shrink::string(value, lower_bound)
}

/// A generator of strings over `alphabet` of up to 100 characters,
/// biased short: the length is drawn as [`vecs`](super::vecs)' is.
///
/// Characters are drawn from the alphabet's positions, each equally
/// likely, so a character listed twice is drawn twice as often. Strings
/// shrink by removing chunks of characters, largest first (see
/// [`shrink::string`]); characters do not shrink. minigun-py's
/// `strings`; its default alphabet is [`PRINTABLE`], and
/// [`DEFAULT_ALPHABET`] adds multi-byte characters.
///
/// ```
/// use minigun::generate::{strings, PRINTABLE};
/// use minigun::Rng;
///
/// let drawn = strings(PRINTABLE).sample(&mut Rng::seed(1)).unwrap();
/// assert!(drawn.head.chars().all(|c| PRINTABLE.contains(c)));
/// ```
///
/// # Panics
///
/// When the alphabet is empty.
#[must_use]
pub fn strings(alphabet: &str) -> Generator<String> {
    let alphabet = alphabet_chars("strings", alphabet);
    let all_ascii = alphabet.iter().all(char::is_ascii);
    let size = Cardinality::finite(alphabet.len() as u64);
    Generator::with_pure_state(
        sized_cardinality(0, COLLECTION_BOUND, size),
        true,
        (alphabet, all_ascii),
        |(alphabet, all_ascii), rng| {
            let bound = draw_small_nat(rng);
            Some(draw_string(rng, 0, bound, alphabet, *all_ascii))
        },
        |(alphabet, all_ascii), rng| {
            let bound = draw_small_nat(rng);
            Some(draw_string_value(rng, 0, bound, alphabet, *all_ascii))
        },
    )
}

/// A generator of strings over `alphabet` with a length `l` in
/// characters where `lower_bound <= l <= upper_bound`, every length
/// equally likely.
///
/// Characters are drawn as [`strings`] draws them; strings shrink by
/// removals while at least `lower_bound` characters remain. Ticker
/// symbols, for example, are
/// `bounded_strings(1, 5, "ABCDEFGHIJKLMNOPQRSTUVWXYZ")`.
///
/// # Panics
///
/// When `lower_bound > upper_bound`, or the alphabet is empty.
#[must_use]
pub fn bounded_strings(
    lower_bound: usize,
    upper_bound: usize,
    alphabet: &str,
) -> Generator<String> {
    assert!(
        lower_bound <= upper_bound,
        "bounded_strings requires lower_bound <= upper_bound, got \
         {lower_bound} > {upper_bound}"
    );
    let alphabet = alphabet_chars("bounded_strings", alphabet);
    let all_ascii = alphabet.iter().all(char::is_ascii);
    let size = Cardinality::finite(alphabet.len() as u64);
    Generator::with_pure_state(
        sized_cardinality(lower_bound, upper_bound, size),
        true,
        (lower_bound, upper_bound, alphabet, all_ascii),
        |(lo, hi, alphabet, all_ascii), rng| {
            Some(draw_string(rng, *lo, *hi, alphabet, *all_ascii))
        },
        |(lo, hi, alphabet, all_ascii), rng| {
            Some(draw_string_value(rng, *lo, *hi, alphabet, *all_ascii))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::heads;

    fn draws<T: Clone + 'static>(
        generator: &Generator<T>,
        seed: u64,
        count: usize,
    ) -> Vec<T> {
        let mut rng = Rng::seed(seed);
        (0..count)
            .map(|_| generator.sample(&mut rng).expect("no discards").head)
            .collect()
    }

    #[test]
    fn printable_is_pythons_string_printable() {
        assert_eq!(PRINTABLE.chars().count(), 100);
        assert!(PRINTABLE.starts_with("0123456789abc"));
        assert!(PRINTABLE.ends_with("~ \t\n\r\x0b\x0c"));
        assert!(DEFAULT_ALPHABET.starts_with(PRINTABLE));
        assert_eq!(DEFAULT_ALPHABET.chars().count(), 110);
        let widths: Vec<usize> = DEFAULT_ALPHABET
            .chars()
            .skip(100)
            .map(char::len_utf8)
            .collect();
        assert_eq!(widths, [2, 2, 2, 2, 2, 3, 3, 3, 4, 4]);
    }

    #[test]
    fn chars_draw_from_the_alphabet_and_shrink_to_its_first() {
        let drawn = draws(&chars("xyz"), 1, 100);
        assert!(drawn.iter().all(|c| "xyz".contains(*c)));
        let tree = chars("xyz").sample(&mut Rng::seed(2)).unwrap();
        assert!(tree.head == 'x' || heads(&tree)[0] == 'x');
        assert_eq!(chars("ab").cardinality(), Cardinality::finite(2));
        // A repeated character shrinks as its first occurrence.
        assert_eq!(chars("bab").cardinality(), Cardinality::finite(2));
        let mut rng = Rng::seed(3);
        for _ in 0..50 {
            let tree = chars("bab").sample(&mut rng).unwrap();
            let expected: &[char] = if tree.head == 'b' { &[] } else { &['b'] };
            assert_eq!(heads(&tree), expected);
        }
    }

    #[test]
    fn char_ranges_skip_surrogates() {
        let around = char_range('\u{d7ff}', '\u{e000}');
        assert_eq!(around.cardinality(), Cardinality::finite(2));
        let drawn = draws(&around, 3, 50);
        assert!(drawn.contains(&'\u{d7ff}') && drawn.contains(&'\u{e000}'));
        let all = char_range('\0', char::MAX);
        assert_eq!(all.cardinality(), Cardinality::finite(0x0011_0000 - 0x800));
        let tree = all.sample(&mut Rng::seed(4)).unwrap();
        assert!(tree.head == '\0' || heads(&tree)[0] == '\0');
        for index in [0, 0xd7ff, 0xd800, 0x10_f7ff] {
            assert_eq!(char_index(char_at(index)), index);
        }
    }

    #[test]
    fn strings_keep_their_alphabet_and_length() {
        let drawn = draws(&bounded_strings(2, 4, "ab\u{e9}"), 5, 200);
        assert!(drawn.iter().all(|s| (2..=4).contains(&s.chars().count())));
        assert!(
            drawn
                .iter()
                .all(|s| s.chars().all(|c| "ab\u{e9}".contains(c)))
        );
        let long = draws(&strings(PRINTABLE), 6, 500);
        assert!(long.iter().all(|s| s.chars().count() <= 100));
        assert!(long.iter().any(String::is_empty));
    }

    #[test]
    fn string_cardinalities_follow_minigun_py() {
        // minigun-py: _sized_cardinality(1, 3, finite(2)) == 14.
        assert_eq!(
            bounded_strings(1, 3, "ab").cardinality(),
            Cardinality::finite(14)
        );
        // 100^100 + ... + 1, about 1e200: still finite, as in minigun-py.
        assert!(strings(PRINTABLE).cardinality().size() > 1e200);
    }

    #[test]
    #[should_panic(expected = "strings requires a non-empty alphabet")]
    fn strings_refuse_an_empty_alphabet() {
        let _ = strings("");
    }

    #[test]
    #[should_panic(
        expected = "bounded_strings requires lower_bound <= upper_bound"
    )]
    fn bounded_strings_refuse_reversed_bounds() {
        let _ = bounded_strings(3, 2, "a");
    }

    #[test]
    #[should_panic(expected = "char_range requires lower_bound <= upper_bound")]
    fn char_range_refuses_reversed_bounds() {
        let _ = char_range('b', 'a');
    }

    /// Draws cross-checked against an independent Python reimplementation
    /// of minigun-py's draw procedures over the same random source.
    #[test]
    fn string_draws_are_pinned() {
        assert_eq!(
            draws(&strings(PRINTABLE), 21, 6),
            [
                "v/2 H\n",
                "X~",
                "X1ke",
                "ZT3!m\"p,fv(}/$ LcDDCdCZmuL%T6fS:Y]sO&4tT^<Mz#a\x0b1_5",
                "",
                "xQ",
            ]
        );
        assert_eq!(
            draws(&bounded_strings(1, 4, "ab\u{e9}"), 22, 8),
            [
                "aaaa",
                "ab",
                "b\u{e9}b",
                "a",
                "a",
                "bb",
                "b\u{e9}b",
                "aaa\u{e9}"
            ]
        );
    }
}
