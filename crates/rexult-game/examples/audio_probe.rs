// 開發用的小工具，不是產品程式碼：失敗時直接中止即可。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use cpal::traits::{DeviceTrait, HostTrait};
fn main() {
    let host = cpal::default_host();
    match host.default_output_device() {
        None => println!("沒有預設輸出裝置"),
        Some(d) => {
            println!("輸出裝置：{}", d.name().unwrap_or_default());
            println!("預設設定：{:?}", d.default_output_config().map(|c| (c.channels(), c.sample_rate().0, c.sample_format())));
        }
    }
}
