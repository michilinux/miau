//! Version order of design section 3.1 (the Debian algorithm).

use std::cmp::Ordering;

fn order(c: Option<&u8>) -> i32 {
    match c {
        None => 0,
        Some(b'~') => -1,
        Some(c) if c.is_ascii_alphabetic() => *c as i32,
        Some(c) => *c as i32 + 256,
    }
}

fn trim_zeros(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|&&c| c == b'0').count();
    &s[n..]
}

pub fn compare(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    while !a.is_empty() || !b.is_empty() {
        let na = a.iter().take_while(|c| !c.is_ascii_digit()).count();
        let nb = b.iter().take_while(|c| !c.is_ascii_digit()).count();
        for i in 0..na.max(nb) {
            let (x, y) = (order(a[..na].get(i)), order(b[..nb].get(i)));
            if x != y {
                return x.cmp(&y);
            }
        }
        (a, b) = (&a[na..], &b[nb..]);
        let da = a.iter().take_while(|c| c.is_ascii_digit()).count();
        let db = b.iter().take_while(|c| c.is_ascii_digit()).count();
        let (xa, xb) = (trim_zeros(&a[..da]), trim_zeros(&b[..db]));
        if xa.len() != xb.len() {
            return xa.len().cmp(&xb.len());
        }
        if xa != xb {
            return xa.cmp(xb);
        }
        (a, b) = (&a[da..], &b[db..]);
    }
    Ordering::Equal
}

/// Whether `version` satisfies `op` (`<`, `<=`, `=`, `>=`, `>`) against `bound`.
pub fn satisfies(version: &str, op: &str, bound: &str) -> Result<bool, String> {
    let o = compare(version, bound);
    Ok(match op {
        "<" => o.is_lt(),
        "<=" => o.is_le(),
        "=" => o.is_eq(),
        ">=" => o.is_ge(),
        ">" => o.is_gt(),
        _ => return Err(format!("unknown version operator `{op}`")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn design_examples() {
        let chain = ["1.9", "1.10"];
        assert!(compare(chain[0], chain[1]).is_lt());
        for w in [["1.1.1", "1.1.1w"], ["2.44~rc1", "2.44"], ["2.44", "2.44.1"], ["20260805", "20261101"], ["1.0~rc1", "1.0"], ["1.02", "1.2.1"]] {
            assert!(compare(w[0], w[1]).is_lt(), "{} < {}", w[0], w[1]);
            assert!(compare(w[1], w[0]).is_gt());
        }
        assert!(compare("1.0", "1.00").is_eq());
        assert_eq!(satisfies("14.2", ">=", "14.0"), Ok(true));
        assert_eq!(satisfies("13", ">=", "14.0"), Ok(false));
        assert!(satisfies("1", "~", "1").is_err());
    }
}
