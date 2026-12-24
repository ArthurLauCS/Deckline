//! 够用的 JSON 解析：只读不写，外加把文字转成 JSON 字符串的 `quote`，和找出顶层一个字段的值在原文里在哪的 `span`
//! （原样换掉这一段，文件其余内容一字不动）。读的都是本机程序返回的规整数据；
//! 不引 serde_json，exe 小一圈，每份内容只解析一次，速度足够。

use std::collections::HashMap;

/// 一个 JSON 值
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(HashMap<String, Json>),
}

/// 取不到字段时返回的空值
static NULL: Json = Json::Null;

impl Json {
    /// 解析一段 JSON 文本；格式不对或末尾有多余内容时为空
    pub fn parse(s: &str) -> Option<Json> {
        let mut p = P { b: s.as_bytes(), i: 0 };
        let v = p.value()?;
        p.ws();
        (p.i == p.b.len()).then_some(v)
    }

    /// 取字段；不是对象或没有这个字段时返回 Null，可以连着写 j.get("a").get("b")
    pub fn get(&self, k: &str) -> &Json {
        match self {
            Json::Obj(m) => m.get(k).unwrap_or(&NULL),
            _ => &NULL,
        }
    }

    /// 字符串的值；不是字符串时为空
    pub fn str(&self) -> Option<&str> {
        if let Json::Str(s) = self { Some(s) } else { None }
    }

    /// 数字的值；不是数字时为空
    pub fn num(&self) -> Option<f64> {
        if let Json::Num(n) = self { Some(*n) } else { None }
    }

    /// 数字取成非负整数；不是数字时为 0
    pub fn u64(&self) -> u64 {
        self.num().map_or(0, |n| n as u64)
    }

    /// 不是布尔值（含字段缺失）时按假处理：Orca 返回里缺字段就是没有这个标记
    pub fn bool(&self) -> bool {
        matches!(self, Json::Bool(true))
    }

    /// 数组的元素；不是数组时为空切片
    pub fn arr(&self) -> &[Json] {
        if let Json::Arr(a) = self { a } else { &[] }
    }
}

/// 写回 JSON 文字，用于把收到的参数原样交回。
impl std::fmt::Display for Json {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        match self {
            Json::Null=>f.write_str("null"),
            Json::Bool(b)=>write!(f,"{b}"),
            Json::Num(n)=>write!(f,"{n}"),
            Json::Str(s)=>f.write_str(&quote(s)),
            Json::Arr(v)=>{
                f.write_str("[")?;
                for (i,v) in v.iter().enumerate() { write!(f,"{}{v}",if i>0 { "," } else { "" })?; }
                f.write_str("]")
            }
            Json::Obj(m)=>{
                f.write_str("{")?;
                for (i,(k,v)) in m.iter().enumerate() { write!(f,"{}{}:{v}",if i>0 { "," } else { "" },quote(k))?; }
                f.write_str("}")
            }
        }
    }
}

/// 把文字写成 JSON 字符串（带两侧引号）：转义引号、反斜杠和控制字符，非 ASCII 字符原样保留为 UTF-8
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 16 + 2);
    out.push('"');
    // 不需要转义的整段一次抄过去。要转义的都是单字节字符，切在它们前后不会断开汉字
    let mut from = 0;
    for (i, b) in s.bytes().enumerate() {
        if b >= 0x20 && b != b'"' && b != b'\\' { continue }
        out.push_str(&s[from..i]);
        from = i + 1;
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            8 => out.push_str("\\b"),
            12 => out.push_str("\\f"),
            b => out.push_str(&format!("\\u{b:04x}")),
        }
    }
    out.push_str(&s[from..]);
    out.push('"');
    out
}

/// 顶层对象里字段 `key` 的值在原文 `s` 里的字节范围；不是对象、没有这个字段或格式不对时为空
pub fn span(s: &str, key: &str) -> Option<std::ops::Range<usize>> {
    let mut p = P { b: s.as_bytes(), i: 0 };
    p.ws();
    p.eat("{")?;
    loop {
        p.ws();
        let k = p.string()?;
        p.ws();
        p.eat(":")?;
        p.ws();
        let start = p.i;
        p.value()?;
        if k == key {
            return Some(start..p.i);
        }
        p.ws();
        p.eat(",")?;
    }
}

/// 解析器：要解析的字节和当前读到的位置
struct P<'a> {
    b: &'a [u8],
    i: usize,
}

impl P<'_> {
    /// 跳过空白
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    /// 接下来正好是 `lit` 就跳过它；不是时为空
    fn eat(&mut self, lit: &str) -> Option<()> {
        self.b[self.i..].starts_with(lit.as_bytes()).then(|| self.i += lit.len())
    }

    /// 读一个值：对象、数组、字符串、布尔、null 或数字
    fn value(&mut self) -> Option<Json> {
        self.ws();
        match *self.b.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut m = HashMap::new();
                self.ws();
                if self.eat("}").is_some() {
                    return Some(Json::Obj(m));
                }
                loop {
                    self.ws();
                    let k = self.string()?;
                    self.ws();
                    self.eat(":")?;
                    let v = self.value()?;
                    m.insert(k, v);
                    self.ws();
                    if self.eat(",").is_none() {
                        self.eat("}")?;
                        return Some(Json::Obj(m));
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut a = Vec::new();
                self.ws();
                if self.eat("]").is_some() {
                    return Some(Json::Arr(a));
                }
                loop {
                    a.push(self.value()?);
                    self.ws();
                    if self.eat(",").is_none() {
                        self.eat("]")?;
                        return Some(Json::Arr(a));
                    }
                }
            }
            b'"' => self.string().map(Json::Str),
            b't' => self.eat("true").map(|_| Json::Bool(true)),
            b'f' => self.eat("false").map(|_| Json::Bool(false)),
            b'n' => self.eat("null").map(|_| Json::Null),
            _ => {
                let st = self.i;
                while self.i < self.b.len() && matches!(self.b[self.i], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
                    self.i += 1;
                }
                std::str::from_utf8(&self.b[st..self.i]).ok()?.parse().ok().map(Json::Num)
            }
        }
    }

    /// 读一个带引号的字符串，处理转义
    fn string(&mut self) -> Option<String> {
        self.eat("\"")?;
        let mut out = Vec::new();
        loop {
            // 到下一个引号或转义为止整段抄过去，几兆的正文也只扫一遍
            let run = self.b.get(self.i..)?.iter().position(|c| matches!(c, b'"' | b'\\'))?;
            out.extend_from_slice(&self.b[self.i..self.i + run]);
            self.i += run + 1;
            match self.b[self.i - 1] {
                b'"' => return String::from_utf8(out).ok(),
                _ => {
                    let e = *self.b.get(self.i)?;
                    self.i += 1;
                    let ch = match e {
                        b'n' => '\n',
                        b't' => '\t',
                        b'r' => '\r',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'u' => {
                            let mut cp = self.hex4()?;
                            // 代理对
                            if (0xD800..0xDC00).contains(&cp) && self.eat("\\u").is_some() {
                                let lo = self.hex4()?;
                                cp = 0x10000 + ((cp - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3FF);
                            }
                            char::from_u32(cp).unwrap_or('\u{FFFD}')
                        }
                        c => c as char,
                    };
                    let mut buf = [0; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
            }
        }
    }

    /// 读转义里的 4 位十六进制数
    fn hex4(&mut self) -> Option<u32> {
        let s = std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?;
        self.i += 4;
        u32::from_str_radix(s, 16).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        let j = Json::parse(r#" {"a":[1,-2.5e1,true,null],"s":"x\"\\\u00e9\ud83d\ude00\n","o":{}} "#).unwrap();
        assert_eq!(j.get("a").arr()[1].num(), Some(-25.0));
        assert_eq!(j.get("a").arr()[2], Json::Bool(true));
        assert_eq!(j.get("s").str(), Some("x\"\\é😀\n"));
        assert_eq!(j.get("o").get("missing"), &Json::Null);
        assert_eq!(Json::parse(r#"{"中文":"值"}"#).unwrap().get("中文").str(), Some("值"));
        assert!(Json::parse("{\"a\":1").is_none());
        assert!(Json::parse("[1,2] x").is_none());
    }

    #[test]
    fn span_finds_a_top_level_value_in_the_original_text() {
        let s = r#"{ "a": [1, {"b": 2}], "oauthAccount" : {"e": "x"} }"#;
        assert_eq!(&s[span(s, "oauthAccount").unwrap()], r#"{"e": "x"}"#);
        assert_eq!(&s[span(s, "a").unwrap()], r#"[1, {"b": 2}]"#);
        assert!(span(s, "b").is_none());
        assert!(span("[1]", "a").is_none());
    }

    #[test]
    fn bool_value() {
        let j = Json::parse(r#"{"t":true,"f":false,"n":null,"s":"true","o":{"x":true}}"#).unwrap();
        assert!(j.get("t").bool());
        assert!(!j.get("f").bool());
        assert!(!j.get("n").bool());
        assert!(!j.get("s").bool());
        assert!(!j.get("missing").bool());
        assert!(j.get("o").get("x").bool());
    }

    #[test]
    fn quote_escapes() {
        assert_eq!(quote("abc"), r#""abc""#);
        assert_eq!(quote(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(quote("a\nb\tc\rd"), r#""a\nb\tc\rd""#);
        assert_eq!(quote("\u{8}\u{c}"), r#""\b\f""#);
        assert_eq!(quote("\u{1}\u{1f}"), r#""\u0001\u001f""#);
        assert_eq!(quote("中文é😀"), "\"中文é😀\"");
        assert_eq!(quote(""), r#""""#);
    }

    #[test]
    fn quote_roundtrip() {
        let s = "id:\"x\"\\n\u{2}中😀";
        assert_eq!(Json::parse(&quote(s)).unwrap().str(), Some(s));
    }
}
