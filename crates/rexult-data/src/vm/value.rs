//! usecode 值型別與純值運算（對照 Exult `Usecode_value`）。

/// usecode 值。`Undef` 是「未初始化」，多數情況下視為整數 0。
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Undef,
    Int(i64),
    Str(String),
    Array(Vec<Value>),
    /// 物件參考；目前只有 NPC（值為 NPC 編號，主角 = 0）。
    Ptr(i32),
}

impl Value {
    pub(super) fn is_false(&self) -> bool {
        match self {
            Value::Undef => true,
            Value::Int(v) => *v == 0,
            Value::Array(a) => a.is_empty(),
            Value::Str(_) => false,
            Value::Ptr(_) => false,
        }
    }

    pub(super) fn is_true(&self) -> bool {
        !self.is_false()
    }

    /// Exult `get_int_value`：只有整數有值，其餘為 0。
    pub fn int(&self) -> i64 {
        match self {
            Value::Int(v) => *v,
            _ => 0,
        }
    }

    /// Exult `need_int_value`：字串轉成整數（atoi）。
    pub(super) fn need_int(&self) -> i64 {
        match self {
            Value::Str(s) => atoi(s),
            Value::Array(a) if !a.is_empty() => a[0].need_int(),
            Value::Ptr(n) => *n as i64,
            v => v.int(),
        }
    }

    /// Exult `get_str_value`：字串、未定義與空陣列（後兩者為空字串）。
    pub(super) fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            Value::Undef => Some(""),
            Value::Array(a) if a.is_empty() => Some(""),
            _ => None,
        }
    }

    pub(super) fn elem0(&self) -> Value {
        match self {
            Value::Array(a) => a.first().cloned().unwrap_or(Value::Int(0)),
            v => v.clone(),
        }
    }

    pub(super) fn elem(&self, i: usize) -> Value {
        match self {
            Value::Array(a) => a.get(i).cloned().unwrap_or(Value::Int(0)),
            _ => Value::Int(0),
        }
    }

    pub(super) fn array_len(&self) -> usize {
        match self {
            Value::Array(a) => a.len(),
            _ => 0,
        }
    }

    pub(super) fn find(&self, v: &Value) -> Option<usize> {
        match self {
            Value::Array(a) => a.iter().position(|x| values_eq(x, v)),
            _ => None,
        }
    }
}

pub(super) fn atoi(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let n: i64 = t.chars().take_while(|c| c.is_ascii_digit()).fold(0i64, |a, c| a.wrapping_mul(10).wrapping_add(c as i64 - '0' as i64));
    if neg {
        -n
    } else {
        n
    }
}

/// `click_on_item` 的回傳值（Exult）：`[物件或 0, x, y, z]`，腳本會直接拿後三項當座標。
pub(super) fn click_result(item: Value, (x, y, z): (i64, i64, i64)) -> Value {
    Value::Array(vec![item, Value::Int(x), Value::Int(y), Value::Int(z)])
}

/// Exult `Usecode_value::operator==`。
pub(super) fn values_eq(a: &Value, b: &Value) -> bool {
    use Value::*;
    match (a, b) {
        (Undef | Int(_), Undef | Int(_)) => a.int() == b.int(),
        (Undef | Int(_), Ptr(_)) | (Ptr(_), Undef | Int(_)) => false,
        (Undef | Int(_), Array(x)) => values_eq(a, &x.first().cloned().unwrap_or(Int(0))),
        (Array(x), Undef | Int(_)) => values_eq(&x.first().cloned().unwrap_or(Int(0)), b),
        (Ptr(x), Ptr(y)) => x == y,
        (Ptr(_), Array(y)) => !y.is_empty() && values_eq(a, &y[0]),
        (Array(x), Ptr(_)) => !x.is_empty() && values_eq(&x[0], b),
        (Array(x), Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| values_eq(p, q)),
        (Str(x), Str(y)) => x == y,
        _ => false,
    }
}

pub(super) fn op_add(a: Value, b: Value) -> Value {
    use Value::*;
    match (a, b) {
        (Undef, b) => b,
        (a, Undef) => a,
        (Int(x), Int(y)) => Int(x.wrapping_add(y)),
        (Int(x), Str(y)) => Str(format!("{x}{y}")),
        (Int(x), _) => Int(x),
        (Str(mut x), Int(y)) => {
            x.push_str(&y.to_string());
            Str(x)
        }
        (Str(mut x), Str(y)) => {
            x.push_str(&y);
            Str(x)
        }
        (Str(x), _) => Str(x),
        _ => Int(0),
    }
}

/// `-`、`*`、`/`、`%` 共用（Exult `operate`）。
pub(super) fn op_arith(a: Value, b: Value, f: impl Fn(i64, i64) -> i64) -> Value {
    use Value::*;
    if matches!(a, Undef) {
        return Int(f(0, b.need_int()));
    }
    if matches!(b, Undef) {
        return Int(0);
    }
    match (a, b) {
        (Int(x), Int(y)) => Int(f(x, y)),
        (Int(x), Str(y)) => Int(f(x, atoi(&y))),
        (Int(x), _) => Int(x),
        (Str(mut x), Str(y)) => {
            x.push(' ');
            x.push_str(&y);
            Str(x)
        }
        (Str(x), _) => Str(x),
        _ => Int(0),
    }
}

pub(super) fn safe_div(x: i64, y: i64) -> i64 {
    if y == 0 {
        if x < 0 {
            i64::MIN
        } else {
            i64::MAX
        }
    } else {
        x.wrapping_div(y)
    }
}

pub(super) fn safe_mod(x: i64, y: i64) -> i64 {
    if y == 0 {
        if x < 0 {
            i64::MIN
        } else {
            i64::MAX
        }
    } else {
        x.wrapping_rem(y)
    }
}

/// 位元組 → 字串：合法 UTF-8（補丁後的譯文）照用，否則視為 Latin-1（原版資料）。
pub(super) fn decode_text(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| c as char).collect(),
    }
}
