//! Deterministic logic: arithmetic and comparisons, evaluated exactly as written.
//! No guessing: anything that does not parse is an error, never a best effort.

use crate::error::{err, ErrorCode, Result};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Op(&'static str),
    LParen,
    RParen,
    Ident(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    Number(f64),
    Bool(bool),
}

impl Outcome {
    pub fn to_json(self) -> Value {
        match self {
            Outcome::Number(n) => {
                let r = (n * 1e10).round() / 1e10; // hide binary noise such as 0.30000000000000004
                if r.fract() == 0.0 && r.abs() < 9e15 { json!(r as i64) } else { json!(r) }
            }
            Outcome::Bool(b) => json!(b),
        }
    }
}

fn map_char(c: char) -> char {
    match c {
        '٠'..='٩' => char::from_digit(c as u32 - '٠' as u32, 10).unwrap(),
        '۰'..='۹' => char::from_digit(c as u32 - '۰' as u32, 10).unwrap(),
        '٫' => '.',
        '×' | 'x' | 'X' => '*',
        '÷' => '/',
        '−' => '-',
        c => c,
    }
}

fn lex(src: &str) -> Result<Vec<Tok>> {
    let chars: Vec<char> = src.chars().map(map_char).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).map_or(false, |d| d.is_ascii_digit())) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            let n = s.parse::<f64>().map_err(|_| crate::CoreError::new(ErrorCode::InvalidInput, format!("bad number '{s}'")))?;
            out.push(Tok::Num(n));
            continue;
        }
        if c.is_ascii_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphabetic() {
                i += 1;
            }
            out.push(Tok::Ident(chars[start..i].iter().collect::<String>().to_lowercase()));
            continue;
        }
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        let op2 = ["<=", ">=", "==", "!=", "**"].iter().find(|o| two == **o).copied();
        if let Some(o) = op2 {
            out.push(Tok::Op(if o == "**" { "^" } else { o }));
            i += 2;
            continue;
        }
        let tok = match c {
            '+' => Tok::Op("+"),
            '-' => Tok::Op("-"),
            '*' => Tok::Op("*"),
            '/' => Tok::Op("/"),
            '%' => Tok::Op("%"),
            '^' => Tok::Op("^"),
            '<' => Tok::Op("<"),
            '>' => Tok::Op(">"),
            '=' => Tok::Op("=="),
            '(' => Tok::LParen,
            ')' => Tok::RParen,
            other => return err(ErrorCode::InvalidInput, format!("unexpected character '{other}'")),
        };
        out.push(tok);
        i += 1;
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        t
    }
    fn is_op(&self, ops: &[&str]) -> Option<&'static str> {
        match self.peek() {
            Some(Tok::Op(o)) if ops.contains(o) => Some(o),
            _ => None,
        }
    }

    fn comparison(&mut self) -> Result<Outcome> {
        let left = self.additive()?;
        if let Some(op) = self.is_op(&["<", ">", "<=", ">=", "==", "!="]) {
            self.pos += 1;
            let right = self.additive()?;
            let ok = match op {
                "<" => left < right,
                ">" => left > right,
                "<=" => left <= right,
                ">=" => left >= right,
                "==" => (left - right).abs() <= 1e-9 * left.abs().max(right.abs()).max(1.0),
                _ => (left - right).abs() > 1e-9 * left.abs().max(right.abs()).max(1.0),
            };
            return Ok(Outcome::Bool(ok));
        }
        Ok(Outcome::Number(left))
    }

    fn additive(&mut self) -> Result<f64> {
        let mut v = self.multiplicative()?;
        while let Some(op) = self.is_op(&["+", "-"]) {
            self.pos += 1;
            let r = self.multiplicative()?;
            v = if op == "+" { v + r } else { v - r };
        }
        Ok(v)
    }

    fn multiplicative(&mut self) -> Result<f64> {
        let mut v = self.power()?;
        while let Some(op) = self.is_op(&["*", "/", "%"]) {
            self.pos += 1;
            let r = self.power()?;
            v = match op {
                "*" => v * r,
                "/" if r == 0.0 => return err(ErrorCode::InvalidInput, "division by zero"),
                "/" => v / r,
                _ if r == 0.0 => return err(ErrorCode::InvalidInput, "modulo by zero"),
                _ => v % r,
            };
        }
        Ok(v)
    }

    fn power(&mut self) -> Result<f64> {
        let base = self.unary()?;
        if self.is_op(&["^"]).is_some() {
            self.pos += 1;
            let exp = self.power()?; // right associative
            return Ok(base.powf(exp));
        }
        Ok(base)
    }

    fn unary(&mut self) -> Result<f64> {
        if self.is_op(&["-"]).is_some() {
            self.pos += 1;
            return Ok(-self.unary()?);
        }
        if self.is_op(&["+"]).is_some() {
            self.pos += 1;
            return self.unary();
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<f64> {
        match self.next() {
            Some(Tok::Num(n)) => {
                // "15 %" as a postfix percentage when nothing follows to modulo against
                if self.is_op(&["%"]).is_some() && !matches!(self.toks.get(self.pos + 1), Some(Tok::Num(_)) | Some(Tok::LParen) | Some(Tok::Ident(_))) {
                    self.pos += 1;
                    return Ok(n / 100.0);
                }
                Ok(n)
            }
            Some(Tok::LParen) => {
                let v = self.additive()?;
                match self.next() {
                    Some(Tok::RParen) => Ok(v),
                    _ => err(ErrorCode::InvalidInput, "missing ')'"),
                }
            }
            Some(Tok::Ident(name)) => {
                let f: fn(f64) -> f64 = match name.as_str() {
                    "sqrt" => f64::sqrt,
                    "abs" => f64::abs,
                    "round" => f64::round,
                    "floor" => f64::floor,
                    "ceil" => f64::ceil,
                    "ln" => f64::ln,
                    "log" => f64::log10,
                    _ => return err(ErrorCode::InvalidInput, format!("unknown function '{name}'")),
                };
                if self.next() != Some(Tok::LParen) {
                    return err(ErrorCode::InvalidInput, format!("'{name}' needs parentheses"));
                }
                let v = self.additive()?;
                if self.next() != Some(Tok::RParen) {
                    return err(ErrorCode::InvalidInput, "missing ')'");
                }
                Ok(f(v))
            }
            Some(t) => err(ErrorCode::InvalidInput, format!("unexpected {t:?}")),
            None => err(ErrorCode::InvalidInput, "expression ends too early"),
        }
    }
}

/// Evaluate an arithmetic expression or a single comparison.
pub fn evaluate(expr: &str) -> Result<Outcome> {
    let toks = lex(expr)?;
    if toks.is_empty() {
        return err(ErrorCode::InvalidInput, "empty expression");
    }
    let mut p = Parser { toks, pos: 0 };
    let out = p.comparison()?;
    if p.pos != p.toks.len() {
        return err(ErrorCode::InvalidInput, "unexpected trailing input");
    }
    if let Outcome::Number(n) = out {
        if !n.is_finite() {
            return err(ErrorCode::InvalidInput, "result is not a finite number");
        }
    }
    Ok(out)
}

const MATH_CHARS: &str = "0123456789.+-*/^%()<>=!×÷−٫٠١٢٣٤٥٦٧٨٩ ";

/// Operators written as words (Arabic / Darija, French, English), longest phrases first.
/// Ambiguous words ("في", "على", "و", "de") are deliberately absent: they are only
/// operators in some sentences.
const WORD_OPS: &[(&str, &str)] = &[
    ("multiplied by", "*"), ("divided by", "/"), ("percent of", "% *"), ("per cent of", "% *"),
    ("multiplié par", "*"), ("divisé par", "/"), ("pour cent de", "% *"), ("pourcent de", "% *"),
    ("مضروب في", "*"), ("مقسوم على", "/"), ("بالمئة من", "% *"), ("بالمائة من", "% *"), ("% من", "% *"), ("% of", "% *"), ("% de", "% *"), ("% du", "% *"),
    ("plus", "+"), ("minus", "-"), ("times", "*"), ("moins", "-"), ("fois", "*"),
    ("زائد", "+"), ("زايد", "+"), ("ناقص", "-"), ("ضرب", "*"), ("تقسيم", "/"), ("قسمة", "/"), ("على", "/"), ("sur", "/"),
];

/// Replace operator words by symbols, but only between two numbers, so ordinary text
/// ("plus de 3 pièces", "ضرب موعد") is left alone.
pub fn words_to_symbols(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < lower.len() {
        let mut matched = false;
        for (w, sym) in WORD_OPS {
            if lower[i..].starts_with(w) {
                let before = lower[..i].trim_end();
                let after = lower[i + w.len()..].trim_start();
                let num_before = before.chars().next_back().map_or(false, |c| c.is_ascii_digit() || ('٠'..='٩').contains(&c) || c == '%' || c == ')');
                let num_after = after.chars().next().map_or(false, |c| c.is_ascii_digit() || ('٠'..='٩').contains(&c) || c == '(');
                let word_start = before.len() == i || !lower[..i].ends_with(|c: char| c.is_alphanumeric());
                if num_before && num_after && word_start {
                    // the spaces around the word are kept as they were
                    out.push_str(sym);
                    i += w.len();
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            let ch = lower[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Find a calculation in free text: the longest run of math characters that holds at
/// least two numbers joined by an operator. Returns (expression, share of the text's
/// non-space characters that the expression covers).
pub fn find_expression(text: &str) -> Option<(String, f64)> {
    let rewritten = words_to_symbols(text);
    let text = rewritten.as_str();
    let mut best: Option<String> = None;
    let mut cur = String::new();
    let flush = |cur: &mut String, best: &mut Option<String>| {
        let t = cur.trim().to_string();
        let numbers = lex(&t).map(|ts| ts.iter().filter(|t| matches!(t, Tok::Num(_))).count()).unwrap_or(0);
        let has_op = t.chars().map(map_char).any(|c| "+-*/^%<>=".contains(c));
        // Well-formed is enough: "1 / 0" is a calculation whose answer is an error, not
        // something other than a calculation.
        let well_formed = match evaluate(&t) {
            Ok(_) => true,
            Err(e) => e.message.contains("by zero") || e.message.contains("finite"),
        };
        if numbers >= 2 && has_op && best.as_ref().map_or(true, |b| t.len() > b.len()) && well_formed {
            *best = Some(t);
        }
        cur.clear();
    };
    for c in text.chars() {
        if MATH_CHARS.contains(c) {
            cur.push(c);
        } else {
            flush(&mut cur, &mut best);
        }
    }
    flush(&mut cur, &mut best);
    let expr = best?;
    let total = text.chars().filter(|c| !c.is_whitespace()).count().max(1);
    let covered = expr.chars().filter(|c| !c.is_whitespace()).count();
    Some((expr, covered as f64 / total as f64))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(e: &str) -> f64 {
        match evaluate(e).unwrap() {
            Outcome::Number(n) => n,
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn arithmetic_and_precedence() {
        assert_eq!(num("2 + 3 * 4"), 14.0);
        assert_eq!(num("(2 + 3) * 4"), 20.0);
        assert_eq!(num("2 ^ 3 ^ 2"), 512.0);
        assert_eq!(num("-3 + 5"), 2.0);
        assert_eq!(num("10 % 3"), 1.0);
        assert_eq!(num("200 * 15%"), 30.0);
        assert_eq!(num("sqrt(16) + abs(-2)"), 6.0);
        assert_eq!(num("١٢ × ٣"), 36.0);
        assert_eq!(num("7 ÷ 2"), 3.5);
        assert_eq!(Outcome::Number(0.1 + 0.2).to_json(), json!(0.3));
    }

    #[test]
    fn comparisons() {
        assert_eq!(evaluate("3 > 2").unwrap(), Outcome::Bool(true));
        assert_eq!(evaluate("2 * 3 = 6").unwrap(), Outcome::Bool(true));
        assert_eq!(evaluate("1 != 1").unwrap(), Outcome::Bool(false));
    }

    #[test]
    fn errors_are_errors() {
        for bad in ["", "1 +", "1 / 0", "(1 + 2", "foo(1)", "2 ** ", "1 2", "a"] {
            assert!(evaluate(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn operator_words_in_three_languages() {
        let calc = |t: &str| {
            let (e, _) = find_expression(t).unwrap_or_else(|| panic!("no expression in {t}"));
            match evaluate(&e).unwrap() {
                Outcome::Number(n) => n,
                o => panic!("{o:?}"),
            }
        };
        assert_eq!(calc("كم يساوي 2500 تقسيم 4"), 625.0);
        assert_eq!(calc("احسب 1500 ضرب 3"), 4500.0);
        assert_eq!(calc("شحال يجي 900 ناقص 250"), 650.0);
        assert_eq!(calc("Combien font 1200 divisé par 3 ?"), 400.0);
        assert_eq!(calc("What is 15 percent of 2400?"), 360.0);
        assert_eq!(calc("950 plus 1250"), 2200.0);
        assert_eq!(calc("احسب 15% من 2000"), 300.0);
        // words that are not operators here are left alone
        assert!(find_expression("appartement avec plus de 3 pièces").is_none());
        assert!(find_expression("ضرب موعد مع الزبون").is_none());
    }

    #[test]
    fn finds_expressions_in_text() {
        let (e, share) = find_expression("calculate 12 * (3 + 4)").unwrap();
        assert_eq!(e, "12 * (3 + 4)");
        assert!(share > 0.4);
        assert!(find_expression("فيلا R+1 للبيع").is_none());
        assert!(find_expression("طابق اول +لتيراس+6غرف").is_none());
        let (_, share) = find_expression("ارض 10*24 للبيع في حي البدر طالب 900 مليون").unwrap();
        assert!(share < 0.3);
    }
}
