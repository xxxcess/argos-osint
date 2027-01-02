//! Exact synchronous max propagation. A line is one isolated, bounded graph.
use std::io::{self, BufRead, Write};
use std::str::SplitWhitespace;

fn number(tokens: &mut SplitWhitespace<'_>) -> Option<usize> {
    tokens.next()?.parse().ok()
}

fn solve(line: &str) -> Option<(Vec<f64>, usize)> {
    let mut tokens = line.split_whitespace();
    let n = number(&mut tokens)?;
    let depth = number(&mut tokens)?;
    if !(1..=4096).contains(&n) || !(1..=64).contains(&depth) {
        return None;
    }
    let initial: Vec<f64> = (0..n)
        .map(|_| tokens.next()?.parse().ok())
        .collect::<Option<_>>()?;
    if !initial.iter().all(|x| x.is_finite()) {
        return None;
    }
    let mut edges = Vec::new();
    while let Some(token) = tokens.next() {
        let dst: usize = token.parse().ok()?;
        let src = number(&mut tokens)?;
        if dst >= n || src >= n || edges.len() >= 65536 {
            return None;
        }
        edges.push((dst, src));
    }
    let mut state = initial.clone();
    for step in 1..=depth {
        let mut next = state.clone();
        for &(dst, src) in &edges {
            next[dst] = next[dst].max(state[src]);
        }
        for (value, original) in next.iter_mut().zip(&initial) {
            *value = 0.65 * original + 0.35 * *value;
        }
        if next == state {
            return Some((state, step));
        }
        state = next;
    }
    Some((state, depth))
}

fn main() -> io::Result<()> {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let (state, steps) = solve(&line?).ok_or(io::ErrorKind::InvalidData)?;
        write!(out, "{steps}")?;
        for value in state {
            write!(out, " {value}")?;
        }
        writeln!(out)?;
        out.flush()?;
    }
    Ok(())
}
