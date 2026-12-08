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

    // Temporary fixture directories are removed when check returns.
    #[test]
    fn temporary_fixture_is_cleaned_up() {
        let created = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = std::sync::Arc::clone(&created);
        minigun::check(
            prop("writes to a temporary fixture", int_range(0u8, 9), move |n| {
                let dir = minigun::fixture::temporary_path()?;
                let file = dir.join("n.txt");
                std::fs::write(&file, n.to_string())?;
                assert_eq!(std::fs::read_to_string(&file)?, n.to_string());
                seen.lock().unwrap().push(dir);
                Ok::<(), std::io::Error>(())
            })
            .attempts(5),
        );
        let dirs = created.lock().unwrap();
        assert_eq!(dirs.len(), 5);
        assert!(dirs.iter().all(|dir| !dir.exists()));
    }

    // #[prop] supports async fn laws (owned and borrowed arguments).
    #[test]
    fn async_prop_macro_works_for_consumers() {
        #[prop("async sorted set is idempotent", xs = vecs(int_range(0u8, 9)))]
        async fn idempotent(xs: &[u8]) -> bool {
            let once = std::future::ready(sorted_set(xs)).await;
            let twice = std::future::ready(sorted_set(&once)).await;
            once == twice
        }

        minigun::check(idempotent());
    }

    #[cfg(feature = "ecosystem")]
    #[test]
    fn optional_ecosystem_features_work_for_consumers() {
        let gen_vec = minigun::generate::from_arbitrary::<Vec<u8>>();
        minigun::check(
            prop("arbitrary sorted_set is sorted", gen_vec, |xs: Vec<u8>| {
                sorted_set(&xs).windows(2).all(|w| w[0] < w[1])
            })
            .attempts(50),
        );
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
