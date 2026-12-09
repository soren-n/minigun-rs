//! The random source.
//!
//! Every draw in minigun comes from an [`Rng`]: xoshiro256** seeded
//! through SplitMix64, both implemented here so that draws are pinned. A
//! given seed gives the same draws for the same arguments on every
//! platform, Rust version and release of minigun, until a release states
//! otherwise; a change to the draws is a breaking change, since it makes
//! regressions files stale. (Arguments such as `usize::MAX` differ
//! between 32-bit and 64-bit targets, and so do the draws they bound.)
//!
//! Reproducibility comes from seeding, independence from forking. A run
//! has one `u64` seed; each property draws from
//! [`Rng::for_property(seed, desc)`](Rng::for_property), so its draws
//! depend only on the seed and its description, not on which other
//! properties run or in what order. A child source made by
//! [`fork`](Rng::fork) is seeded from one draw on its parent.
//!
//! With `feature = "rand_core"`, [`Rng`] also implements
//! `rand_core::TryRng` (and therefore `rand_core::Rng`) and
//! `rand_core::SeedableRng`.
//!
//! ```
//! use minigun::Rng;
//!
//! let mut rng = Rng::seed(42);
//! let die = rng.draw_int(1, 6);
//! assert!((1..=6).contains(&die));
//!
//! let mut again = Rng::seed(42);
//! assert_eq!(again.draw_int(1, 6), die);
//! ```

use crate::integer::Integer;

/// The increment of SplitMix64: the odd integer nearest to 2^64 / phi.
const GOLDEN_GAMMA: u64 = 0x9e37_79b9_7f4a_7c15;

/// The SplitMix64 output function: a bijective mix of a 64-bit state.
fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The SplitMix64 generator, used only to expand a seed into a
/// xoshiro256** state.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(GOLDEN_GAMMA);
        mix64(self.0)
    }
}

/// The 64-bit FNV-1a hash of `bytes`: stable, and defined by its
/// constants alone.
fn fnv1a64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    bytes.iter().fold(OFFSET_BASIS, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(PRIME)
    })
}

/// The seed of a property's source: a stable hash of the run seed and
/// the property's description.
///
/// Implemented in the crate, never with `std::hash`, whose hashers are
/// neither stable across releases nor, for `RandomState`, across
/// processes.
fn property_seed(seed: u64, desc: &str) -> u64 {
    mix64(mix64(seed) ^ fnv1a64(desc.as_bytes()))
}

/// A random source: xoshiro256** seeded through SplitMix64.
///
/// Sources are deterministic: two sources made from the same seed give
/// the same draws for the same arguments, on every platform. Draw methods advance the source in
/// place. A source is cheap to clone, and a clone continues with the same
/// draws as the original.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng {
    state: [u64; 4],
}

impl Rng {
    /// A source seeded with `seed`.
    ///
    /// The seed is expanded into the 256-bit state by four SplitMix64
    /// outputs, which are never all zero.
    #[must_use]
    pub fn seed(seed: u64) -> Rng {
        let mut expand = SplitMix64(seed);
        Rng {
            state: [expand.next(), expand.next(), expand.next(), expand.next()],
        }
    }

    /// The source of the property described by `desc` in a run seeded
    /// with `seed`.
    ///
    /// The source depends only on the two arguments, through a stable
    /// hash implemented in the crate, so a property's draws are the same
    /// whichever other properties run alongside it.
    #[must_use]
    pub fn for_property(seed: u64, desc: &str) -> Rng {
        Rng::seed(property_seed(seed, desc))
    }

    /// A child source, seeded from one draw on this source.
    ///
    /// The child is deterministic given this source's history, and its
    /// draws are statistically independent of the parent's later draws
    /// and of other children.
    #[must_use]
    pub fn fork(&mut self) -> Rng {
        Rng::seed(self.next_u64())
    }

    /// The internal 256-bit xoshiro256** state, captured before an attempt
    /// so a respawned shrink worker can redraw that attempt in `O(1)`.
    pub(crate) fn state(&self) -> [u64; 4] {
        self.state
    }

    /// Restore a source from a 256-bit state captured by [`Rng::state`].
    pub(crate) fn from_state(state: [u64; 4]) -> Rng {
        Rng { state }
    }

    /// The next 64 random bits; the step of xoshiro256**.
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let [s0, s1, s2, s3] = &mut self.state;
        let result = s1.wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = *s1 << 17;
        *s2 ^= *s0;
        *s3 ^= *s1;
        *s1 ^= *s2;
        *s0 ^= *s3;
        *s2 ^= t;
        *s3 = s3.rotate_left(45);
        result
    }

    /// The next 128 random bits: two draws, the first giving the high
    /// half.
    #[inline]
    fn next_u128(&mut self) -> u128 {
        let high = u128::from(self.next_u64());
        let low = u128::from(self.next_u64());
        (high << 64) | low
    }

    /// A boolean, each value equally likely.
    #[inline]
    pub fn draw_bool(&mut self) -> bool {
        self.next_u64() >> 63 == 1
    }

    /// An integer `n` with `lower_bound <= n <= upper_bound`, every value
    /// equally likely; for any integer type, `i128` and `u128` included.
    ///
    /// Spans within 64 bits draw with Lemire's multiply-and-reject
    /// method, wider spans by masked rejection; neither is biased.
    ///
    /// # Panics
    ///
    /// When `lower_bound > upper_bound`.
    #[inline]
    pub fn draw_int<T: Integer>(
        &mut self,
        lower_bound: T,
        upper_bound: T,
    ) -> T {
        assert!(
            lower_bound <= upper_bound,
            "draw_int requires lower_bound <= upper_bound, got \
             {lower_bound:?} > {upper_bound:?}"
        );
        if const { std::mem::size_of::<T>() <= 8 } {
            let lower = lower_bound.to_u64_offset();
            let span = upper_bound.to_u64_offset() - lower;
            return T::from_u64_offset(lower + self.lemire(span));
        }
        let lower = lower_bound.to_offset();
        let span = upper_bound.to_offset() - lower;
        T::from_offset(lower + self.draw_offset(span))
    }

    /// An offset `n` with `0 <= n <= span`, every value equally likely.
    #[inline]
    pub(crate) fn draw_offset(&mut self, span: u128) -> u128 {
        if let Ok(span) = u64::try_from(span) {
            return u128::from(self.lemire(span));
        }
        if span == u128::MAX {
            return self.next_u128();
        }
        let mask = u128::MAX >> span.leading_zeros();
        loop {
            let candidate = self.next_u128() & mask;
            if candidate <= span {
                return candidate;
            }
        }
    }

    /// Lemire's nearly divisionless method: an `n` with `0 <= n <= span`,
    /// every value equally likely.
    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    pub(crate) fn lemire(&mut self, span: u64) -> u64 {
        if span == u64::MAX {
            return self.next_u64();
        }
        let range = span + 1;
        // The casts keep the low half of the 128-bit product, by design.
        let mut product = u128::from(self.next_u64()) * u128::from(range);
        if (product as u64) < range {
            let threshold = range.wrapping_neg() % range;
            while (product as u64) < threshold {
                product = u128::from(self.next_u64()) * u128::from(range);
            }
        }
        (product >> 64) as u64
    }

    /// A float `x` with `lower_bound <= x <= upper_bound`.
    ///
    /// Drawn as `lower_bound + (upper_bound - lower_bound) * p` for a
    /// [`probability`](Rng::probability) `p`. When the span overflows (a
    /// range from near `f64::MIN` to near `f64::MAX`), the bounds are
    /// interpolated instead, `lower_bound * (1 - p) + upper_bound * p`,
    /// each term finite. The result is clamped to the range, so rounding
    /// cannot leave it.
    ///
    /// # Panics
    ///
    /// When a bound is not finite, or `lower_bound > upper_bound`.
    pub fn draw_float(&mut self, lower_bound: f64, upper_bound: f64) -> f64 {
        assert!(
            lower_bound.is_finite() && upper_bound.is_finite(),
            "draw_float requires finite bounds, got lower_bound = \
             {lower_bound:?} and upper_bound = {upper_bound:?}"
        );
        assert!(
            lower_bound <= upper_bound,
            "draw_float requires lower_bound <= upper_bound, got \
             {lower_bound:?} > {upper_bound:?}"
        );
        let p = self.probability();
        let span = upper_bound - lower_bound;
        let value = if span.is_finite() {
            lower_bound + span * p
        } else {
            lower_bound * (1.0 - p) + upper_bound * p
        };
        value.clamp(lower_bound, upper_bound)
    }

    /// A float `p` with `0.0 <= p < 1.0`: one of the 2^53 multiples of
    /// 2^-53 in that range, each equally likely.
    #[inline]
    #[allow(clippy::cast_precision_loss)]
    pub fn probability(&mut self) -> f64 {
        // The top 53 bits are exactly representable in an f64.
        (self.next_u64() >> 11) as f64 * f64::from_bits(0x3ca0_0000_0000_0000)
    }

    /// One of `items`, each equally likely.
    ///
    /// # Panics
    ///
    /// When `items` is empty.
    #[inline]
    pub fn choice<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        assert!(!items.is_empty(), "choice requires at least one item");
        &items[self.draw_int(0, items.len() - 1)]
    }

    /// One of `items`, with probability proportional to its weight in
    /// `weights`. Items of weight zero are never drawn.
    ///
    /// # Panics
    ///
    /// When `items` is empty, `weights` and `items` differ in length, or
    /// the total weight is zero or overflows `u64`.
    pub fn weighted_choice<'a, T>(
        &mut self,
        weights: &[u64],
        items: &'a [T],
    ) -> &'a T {
        assert!(
            !items.is_empty(),
            "weighted_choice requires at least one item"
        );
        assert_eq!(
            weights.len(),
            items.len(),
            "weighted_choice received {} weights for {} items",
            weights.len(),
            items.len()
        );
        let total = weights
            .iter()
            .try_fold(0u64, |total, &weight| total.checked_add(weight))
            .expect("weighted_choice requires a total weight within u64");
        assert!(
            total > 0,
            "weighted_choice requires a positive total weight"
        );
        let mut point = self.draw_int(0, total - 1);
        for (&weight, item) in weights.iter().zip(items) {
            if point < weight {
                return item;
            }
            point -= weight;
        }
        unreachable!("the drawn point lies below the total weight")
    }
}

#[cfg(feature = "rand_core")]
#[cfg_attr(docsrs, doc(cfg(feature = "rand_core")))]
impl rand_core::TryRng for Rng {
    type Error = core::convert::Infallible;

    #[allow(clippy::cast_possible_truncation)]
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Ok((self.next_u64() >> 32) as u32)
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        Ok(self.next_u64())
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
        let (chunks, remainder) = dst.as_chunks_mut::<8>();
        for chunk in chunks {
            *chunk = self.next_u64().to_le_bytes();
        }
        if !remainder.is_empty() {
            let word = self.next_u64().to_le_bytes();
            remainder.copy_from_slice(&word[..remainder.len()]);
        }
        Ok(())
    }
}

#[cfg(feature = "rand_core")]
#[cfg_attr(docsrs, doc(cfg(feature = "rand_core")))]
impl rand_core::SeedableRng for Rng {
    type Seed = [u8; 32];

    fn from_seed(seed: Self::Seed) -> Self {
        let state = [
            u64::from_le_bytes([
                seed[0], seed[1], seed[2], seed[3], seed[4], seed[5], seed[6],
                seed[7],
            ]),
            u64::from_le_bytes([
                seed[8], seed[9], seed[10], seed[11], seed[12], seed[13],
                seed[14], seed[15],
            ]),
            u64::from_le_bytes([
                seed[16], seed[17], seed[18], seed[19], seed[20], seed[21],
                seed[22], seed[23],
            ]),
            u64::from_le_bytes([
                seed[24], seed[25], seed[26], seed[27], seed[28], seed[29],
                seed[30], seed[31],
            ]),
        ];
        // xoshiro256** is stuck at zero if the entire 256-bit state is zero.
        if state == [0; 4] {
            Rng::seed(0)
        } else {
            Rng { state }
        }
    }

    fn seed_from_u64(state: u64) -> Self {
        Rng::seed(state)
    }
}

#[cfg(test)]
mod tests {
    use super::{Rng, SplitMix64, fnv1a64};

    /// The first outputs of the reference `splitmix64.c` seeded with
    /// 1234567.
    #[test]
    fn splitmix64_matches_the_reference() {
        let mut expand = SplitMix64(1_234_567);
        let outputs: Vec<u64> = (0..5).map(|_| expand.next()).collect();
        assert_eq!(
            outputs,
            [
                6_457_827_717_110_365_317,
                3_203_168_211_198_807_973,
                9_817_491_932_198_370_423,
                4_593_380_528_125_082_431,
                16_408_922_859_458_223_821,
            ]
        );
    }

    /// The first outputs of the reference `xoshiro256starstar.c` from the
    /// state `[1, 2, 3, 4]`.
    #[test]
    fn xoshiro256starstar_matches_the_reference() {
        let mut rng = Rng {
            state: [1, 2, 3, 4],
        };
        let outputs: Vec<u64> = (0..10).map(|_| rng.next_u64()).collect();
        assert_eq!(
            outputs,
            [
                11_520,
                0,
                1_509_978_240,
                1_215_971_899_390_074_240,
                1_216_172_134_540_287_360,
                607_988_272_756_665_600,
                16_172_922_978_634_559_625,
                8_476_171_486_693_032_832,
                10_595_114_339_597_558_777,
                2_904_607_092_377_533_576,
            ]
        );
    }

    #[test]
    fn equal_seeds_give_equal_draws() {
        let mut a = Rng::seed(9);
        let mut b = Rng::seed(9);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        assert_eq!(Rng::for_property(9, "p"), Rng::for_property(9, "p"));
        assert_ne!(Rng::for_property(9, "p"), Rng::for_property(9, "q"));
        assert_ne!(Rng::for_property(9, "p"), Rng::for_property(10, "p"));
    }

    #[test]
    fn a_fork_is_independent_of_its_parent() {
        let mut parent = Rng::seed(3);
        let mut child = parent.fork();
        let mut sibling = parent.fork();
        let draws = |rng: &mut Rng| [0; 4].map(|_| rng.next_u64());
        let (p, c, s) =
            (draws(&mut parent), draws(&mut child), draws(&mut sibling));
        assert_ne!(p, c);
        assert_ne!(c, s);
    }

    #[test]
    fn narrow_draws_reach_every_value() {
        let mut rng = Rng::seed(1);
        let mut seen = [false; 256];
        for _ in 0..20_000 {
            let value = rng.draw_int(i8::MIN, i8::MAX);
            seen[usize::from(value.cast_unsigned())] = true;
        }
        assert!(seen.iter().all(|&s| s));
        let mut seen = [false; 3];
        for _ in 0..1000 {
            seen[usize::from(rng.draw_int(4u8, 6) - 4)] = true;
        }
        assert_eq!(seen, [true; 3]);
    }

    #[test]
    fn draws_stay_in_their_range() {
        let mut rng = Rng::seed(2);
        for _ in 0..1000 {
            assert_eq!(rng.draw_int(5i64, 5), 5);
            assert!(rng.draw_int(-7i16, -3) <= -3);
            let wide = rng.draw_int(1u128 << 64, (1u128 << 100) + 3);
            assert!((1u128 << 64..=(1u128 << 100) + 3).contains(&wide));
            let top = rng.draw_int(i128::MAX - 2, i128::MAX);
            assert!(top >= i128::MAX - 2);
            let p = rng.probability();
            assert!((0.0..1.0).contains(&p));
            let x = rng.draw_float(f64::MIN, f64::MAX);
            assert!(x.is_finite());
            let y = rng.draw_float(0.25, 0.5);
            assert!((0.25..=0.5).contains(&y));
            assert_eq!(rng.draw_float(1.5, 1.5).to_bits(), 1.5f64.to_bits());
        }
    }

    /// Pearson's chi-square statistic of observed counts against equal
    /// expected counts.
    #[allow(clippy::cast_precision_loss)]
    fn chi_square(counts: &[u32]) -> f64 {
        let total: u32 = counts.iter().sum();
        let expected = f64::from(total) / counts.len() as f64;
        counts
            .iter()
            .map(|&count| (f64::from(count) - expected).powi(2) / expected)
            .sum()
    }

    #[test]
    fn draws_are_uniform() {
        // With 9 degrees of freedom, a statistic above 27.9 has
        // probability 0.001; the seed is fixed, so the test is stable.
        let mut rng = Rng::seed(5);
        let mut digits = [0u32; 10];
        for _ in 0..10_000 {
            digits[usize::from(rng.draw_int(0u8, 9))] += 1;
        }
        assert!(chi_square(&digits) < 27.9, "{digits:?}");
        // Weights 1 and 3 over three items: compare against the
        // equal split of four units.
        let mut units = [0u32; 4];
        for _ in 0..8000 {
            let item = *rng.weighted_choice(&[1, 0, 3], &[0, 1, 2]);
            let unit = if item == 0 { 0 } else { 1 + rng.draw_int(0, 2) };
            units[unit] += 1;
        }
        assert!(chi_square(&units) < 16.3, "{units:?}");
    }

    #[test]
    fn a_range_across_signed_zero_holds_both_zeros() {
        let mut rng = Rng::seed(6);
        for _ in 0..100 {
            assert_eq!(rng.draw_float(-0.0, 0.0), 0.0);
        }
    }

    #[test]
    fn weight_zero_is_never_drawn() {
        let mut rng = Rng::seed(4);
        let mut seen = [0usize; 3];
        for _ in 0..1000 {
            seen[*rng.weighted_choice(&[1, 0, 1], &[0, 1, 2])] += 1;
        }
        assert_eq!(seen[1], 0);
        assert!(seen[0] > 0 && seen[2] > 0);
    }

    #[test]
    #[should_panic(expected = "draw_int requires lower_bound <= upper_bound")]
    fn draw_int_rejects_an_empty_range() {
        Rng::seed(0).draw_int(2, 1);
    }

    #[test]
    #[should_panic(expected = "draw_float requires finite bounds")]
    fn draw_float_rejects_an_infinite_bound() {
        Rng::seed(0).draw_float(0.0, f64::INFINITY);
    }

    #[test]
    #[should_panic(expected = "draw_float requires finite bounds")]
    fn draw_float_rejects_nan() {
        Rng::seed(0).draw_float(f64::NAN, 1.0);
    }

    #[test]
    #[should_panic(expected = "draw_float requires lower_bound <= upper_bound")]
    fn draw_float_rejects_an_empty_range() {
        Rng::seed(0).draw_float(1.0, 0.0);
    }

    #[test]
    #[should_panic(expected = "choice requires at least one item")]
    fn choice_rejects_no_items() {
        Rng::seed(0).choice::<u8>(&[]);
    }

    #[test]
    #[should_panic(expected = "weighted_choice requires at least one item")]
    fn weighted_choice_rejects_no_items() {
        Rng::seed(0).weighted_choice::<u8>(&[], &[]);
    }

    #[test]
    #[should_panic(expected = "weighted_choice received 1 weights for 2 items")]
    fn weighted_choice_rejects_a_length_mismatch() {
        Rng::seed(0).weighted_choice(&[1], &[1, 2]);
    }

    #[test]
    #[should_panic(expected = "weighted_choice requires a positive total")]
    fn weighted_choice_rejects_zero_total() {
        Rng::seed(0).weighted_choice(&[0, 0], &[1, 2]);
    }

    #[test]
    #[should_panic(expected = "weighted_choice requires a total weight within")]
    fn weighted_choice_rejects_an_overflowing_total() {
        Rng::seed(0).weighted_choice(&[u64::MAX, 1], &[1, 2]);
    }

    /// The published FNV-1a test vectors.
    #[test]
    fn fnv1a64_matches_the_reference() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[allow(clippy::cast_possible_truncation)]
    fn ref_draw_int<T: crate::integer::Integer>(
        rng: &mut Rng,
        lo: T,
        hi: T,
    ) -> T {
        let lower = lo.to_offset();
        let span = hi.to_offset() - lower;
        let off = if let Ok(s) = u64::try_from(span) {
            let v = if s == u64::MAX {
                rng.next_u64()
            } else {
                let range = s + 1;
                let mut product =
                    u128::from(rng.next_u64()) * u128::from(range);
                if (product as u64) < range {
                    let threshold = range.wrapping_neg() % range;
                    while (product as u64) < threshold {
                        product =
                            u128::from(rng.next_u64()) * u128::from(range);
                    }
                }
                (product >> 64) as u64
            };
            u128::from(v)
        } else if span == u128::MAX {
            rng.next_u128()
        } else {
            let mask = u128::MAX >> span.leading_zeros();
            loop {
                let candidate = rng.next_u128() & mask;
                if candidate <= span {
                    break candidate;
                }
            }
        };
        T::from_offset(lower + off)
    }

    #[test]
    fn draw_int_matches_128bit_reference_across_all_widths() {
        use crate::check_with_seed;
        use crate::generate::{self, tuples};
        use crate::integer::Integer;
        use crate::specify::{conj, prop};

        fn check_type<T: Integer>(seed: u64, a: T, b: T) -> bool {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            let mut r1 = Rng::seed(seed);
            let mut r2 = Rng::seed(seed);
            for _ in 0..8 {
                if r1.draw_int(lo, hi) != ref_draw_int(&mut r2, lo, hi) {
                    return false;
                }
            }
            r1.state() == r2.state()
        }

        // Full-range and degenerate edge cases across every Integer width.
        for seed in [0, 1, 7, 42, u64::MAX] {
            assert!(check_type(seed, u8::MIN, u8::MAX));
            assert!(check_type(seed, i8::MIN, i8::MAX));
            assert!(check_type(seed, u16::MIN, u16::MAX));
            assert!(check_type(seed, i16::MIN, i16::MAX));
            assert!(check_type(seed, u32::MIN, u32::MAX));
            assert!(check_type(seed, i32::MIN, i32::MAX));
            assert!(check_type(seed, u64::MIN, u64::MAX));
            assert!(check_type(seed, i64::MIN, i64::MAX));
            assert!(check_type(seed, usize::MIN, usize::MAX));
            assert!(check_type(seed, isize::MIN, isize::MAX));
            assert!(check_type(seed, u128::MIN, u128::MAX));
            assert!(check_type(seed, i128::MIN, i128::MAX));
            assert!(check_type(seed, 5i64, 5i64));
            assert!(check_type(seed, 1u128 << 100, (1u128 << 100) + 10));
        }

        let spec = conj([
            prop(
                "i64 draw_int matches reference",
                tuples((
                    generate::ints::<u64>(),
                    generate::ints::<i64>(),
                    generate::ints::<i64>(),
                )),
                |(s, a, b)| check_type(s, a, b),
            )
            .attempts(100)
            .into(),
            prop(
                "u64 draw_int matches reference",
                tuples((
                    generate::ints::<u64>(),
                    generate::ints::<u64>(),
                    generate::ints::<u64>(),
                )),
                |(s, a, b)| check_type(s, a, b),
            )
            .attempts(100)
            .into(),
            prop(
                "i128 draw_int matches reference",
                tuples((
                    generate::ints::<u64>(),
                    generate::ints::<i128>(),
                    generate::ints::<i128>(),
                )),
                |(s, a, b)| check_type(s, a, b),
            )
            .attempts(80)
            .into(),
            prop(
                "u128 draw_int matches reference",
                tuples((
                    generate::ints::<u64>(),
                    generate::ints::<u128>(),
                    generate::ints::<u128>(),
                )),
                |(s, a, b)| check_type(s, a, b),
            )
            .attempts(80)
            .into(),
        ]);
        check_with_seed(spec, 0x3333_0001);
    }
}

#[cfg(test)]
mod golden {
    use super::{Rng, property_seed};

    /// Every kind of draw from fixed seeds, one line each.
    fn transcript() -> Vec<String> {
        let mut lines = vec![
            format!("{}", property_seed(42, "sort is idempotent")),
            format!("{}", property_seed(0, "")),
        ];
        let mut rng = Rng::seed(42);
        lines.push(format!("{:?}", [0; 4].map(|_| rng.next_u64())));
        let mut rng = Rng::for_property(42, "reverse twice is identity");
        lines.push(format!("{:?}", [0; 3].map(|_| rng.next_u64())));
        let mut rng = Rng::seed(7);
        lines.push(format!("{:?}", [0; 8].map(|_| rng.draw_int(1u8, 6))));
        lines.push(format!(
            "{:?}",
            [0; 2].map(|_| rng.draw_int(i64::MIN, i64::MAX))
        ));
        lines.push(format!("{:?}", rng.draw_int(i128::MIN, i128::MAX)));
        lines.push(format!(
            "{:?}",
            [0; 2].map(|_| rng.draw_int(0u128, 10u128.pow(30)))
        ));
        lines.push(format!("{:?}", [0; 3].map(|_| rng.draw_int(-3i32, 3))));
        lines.push(format!("{:?}", [0; 8].map(|_| rng.draw_bool())));
        lines.push(format!("{:?}", [0; 2].map(|_| rng.probability())));
        lines.push(format!("{:?}", [0; 2].map(|_| rng.draw_float(-1.0, 1.0))));
        lines.push(format!("{:?}", rng.draw_float(f64::MIN, f64::MAX)));
        lines.push(format!(
            "{:?}",
            [0; 6].map(|_| *rng.weighted_choice(&[1, 0, 3], &['a', 'b', 'c']))
        ));
        lines.push(format!("{:?}", [0; 4].map(|_| *rng.choice(&[10, 20, 30]))));
        lines
            .push(format!("{:?}", [0; 4].map(|_| rng.draw_int(0u64, 1 << 63))));
        lines.push(format!(
            "{:?}",
            [0; 3].map(|_| rng.draw_int(0u128, 1 << 64))
        ));
        lines.push(format!("{:?}", rng.draw_int(0usize, 1000)));
        lines.push(format!("{}", rng.fork().next_u64()));
        lines.push(format!("{}", rng.next_u64()));
        lines
    }

    /// The transcript, cross-checked against an independent
    /// implementation of the same algorithms when it was pinned. A change
    /// here changes draws: a breaking change, which makes every
    /// regressions file stale.
    const EXPECTED: [&str; 20] = [
        "14967165639747421356",
        "17665956581633026203",
        "[1546998764402558742, 6990951692964543102, 12544586762248559009, \
         17057574109182124193]",
        "[11912532650677422974, 6158484234375955570, 16638417095066951456]",
        "[5, 2, 6, 6, 6, 6, 1, 1]",
        "[-1776301068955122400, -6422859158595436189]",
        "14076664344476434935014353573143289816",
        "[836061106684174435355626076695, 416211128572748546292041691723]",
        "[-2, 0, -2]",
        "[false, false, true, true, false, true, false, false]",
        "[0.590474927485465, 0.17550364006327712]",
        "[-0.040523524422091395, -0.8248525368717115]",
        "-1.3048079684491735e308",
        "['c', 'c', 'c', 'c', 'c', 'c']",
        "[30, 30, 30, 10]",
        // These draws take the rejection loops: four rejections in
        // Lemire's method, then two in masked rejection.
        "[1631051064889654358, 449224055783796353, 6863119633270757577, \
         6312651014193904977]",
        "[15500728646886288874, 9472066127792818046, 16964327605779188257]",
        "100",
        "5254207489544445530",
        "17173051124831561838",
    ];

    #[test]
    fn draws_are_pinned() {
        assert_eq!(transcript(), EXPECTED);
    }

    #[test]
    fn state_round_trips_exact_future_draws() {
        let mut rng = Rng::for_property(42, "state round-trip");
        for _ in 0..37 {
            let _ = rng.next_u64();
        }
        let saved = rng.state();
        let mut restored = Rng::from_state(saved);
        assert_eq!(restored.state(), saved);
        for _ in 0..50 {
            assert_eq!(rng.next_u64(), restored.next_u64());
        }
    }

    #[cfg(feature = "rand_core")]
    #[test]
    fn rand_core_traits_match_rng_and_handle_zero_seed() {
        use rand_core::{Rng as RandRng, SeedableRng};

        let mut a = Rng::seed(42);
        let mut b = <Rng as SeedableRng>::seed_from_u64(42);
        assert_eq!(a, b);
        assert_eq!(a.next_u64(), RandRng::next_u64(&mut b));
        assert_eq!((a.next_u64() >> 32) as u32, RandRng::next_u32(&mut b));

        let mut bytes_a = [0u8; 19];
        let mut bytes_b = [0u8; 19];
        RandRng::fill_bytes(&mut a, &mut bytes_a);
        RandRng::fill_bytes(&mut b, &mut bytes_b);
        assert_eq!(bytes_a, bytes_b);
        assert_ne!(bytes_a, [0u8; 19]);

        // Empty slice must not advance the RNG.
        let before = a.clone();
        RandRng::fill_bytes(&mut a, &mut []);
        assert_eq!(a, before);

        // Exact word multiples (8, 16) consume 1 and 2 words respectively.
        let mut expected = a.clone();
        let w1 = expected.next_u64().to_le_bytes();
        let mut buf8 = [0u8; 8];
        RandRng::fill_bytes(&mut a, &mut buf8);
        assert_eq!(buf8, w1);
        assert_eq!(a, expected);

        let mut buf16 = [0u8; 16];
        RandRng::fill_bytes(&mut a, &mut buf16);
        assert_eq!(&buf16[..8], &expected.next_u64().to_le_bytes());
        assert_eq!(&buf16[8..], &expected.next_u64().to_le_bytes());
        assert_eq!(a, expected);

        // Short sub-word slices (1..=7) consume 1 word each.
        for len in 1..=7 {
            let mut buf = vec![0u8; len];
            let word = expected.next_u64().to_le_bytes();
            RandRng::fill_bytes(&mut a, &mut buf);
            assert_eq!(buf, word[..len]);
            assert_eq!(a, expected);
        }

        // All-zero seed must produce a valid non-zero xoshiro256** state.
        let mut from_zeros = <Rng as SeedableRng>::from_seed([0u8; 32]);
        assert_eq!(from_zeros, Rng::seed(0));
        assert_ne!(RandRng::next_u64(&mut from_zeros), 0);

        // Non-zero 32-byte seed loads the four little-endian state words.
        let mut raw = [0u8; 32];
        raw[0] = 1;
        raw[8] = 2;
        raw[16] = 3;
        raw[24] = 4;
        let mut from_raw = <Rng as SeedableRng>::from_seed(raw);
        assert_eq!(RandRng::next_u64(&mut from_raw), 11_520);
    }
}
