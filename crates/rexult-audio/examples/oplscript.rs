// 開發用的小工具，不是產品程式碼：失敗時直接中止即可。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rexult_audio::opl::Opl;
use std::io::{Read, Write};
fn main() {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s).unwrap();
    let mut o = Opl::new();
    let mut out = Vec::new();
    let mut it = s.split_whitespace();
    while let Some(c) = it.next() {
        if c == "w" {
            let r = u16::from_str_radix(it.next().unwrap(), 16).unwrap();
            let v = u8::from_str_radix(it.next().unwrap(), 16).unwrap();
            o.write(r as usize, v);
        } else {
            let n: usize = it.next().unwrap().parse().unwrap();
            for _ in 0..n {
                out.extend_from_slice(&o.sample().to_le_bytes());
            }
        }
    }
    std::io::stdout().write_all(&out).unwrap();
}
