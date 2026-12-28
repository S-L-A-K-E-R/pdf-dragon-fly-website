//! Reads a content stream while remembering where every operation sits in the bytes, so an edit can
//! replace one operation and leave everything around it byte for byte as it was.

use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum Operand {
    Num(f64),
    Str(Vec<u8>),
    Name(Vec<u8>),
    Arr(Vec<Operand>),
    Dict(Vec<(Vec<u8>, Operand)>),
    Other,
}

impl Operand {
    pub fn num(&self) -> f64 {
        if let Operand::Num(n) = self { *n } else { 0.0 }
    }

    pub fn name(&self) -> Option<&[u8]> {
        if let Operand::Name(n) = self { Some(n) } else { None }
    }
}

#[derive(Clone, Debug)]
pub struct Op {
    pub name: Vec<u8>,
    pub args: Vec<Operand>,
    /// From the first operand to the end of the operator.
    pub range: Range<usize>,
}

impl Op {
    pub fn arg(&self, i: usize) -> f64 {
        self.args.get(i).map_or(0.0, Operand::num)
    }
}

fn is_ws(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delim(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

struct Lexer<'a> {
    d: &'a [u8],
    p: usize,
}

enum Tok {
    Val(Operand),
    Op(Vec<u8>),
    /// A stray closing bracket.
    Junk,
}

const MAX_DEPTH: usize = 64;

impl Lexer<'_> {
    fn skip_ws(&mut self) {
        while let Some(&b) = self.d.get(self.p) {
            if is_ws(b) {
                self.p += 1;
            } else if b == b'%' {
                while self.d.get(self.p).is_some_and(|b| !matches!(b, 10 | 13)) {
                    self.p += 1;
                }
            } else {
                break;
            }
        }
    }

    fn regular(&mut self) -> &[u8] {
        let s = self.p;
        while self.d.get(self.p).is_some_and(|b| !is_ws(*b) && !is_delim(*b)) {
            self.p += 1;
        }
        &self.d[s..self.p]
    }

    fn name(&mut self) -> Vec<u8> {
        self.p += 1;
        let raw = self.regular();
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if raw[i] == b'#'
                && i + 2 < raw.len()
                && let (Some(h), Some(l)) = (hex(raw[i + 1]), hex(raw[i + 2]))
            {
                out.push((h * 16 + l) as u8);
                i += 3;
            } else {
                out.push(raw[i]);
                i += 1;
            }
        }
        out
    }

    fn string(&mut self) -> Vec<u8> {
        self.p += 1;
        let mut out = vec![];
        let mut depth = 1;
        while let Some(&b) = self.d.get(self.p) {
            self.p += 1;
            match b {
                b'(' => {
                    depth += 1;
                    out.push(b);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    out.push(b);
                }
                b'\\' => {
                    let Some(&e) = self.d.get(self.p) else { break };
                    self.p += 1;
                    match e {
                        b'n' => out.push(10),
                        b'r' => out.push(13),
                        b't' => out.push(9),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'0'..=b'7' => {
                            let mut v = (e - b'0') as u32;
                            for _ in 0..2 {
                                match self.d.get(self.p) {
                                    Some(&o @ b'0'..=b'7') => {
                                        v = v * 8 + (o - b'0') as u32;
                                        self.p += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(v as u8);
                        }
                        13 => {
                            if self.d.get(self.p) == Some(&10) {
                                self.p += 1;
                            }
                        }
                        10 => {}
                        o => out.push(o),
                    }
                }
                13 => {
                    if self.d.get(self.p) == Some(&10) {
                        self.p += 1;
                    }
                    out.push(10);
                }
                _ => out.push(b),
            }
        }
        out
    }

    fn hex_string(&mut self) -> Vec<u8> {
        self.p += 1;
        let mut out = vec![];
        let mut hi = None;
        while let Some(&b) = self.d.get(self.p) {
            self.p += 1;
            if b == b'>' {
                break;
            }
            let Some(v) = (b as char).to_digit(16) else { continue };
            match hi.take() {
                None => hi = Some(v),
                Some(h) => out.push((h * 16 + v) as u8),
            }
        }
        if let Some(h) = hi {
            out.push((h * 16) as u8);
        }
        out
    }

    fn next(&mut self, depth: usize) -> Option<Tok> {
        self.skip_ws();
        let b = *self.d.get(self.p)?;
        Some(match b {
            b'/' => Tok::Val(Operand::Name(self.name())),
            b'(' => Tok::Val(Operand::Str(self.string())),
            b'<' if self.d.get(self.p + 1) == Some(&b'<') => {
                self.p += 2;
                let mut items = vec![];
                loop {
                    self.skip_ws();
                    if self.d[self.p..].starts_with(b">>") {
                        self.p += 2;
                        break;
                    }
                    if depth > MAX_DEPTH {
                        return None;
                    }
                    match self.next(depth + 1) {
                        Some(Tok::Val(v)) => items.push(v),
                        Some(_) => items.push(Operand::Other),
                        None => break,
                    }
                }
                let mut dict = vec![];
                let mut it = items.into_iter();
                while let (Some(k), Some(v)) = (it.next(), it.next()) {
                    if let Operand::Name(k) = k {
                        dict.push((k, v));
                    }
                }
                Tok::Val(Operand::Dict(dict))
            }
            b'<' => Tok::Val(Operand::Str(self.hex_string())),
            b'[' => {
                self.p += 1;
                let mut items = vec![];
                loop {
                    self.skip_ws();
                    match self.d.get(self.p) {
                        None => break,
                        Some(b']') => {
                            self.p += 1;
                            break;
                        }
                        _ => {}
                    }
                    if depth > MAX_DEPTH {
                        return None;
                    }
                    match self.next(depth + 1) {
                        Some(Tok::Val(v)) => items.push(v),
                        Some(_) => items.push(Operand::Other),
                        None => break,
                    }
                }
                Tok::Val(Operand::Arr(items))
            }
            b')' | b'>' | b']' | b'{' | b'}' => {
                self.p += 1;
                Tok::Junk
            }
            _ => {
                let r = self.regular().to_vec();
                match r.as_slice() {
                    b"true" | b"false" | b"null" => Tok::Val(Operand::Other),
                    _ => match parse_num(&r) {
                        Some(n) => Tok::Val(Operand::Num(n)),
                        None => Tok::Op(r),
                    },
                }
            }
        })
    }

    /// Moves past the data of an inline image, to just after `EI`.
    fn skip_inline_image(&mut self) {
        self.p += 1;
        let mut i = self.p;
        while i + 2 <= self.d.len() {
            let before = i == self.p || is_ws(self.d[i - 1]);
            let after = self.d.get(i + 2).is_none_or(|b| is_ws(*b));
            if &self.d[i..i + 2] == b"EI" && before && after {
                let tail = &self.d[(i + 2)..(i + 14).min(self.d.len())];
                if tail.iter().all(|b| is_ws(*b) && *b != 0 || (32..127).contains(b)) {
                    self.p = i + 2;
                    return;
                }
            }
            i += 1;
        }
        self.p = self.d.len();
    }
}

fn parse_num(r: &[u8]) -> Option<f64> {
    let first = *r.first()?;
    if !(first.is_ascii_digit() || matches!(first, b'+' | b'-' | b'.')) {
        return None;
    }
    let s = std::str::from_utf8(r).ok()?;
    if let Ok(v) = s.parse::<f64>() {
        return Some(v);
    }
    // Seen in the wild: "--12", "12-3", "1.2.3".
    let neg = s.starts_with('-');
    let body = s.trim_start_matches(['-', '+']);
    let mut dot = false;
    let end = body
        .find(|c: char| !(c.is_ascii_digit() || c == '.' && !std::mem::replace(&mut dot, true)))
        .unwrap_or(body.len());
    let v: f64 = body[..end].parse().ok()?;
    Some(if neg { -v } else { v })
}

pub fn parse(data: &[u8]) -> Vec<Op> {
    let mut lx = Lexer { d: data, p: 0 };
    let mut ops = vec![];
    let mut args = vec![];
    let mut start = None;
    loop {
        lx.skip_ws();
        let at = lx.p;
        match lx.next(0) {
            None => break,
            Some(Tok::Junk) => {}
            Some(Tok::Val(v)) => {
                start.get_or_insert(at);
                args.push(v);
            }
            Some(Tok::Op(name)) => {
                if name == b"ID" {
                    lx.skip_inline_image();
                }
                ops.push(Op {
                    name,
                    args: std::mem::take(&mut args),
                    range: start.take().unwrap_or(at)..lx.p,
                });
            }
        }
    }
    ops
}

/// Writes a PDF string, choosing the shorter readable form.
pub fn write_str(out: &mut Vec<u8>, s: &[u8]) {
    if s.iter().all(|b| (32..127).contains(b)) {
        out.push(b'(');
        for &b in s {
            if matches!(b, b'(' | b')' | b'\\') {
                out.push(b'\\');
            }
            out.push(b);
        }
        out.push(b')');
    } else {
        out.push(b'<');
        for b in s {
            out.extend_from_slice(format!("{b:02X}").as_bytes());
        }
        out.push(b'>');
    }
}

pub fn write_name(out: &mut Vec<u8>, n: &[u8]) {
    out.push(b'/');
    for &b in n {
        if (33..127).contains(&b) && !is_delim(b) && b != b'#' {
            out.push(b);
        } else {
            out.extend_from_slice(format!("#{b:02X}").as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_cover_the_whole_operation() {
        let src = b"BT /F1 12 Tf [(a\\)b) -20 <4142>] TJ % note\n(x)' ET";
        let ops = parse(src);
        let text: Vec<_> =
            ops.iter().map(|o| String::from_utf8_lossy(&src[o.range.clone()]).into_owned()).collect();
        assert_eq!(text, ["BT", "/F1 12 Tf", "[(a\\)b) -20 <4142>] TJ", "(x)'", "ET"]);
        assert_eq!(
            ops[2].args[0],
            Operand::Arr(vec![
                Operand::Str(b"a)b".to_vec()),
                Operand::Num(-20.0),
                Operand::Str(b"AB".to_vec())
            ])
        );
    }

    #[test]
    fn inline_images_are_skipped() {
        let src = b"q BI /W 1 /H 1 ID \x00 EI\xff(Tj\x01 EI Q (a) Tj";
        let names: Vec<_> = parse(src).into_iter().map(|o| o.name).collect();
        assert_eq!(names, [b"q".to_vec(), b"BI".to_vec(), b"ID".to_vec(), b"Q".to_vec(), b"Tj".to_vec()]);
    }

    #[test]
    fn odd_numbers() {
        assert_eq!(parse_num(b"--12"), Some(-12.0));
        assert_eq!(parse_num(b"1.2.3"), Some(1.2));
        assert_eq!(parse_num(b"T*"), None);
    }
}
