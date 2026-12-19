# rexult 開發規範

- **格式檢查**：修改 Rust 程式碼後，執行 `cargo fmt --all -- --check` 確認格式符合 `rustfmt.toml`（`max_width = 200`、`use_small_heuristics = "Max"`）。
- **禁止 panic 呼叫**：production 程式碼不可使用 `unwrap()`、`expect()`、`panic!()`、`unreachable!()`、`todo!()`、`unimplemented!()`（已於 `Cargo.toml` 的 `[workspace.lints.clippy]` 設為 `deny`）。改用 `?`、`Option`/`Result` 組合子、`.get()` / `.first()` 或明確的錯誤回傳；`clippy.toml` 僅允許在測試中使用。
- **驗證流程**：修改程式碼後執行 `cargo check --workspace --all-targets`、`cargo clippy --workspace --all-targets`（維持 **0 警告**）與相關測試；涉及 Exult 移植的幾何／座標公式（例如 `barge.rs`、`render.rs`）時，務必先確認取整與座標原點慣例，並跑對應的 `real_data` 整合測試。
- **存檔格式**：`crates/rexult-data/src/save.rs` 新存檔使用 `RXSV2`（TLV 區段格式），新增欄位時請新增獨立 `TAG_*` 區段並保留 `RXSV1` 向下相容讀取。
- **即時音訊回呼**：`crates/rexult-game/src/audio.rs` 的 cpal 回呼不可使用阻塞 `Mutex::lock()` 或無緩衝檔案 I/O；使用 `try_lock()`，搶鎖失敗時從上一段尾端線性淡出到 `0` 以避免爆音。
- **未追蹤翻譯檔**：除非使用者明確要求，否則不要修改或 commit `translations/` 底下的檔案。
