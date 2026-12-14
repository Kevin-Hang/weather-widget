// 极简 JSON 解析器：只覆盖天气/地理接口返回的结构。
#[derive(Debug, Clone)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(kv) => kv.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn f64(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }
    pub fn str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }
    pub fn arr(&self) -> Option<&Vec<Json>> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }
    pub fn number_at(&self, key: &str, index: usize) -> Option<f64> {
        self.get(key)?.arr()?.get(index)?.f64()
    }
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> P<'a> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn peek(&self) -> u8 {
        if self.i < self.b.len() {
            self.b[self.i]
        } else {
            0
        }
    }
    fn value(&mut self, remaining: usize) -> Option<Json> {
        self.ws();
        match self.peek() {
            b'{' => self.object(remaining.checked_sub(1)?),
            b'[' => self.array(remaining.checked_sub(1)?),
            b'"' => self.string().map(Json::Str),
            b't' => self.lit(b"true", Json::Bool(true)),
            b'f' => self.lit(b"false", Json::Bool(false)),
            b'n' => self.lit(b"null", Json::Null),
            _ => self.number(),
        }
    }
    fn lit(&mut self, s: &[u8], v: Json) -> Option<Json> {
        if self.b[self.i..].starts_with(s) {
            self.i += s.len();
            Some(v)
        } else {
            None
        }
    }
    fn number(&mut self) -> Option<Json> {
        let start = self.i;
        if self.peek() == b'-' {
            self.i += 1;
        }
        if self.peek() == b'0' {
            self.i += 1;
        } else {
            self.digits()?;
        }
        if self.peek() == b'.' {
            self.i += 1;
            self.digits()?;
        }
        if matches!(self.peek(), b'e' | b'E') {
            self.i += 1;
            if matches!(self.peek(), b'+' | b'-') {
                self.i += 1;
            }
            self.digits()?;
        }
        let n = std::str::from_utf8(&self.b[start..self.i]).ok()?.parse::<f64>().ok()?;
        n.is_finite().then_some(Json::Num(n))
    }
    fn digits(&mut self) -> Option<()> {
        let start = self.i;
        while self.peek().is_ascii_digit() {
            self.i += 1;
        }
        (self.i > start).then_some(())
    }
    fn string(&mut self) -> Option<String> {
        if self.peek() != b'"' {
            return None;
        }
        self.i += 1;
        let mut out = String::new();
        loop {
            if self.i >= self.b.len() {
                return None;
            }
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return Some(out),
                b'\\' => {
                    if self.i >= self.b.len() {
                        return None;
                    }
                    let e = self.b[self.i];
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            if self.i + 4 > self.b.len() {
                                return None;
                            }
                            let hex = std::str::from_utf8(&self.b[self.i..self.i + 4]).ok()?;
                            let mut cp = u32::from_str_radix(hex, 16).ok()?;
                            self.i += 4;
                            if (0xD800..0xDC00).contains(&cp) && self.i + 6 <= self.b.len() && self.b[self.i] == b'\\' && self.b[self.i + 1] == b'u' {
                                let hex2 = std::str::from_utf8(&self.b[self.i + 2..self.i + 6]).ok()?;
                                if let Ok(low) = u32::from_str_radix(hex2, 16) {
                                    if (0xDC00..0xE000).contains(&low) {
                                        cp = 0x10000 + ((cp - 0xD800) << 10) + (low - 0xDC00);
                                        self.i += 6;
                                    }
                                }
                            }
                            out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                        }
                        _ => return None,
                    }
                }
                _ => {
                    // 原始 UTF-8 字节直出
                    let start = self.i - 1;
                    let mut end = self.i;
                    while end < self.b.len() && self.b[end] != b'"' && self.b[end] != b'\\' {
                        end += 1;
                    }
                    if self.b[start..end].iter().any(|&b| b < 0x20) {
                        return None;
                    }
                    out.push_str(std::str::from_utf8(&self.b[start..end]).ok()?);
                    self.i = end;
                }
            }
        }
    }
    fn array(&mut self, remaining: usize) -> Option<Json> {
        self.i += 1; // [
        let mut v = Vec::new();
        loop {
            self.ws();
            if v.is_empty() && self.peek() == b']' {
                self.i += 1;
                return Some(Json::Arr(v));
            }
            v.push(self.value(remaining)?);
            self.ws();
            match self.peek() {
                b',' => self.i += 1,
                b']' => {
                    self.i += 1;
                    return Some(Json::Arr(v));
                }
                _ => return None,
            }
        }
    }
    fn object(&mut self, remaining: usize) -> Option<Json> {
        self.i += 1; // {
        let mut kv = Vec::new();
        loop {
            self.ws();
            if kv.is_empty() && self.peek() == b'}' {
                self.i += 1;
                return Some(Json::Obj(kv));
            }
            let k = self.string()?;
            self.ws();
            if self.peek() != b':' {
                return None;
            }
            self.i += 1;
            let v = self.value(remaining)?;
            kv.push((k, v));
            self.ws();
            match self.peek() {
                b',' => self.i += 1,
                b'}' => {
                    self.i += 1;
                    return Some(Json::Obj(kv));
                }
                _ => return None,
            }
        }
    }
}

pub fn parse(text: &str) -> Option<Json> {
    let b = text.as_bytes();
    let mut p = P { b, i: 0 };
    let value = p.value(64)?;
    p.ws();
    (p.i == b.len()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_mixed_nesting() {
        for depth in [32, 33, 10000] {
            let input = format!("{}0{}", r#"[{"a":"#.repeat(depth), "}]".repeat(depth));
            assert_eq!(parse(&input).is_some(), depth <= 32);
        }
    }

    #[test]
    fn rejects_malformed_or_partial_input() {
        for bad in ["[] true", "[1,]", "{\"x\":1,}", "01", "+1", "1.", "1e999", "\"a\nb\""] {
            assert!(parse(bad).is_none(), "{bad:?}");
        }
        assert_eq!(parse(" -1.42e+2 \n").unwrap().f64(), Some(-142.0));
    }
}
