//! Line diff (longest common subsequence) with unified-style hunks.

use serde_json::{json, Value};

#[derive(Debug, PartialEq)]
pub enum Op<'a> {
    Same(&'a str),
    Del(&'a str),
    Add(&'a str),
}

pub fn ops<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<Op<'a>> {
    // Trim the common prefix and suffix first: most edits are local.
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (ma, mb) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut out: Vec<Op> = a[..pre].iter().map(|l| Op::Same(l)).collect();
    if ma.len() * mb.len() > 16_000_000 {
        out.extend(ma.iter().map(|l| Op::Del(l)));
        out.extend(mb.iter().map(|l| Op::Add(l)));
    } else {
        let (n, m) = (ma.len(), mb.len());
        let mut dp = vec![0u32; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                dp[i * (m + 1) + j] = if ma[i] == mb[j] { dp[(i + 1) * (m + 1) + j + 1] + 1 } else { dp[(i + 1) * (m + 1) + j].max(dp[i * (m + 1) + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if ma[i] == mb[j] {
                out.push(Op::Same(ma[i]));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * (m + 1) + j] >= dp[i * (m + 1) + j + 1] {
                out.push(Op::Del(ma[i]));
                i += 1;
            } else {
                out.push(Op::Add(mb[j]));
                j += 1;
            }
        }
        out.extend(ma[i..].iter().map(|l| Op::Del(l)));
        out.extend(mb[j..].iter().map(|l| Op::Add(l)));
    }
    out.extend(a[a.len() - suf..].iter().map(|l| Op::Same(l)));
    out
}

/// Unified diff text plus counts.
pub fn unified(a: &str, b: &str, context: usize) -> Value {
    let (la, lb): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let ops = ops(&la, &lb);
    let changed: Vec<usize> = ops.iter().enumerate().filter(|(_, o)| !matches!(o, Op::Same(_))).map(|(i, _)| i).collect();
    let (adds, dels) = (ops.iter().filter(|o| matches!(o, Op::Add(_))).count(), ops.iter().filter(|o| matches!(o, Op::Del(_))).count());
    let mut text = String::new();
    let mut k = 0;
    while k < changed.len() {
        let start = changed[k].saturating_sub(context);
        let mut end = changed[k] + context + 1;
        while k + 1 < changed.len() && changed[k + 1] <= end + context {
            k += 1;
            end = changed[k] + context + 1;
        }
        let end = end.min(ops.len());
        // line numbers of the hunk start in a and b
        let (mut na, mut nb) = (1, 1);
        for o in &ops[..start] {
            match o {
                Op::Same(_) => {
                    na += 1;
                    nb += 1;
                }
                Op::Del(_) => na += 1,
                Op::Add(_) => nb += 1,
            }
        }
        text.push_str(&format!("@@ -{na} +{nb} @@\n"));
        for o in &ops[start..end] {
            match o {
                Op::Same(l) => text.push_str(&format!(" {l}\n")),
                Op::Del(l) => text.push_str(&format!("-{l}\n")),
                Op::Add(l) => text.push_str(&format!("+{l}\n")),
            }
        }
        k += 1;
    }
    json!({"identical": adds + dels == 0, "added": adds, "removed": dels, "diff": text})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_diff() {
        let d = unified("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n", 1);
        assert_eq!(d["added"], 2);
        assert_eq!(d["removed"], 1);
        assert!(d["diff"].as_str().unwrap().contains("-b\n+B\n"));
        assert_eq!(unified("x\n", "x\n", 2)["identical"], true);
    }
}
