//! 隨身物品型別 `Item` 與品質／數量換算（`carried`、`stored_quality`、`units`）。

/// 鑰匙的 shape：它的 quality 決定能開哪一道鎖。
pub const KEY_SHAPE: u16 = 641;

/// 隨身物品清單只有 `(shape, frame, q)` 一個數值欄位：堆疊物（class 3）放數量，鑰匙放 quality，
/// 其餘是 1。`qbyte` 是世界物件／IREG 的 quality 位元組。
pub fn carried(class: u8, shape: u16, qbyte: u8) -> u16 {
    if class == 3 {
        (qbyte & 0x7f).max(1) as u16
    } else if shape == KEY_SHAPE {
        qbyte.max(1) as u16
    } else {
        1
    }
}

/// 物品節點要另外記住的 quality（見 [`Item::quality`]）。
pub fn stored_quality(class: u8, shape: u16, qbyte: u8) -> u8 {
    // usecode 比對的是原始位元組（Exult `get_quality`）；只有數量類（那是數量）與旗標類（class 5，
    // 載入時歸零）例外。
    if class == 3 || class == 5 || shape == KEY_SHAPE {
        0
    } else {
        qbyte
    }
}

/// 隨身清單的一筆算幾件（算重量、顯示數量、用掉一件時用）。
pub fn units(shape: u16, q: u16) -> u16 {
    if shape == KEY_SHAPE && q > 0 {
        1
    } else {
        q
    }
}

/// 容器內的一件物品（可再含內容物）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub shape: u16,
    pub frame: u8,
    pub quantity: u16,
    pub children: Vec<Item>,
    /// 法術書：九圈的法術旗標（每圈 8 位元）；其他物品為 `None`。
    pub circles: Option<[u8; 9]>,
    /// IREG 的 quality 位元組（水桶裝什麼、骨灰罈是誰的…）；堆疊物與鑰匙記在 `quantity`，這裡是 0。
    pub quality: u8,
    /// 別人的東西：Exult 沒有 `okay_to_take` 旗標的物品，有人看到你拿會報官。
    pub owned: bool,
    /// 隊友的東西：玩家放在包裡、不穿戴的。沒標記的照 `READY.DAT` 推算。
    pub stowed: bool,
    /// 在容器視窗裡的位置（熱點相對擺放區的像素）；`None` 由畫面排。
    pub pos: Option<(u8, u8)>,
}

impl Item {
    /// 沒有內容物的一件（或一疊）東西。
    pub fn new(shape: u16, frame: u8, quantity: u16) -> Self {
        Self { shape, frame, quantity, children: Vec::new(), circles: None, quality: 0, owned: false, stowed: false, pos: None }
    }
}
