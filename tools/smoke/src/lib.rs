//! A library under test, with ordinary unit tests beside minigun's
//! harness target, as a user's crate has them.

/// `xs` sorted, without duplicates.
#[must_use]
pub fn sorted_set(xs: &[u8]) -> Vec<u8> {
    let mut ys = xs.to_vec();
    ys.sort_unstable();
    ys.dedup();
    ys
}

#[cfg(test)]
mod tests {
    use super::sorted_set;
    use minigun::generate::{int_range, vecs};
    use minigun::prop;

    #[test]
    fn sorted_set_of_nothing() {
        assert_eq!(sorted_set(&[]), Vec::<u8>::new());
    }

    // check runs inside an ordinary #[test], on libtest's threads.
    #[test]
    fn sorted_set_is_sorted() {
        minigun::check(prop(
            "a sorted set is strictly increasing",
            vecs(int_range(0u8, 9)),
            |xs: Vec<u8>| sorted_set(&xs).windows(2).all(|w| w[0] < w[1]),
        ));
    }

    #[test]
    #[should_panic(expected = "reproduce with minigun::check_with_seed")]
    fn sorted_set_keeps_its_length() {
        minigun::check(prop(
            "a sorted set keeps the length",
            vecs(int_range(0u8, 9)),
            |xs: Vec<u8>| sorted_set(&xs).len() == xs.len(),
        ));
    }

    // A regressions file: the first run records the failure, later runs
    // replay it before their own attempts.
    #[test]
    #[should_panic(expected = "reproduce with minigun::check_with")]
    fn sorted_set_keeps_its_length_recorded() {
        let options = minigun::CheckOptions::new()
            .regressions("target/smoke-regressions/length.json");
        minigun::check_with(
            prop(
                "a sorted set keeps the length, recorded",
                vecs(int_range(0u8, 9)),
                |xs: Vec<u8>| sorted_set(&xs).len() == xs.len(),
            ),
            &options,
        );
    }
}
