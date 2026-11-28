//! Stop-order optimization on a cost matrix (time or distance), keeping fixed endpoints.
//!
//! * Up to [`EXACT_MAX_FREE`] movable stops: exact dynamic programming (Held–Karp) over every
//!   order, so the result is optimal for the matrix.
//! * Up to [`MAX_STOPS`] stops: nearest-neighbour start, then 2-opt and or-opt local search until
//!   no move improves. This is a bounded heuristic; the result says so and is never worse than
//!   the given order.
//! * More stops are refused with a typed error rather than run slowly.
//!
//! Unreachable pairs have infinite cost. An order whose total is infinite is reported as such.

use serde::Serialize;

pub const EXACT_MAX_FREE: usize = 9;
pub const MAX_STOPS: usize = 50;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// Visiting order as indices into the input stops.
    pub order: Vec<usize>,
    /// "exact" or "heuristic".
    pub method: &'static str,
    pub cost_before: f64,
    pub cost_after: f64,
}

pub fn path_cost(m: &[Vec<f64>], order: &[usize]) -> f64 {
    order.windows(2).map(|w| m[w[0]][w[1]]).sum()
}

/// Optimize the order of `n = m.len()` stops. `fix_first` keeps stop 0 first, `fix_last` keeps
/// stop n-1 last.
pub fn optimize(m: &[Vec<f64>], fix_first: bool, fix_last: bool) -> Result<Plan, String> {
    let n = m.len();
    if n < 2 {
        return Err("give at least two stops".into());
    }
    if n > MAX_STOPS {
        return Err(format!("stop optimization is limited to {MAX_STOPS} stops ({n} given)"));
    }
    let given: Vec<usize> = (0..n).collect();
    let before = path_cost(m, &given);
    let start = fix_first.then_some(0);
    let end = fix_last.then_some(n - 1);
    let free: Vec<usize> = (0..n).filter(|i| Some(*i) != start && Some(*i) != end).collect();
    let (order, method) = if free.len() <= EXACT_MAX_FREE {
        (held_karp(m, start, end, &free), "exact")
    } else {
        (local_search(m, start, end, &free), "heuristic")
    };
    let after = path_cost(m, &order);
    // Never return something worse than the given order (ties keep the given order).
    if after.partial_cmp(&before) != Some(std::cmp::Ordering::Less) {
        return Ok(Plan { order: given, method, cost_before: before, cost_after: before });
    }
    Ok(Plan { order, method, cost_before: before, cost_after: after })
}

fn held_karp(m: &[Vec<f64>], start: Option<usize>, end: Option<usize>, free: &[usize]) -> Vec<usize> {
    let k = free.len();
    if k == 0 {
        return start.into_iter().chain(end).collect();
    }
    let full = 1usize << k;
    // dp[mask][j]: cheapest path that starts at `start` (or anywhere), visits `mask`, ends at free[j].
    let mut dp = vec![vec![f64::INFINITY; k]; full];
    let mut parent = vec![vec![usize::MAX; k]; full];
    for j in 0..k {
        dp[1 << j][j] = start.map_or(0.0, |s| m[s][free[j]]);
    }
    for mask in 1..full {
        for j in 0..k {
            let cur = dp[mask][j];
            if mask & (1 << j) == 0 || !cur.is_finite() {
                continue;
            }
            for t in 0..k {
                if mask & (1 << t) != 0 {
                    continue;
                }
                let next = mask | (1 << t);
                let c = cur + m[free[j]][free[t]];
                if c < dp[next][t] {
                    dp[next][t] = c;
                    parent[next][t] = j;
                }
            }
        }
    }
    let last_mask = full - 1;
    let mut best = (f64::INFINITY, 0usize);
    for j in 0..k {
        let c = dp[last_mask][j] + end.map_or(0.0, |e| m[free[j]][e]);
        if c < best.0 {
            best = (c, j);
        }
    }
    if !best.0.is_finite() {
        // Nothing finite: keep the given order of the free stops.
        return start.into_iter().chain(free.iter().copied()).chain(end).collect();
    }
    let mut seq = Vec::with_capacity(k);
    let (mut mask, mut j) = (last_mask, best.1);
    while j != usize::MAX {
        seq.push(free[j]);
        let p = parent[mask][j];
        mask &= !(1 << j);
        j = p;
    }
    seq.reverse();
    start.into_iter().chain(seq).chain(end).collect()
}

fn local_search(m: &[Vec<f64>], start: Option<usize>, end: Option<usize>, free: &[usize]) -> Vec<usize> {
    // Nearest neighbour from the start (or from the first free stop).
    let mut left: Vec<usize> = free.to_vec();
    let mut seq: Vec<usize> = Vec::with_capacity(free.len());
    let mut cur = match start {
        Some(s) => s,
        None => left.remove(0),
    };
    if start.is_none() {
        seq.push(cur);
    }
    while !left.is_empty() {
        let (pos, _) = left
            .iter()
            .enumerate()
            .min_by(|a, b| m[cur][*a.1].total_cmp(&m[cur][*b.1]))
            .unwrap_or((0, &left[0]));
        cur = left.remove(pos);
        seq.push(cur);
    }
    let build =
        |seq: &[usize]| -> Vec<usize> { start.into_iter().chain(seq.iter().copied()).chain(end).collect() };
    let cost = |seq: &[usize]| path_cost(m, &build(seq));
    let mut best = cost(&seq);
    let mut improved = true;
    let mut rounds = 0;
    while improved && rounds < 200 {
        improved = false;
        rounds += 1;
        // 2-opt: reverse seq[i..=j]
        for i in 0..seq.len() {
            for j in i + 1..seq.len() {
                seq[i..=j].reverse();
                let c = cost(&seq);
                if c + 1e-9 < best {
                    best = c;
                    improved = true;
                } else {
                    seq[i..=j].reverse();
                }
            }
        }
        // or-opt: move one stop elsewhere
        for i in 0..seq.len() {
            for j in 0..seq.len() {
                if i == j {
                    continue;
                }
                let s = seq.remove(i);
                seq.insert(j, s);
                let c = cost(&seq);
                if c + 1e-9 < best {
                    best = c;
                    improved = true;
                } else {
                    let s = seq.remove(j);
                    seq.insert(i, s);
                }
            }
        }
    }
    build(&seq)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_matrix(xs: &[f64]) -> Vec<Vec<f64>> {
        xs.iter().map(|a| xs.iter().map(|b| (a - b).abs()).collect()).collect()
    }

    fn brute(m: &[Vec<f64>], fix_first: bool, fix_last: bool) -> f64 {
        fn perms(v: &mut Vec<usize>, k: usize, out: &mut Vec<Vec<usize>>) {
            if k == v.len() {
                out.push(v.clone());
                return;
            }
            for i in k..v.len() {
                v.swap(k, i);
                perms(v, k + 1, out);
                v.swap(k, i);
            }
        }
        let n = m.len();
        let mut all = vec![];
        perms(&mut (0..n).collect(), 0, &mut all);
        all.into_iter()
            .filter(|o| (!fix_first || o[0] == 0) && (!fix_last || o[n - 1] == n - 1))
            .map(|o| path_cost(m, &o))
            .fold(f64::INFINITY, f64::min)
    }

    #[test]
    fn exact_matches_brute_force() {
        // Points on a line given out of order; asymmetric costs too.
        let mut m = line_matrix(&[0.0, 7.0, 2.0, 9.0, 4.0, 1.0, 10.0]);
        m[3][1] += 5.0; // one-way-ish penalty
        for (ff, fl) in [(true, true), (true, false), (false, false)] {
            let p = optimize(&m, ff, fl).unwrap();
            assert_eq!(p.method, "exact");
            assert!((p.cost_after - brute(&m, ff, fl)).abs() < 1e-9, "{ff} {fl} {p:?}");
            if ff {
                assert_eq!(p.order[0], 0);
            }
            if fl {
                assert_eq!(*p.order.last().unwrap(), m.len() - 1);
            }
            let mut sorted = p.order.clone();
            sorted.sort();
            assert_eq!(sorted, (0..m.len()).collect::<Vec<_>>());
        }
    }

    #[test]
    fn oracle_order_and_unreachable() {
        // The routing oracle: A, {B, C}, D where C before B is better.
        let m = vec![
            vec![0.0, 10.0, 3.0, 12.0],
            vec![10.0, 0.0, 6.0, 2.0],
            vec![3.0, 6.0, 0.0, 9.0],
            vec![12.0, 2.0, 9.0, 0.0],
        ];
        let p = optimize(&m, true, true).unwrap();
        assert_eq!(p.order, vec![0, 2, 1, 3]);
        assert!(p.cost_after < p.cost_before);
        // An unreachable pair is avoided when an order without it exists.
        let mut u = m.clone();
        u[2][1] = f64::INFINITY;
        let p = optimize(&u, true, true).unwrap();
        assert!(p.cost_after.is_finite());
    }

    #[test]
    fn heuristic_is_bounded_and_not_worse() {
        let xs: Vec<f64> = (0..30).map(|i| ((i * 37) % 30) as f64).collect();
        let m = line_matrix(&xs);
        let p = optimize(&m, true, true).unwrap();
        assert_eq!(p.method, "heuristic");
        assert!(p.cost_after <= p.cost_before);
        // On a line the optimum from fixed ends is close to the span; local search gets within 2×.
        let span = (xs[0] - 0.0).abs() + 29.0 + (29.0 - xs[29]).abs();
        assert!(p.cost_after <= 2.0 * span + 1e-9, "{} vs {span}", p.cost_after);
        assert!(optimize(&vec![vec![0.0; 51]; 51], true, true).is_err());
    }
}
