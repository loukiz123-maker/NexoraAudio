//! Минимальный JSON без внешних зависимостей: парсинг и «красивая»
//! сериализация. Используется для файла проекта.
//!
//! Поддерживаемый синтаксис — обычный JSON (RFC 8259): объекты, массивы,
//! строки с escape-последовательностями (включая `\uXXXX` и суррогатные
//! пары), числа, true/false/null. Сериализация — с отступами в 2 пробела,
//! UTF-8 передаётся как есть (кириллица в файле проекта читаема).

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    /// Порядок ключей сохраняется — сериализация детерминирована.
    Obj(Vec<(String, Json)>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct JsonError {
    pub line: usize,
    pub col: usize,
    pub msg: String,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ошибка разбора JSON, строка {}, столбец {}: {}",
            self.line, self.col, self.msg
        )
    }
}

impl std::error::Error for JsonError {}

impl Json {
    pub fn obj_get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// Целое неотрицательное число (JSON-число без дробной части).
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Num(n) if n.fract() == 0.0 && *n >= 0.0 && *n <= u64::MAX as f64 => {
                Some(*n as u64)
            }
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Парсинг
// ---------------------------------------------------------------------------

pub fn parse(s: &str) -> Result<Json, JsonError> {
    let mut p = Parser {
        b: s.as_bytes(),
        i: 0,
    };
    p.skip_ws();
    let v = p.value()?;
    p.skip_ws();
    if p.i != p.b.len() {
        return Err(p.err("лишние символы после значения"));
    }
    Ok(v)
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn pos(&self) -> (usize, usize) {
        let mut line = 1;
        let mut col = 1;
        for &c in &self.b[..self.i.min(self.b.len())] {
            if c == b'\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
        }
        (line, col)
    }

    fn err(&self, msg: &str) -> JsonError {
        let (line, col) = self.pos();
        JsonError {
            line,
            col,
            msg: msg.to_string(),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let c = self.peek();
        if c.is_some() {
            self.i += 1;
        }
        c
    }

    fn skip_ws(&mut self) {
        while matches!(
            self.peek(),
            Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r')
        ) {
            self.i += 1;
        }
    }

    fn expect(&mut self, c: u8) -> Result<(), JsonError> {
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            Err(self.err(&format!("ожидался символ '{}'", c as char)))
        }
    }

    fn value(&mut self) -> Result<Json, JsonError> {
        match self.peek() {
            None => Err(self.err("неожиданный конец файла")),
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.keyword("true", Json::Bool(true)),
            Some(b'f') => self.keyword("false", Json::Bool(false)),
            Some(b'n') => self.keyword("null", Json::Null),
            Some(c) if c == b'-' || c.is_ascii_digit() => self.number(),
            Some(c) => Err(self.err(&format!("неожидаемый символ '{}'", c as char))),
        }
    }

    fn keyword(&mut self, kw: &str, v: Json) -> Result<Json, JsonError> {
        if self.b[self.i..].starts_with(kw.as_bytes()) {
            self.i += kw.len();
            Ok(v)
        } else {
            Err(self.err(&format!("ожидалось «{kw}»")))
        }
    }

    fn number(&mut self) -> Result<Json, JsonError> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        // целая часть
        let digits_start = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.i += 1;
        }
        if self.i == digits_start {
            return Err(self.err("ожидалась цифра"));
        }
        // дробная
        if self.peek() == Some(b'.') {
            self.i += 1;
            let fs = self.i;
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.i += 1;
            }
            if self.i == fs {
                return Err(self.err("ожидалась цифра после точки"));
            }
        }
        // экспонента
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.i += 1;
            }
            let es = self.i;
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.i += 1;
            }
            if self.i == es {
                return Err(self.err("ожидалась цифра в показателе степени"));
            }
        }
        let text = std::str::from_utf8(&self.b[start..self.i]).unwrap_or("");
        match text.parse::<f64>() {
            Ok(n) => Ok(Json::Num(n)),
            Err(_) => Err(self.err("некорректное число")),
        }
    }

    fn string(&mut self) -> Result<String, JsonError> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            match self.bump() {
                None => return Err(self.err("незакрытая строка")),
                Some(b'"') => return Ok(out),
                Some(b'\\') => match self.bump() {
                    None => return Err(self.err("незакрытая escape-последовательность")),
                    Some(b'"') => out.push('"'),
                    Some(b'\\') => out.push('\\'),
                    Some(b'/') => out.push('/'),
                    Some(b'b') => out.push('\u{0008}'),
                    Some(b'f') => out.push('\u{000C}'),
                    Some(b'n') => out.push('\n'),
                    Some(b'r') => out.push('\r'),
                    Some(b't') => out.push('\t'),
                    Some(b'u') => {
                        let hi = self.hex4()?;
                        if (0xD800..0xDC00).contains(&hi) {
                            // суррогатная пара
                            if self.peek() == Some(b'\\') {
                                self.i += 1;
                                if self.bump() != Some(b'u') {
                                    return Err(self.err("ожидалась вторая часть суррогатной пары"));
                                }
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return Err(self.err("некорректная суррогатная пара"));
                                }
                                let c = 0x1_0000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
                                match char::from_u32(c) {
                                    Some(c) => out.push(c),
                                    None => return Err(self.err("некорректный символ \\u")),
                                }
                            } else {
                                return Err(self.err("ожидалась вторая часть суррогатной пары"));
                            }
                        } else {
                            match char::from_u32(hi) {
                                Some(c) => out.push(c),
                                None => return Err(self.err("некорректный символ \\u")),
                            }
                        }
                    }
                    Some(other) => {
                        return Err(self.err(&format!(
                            "неизвестная escape-последовательность \\{}",
                            other as char
                        )))
                    }
                },
                Some(c) if c < 0x20 => {
                    return Err(self.err("управляющий символ внутри строки должен быть экранирован"))
                }
                Some(c) => {
                    // UTF-8: собираем последовательность байт
                    let len = utf8_len(c);
                    if len == 0 {
                        return Err(self.err("некорректный UTF-8"));
                    }
                    let start = self.i - 1;
                    for _ in 1..len {
                        if self.bump().is_none() {
                            return Err(self.err("обрыв UTF-8-последовательности"));
                        }
                    }
                    match std::str::from_utf8(&self.b[start..self.i]) {
                        Ok(s) => out.push_str(s),
                        Err(_) => return Err(self.err("некорректный UTF-8")),
                    }
                }
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        let mut v: u32 = 0;
        for _ in 0..4 {
            let c = self
                .bump()
                .ok_or_else(|| self.err("обрыв \\u-последовательности"))?;
            let d = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => return Err(self.err("ожидалась hex-цифра в \\u")),
            };
            v = v * 16 + d as u32;
        }
        Ok(v)
    }

    fn array(&mut self) -> Result<Json, JsonError> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            self.skip_ws();
            items.push(self.value()?);
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b']') => return Ok(Json::Arr(items)),
                _ => return Err(self.err("ожидалась ',' или ']' в массиве")),
            }
        }
    }

    fn object(&mut self) -> Result<Json, JsonError> {
        self.expect(b'{')?;
        let mut pairs = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(Json::Obj(pairs));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(self.err("ожидалось имя ключа в кавычках"));
            }
            let key = self.string()?;
            self.skip_ws();
            self.expect(b':')?;
            self.skip_ws();
            let val = self.value()?;
            if pairs.iter().any(|(k, _)| *k == key) {
                return Err(self.err(&format!("дублирующийся ключ «{key}»")));
            }
            pairs.push((key, val));
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b'}') => return Ok(Json::Obj(pairs)),
                _ => return Err(self.err("ожидалась ',' или '}' в объекте")),
            }
        }
    }
}

fn utf8_len(first: u8) -> usize {
    match first {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 0,
    }
}

// ---------------------------------------------------------------------------
// Сериализация
// ---------------------------------------------------------------------------

/// Сериализует значение в читаемый JSON (отступ 2 пробела, UTF-8 как есть).
pub fn to_pretty(v: &Json) -> String {
    let mut out = String::new();
    write_pretty(v, 0, &mut out);
    out.push('\n');
    out
}

fn write_pretty(v: &Json, indent: usize, out: &mut String) {
    match v {
        Json::Null => out.push_str("null"),
        Json::Bool(true) => out.push_str("true"),
        Json::Bool(false) => out.push_str("false"),
        Json::Num(n) => {
            if !n.is_finite() {
                out.push_str("null"); // JSON не имеет NaN/Inf
            } else if n.fract() == 0.0 && n.abs() <= 9.0e18 {
                out.push_str(&format!("{}", *n as i64));
            } else {
                out.push_str(&format!("{n}"));
            }
        }
        Json::Str(s) => write_json_str(s, out),
        Json::Arr(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                push_indent(indent + 1, out);
                write_pretty(item, indent + 1, out);
                if i + 1 != items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(indent, out);
            out.push(']');
        }
        Json::Obj(pairs) => {
            if pairs.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for (i, (k, val)) in pairs.iter().enumerate() {
                push_indent(indent + 1, out);
                write_json_str(k, out);
                out.push_str(": ");
                write_pretty(val, indent + 1, out);
                if i + 1 != pairs.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(indent, out);
            out.push('}');
        }
    }
}

fn push_indent(n: usize, out: &mut String) {
    for _ in 0..n {
        out.push_str("  ");
    }
}

fn write_json_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_scalars() {
        assert_eq!(parse("null").unwrap(), Json::Null);
        assert_eq!(parse("true").unwrap(), Json::Bool(true));
        assert_eq!(parse("false").unwrap(), Json::Bool(false));
        assert_eq!(parse("42").unwrap(), Json::Num(42.0));
        assert_eq!(parse("-1.5e2").unwrap(), Json::Num(-150.0));
        assert_eq!(parse("\"текст\"").unwrap(), Json::Str("текст".into()));
    }

    #[test]
    fn parse_nested_and_escapes() {
        let v = parse(r#"{"a": [1, {"b": "x\ty\nz"}], "c": "\u0416\u0443\u043a"}"#).unwrap();
        let a = v.obj_get("a").unwrap().as_arr().unwrap();
        assert_eq!(a[0].as_f64(), Some(1.0));
        let inner = a[1].obj_get("b").unwrap().as_str().unwrap();
        assert_eq!(inner, "x\ty\nz");
        assert_eq!(v.obj_get("c").unwrap().as_str().unwrap(), "Жук");
    }

    #[test]
    fn parse_surrogate_pair() {
        // U+1F600 😀 = \uD83D\uDE00
        let v = parse(r#""\uD83D\uDE00""#).unwrap();
        assert_eq!(v.as_str().unwrap(), "😀");
    }

    #[test]
    fn errors_have_positions() {
        let e = parse("{\n  \"a\": }").unwrap_err();
        assert_eq!(e.line, 2);
        assert!(e.to_string().contains("строка 2"));
        assert!(parse("[1,2").is_err());
        assert!(parse("{\"a\":1,}").is_err());
        assert!(parse("\"abc").is_err());
        assert!(parse("tru").is_err());
        assert!(parse("{} extra").is_err());
    }

    #[test]
    fn pretty_roundtrip() {
        let src = r#"{"name":"Проект","tracks":[{"id":1,"mute":false,"gain_db":-3.5}],"n":100000000000000000000}"#;
        let v = parse(src).unwrap();
        let text = to_pretty(&v);
        let v2 = parse(&text).unwrap();
        assert_eq!(v, v2);
        // кириллица остаётся читаемой (не экранируется)
        assert!(text.contains("Проект"));
        // отступы
        assert!(text.contains("\n  \"name\""));
    }

    #[test]
    fn control_chars_escaped_on_write() {
        let v = Json::Str("a\u{0001}b".into());
        let t = to_pretty(&v);
        assert!(t.contains("\\u0001"));
        assert_eq!(parse(t.trim()).unwrap(), v);
    }

    #[test]
    fn number_forms() {
        assert_eq!(to_pretty(&Json::Num(3.0)).trim(), "3");
        assert_eq!(to_pretty(&Json::Num(-0.5)).trim(), "-0.5");
        assert_eq!(to_pretty(&Json::Num(f64::NAN)).trim(), "null");
    }
}
