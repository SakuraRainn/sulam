//! Random choices for the library mirror. The build takes any [`Rng`], so
//! tests can fix every pick; an install uses [`OsRng`], the kernel's random
//! source. The generated pages use [`SplitMix64`] seeded from a number kept in
//! the manifest, so a rerun writes the same pages.

/// A source of random 64-bit numbers.
pub trait Rng {
    fn next_u64(&mut self) -> u64;
}

/// A number in `0..n`; `n` must not be 0.
pub fn below(rng: &mut dyn Rng, n: usize) -> usize {
    assert!(n > 0, "below(0)");
    // Multiply-shift: no modulo bias worth the name for small n.
    ((u128::from(rng.next_u64()) * n as u128) >> 64) as usize
}

/// A number in `lo..=hi`.
pub fn between(rng: &mut dyn Rng, lo: usize, hi: usize) -> usize {
    assert!(lo <= hi, "between({lo}, {hi})");
    lo + below(rng, hi - lo + 1)
}

/// Puts `items` in a random order (Fisher-Yates).
pub fn shuffle<T>(rng: &mut dyn Rng, items: &mut [T]) {
    for i in (1..items.len()).rev() {
        let j = below(rng, i + 1);
        items.swap(i, j);
    }
}

/// One of `items` at random.
pub fn pick<'a, T>(rng: &mut dyn Rng, items: &'a [T]) -> Option<&'a T> {
    if items.is_empty() {
        None
    } else {
        Some(&items[below(rng, items.len())])
    }
}

/// The kernel's random source (`getrandom(2)`).
pub struct OsRng;

impl Rng for OsRng {
    fn next_u64(&mut self) -> u64 {
        let mut b = [0u8; 8];
        // getrandom(2) only fails on a kernel without it or a broken
        // sandbox; the installer cannot run there at all.
        getrandom::fill(&mut b).expect("the system random source failed");
        u64::from_le_bytes(b)
    }
}

/// A small seeded generator (SplitMix64): the same seed gives the same
/// numbers on every machine.
pub struct SplitMix64(pub u64);

impl Rng for SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_numbers_are_fixed_and_in_range() {
        let mut a = SplitMix64(7);
        let mut b = SplitMix64(7);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        let mut r = SplitMix64(1);
        let mut seen = [false; 6];
        for _ in 0..1000 {
            let n = between(&mut r, 3, 8);
            assert!((3..=8).contains(&n));
            seen[n - 3] = true;
        }
        assert!(seen.iter().all(|&s| s), "every count 3..=8 comes up");
    }

    #[test]
    fn shuffle_keeps_the_items() {
        let mut r = SplitMix64(3);
        let mut v: Vec<u32> = (0..20).collect();
        shuffle(&mut r, &mut v);
        let mut sorted = v.clone();
        sorted.sort();
        assert_eq!(sorted, (0..20).collect::<Vec<_>>());
        assert_ne!(v, sorted, "20 items are very unlikely to stay in order");
        assert_eq!(pick(&mut r, &[] as &[u32]), None);
    }

    #[test]
    fn os_rng_gives_different_numbers() {
        let mut r = OsRng;
        assert_ne!(r.next_u64(), r.next_u64());
    }
}
