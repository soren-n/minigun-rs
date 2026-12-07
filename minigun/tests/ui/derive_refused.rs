// Types `Generate` cannot be derived for, and misplaced options.
use minigun::Generate;

#[derive(Clone, Copy, Generate)]
union Bits {
    word: u32,
    bytes: [u8; 4],
}

#[derive(Clone, Generate)]
enum Empty {}

#[derive(Clone, Generate)]
enum Never {
    #[generate(weight = 0)]
    A,
}

#[derive(Clone, Generate)]
enum Misplaced {
    #[generate(with = minigun::generate::bools())]
    A(bool),
}

#[derive(Clone, Generate)]
struct Unknown(#[generate(depth = 3)] u8);

#[derive(Clone, Generate)]
struct Borrowing<'a>(&'a u8);

fn main() {}
