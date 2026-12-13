//! 書本與卷軸的斷行分頁（規則照 Exult 的 `Text_gump::paint_page`）。

/// 一頁（書是左右其中一欄）的各行。
pub type Page = Vec<String>;

/// 把剩下的文字全部排出來要幾行。
fn count_lines(text: &str, wrap: &dyn Fn(&str) -> Vec<String>) -> usize {
    text.split('~').map(|s| if s.trim().is_empty() { 1 } else { wrap(s).len().max(1) }).sum()
}

/// `~` 換行（連續兩個是空一行）。`*` 在書上是跳到下一欄；在卷軸上是換頁，但剩下的文字
/// 連同兩行空間還放得下時就接在同一頁。黑門卷軸的「空白加 `~~`」同樣算換頁點；蛇島卷軸
/// 第一頁前五行內不理會 `*`。`columns` 是一面有幾欄（書 2、卷軸 1）；翻面後不以空行開頭。
/// `wrap` 把一段放不下的文字斷成幾行。
pub fn paginate(text: &str, lines_per_page: usize, columns: usize, scroll: bool, serpent_isle: bool, wrap: &dyn Fn(&str) -> Vec<String>) -> Vec<Page> {
    let per = lines_per_page.max(1);
    let columns = columns.max(1);
    let mut pages: Vec<Page> = Vec::new();
    let mut page: Page = Vec::new();
    let mut start = 0;
    while let Some(rest) = text.get(start..).filter(|r| !r.is_empty()) {
        let end = rest.find(['~', '*']).unwrap_or(rest.len());
        let (segment, tail) = rest.split_at(end);
        // 黑門卷軸：` ~~`（前面不是 `~~`）。
        let soft = scroll && !serpent_isle && segment.ends_with(' ') && tail.starts_with("~~") && !text.get(..(start + end).saturating_sub(1)).is_some_and(|t| t.ends_with("~~"));
        let star = tail.starts_with('*');
        let before = page.len();
        start += end + 1;
        let mut lines = if segment.trim().is_empty() { Vec::new() } else { wrap(segment) };
        if lines.is_empty() && tail.starts_with('~') {
            lines.push(String::new());
        }
        for line in lines {
            if page.len() == per {
                pages.push(std::mem::take(&mut page));
            }
            let spread_start = !pages.is_empty() && pages.len().is_multiple_of(columns) && page.is_empty();
            if !(spread_start && line.is_empty()) {
                page.push(line);
            }
        }
        if !(star || soft) {
            continue;
        }
        if soft {
            start += 1;
        }
        if scroll {
            if serpent_isle && pages.is_empty() && before <= 5 {
                continue;
            }
            let after = text.get(start..).unwrap_or("");
            let room = per.saturating_sub(page.len() + 2);
            if !after.is_empty() && !after.contains('*') && room > 0 && count_lines(after, wrap) <= room {
                if soft {
                    page.push(String::new());
                }
                continue;
            }
        }
        if !page.is_empty() {
            pages.push(std::mem::take(&mut page));
        }
    }
    if !page.is_empty() {
        pages.push(page);
    }
    pages
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一個單字一行。
    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn breaks_lines_and_pages() {
        // 右欄可以用空行開頭；翻面後（這裡一面一欄）不行。
        let full = vec!["aaa".to_string(), "bbb".into(), "ccc".into()];
        assert_eq!(paginate("aaa bbb ccc~~ddd", 3, 2, false, false, &words), vec![full.clone(), vec![String::new(), "ddd".into()]]);
        assert_eq!(paginate("aaa bbb ccc~~ddd", 3, 1, false, false, &words), vec![full, vec!["ddd".to_string()]]);
        assert_eq!(paginate("a~~b", 9, 2, false, false, &words), vec![vec!["a".to_string(), String::new(), "b".into()]]);
        // 書的 `*` 跳到下一欄。
        assert_eq!(paginate("a*b", 9, 2, false, false, &words).len(), 2);
    }

    #[test]
    fn scroll_breaks_only_when_the_rest_does_not_fit() {
        // 剩下的放得下就接在同一頁。
        assert_eq!(paginate("a*b", 9, 1, true, false, &words).len(), 1);
        assert_eq!(paginate("a*b c d e f g h", 9, 1, true, false, &words).len(), 2);
        assert_eq!(paginate("a ~~b", 9, 1, true, false, &words), vec![vec!["a".to_string(), String::new(), "b".into()]]);
        assert_eq!(paginate("a ~~b c d e f g h", 9, 1, true, false, &words).len(), 2);
        // 蛇島卷軸開頭不換頁。
        assert_eq!(paginate("a*b c d e f g h", 9, 1, true, true, &words).len(), 1);
    }
}
