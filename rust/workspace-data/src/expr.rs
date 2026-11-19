//! Restricted expression language for the field calculator and the query builder.
//!
//! Grammar (case-insensitive keywords):
//! ```text
//! expr    := or
//! or      := and ("OR" and)*
//! and     := not ("AND" not)*
//! not     := "NOT" not | cmp
//! cmp     := add [ ("=" | "!=" | "<>" | "<" | "<=" | ">" | ">=") add
//!                | ["NOT"] "IN" "(" expr ("," expr)* ")"
//!                | ["NOT"] ("LIKE" | "ILIKE") add
//!                | "IS" ["NOT"] "NULL"
//!                | ["NOT"] "BETWEEN" add "AND" add ]
//! add     := mul (("+" | "-" | "||") mul)*
//! mul     := unary (("*" | "/" | "%") unary)*
//! unary   := "-" unary | atom
//! atom    := number | 'string' | TRUE | FALSE | NULL | "field" | field | func "(" args ")" | $geomfunc | "(" expr ")"
//! ```
//! There is no free SQL: fields are checked against the schema, literals are escaped by the
//! compiler, and only the functions below exist. `$area`, `$length`, `$x`, `$y`, `$perimeter`
//! and `$geometry_type` work in the calculator but not in filters.

use anyhow::{Result, anyhow, bail};
use serde_json::{Map, Number, Value};

use crate::model::{FieldDef, FieldType, qi};

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    Str(String),
    Field(String),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    In { expr: Box<Expr>, list: Vec<Expr>, negated: bool },
    Like { expr: Box<Expr>, pattern: Box<Expr>, ci: bool, negated: bool },
    IsNull { expr: Box<Expr>, negated: bool },
    Between { expr: Box<Expr>, lo: Box<Expr>, hi: Box<Expr>, negated: bool },
    Call(Func, Vec<Expr>),
    Geom(GeomFn),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Concat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Func {
    Lower,
    Upper,
    Length,
    Trim,
    Substr,
    Abs,
    Round,
    Coalesce,
    Concat,
    ToNumber,
    ToText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeomFn {
    Area,
    Length,
    Perimeter,
    X,
    Y,
    GeometryType,
}

impl Func {
    fn parse(name: &str) -> Option<(Func, usize, usize)> {
        Some(match name.to_ascii_lowercase().as_str() {
            "lower" => (Func::Lower, 1, 1),
            "upper" => (Func::Upper, 1, 1),
            "length" => (Func::Length, 1, 1),
            "trim" => (Func::Trim, 1, 1),
            "substr" => (Func::Substr, 2, 3),
            "abs" => (Func::Abs, 1, 1),
            "round" => (Func::Round, 1, 2),
            "coalesce" => (Func::Coalesce, 1, 16),
            "concat" => (Func::Concat, 1, 16),
            "to_number" => (Func::ToNumber, 1, 1),
            "to_text" => (Func::ToText, 1, 1),
            _ => return None,
        })
    }
}

// ---------------------------------------------------------------------------- lexer

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(String),
    Str(String),
    Ident(String),
    Quoted(String),
    Dollar(String),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
}

fn lex(src: &str) -> Result<Vec<Tok>> {
    let c: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch.is_ascii_digit() || (ch == '.' && c.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let s = i;
            while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.') {
                i += 1;
            }
            if i < c.len() && (c[i] == 'e' || c[i] == 'E') {
                i += 1;
                if i < c.len() && (c[i] == '+' || c[i] == '-') {
                    i += 1;
                }
                while i < c.len() && c[i].is_ascii_digit() {
                    i += 1;
                }
            }
            out.push(Tok::Num(c[s..i].iter().collect()));
        } else if ch == '\'' || ch == '"' {
            let q = ch;
            i += 1;
            let mut s = String::new();
            loop {
                if i >= c.len() {
                    bail!(
                        "unterminated {} at position {}",
                        if q == '\'' { "string" } else { "field name" },
                        i
                    );
                }
                if c[i] == q {
                    if c.get(i + 1) == Some(&q) {
                        s.push(q);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                s.push(c[i]);
                i += 1;
            }
            out.push(if q == '\'' { Tok::Str(s) } else { Tok::Quoted(s) });
        } else if ch.is_alphabetic() || ch == '_' || ch == '$' {
            let s = i;
            i += 1;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            let w: String = c[s..i].iter().collect();
            out.push(if let Some(d) = w.strip_prefix('$') {
                Tok::Dollar(d.to_ascii_lowercase())
            } else {
                Tok::Ident(w)
            });
        } else {
            let two: String = c[i..(i + 2).min(c.len())].iter().collect();
            let op: &'static str = match two.as_str() {
                "<=" => "<=",
                ">=" => ">=",
                "!=" => "!=",
                "<>" => "!=",
                "||" => "||",
                _ => "",
            };
            if !op.is_empty() {
                out.push(Tok::Op(op));
                i += 2;
                continue;
            }
            out.push(match ch {
                '(' => Tok::LParen,
                ')' => Tok::RParen,
                ',' => Tok::Comma,
                '=' => Tok::Op("="),
                '<' => Tok::Op("<"),
                '>' => Tok::Op(">"),
                '+' => Tok::Op("+"),
                '-' => Tok::Op("-"),
                '*' => Tok::Op("*"),
                '/' => Tok::Op("/"),
                '%' => Tok::Op("%"),
                _ => bail!("unexpected character '{ch}' at position {i}"),
            });
            i += 1;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------- parser

struct Parser {
    t: Vec<Tok>,
    i: usize,
}

const MAX_DEPTH: usize = 64;

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }
    fn kw(&self, k: &str) -> bool {
        matches!(self.peek(), Some(Tok::Ident(w)) if w.eq_ignore_ascii_case(k))
    }
    fn eat_kw(&mut self, k: &str) -> bool {
        if self.kw(k) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == Some(t) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, t: Tok, what: &str) -> Result<()> {
        if self.eat(&t) { Ok(()) } else { bail!("expected {what}") }
    }
    fn or(&mut self, d: usize) -> Result<Expr> {
        if d > MAX_DEPTH {
            bail!("expression is nested too deeply");
        }
        let mut l = self.and(d + 1)?;
        while self.eat_kw("OR") {
            l = Expr::Bin(BinOp::Or, Box::new(l), Box::new(self.and(d + 1)?));
        }
        Ok(l)
    }
    fn and(&mut self, d: usize) -> Result<Expr> {
        let mut l = self.not(d + 1)?;
        while self.eat_kw("AND") {
            l = Expr::Bin(BinOp::And, Box::new(l), Box::new(self.not(d + 1)?));
        }
        Ok(l)
    }
    fn not(&mut self, d: usize) -> Result<Expr> {
        if d > MAX_DEPTH {
            bail!("expression is nested too deeply");
        }
        if self.eat_kw("NOT") {
            return Ok(Expr::Not(Box::new(self.not(d + 1)?)));
        }
        self.cmp(d + 1)
    }
    fn cmp(&mut self, d: usize) -> Result<Expr> {
        let l = self.add(d + 1)?;
        if let Some(Tok::Op(op)) = self.peek().cloned() {
            let bop = match op {
                "=" => Some(BinOp::Eq),
                "!=" => Some(BinOp::Ne),
                "<" => Some(BinOp::Lt),
                "<=" => Some(BinOp::Le),
                ">" => Some(BinOp::Gt),
                ">=" => Some(BinOp::Ge),
                _ => None,
            };
            if let Some(b) = bop {
                self.i += 1;
                return Ok(Expr::Bin(b, Box::new(l), Box::new(self.add(d + 1)?)));
            }
        }
        if self.eat_kw("IS") {
            let negated = self.eat_kw("NOT");
            if !self.eat_kw("NULL") {
                bail!("expected NULL after IS");
            }
            return Ok(Expr::IsNull { expr: Box::new(l), negated });
        }
        let save = self.i;
        let negated = self.eat_kw("NOT");
        if self.eat_kw("IN") {
            self.expect(Tok::LParen, "( after IN")?;
            let mut list = vec![self.or(d + 1)?];
            while self.eat(&Tok::Comma) {
                list.push(self.or(d + 1)?);
            }
            self.expect(Tok::RParen, ") closing IN list")?;
            if list.len() > 1000 {
                bail!("IN list is limited to 1000 values");
            }
            return Ok(Expr::In { expr: Box::new(l), list, negated });
        }
        if self.kw("LIKE") || self.kw("ILIKE") {
            let ci = self.kw("ILIKE");
            self.i += 1;
            return Ok(Expr::Like { expr: Box::new(l), pattern: Box::new(self.add(d + 1)?), ci, negated });
        }
        if self.eat_kw("BETWEEN") {
            let lo = self.add(d + 1)?;
            if !self.eat_kw("AND") {
                bail!("expected AND in BETWEEN");
            }
            let hi = self.add(d + 1)?;
            return Ok(Expr::Between { expr: Box::new(l), lo: Box::new(lo), hi: Box::new(hi), negated });
        }
        self.i = save;
        Ok(l)
    }
    fn add(&mut self, d: usize) -> Result<Expr> {
        let mut l = self.mul(d + 1)?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op("+")) => BinOp::Add,
                Some(Tok::Op("-")) => BinOp::Sub,
                Some(Tok::Op("||")) => BinOp::Concat,
                _ => break,
            };
            self.i += 1;
            l = Expr::Bin(op, Box::new(l), Box::new(self.mul(d + 1)?));
        }
        Ok(l)
    }
    fn mul(&mut self, d: usize) -> Result<Expr> {
        let mut l = self.unary(d + 1)?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op("*")) => BinOp::Mul,
                Some(Tok::Op("/")) => BinOp::Div,
                Some(Tok::Op("%")) => BinOp::Mod,
                _ => break,
            };
            self.i += 1;
            l = Expr::Bin(op, Box::new(l), Box::new(self.unary(d + 1)?));
        }
        Ok(l)
    }
    fn unary(&mut self, d: usize) -> Result<Expr> {
        if d > MAX_DEPTH {
            bail!("expression is nested too deeply");
        }
        if self.eat(&Tok::Op("-")) {
            return Ok(Expr::Neg(Box::new(self.unary(d + 1)?)));
        }
        self.atom(d + 1)
    }
    fn atom(&mut self, d: usize) -> Result<Expr> {
        let t = self.peek().cloned().ok_or_else(|| anyhow!("unexpected end of expression"))?;
        self.i += 1;
        Ok(match t {
            Tok::Num(n) => {
                if !n.contains(['.', 'e', 'E'])
                    && let Ok(v) = n.parse::<i64>()
                {
                    Expr::Int(v)
                } else {
                    Expr::Real(n.parse::<f64>().map_err(|_| anyhow!("invalid number {n}"))?)
                }
            }
            Tok::Str(s) => Expr::Str(s),
            Tok::Quoted(f) => Expr::Field(f),
            Tok::Dollar(g) => Expr::Geom(match g.as_str() {
                "area" => GeomFn::Area,
                "length" => GeomFn::Length,
                "perimeter" => GeomFn::Perimeter,
                "x" => GeomFn::X,
                "y" => GeomFn::Y,
                "geometry_type" => GeomFn::GeometryType,
                _ => bail!("unknown geometry value ${g}"),
            }),
            Tok::LParen => {
                let e = self.or(d + 1)?;
                self.expect(Tok::RParen, ")")?;
                e
            }
            Tok::Ident(w) => {
                let lw = w.to_ascii_lowercase();
                match lw.as_str() {
                    "true" => Expr::Bool(true),
                    "false" => Expr::Bool(false),
                    "null" => Expr::Null,
                    _ if self.peek() == Some(&Tok::LParen) => {
                        let (f, min, max) =
                            Func::parse(&lw).ok_or_else(|| anyhow!("unknown function {w}()"))?;
                        self.i += 1;
                        let mut args = Vec::new();
                        if !self.eat(&Tok::RParen) {
                            args.push(self.or(d + 1)?);
                            while self.eat(&Tok::Comma) {
                                args.push(self.or(d + 1)?);
                            }
                            self.expect(Tok::RParen, ") closing the function call")?;
                        }
                        if args.len() < min || args.len() > max {
                            bail!("{lw}() takes {min}..{max} arguments, got {}", args.len());
                        }
                        Expr::Call(f, args)
                    }
                    "and" | "or" | "not" | "in" | "like" | "ilike" | "is" | "between" => {
                        bail!("unexpected keyword {w}")
                    }
                    _ => Expr::Field(w),
                }
            }
            other => bail!("unexpected {other:?}"),
        })
    }
}

pub fn parse(src: &str) -> Result<Expr> {
    if src.len() > 10_000 {
        bail!("expression is longer than 10 000 characters");
    }
    let t = lex(src)?;
    if t.is_empty() {
        bail!("empty expression");
    }
    let mut p = Parser { t, i: 0 };
    let e = p.or(0)?;
    if p.i != p.t.len() {
        bail!("unexpected {:?} after the end of the expression", p.t[p.i]);
    }
    Ok(e)
}

/// Field names referenced by an expression.
pub fn fields(e: &Expr, out: &mut Vec<String>) {
    match e {
        Expr::Field(f) => {
            if !out.contains(f) {
                out.push(f.clone())
            }
        }
        Expr::Neg(a) | Expr::Not(a) => fields(a, out),
        Expr::Bin(_, a, b) => {
            fields(a, out);
            fields(b, out)
        }
        Expr::In { expr, list, .. } => {
            fields(expr, out);
            list.iter().for_each(|x| fields(x, out))
        }
        Expr::Like { expr, pattern, .. } => {
            fields(expr, out);
            fields(pattern, out)
        }
        Expr::IsNull { expr, .. } => fields(expr, out),
        Expr::Between { expr, lo, hi, .. } => {
            fields(expr, out);
            fields(lo, out);
            fields(hi, out)
        }
        Expr::Call(_, a) => a.iter().for_each(|x| fields(x, out)),
        _ => {}
    }
}

fn uses_geometry(e: &Expr) -> bool {
    match e {
        Expr::Geom(_) => true,
        Expr::Neg(a) | Expr::Not(a) | Expr::IsNull { expr: a, .. } => uses_geometry(a),
        Expr::Bin(_, a, b) | Expr::Like { expr: a, pattern: b, .. } => uses_geometry(a) || uses_geometry(b),
        Expr::In { expr, list, .. } => uses_geometry(expr) || list.iter().any(uses_geometry),
        Expr::Between { expr, lo, hi, .. } => uses_geometry(expr) || uses_geometry(lo) || uses_geometry(hi),
        Expr::Call(_, a) => a.iter().any(uses_geometry),
        _ => false,
    }
}

/// Parse and check field references against a schema.
pub fn parse_checked(src: &str, schema: &[FieldDef]) -> Result<Expr> {
    let e = parse(src)?;
    let mut fs = Vec::new();
    fields(&e, &mut fs);
    for f in fs {
        if f != "fid" && !schema.iter().any(|d| d.name == f) {
            let hint = schema
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case(&f))
                .map(|d| format!(" (did you mean \"{}\"?)", d.name));
            bail!("unknown field \"{f}\"{}", hint.unwrap_or_default());
        }
    }
    Ok(e)
}

// ---------------------------------------------------------------------------- SQL

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Sqlite,
    Postgres,
}

fn lit_str(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Compile a filter to an SQL boolean expression. Geometry functions are not allowed.
pub fn to_sql(e: &Expr, d: Dialect, schema: &[FieldDef]) -> Result<String> {
    if uses_geometry(e) {
        bail!(
            "geometry values ($area, $length, …) are only available in the field calculator, not in filters"
        );
    }
    sql(e, d, schema)
}

fn sql(e: &Expr, d: Dialect, schema: &[FieldDef]) -> Result<String> {
    Ok(match e {
        Expr::Null => "NULL".into(),
        Expr::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Expr::Int(i) => i.to_string(),
        Expr::Real(r) => {
            if !r.is_finite() {
                bail!("non-finite number");
            }
            format!("{r:?}")
        }
        Expr::Str(s) => lit_str(s),
        Expr::Field(f) => {
            if f == "fid" {
                qi("fid")
            } else {
                schema.iter().find(|x| &x.name == f).ok_or_else(|| anyhow!("unknown field \"{f}\""))?;
                qi(f)
            }
        }
        Expr::Neg(a) => format!("(-{})", sql(a, d, schema)?),
        Expr::Not(a) => format!("(NOT {})", sql(a, d, schema)?),
        Expr::Bin(op, a, b) => {
            let (l, r) = (sql(a, d, schema)?, sql(b, d, schema)?);
            match op {
                BinOp::Div => format!("((1.0 * {l}) / NULLIF({r}, 0))"),
                BinOp::Concat => format!("({} || {})", text(&l, d), text(&r, d)),
                _ => {
                    let o = match op {
                        BinOp::Or => "OR",
                        BinOp::And => "AND",
                        BinOp::Eq => "=",
                        BinOp::Ne => "<>",
                        BinOp::Lt => "<",
                        BinOp::Le => "<=",
                        BinOp::Gt => ">",
                        BinOp::Ge => ">=",
                        BinOp::Add => "+",
                        BinOp::Sub => "-",
                        BinOp::Mul => "*",
                        BinOp::Mod => "%",
                        BinOp::Div | BinOp::Concat => unreachable!(),
                    };
                    format!("({l} {o} {r})")
                }
            }
        }
        Expr::In { expr, list, negated } => {
            let items: Result<Vec<_>> = list.iter().map(|x| sql(x, d, schema)).collect();
            format!(
                "({} {}IN ({}))",
                sql(expr, d, schema)?,
                if *negated { "NOT " } else { "" },
                items?.join(", ")
            )
        }
        Expr::Like { expr, pattern, ci, negated } => {
            let (x, p) = (text(&sql(expr, d, schema)?, d), sql(pattern, d, schema)?);
            let n = if *negated { "NOT " } else { "" };
            // SQLite connections run with case_sensitive_like=ON, matching PostgreSQL LIKE.
            match (ci, d) {
                (false, _) => format!("({x} {n}LIKE {p})"),
                (true, Dialect::Postgres) => format!("({x} {n}ILIKE {p})"),
                (true, Dialect::Sqlite) => format!("(LOWER({x}) {n}LIKE LOWER({p}))"),
            }
        }
        Expr::IsNull { expr, negated } => {
            format!("({} IS {}NULL)", sql(expr, d, schema)?, if *negated { "NOT " } else { "" })
        }
        Expr::Between { expr, lo, hi, negated } => format!(
            "({} {}BETWEEN {} AND {})",
            sql(expr, d, schema)?,
            if *negated { "NOT " } else { "" },
            sql(lo, d, schema)?,
            sql(hi, d, schema)?
        ),
        Expr::Call(f, args) => {
            let a: Result<Vec<String>> = args.iter().map(|x| sql(x, d, schema)).collect();
            let a = a?;
            match f {
                Func::Lower => format!("LOWER({})", text(&a[0], d)),
                Func::Upper => format!("UPPER({})", text(&a[0], d)),
                Func::Length => format!("LENGTH({})", text(&a[0], d)),
                Func::Trim => format!("TRIM({})", text(&a[0], d)),
                Func::Substr => format!("SUBSTR({}, {})", text(&a[0], d), a[1..].join(", ")),
                Func::Abs => format!("ABS({})", a[0]),
                Func::Round => match (d, a.get(1)) {
                    (Dialect::Postgres, Some(n)) => {
                        format!("ROUND(({})::numeric, {n})::double precision", a[0])
                    }
                    (Dialect::Postgres, None) => format!("ROUND(({})::numeric)::double precision", a[0]),
                    (Dialect::Sqlite, Some(n)) => format!("ROUND({}, {n})", a[0]),
                    (Dialect::Sqlite, None) => format!("ROUND({})", a[0]),
                },
                Func::Coalesce => format!("COALESCE({})", a.join(", ")),
                Func::Concat => format!(
                    "({})",
                    a.iter()
                        .map(|x| format!("COALESCE({}, '')", text(x, d)))
                        .collect::<Vec<_>>()
                        .join(" || ")
                ),
                Func::ToNumber => match d {
                    Dialect::Postgres => {
                        format!("CAST(NULLIF(TRIM({}), '') AS double precision)", text(&a[0], d))
                    }
                    Dialect::Sqlite => format!("CAST({} AS REAL)", a[0]),
                },
                Func::ToText => text(&a[0], d),
            }
        }
        Expr::Geom(_) => bail!("geometry values are not available in filters"),
    })
}

fn text(x: &str, d: Dialect) -> String {
    match d {
        Dialect::Postgres => format!("CAST({x} AS TEXT)"),
        Dialect::Sqlite => format!("CAST({x} AS TEXT)"),
    }
}

// ---------------------------------------------------------------------------- evaluation

/// Geometry measures supplied by the caller (computed in metres / m² on the ellipsoid).
#[derive(Debug, Clone, Default)]
pub struct GeomValues {
    pub area_m2: Option<f64>,
    pub length_m: Option<f64>,
    pub perimeter_m: Option<f64>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub geometry_type: Option<String>,
}

pub struct Row<'a> {
    pub fid: i64,
    pub props: &'a Map<String, Value>,
    pub geom: &'a GeomValues,
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn as_text(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.into()),
        other => Some(other.to_string()),
    }
}

fn truthy(v: &Value) -> Option<bool> {
    match v {
        Value::Null => None,
        Value::Bool(b) => Some(*b),
        other => num(other).map(|n| n != 0.0),
    }
}

fn real(x: f64) -> Value {
    if x.is_finite() && x.fract() == 0.0 && x.abs() < 9.0e15 {
        Value::Number(Number::from(x as i64))
    } else {
        Number::from_f64(x).map(Value::Number).unwrap_or(Value::Null)
    }
}

fn compare(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    if a.is_null() || b.is_null() {
        return None;
    }
    if let (Some(x), Some(y)) = (num(a), num(b))
        && (a.is_number() || b.is_number() || a.is_boolean() || b.is_boolean())
    {
        return x.partial_cmp(&y);
    }
    Some(as_text(a)?.cmp(&as_text(b)?))
}

fn like(text: &str, pat: &str, ci: bool) -> bool {
    let (t, p): (Vec<char>, Vec<char>) = if ci {
        (text.to_lowercase().chars().collect(), pat.to_lowercase().chars().collect())
    } else {
        (text.chars().collect(), pat.chars().collect())
    };
    // Iterative wildcard matching (% = any run, _ = one char).
    let (mut ti, mut pi, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '_' || (p[pi] != '%' && p[pi] == t[ti])) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '%' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '%' {
        pi += 1;
    }
    pi == p.len()
}

/// Evaluate with SQL three-valued logic; `/` is real division and x/0 is NULL.
pub fn eval(e: &Expr, row: &Row) -> Result<Value> {
    Ok(match e {
        Expr::Null => Value::Null,
        Expr::Bool(b) => Value::Bool(*b),
        Expr::Int(i) => Value::Number((*i).into()),
        Expr::Real(r) => real(*r),
        Expr::Str(s) => Value::String(s.clone()),
        Expr::Field(f) => {
            if f == "fid" {
                Value::Number(row.fid.into())
            } else {
                row.props.get(f).cloned().unwrap_or(Value::Null)
            }
        }
        Expr::Neg(a) => match num(&eval(a, row)?) {
            Some(x) => real(-x),
            None => Value::Null,
        },
        Expr::Not(a) => match truthy(&eval(a, row)?) {
            Some(b) => Value::Bool(!b),
            None => Value::Null,
        },
        Expr::Bin(op, a, b) => {
            let l = eval(a, row)?;
            match op {
                BinOp::And => {
                    let lt = truthy(&l);
                    if lt == Some(false) {
                        return Ok(Value::Bool(false));
                    }
                    let rt = truthy(&eval(b, row)?);
                    match (lt, rt) {
                        (_, Some(false)) => Value::Bool(false),
                        (Some(true), Some(true)) => Value::Bool(true),
                        _ => Value::Null,
                    }
                }
                BinOp::Or => {
                    let lt = truthy(&l);
                    if lt == Some(true) {
                        return Ok(Value::Bool(true));
                    }
                    let rt = truthy(&eval(b, row)?);
                    match (lt, rt) {
                        (_, Some(true)) => Value::Bool(true),
                        (Some(false), Some(false)) => Value::Bool(false),
                        _ => Value::Null,
                    }
                }
                _ => {
                    let r = eval(b, row)?;
                    match op {
                        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                            match compare(&l, &r) {
                                None => Value::Null,
                                Some(o) => Value::Bool(match op {
                                    BinOp::Eq => o.is_eq(),
                                    BinOp::Ne => o.is_ne(),
                                    BinOp::Lt => o.is_lt(),
                                    BinOp::Le => o.is_le(),
                                    BinOp::Gt => o.is_gt(),
                                    _ => o.is_ge(),
                                }),
                            }
                        }
                        BinOp::Concat => match (as_text(&l), as_text(&r)) {
                            (Some(x), Some(y)) => Value::String(x + &y),
                            _ => Value::Null,
                        },
                        _ => match (num(&l), num(&r)) {
                            (Some(x), Some(y)) => match op {
                                BinOp::Add => real(x + y),
                                BinOp::Sub => real(x - y),
                                BinOp::Mul => real(x * y),
                                BinOp::Div => {
                                    if y == 0.0 {
                                        Value::Null
                                    } else {
                                        real(x / y)
                                    }
                                }
                                _ => {
                                    if y == 0.0 {
                                        Value::Null
                                    } else {
                                        real(x % y)
                                    }
                                }
                            },
                            _ => Value::Null,
                        },
                    }
                }
            }
        }
        Expr::In { expr, list, negated } => {
            let v = eval(expr, row)?;
            if v.is_null() {
                return Ok(Value::Null);
            }
            let mut saw_null = false;
            for x in list {
                let xv = eval(x, row)?;
                match compare(&v, &xv) {
                    Some(o) if o.is_eq() => return Ok(Value::Bool(!negated)),
                    None => saw_null = true,
                    _ => {}
                }
            }
            if saw_null { Value::Null } else { Value::Bool(*negated) }
        }
        Expr::Like { expr, pattern, ci, negated } => {
            match (as_text(&eval(expr, row)?), as_text(&eval(pattern, row)?)) {
                (Some(t), Some(p)) => Value::Bool(like(&t, &p, *ci) != *negated),
                _ => Value::Null,
            }
        }
        Expr::IsNull { expr, negated } => Value::Bool(eval(expr, row)?.is_null() != *negated),
        Expr::Between { expr, lo, hi, negated } => {
            let v = eval(expr, row)?;
            match (compare(&v, &eval(lo, row)?), compare(&v, &eval(hi, row)?)) {
                (Some(a), Some(b)) => Value::Bool((a.is_ge() && b.is_le()) != *negated),
                _ => Value::Null,
            }
        }
        Expr::Call(f, args) => {
            let a: Result<Vec<Value>> = args.iter().map(|x| eval(x, row)).collect();
            let a = a?;
            match f {
                Func::Lower => as_text(&a[0]).map(|s| Value::String(s.to_lowercase())).unwrap_or(Value::Null),
                Func::Upper => as_text(&a[0]).map(|s| Value::String(s.to_uppercase())).unwrap_or(Value::Null),
                Func::Length => as_text(&a[0])
                    .map(|s| Value::Number((s.chars().count() as i64).into()))
                    .unwrap_or(Value::Null),
                Func::Trim => {
                    as_text(&a[0]).map(|s| Value::String(s.trim().to_string())).unwrap_or(Value::Null)
                }
                Func::Substr => match (as_text(&a[0]), num(&a[1])) {
                    (Some(s), Some(start)) => {
                        let chars: Vec<char> = s.chars().collect();
                        let st = (start.max(1.0) as usize).saturating_sub(1).min(chars.len());
                        let len = a.get(2).and_then(num).map(|l| l.max(0.0) as usize).unwrap_or(chars.len());
                        Value::String(chars[st..(st + len).min(chars.len())].iter().collect())
                    }
                    _ => Value::Null,
                },
                Func::Abs => num(&a[0]).map(|x| real(x.abs())).unwrap_or(Value::Null),
                Func::Round => match num(&a[0]) {
                    Some(x) => {
                        let n = a.get(1).and_then(num).unwrap_or(0.0).clamp(-10.0, 15.0) as i32;
                        let m = 10f64.powi(n);
                        real((x * m).round() / m)
                    }
                    None => Value::Null,
                },
                Func::Coalesce => a.into_iter().find(|v| !v.is_null()).unwrap_or(Value::Null),
                Func::Concat => Value::String(a.iter().filter_map(as_text).collect::<String>()),
                Func::ToNumber => num(&a[0]).map(real).unwrap_or(Value::Null),
                Func::ToText => as_text(&a[0]).map(Value::String).unwrap_or(Value::Null),
            }
        }
        Expr::Geom(g) => {
            let v = row.geom;
            match g {
                GeomFn::Area => v.area_m2.map(real),
                GeomFn::Length => v.length_m.map(real),
                GeomFn::Perimeter => v.perimeter_m.map(real),
                GeomFn::X => v.x.map(real),
                GeomFn::Y => v.y.map(real),
                GeomFn::GeometryType => v.geometry_type.clone().map(Value::String),
            }
            .unwrap_or(Value::Null)
        }
    })
}

/// Coerce a value to a field type; `Err` names the reason.
pub fn coerce(v: &Value, ty: FieldType) -> Result<Value> {
    if v.is_null() {
        return Ok(Value::Null);
    }
    Ok(match ty {
        FieldType::Integer => match v {
            Value::Number(n) if n.is_i64() => v.clone(),
            Value::Number(n) => {
                let f = n.as_f64().unwrap_or(f64::NAN);
                if f.fract() != 0.0 || !f.is_finite() {
                    bail!("{f} is not a whole number");
                }
                Value::Number((f as i64).into())
            }
            Value::Bool(b) => Value::Number((*b as i64).into()),
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    return Ok(Value::Null);
                }
                Value::Number(t.parse::<i64>().map_err(|_| anyhow!("'{s}' is not a whole number"))?.into())
            }
            _ => bail!("not a whole number"),
        },
        FieldType::Real => {
            if let Value::String(s) = v
                && s.trim().is_empty()
            {
                return Ok(Value::Null);
            }
            let f = num(v).ok_or_else(|| anyhow!("'{}' is not a number", as_text(v).unwrap_or_default()))?;
            Number::from_f64(f).map(Value::Number).ok_or_else(|| anyhow!("not a finite number"))?
        }
        FieldType::Text => Value::String(as_text(v).unwrap_or_default()),
        FieldType::Boolean => match v {
            Value::Bool(_) => v.clone(),
            Value::Number(n) => Value::Bool(n.as_f64().unwrap_or(0.0) != 0.0),
            Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "t" | "yes" | "y" | "1" => Value::Bool(true),
                "false" | "f" | "no" | "n" | "0" => Value::Bool(false),
                "" => Value::Null,
                _ => bail!("'{s}' is not true/false"),
            },
            _ => bail!("not true/false"),
        },
        FieldType::Date => {
            let s = as_text(v).unwrap_or_default();
            let d = s.get(..10).unwrap_or("");
            chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d")
                .map_err(|_| anyhow!("'{s}' is not a date (YYYY-MM-DD)"))?;
            Value::String(d.to_string())
        }
        FieldType::DateTime => {
            let s = as_text(v).unwrap_or_default();
            let t = chrono::DateTime::parse_from_rfc3339(&s)
                .map(|d| d.with_timezone(&chrono::Utc))
                .or_else(|_| {
                    chrono::NaiveDateTime::parse_from_str(&s, "%Y-%m-%dT%H:%M:%S").map(|n| n.and_utc())
                })
                .or_else(|_| {
                    chrono::NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S").map(|n| n.and_utc())
                })
                .map_err(|_| anyhow!("'{s}' is not a date-time (ISO 8601)"))?;
            Value::String(t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Vec<FieldDef> {
        vec![
            FieldDef { name: "name".into(), ty: FieldType::Text },
            FieldDef { name: "pop".into(), ty: FieldType::Integer },
            FieldDef { name: "area km".into(), ty: FieldType::Real },
        ]
    }

    fn ev(src: &str, props: Value) -> Value {
        let p = props.as_object().unwrap().clone();
        let g = GeomValues { area_m2: Some(2_000_000.0), ..Default::default() };
        eval(&parse_checked(src, &schema()).unwrap(), &Row { fid: 7, props: &p, geom: &g }).unwrap()
    }

    #[test]
    fn evaluates_with_sql_null_semantics() {
        let r = json!({"name": "Delft", "pop": 104000, "area km": 24.06});
        assert_eq!(ev("pop / \"area km\"", r.clone()), json!(104000.0 / 24.06));
        assert_eq!(ev("round(pop / 1000)", r.clone()), json!(104));
        assert_eq!(ev("upper(name) || '-' || fid", r.clone()), json!("DELFT-7"));
        assert_eq!(ev("name LIKE 'De%' AND pop BETWEEN 100000 AND 200000", r.clone()), json!(true));
        assert_eq!(ev("name ILIKE 'delft'", r.clone()), json!(true));
        assert_eq!(ev("name LIKE 'delft'", r.clone()), json!(false));
        assert_eq!(ev("name IS NULL", json!({})), json!(true));
        assert_eq!(ev("pop > 5 OR NULL", json!({"pop": 1})), Value::Null);
        assert_eq!(ev("pop > 5 OR NULL", json!({"pop": 9})), json!(true));
        assert_eq!(ev("pop / 0", r.clone()), Value::Null);
        assert_eq!(ev("$area / 1000000", r.clone()), json!(2));
        assert_eq!(ev("pop IN (1, 104000)", r.clone()), json!(true));
        assert_eq!(ev("coalesce(name, 'x')", json!({})), json!("x"));
    }

    #[test]
    fn rejects_unknown_fields_and_sql() {
        assert!(
            parse_checked("Name = 'x'", &schema()).unwrap_err().to_string().contains("did you mean \"name\"")
        );
        assert!(parse("pop = 1; DROP TABLE x").is_err());
        assert!(parse_checked("pop = 1 -- comment", &schema()).is_err());
        assert!(parse("load_extension('x')").is_err());
    }

    #[test]
    fn compiles_to_both_dialects() {
        let e = parse_checked(
            "name ILIKE 'd%' AND round(\"area km\", 1) >= 2.5 AND name != 'O''Neil'",
            &schema(),
        )
        .unwrap();
        let s = to_sql(&e, Dialect::Sqlite, &schema()).unwrap();
        assert!(
            s.contains("LOWER(CAST(\"name\" AS TEXT)) LIKE LOWER('d%')") && s.contains("'O''Neil'"),
            "{s}"
        );
        let p = to_sql(&e, Dialect::Postgres, &schema()).unwrap();
        assert!(p.contains("ILIKE") && p.contains("::numeric"), "{p}");
        assert!(to_sql(&parse("$area > 1").unwrap(), Dialect::Sqlite, &schema()).is_err());
    }

    #[test]
    fn coerces_typed_edits() {
        assert_eq!(coerce(&json!("42"), FieldType::Integer).unwrap(), json!(42));
        assert!(coerce(&json!("4.2"), FieldType::Integer).is_err());
        assert_eq!(coerce(&json!("yes"), FieldType::Boolean).unwrap(), json!(true));
        assert_eq!(coerce(&json!("2025-06-13T10:00:00Z"), FieldType::Date).unwrap(), json!("2025-06-13"));
        assert!(coerce(&json!("13/06/2025"), FieldType::Date).is_err());
    }
}
