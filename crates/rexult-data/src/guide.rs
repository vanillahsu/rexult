//! 外部攻略／任務提示（`<bg|si>.guide.json`）。
//!
//! 為了不把受版權保護的攻略全文寫死進程式，文字由使用者放在譯文資料夾（與 `autonotes.txt` 相同）。
//! 每個步驟依 usecode 全域旗標自動判斷狀態（未解鎖／進行中／已完成），並提供分級防暴雷提示。

use crate::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    /// 前置旗標尚未達成。
    Locked,
    /// 前置旗標已達成、完成旗標尚未設起。
    Active,
    /// 完成旗標已設起。
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuideStep {
    pub title: String,
    #[serde(default)]
    pub requires_flags: Vec<u16>,
    #[serde(default)]
    pub done_flag: Option<u16>,
    #[serde(default)]
    pub hints: Vec<String>,
    #[serde(default)]
    pub location: Option<(u16, u16)>,
}

impl GuideStep {
    /// 依目前的全域旗標判斷這個步驟的狀態。
    pub fn status(&self, flag: impl Fn(u16) -> bool) -> StepStatus {
        if self.done_flag.is_some_and(&flag) {
            StepStatus::Done
        } else if self.requires_flags.iter().all(|&f| flag(f)) {
            StepStatus::Active
        } else {
            StepStatus::Locked
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guide {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub steps: Vec<GuideStep>,
}

impl Guide {
    pub fn parse(json: &str) -> Result<Self> {
        Ok(serde_json::from_str(json)?)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Self::parse(&text)
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_guide_json_and_tracks_step_status() {
        let json = r#"{
            "title": "Test Guide",
            "steps": [
                {
                    "title": "Talk to Iolo",
                    "done_flag": 10,
                    "hints": ["Go east", "Speak to Iolo"],
                    "location": [100, 200]
                },
                {
                    "title": "Find the key",
                    "requires_flags": [10],
                    "done_flag": 20,
                    "hints": ["Search the shed"]
                }
            ]
        }"#;
        let guide = Guide::parse(json).unwrap();
        assert_eq!(guide.title, "Test Guide");
        assert_eq!(guide.steps.len(), 2);
        assert_eq!(guide.steps[0].location, Some((100, 200)));

        // No flags set: step 0 active, step 1 locked.
        assert_eq!(guide.steps[0].status(|_| false), StepStatus::Active);
        assert_eq!(guide.steps[1].status(|_| false), StepStatus::Locked);

        // Flag 10 set: step 0 done, step 1 active.
        assert_eq!(guide.steps[0].status(|f| f == 10), StepStatus::Done);
        assert_eq!(guide.steps[1].status(|f| f == 10), StepStatus::Active);

        // Both set: both done.
        assert_eq!(guide.steps[0].status(|f| f == 10 || f == 20), StepStatus::Done);
        assert_eq!(guide.steps[1].status(|f| f == 10 || f == 20), StepStatus::Done);
    }
}
