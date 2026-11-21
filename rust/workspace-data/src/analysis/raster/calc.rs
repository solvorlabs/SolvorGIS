//! The raster calculator: a small arithmetic language evaluated per pixel on strips.
//!
//! ```text
//! (a.B08 - a.B04) / (a.B08 + a.B04)        bands by name
//! where(b.1 > 0.3, 1, 0)                   band by index; conditional
//! max(a, 0) ^ 0.5                          `a` alone is band 1
//! ```
//!
//! Variables are input letters (`a`, `b`, …) with an optional band (`.B04`, `.4`, `[4]`).
//! Operators: `+ - * / ^`, comparisons `< <= > >= == !=` (1 or 0), `and or not`.
//! Functions: `abs sqrt exp ln log10 min max clamp where isnodata round floor ceil`.
//!
//! NoData rules: any NoData operand gives NoData, except inside `isnodata(x)` and the branch of
//! `where` that is not taken. Division by zero, `sqrt` of a negative number and `ln` of zero or
//! less give NoData too; each is counted in the run statistics, never turned into a number.

use super::{JobError, R};

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Num(f64),
    /// (input letter index, band selector as written)
    Var(usize, Option<String>),
    Neg(Box<Node>),
    Not(Box<Node>),
    Bin(Op, Box<Node>, Box<Node>),
    Call(Fun, Vec<Node>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fun {
    Abs,
    Sqrt,
    Exp,
    Ln,
    Log10,
    Min,
    Max,
    Clamp,
    Where,
    IsNoData,
    Round,
    Floor,
    Ceil,
}

/// Counters of values that became NoData for an arithmetic reason.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub divide_by_zero: u64,
    pub domain: u64,
}

fn bad(msg: impl Into<String>) -> JobError {
    JobError::new("invalid_input", msg)
        .action("Check the expression; e.g. (a.B08 - a.B04) / (a.B08 + a.B04).")
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Sym(&'static str),
}

fn lex(src: &str) -> R<Vec<Tok>> {
    let c: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch.is_ascii_digit()
            || (ch == '.'
                && c.get(i + 1).is_some_and(char::is_ascii_digit)
                && !matches!(out.last(), Some(Tok::Ident(_))))
        {
            let s = i;
            while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.') {
                i += 1;
            }
            if i < c.len()
                && (c[i] == 'e' || c[i] == 'E')
                && c.get(i + 1).is_some_and(|x| x.is_ascii_digit() || *x == '-' || *x == '+')
            {
                i += 2;
                while i < c.len() && c[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let t: String = c[s..i].iter().collect();
            out.push(Tok::Num(t.parse().map_err(|_| bad(format!("'{t}' is not a number")))?));
        } else if ch.is_alphabetic() || ch == '_' {
            let s = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            out.push(Tok::Ident(c[s..i].iter().collect()));
        } else {
            let two: String = c[i..(i + 2).min(c.len())].iter().collect();
            let sym = match two.as_str() {
                "<=" => Some("<="),
                ">=" => Some(">="),
                "==" => Some("=="),
                "!=" => Some("!="),
                "&&" => Some("and"),
                "||" => Some("or"),
                _ => None,
            };
            if let Some(s) = sym {
                out.push(Tok::Sym(s));
                i += 2;
                continue;
            }
            let s = match ch {
                '+' => "+",
                '-' => "-",
                '*' => "*",
                '/' => "/",
                '^' => "^",
                '<' => "<",
                '>' => ">",
                '(' => "(",
                ')' => ")",
                ',' => ",",
                '.' => ".",
                '[' => "[",
                ']' => "]",
                '!' => "not",
                '=' => "==",
                _ => return Err(bad(format!("unexpected character '{ch}'"))),
            };
            out.push(Tok::Sym(s));
            i += 1;
        }
    }
    Ok(out)
}

struct P {
    t: Vec<Tok>,
    i: usize,
    inputs: usize,
}

impl P {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }
    fn eat(&mut self, s: &str) -> bool {
        if matches!(self.peek(), Some(Tok::Sym(x)) if *x == s)
            || matches!(self.peek(), Some(Tok::Ident(x)) if x.eq_ignore_ascii_case(s))
        {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, s: &str) -> R<()> {
        if self.eat(s) { Ok(()) } else { Err(bad(format!("expected '{s}'"))) }
    }
    fn or(&mut self) -> R<Node> {
        let mut l = self.and()?;
        while self.eat("or") {
            l = Node::Bin(Op::Or, Box::new(l), Box::new(self.and()?));
        }
        Ok(l)
    }
    fn and(&mut self) -> R<Node> {
        let mut l = self.not()?;
        while self.eat("and") {
            l = Node::Bin(Op::And, Box::new(l), Box::new(self.not()?));
        }
        Ok(l)
    }
    fn not(&mut self) -> R<Node> {
        if self.eat("not") { Ok(Node::Not(Box::new(self.not()?))) } else { self.cmp() }
    }
    fn cmp(&mut self) -> R<Node> {
        let l = self.add()?;
        for (s, op) in
            [("<=", Op::Le), (">=", Op::Ge), ("==", Op::Eq), ("!=", Op::Ne), ("<", Op::Lt), (">", Op::Gt)]
        {
            if self.eat(s) {
                return Ok(Node::Bin(op, Box::new(l), Box::new(self.add()?)));
            }
        }
        Ok(l)
    }
    fn add(&mut self) -> R<Node> {
        let mut l = self.mul()?;
        loop {
            if self.eat("+") {
                l = Node::Bin(Op::Add, Box::new(l), Box::new(self.mul()?));
            } else if self.eat("-") {
                l = Node::Bin(Op::Sub, Box::new(l), Box::new(self.mul()?));
            } else {
                return Ok(l);
            }
        }
    }
    fn mul(&mut self) -> R<Node> {
        let mut l = self.unary()?;
        loop {
            if self.eat("*") {
                l = Node::Bin(Op::Mul, Box::new(l), Box::new(self.unary()?));
            } else if self.eat("/") {
                l = Node::Bin(Op::Div, Box::new(l), Box::new(self.unary()?));
            } else {
                return Ok(l);
            }
        }
    }
    fn unary(&mut self) -> R<Node> {
        if self.eat("-") {
            return Ok(Node::Neg(Box::new(self.unary()?)));
        }
        if self.eat("+") {
            return self.unary();
        }
        self.pow()
    }
    fn pow(&mut self) -> R<Node> {
        let base = self.atom()?;
        if self.eat("^") {
            // Right-associative; binds tighter than unary minus on the left.
            return Ok(Node::Bin(Op::Pow, Box::new(base), Box::new(self.unary()?)));
        }
        Ok(base)
    }
    fn atom(&mut self) -> R<Node> {
        match self.peek().cloned() {
            Some(Tok::Num(n)) => {
                self.i += 1;
                Ok(Node::Num(n))
            }
            Some(Tok::Sym("(")) => {
                self.i += 1;
                let e = self.or()?;
                self.expect(")")?;
                Ok(e)
            }
            Some(Tok::Ident(id)) => {
                self.i += 1;
                let low = id.to_ascii_lowercase();
                if self.eat("(") {
                    let f = match low.as_str() {
                        "abs" => Fun::Abs,
                        "sqrt" => Fun::Sqrt,
                        "exp" => Fun::Exp,
                        "ln" | "log" => Fun::Ln,
                        "log10" => Fun::Log10,
                        "min" => Fun::Min,
                        "max" => Fun::Max,
                        "clamp" => Fun::Clamp,
                        "where" | "if" => Fun::Where,
                        "isnodata" => Fun::IsNoData,
                        "round" => Fun::Round,
                        "floor" => Fun::Floor,
                        "ceil" => Fun::Ceil,
                        _ => return Err(bad(format!("unknown function {id}()"))),
                    };
                    let mut args = Vec::new();
                    if !self.eat(")") {
                        loop {
                            args.push(self.or()?);
                            if self.eat(")") {
                                break;
                            }
                            self.expect(",")?;
                        }
                    }
                    let (lo, hi) = match f {
                        Fun::Min | Fun::Max => (2, 16),
                        Fun::Clamp | Fun::Where => (3, 3),
                        _ => (1, 1),
                    };
                    if args.len() < lo || args.len() > hi {
                        return Err(bad(format!(
                            "{id}() takes {lo}{} argument(s)",
                            if hi > lo { "+" } else { "" }
                        )));
                    }
                    return Ok(Node::Call(f, args));
                }
                if low == "nodata" {
                    return Ok(Node::Num(f64::NAN));
                }
                if low.len() != 1 || !low.as_bytes()[0].is_ascii_lowercase() {
                    return Err(bad(format!("unknown name '{id}': inputs are a, b, c…")));
                }
                let k = (low.as_bytes()[0] - b'a') as usize;
                if k >= self.inputs {
                    return Err(bad(format!("input '{low}' is not given ({} input(s))", self.inputs)));
                }
                let band = if self.eat(".") {
                    match self.peek().cloned() {
                        Some(Tok::Ident(b)) => {
                            self.i += 1;
                            Some(b)
                        }
                        Some(Tok::Num(n)) if n.fract() == 0.0 => {
                            self.i += 1;
                            Some(format!("{}", n as i64))
                        }
                        _ => return Err(bad(format!("expected a band after '{low}.'"))),
                    }
                } else if self.eat("[") {
                    let b = match self.peek().cloned() {
                        Some(Tok::Num(n)) if n.fract() == 0.0 => format!("{}", n as i64),
                        Some(Tok::Ident(b)) => b,
                        _ => return Err(bad("expected a band number in [ ]")),
                    };
                    self.i += 1;
                    self.expect("]")?;
                    Some(b)
                } else {
                    None
                };
                Ok(Node::Var(k, band))
            }
            _ => Err(bad("the expression is incomplete")),
        }
    }
}

/// Parse an expression over `inputs` raster inputs.
pub fn parse(src: &str, inputs: usize) -> R<Node> {
    if src.trim().is_empty() {
        return Err(bad("the expression is empty"));
    }
    if src.len() > 4000 {
        return Err(bad("the expression is too long"));
    }
    let mut p = P { t: lex(src)?, i: 0, inputs };
    let n = p.or()?;
    if p.i != p.t.len() {
        return Err(bad("unexpected text after the end of the expression"));
    }
    Ok(n)
}

/// Every (input, band selector) the expression reads.
pub fn variables(n: &Node, out: &mut Vec<(usize, Option<String>)>) {
    match n {
        Node::Var(k, b) => {
            if !out.contains(&(*k, b.clone())) {
                out.push((*k, b.clone()));
            }
        }
        Node::Neg(x) | Node::Not(x) => variables(x, out),
        Node::Bin(_, a, b) => {
            variables(a, out);
            variables(b, out);
        }
        Node::Call(_, args) => args.iter().for_each(|a| variables(a, out)),
        Node::Num(_) => {}
    }
}

fn truth(v: f64) -> bool {
    v != 0.0
}

/// Evaluate on one pixel. `get(i)` returns the value of the i-th variable (from [`variables`]).
pub fn eval(n: &Node, vars: &[(usize, Option<String>)], get: &dyn Fn(usize) -> f64, c: &mut Counts) -> f64 {
    match n {
        Node::Num(x) => *x,
        Node::Var(k, b) => {
            let i = vars.iter().position(|v| v.0 == *k && &v.1 == b).expect("variable collected");
            get(i)
        }
        Node::Neg(x) => -eval(x, vars, get, c),
        Node::Not(x) => {
            let v = eval(x, vars, get, c);
            if v.is_nan() { f64::NAN } else { (!truth(v)) as u8 as f64 }
        }
        Node::Bin(op, a, b) => {
            let x = eval(a, vars, get, c);
            let y = eval(b, vars, get, c);
            if x.is_nan() || y.is_nan() {
                return f64::NAN;
            }
            match op {
                Op::Add => x + y,
                Op::Sub => x - y,
                Op::Mul => x * y,
                Op::Div => {
                    if y == 0.0 {
                        c.divide_by_zero += 1;
                        f64::NAN
                    } else {
                        x / y
                    }
                }
                Op::Pow => {
                    let r = x.powf(y);
                    if r.is_finite() {
                        r
                    } else {
                        c.domain += 1;
                        f64::NAN
                    }
                }
                Op::Lt => (x < y) as u8 as f64,
                Op::Le => (x <= y) as u8 as f64,
                Op::Gt => (x > y) as u8 as f64,
                Op::Ge => (x >= y) as u8 as f64,
                Op::Eq => (x == y) as u8 as f64,
                Op::Ne => (x != y) as u8 as f64,
                Op::And => (truth(x) && truth(y)) as u8 as f64,
                Op::Or => (truth(x) || truth(y)) as u8 as f64,
            }
        }
        Node::Call(f, args) => {
            if *f == Fun::IsNoData {
                return eval(&args[0], vars, get, c).is_nan() as u8 as f64;
            }
            if *f == Fun::Where {
                let cond = eval(&args[0], vars, get, c);
                if cond.is_nan() {
                    return f64::NAN;
                }
                return if truth(cond) { eval(&args[1], vars, get, c) } else { eval(&args[2], vars, get, c) };
            }
            let v: Vec<f64> = args.iter().map(|a| eval(a, vars, get, c)).collect();
            if v.iter().any(|x| x.is_nan()) {
                return f64::NAN;
            }
            let dom = |ok: bool, r: f64, c: &mut Counts| {
                if ok {
                    r
                } else {
                    c.domain += 1;
                    f64::NAN
                }
            };
            match f {
                Fun::Abs => v[0].abs(),
                Fun::Sqrt => dom(v[0] >= 0.0, v[0].sqrt(), c),
                Fun::Exp => v[0].exp(),
                Fun::Ln => dom(v[0] > 0.0, v[0].ln(), c),
                Fun::Log10 => dom(v[0] > 0.0, v[0].log10(), c),
                Fun::Min => v.iter().copied().fold(f64::INFINITY, f64::min),
                Fun::Max => v.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                Fun::Clamp => v[0].max(v[1]).min(v[2]),
                Fun::Round => v[0].round(),
                Fun::Floor => v[0].floor(),
                Fun::Ceil => v[0].ceil(),
                Fun::Where | Fun::IsNoData => unreachable!(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str, vals: &[f64]) -> (f64, Counts) {
        let n = parse(src, 3).unwrap();
        let mut vars = Vec::new();
        variables(&n, &mut vars);
        let mut c = Counts::default();
        let v = eval(&n, &vars, &|i| vals[i], &mut c);
        (v, c)
    }

    #[test]
    fn arithmetic_and_precedence() {
        assert_eq!(run("1 + 2 * 3 ^ 2", &[]).0, 19.0);
        assert_eq!(run("-2 ^ 2", &[]).0, -4.0);
        assert_eq!(run("2 ^ 3 ^ 2", &[]).0, 512.0);
        assert_eq!(run("(a.B08 - a.B04) / (a.B08 + a.B04)", &[0.5, 0.1]).0, (0.5 - 0.1) / 0.6);
        assert_eq!(run("where(a > 2, 10, 20)", &[3.0]).0, 10.0);
        assert_eq!(run("a[2] >= 1 and not (b == 0)", &[1.0, 2.0]).0, 1.0);
        assert_eq!(run("max(a, b, 7)", &[1.0, 9.0]).0, 9.0);
    }

    #[test]
    fn nodata_and_division_by_zero() {
        let (v, c) = run("a / b", &[1.0, 0.0]);
        assert!(v.is_nan());
        assert_eq!(c.divide_by_zero, 1);
        assert!(run("a + 1", &[f64::NAN]).0.is_nan());
        assert_eq!(run("isnodata(a)", &[f64::NAN]).0, 1.0);
        // The branch not taken may be NoData.
        assert_eq!(run("where(a > 0, a, b)", &[2.0, f64::NAN]).0, 2.0);
        let (v, c) = run("sqrt(a)", &[-1.0]);
        assert!(v.is_nan() && c.domain == 1);
    }

    #[test]
    fn errors_are_readable() {
        assert!(parse("a +", 1).unwrap_err().message.contains("incomplete"));
        assert!(parse("d * 2", 2).unwrap_err().message.contains("not given"));
        assert!(parse("foo(a)", 1).unwrap_err().message.contains("unknown function"));
        assert!(parse("a.", 1).is_err());
    }
}
