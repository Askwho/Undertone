//! Shuffle: picking episodes at random, fairly across podcasts if asked, and to fill
//! an amount of listening time if asked.

use std::collections::HashMap;

/// A small, fast generator (SplitMix64), seeded from the system. Nothing here needs more.
pub struct Rng(u64);

impl Rng {
    pub fn new() -> Rng {
        let mut b = [0u8; 8];
        let _ = getrandom::fill(&mut b);
        Rng(u64::from_le_bytes(b))
    }
    #[cfg(test)]
    pub fn seeded(seed: u64) -> Rng {
        Rng(seed)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// 0..n
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = self.below(i + 1);
            v.swap(i, j);
        }
    }
}

/// The order episodes come out in. With `spread`, every podcast gets one before any
/// gets a second, so a daily news show with three thousand episodes doesn't drown out
/// a monthly one with thirty.
fn order(pool: Vec<(i64, i64, Option<f64>)>, spread: bool, rng: &mut Rng) -> Vec<(i64, Option<f64>)> {
    if !spread {
        let mut all: Vec<_> = pool.into_iter().map(|(id, _, d)| (id, d)).collect();
        rng.shuffle(&mut all);
        return all;
    }
    let mut by_pod: HashMap<i64, Vec<(i64, Option<f64>)>> = HashMap::new();
    for (id, pod, d) in pool {
        by_pod.entry(pod).or_default().push((id, d));
    }
    let mut groups: Vec<Vec<(i64, Option<f64>)>> = by_pod.into_values().collect();
    for g in groups.iter_mut() {
        rng.shuffle(g);
    }
    let mut out = Vec::new();
    while !groups.is_empty() {
        rng.shuffle(&mut groups);
        for g in groups.iter_mut() {
            if let Some(x) = g.pop() {
                out.push(x);
            }
        }
        groups.retain(|g| !g.is_empty());
    }
    out
}

/// The most Shuffle hands back at once.
const MOST: usize = 200;

/// Picks from (episode, podcast, length) at random: `count` of them, or, with a
/// `budget` in seconds, enough to fill about that long without running far over.
pub fn pick(pool: Vec<(i64, i64, Option<f64>)>, count: i64, budget: Option<f64>, spread: bool) -> Vec<i64> {
    pick_with(pool, count, budget, spread, &mut Rng::new())
}

pub fn pick_with(pool: Vec<(i64, i64, Option<f64>)>, count: i64, budget: Option<f64>, spread: bool, rng: &mut Rng) -> Vec<i64> {
    let order = order(pool, spread, rng);
    let Some(budget) = budget.filter(|b| *b > 0.0) else {
        return order.into_iter().take((count.max(1) as usize).min(MOST)).map(|(id, _)| id).collect();
    };
    // Close enough is 5% either side, or two minutes on a short budget.
    let slack = (budget * 0.05).max(120.0);
    let mut total = 0.0;
    let mut out = Vec::new();
    for (id, d) in order {
        // An episode of unknown length can't be counted towards a time.
        let Some(d) = d.filter(|d| *d > 0.0) else { continue };
        if total + d > budget + slack {
            continue;
        }
        total += d;
        out.push(id);
        if total >= budget - slack || out.len() >= MOST {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> Vec<(i64, i64, Option<f64>)> {
        // Podcast 1: a hundred short episodes. Podcasts 2 to 5: two hour-long ones each.
        let mut v: Vec<_> = (0..100).map(|i| (i, 1, Some(600.0))).collect();
        for p in 2..=5 {
            v.push((1000 + p * 10, p, Some(3600.0)));
            v.push((1001 + p * 10, p, Some(3600.0)));
        }
        v
    }

    #[test]
    fn count_is_honoured_and_nothing_repeats() {
        let got = pick_with(pool(), 20, None, false, &mut Rng::seeded(1));
        assert_eq!(got.len(), 20);
        let mut d = got.clone();
        d.sort();
        d.dedup();
        assert_eq!(d.len(), 20);
    }

    #[test]
    fn spread_gives_each_podcast_a_turn_first() {
        let got = pick_with(pool(), 5, None, true, &mut Rng::seeded(7));
        let mut pods: Vec<i64> = got.iter().map(|id| if *id < 1000 { 1 } else { (id - 1000) / 10 }).collect();
        pods.sort();
        assert_eq!(pods, vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_budget_is_filled_without_running_far_over() {
        for seed in 0..50 {
            let got = pick_with(pool(), 0, Some(7200.0), true, &mut Rng::seeded(seed));
            let p = pool();
            let total: f64 = got.iter().map(|id| p.iter().find(|x| x.0 == *id).unwrap().2.unwrap()).sum();
            assert!(total >= 7200.0 - 360.0 && total <= 7200.0 + 360.0, "seed {seed}: {total}");
        }
    }

    #[test]
    fn unknown_lengths_are_skipped_for_a_budget() {
        let got = pick_with(vec![(1, 1, None), (2, 1, Some(1800.0))], 0, Some(1800.0), false, &mut Rng::seeded(3));
        assert_eq!(got, vec![2]);
    }
}
