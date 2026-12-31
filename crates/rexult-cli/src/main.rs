use rexult_data::flex::Flex;
use rexult_data::font::{BitmapFont, CjkFont, TextRenderer, TextStyle};
use rexult_data::game::{GameDir, GameKind};
use rexult_data::map::{ShapeInfos, WorldMap};
use rexult_data::palette::Palette;
use rexult_data::patch;
use rexult_data::render::{MapRenderer, View};
use rexult_data::shape;
use rexult_data::translation::{self, TranslationFile};
use rexult_data::usecode::Usecode;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
rexult — Ultima VII（DOS）資料工具

用法：
  rexult info    <遊戲目錄> [--game bg|si]
  rexult export  <遊戲目錄> -o <翻譯檔.json> [--game bg|si] [--merge|--force]
                 [--tsv <檔案.tsv>]   另外輸出給外部翻譯工具用的 TSV
  rexult show    <遊戲目錄> <函式id>  [--game bg|si]   (id 可用 0x 十六進位)
  rexult check   <翻譯檔.json>        檢查譯文控制碼（@ * ~ %）是否與原文一致
  rexult patch   <遊戲目錄> <翻譯檔.json> -o <補丁目錄> [--game bg|si] [--dry-run]
                 產生 <補丁目錄>/usecode 與 text.flx（放進 Exult 的 patch 目錄即可載入）；--dry-run 只驗證不寫檔
  rexult import-tsv <翻譯檔.json> <檔案.tsv> [-o <輸出.json>]
                 將外部翻譯工具輸出的 TSV 譯文匯回翻譯檔（預設覆寫原 JSON）
  rexult shape   <遊戲目錄> <檔名> <索引> -o <圖.png> [--frame N] [--pal N] [--scale N]
                 把 FLEX 內第 <索引> 個 shape 的影格輸出成 PNG（檔名如 SHAPES.VGA、FACES.VGA）
  rexult text    <遊戲目錄> '<文字>' -o <圖.png> [--font N] [--cjk-font <字型檔>] [--scale N]
                 以原版點陣字型 + 漢字 TrueType 混排並輸出 PNG（--font 為 FONTS.VGA 內的字型編號，預設 0）
  rexult map     <遊戲目錄> -o <圖.png> [--at x,y,寬,高] [--lift N] [--scale N] [--overview] [--time 0~7] [--no-state|--no-npc|--only-npc|--no-terrain]
                 渲染世界地圖（tile 座標；--overview 輸出 3072×3072 全圖縮圖，--lift 隱藏屋頂）
  rexult talk    <遊戲目錄> <NPC編號> [--pick '答1,答2,bye'] [--usecode <補丁目錄內的 usecode>] [--hour H]
                 以 usecode 虛擬機與 NPC 對話（互動：輸入選項編號；--pick 以答案文字或編號自動回答，用完後選 bye）
  rexult paperdoll <遊戲目錄> -o <圖.png> [--scale N]   蛇島：輸出主角紙娃娃疊圖（檢查用）
  rexult dialog  <遊戲目錄> -o <圖.png> [--face N] [--scale N]  輸出對話框預覽 PNG
  rexult fill    <翻譯檔.json>        相同原文自動套用已有譯文
  rexult inspect-save <存檔.sav>      檢查 RXSV1/RXSV2 存檔狀態與異常（死亡 NPC 腳本、排程不一致）

<遊戲目錄> 可為安裝根目錄或其 STATIC 子目錄。--merge 會保留 -o 檔案中既有的譯文。";

type R<T> = Result<T, Box<dyn std::error::Error>>;

struct Args {
    pos: Vec<String>,
    out: Option<PathBuf>,
    tsv: Option<PathBuf>,
    game: Option<GameKind>,
    merge: bool,
    force: bool,
    dry_run: bool,
    frame: usize,
    font: usize,
    pal: usize,
    scale: u32,
    cjk_font: Option<PathBuf>,
    view: [i32; 4],
    lift: u8,
    overview: bool,
    no_state: bool,
    pick: Option<String>,
    usecode: Option<PathBuf>,
    hour: Option<i64>,
    time: Option<u8>,
    layers: u8,
}

fn parse_args() -> R<Args> {
    let mut a = Args {
        pos: vec![],
        out: None,
        tsv: None,
        game: None,
        merge: false,
        force: false,
        dry_run: false,
        frame: 0,
        font: 0,
        pal: 0,
        scale: 1,
        cjk_font: None,
        view: [1000, 2300, 80, 50],
        lift: 255,
        overview: false,
        no_state: false,
        pick: None,
        usecode: None,
        hour: None,
        time: None,
        layers: rexult_data::map::ALL_LAYERS,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-o" | "--out" => a.out = Some(it.next().ok_or("-o 需要檔名")?.into()),
            "--tsv" => a.tsv = Some(it.next().ok_or("--tsv 需要檔名")?.into()),
            "--game" => {
                let v = it.next().ok_or("--game 需要 bg 或 si")?;
                a.game = Some(GameKind::from_code(&v).ok_or("--game 只接受 bg 或 si")?);
            }
            "--merge" => a.merge = true,
            "--force" => a.force = true,
            "--dry-run" => a.dry_run = true,
            "--overview" => a.overview = true,
            "--no-state" => a.no_state = true,
            "--pick" => a.pick = Some(it.next().ok_or("--pick 需要答案清單")?),
            "--usecode" => a.usecode = Some(it.next().ok_or("--usecode 需要檔案")?.into()),
            "--hour" => a.hour = Some(it.next().ok_or("--hour 需要 0~23")?.parse()?),
            "--time" => a.time = Some(it.next().ok_or("--time 需要 0~7")?.parse::<u8>()? % 8),
            "--no-npc" => a.layers &= !4,
            "--only-npc" => a.layers = 4 | rexult_data::map::TERRAIN_LAYER,
            "--no-terrain" => a.layers &= !rexult_data::map::TERRAIN_LAYER,
            "--lift" => a.lift = it.next().ok_or("--lift 需要數字")?.parse()?,
            "--at" => {
                let v = it.next().ok_or("--at 需要 x,y,寬,高（tile）")?;
                let n: Vec<i32> = v.split(',').map(|x| x.trim().parse()).collect::<Result<_, _>>()?;
                a.view = n.try_into().map_err(|_| "--at 需要 4 個數字：x,y,寬,高")?;
            }
            "--frame" => a.frame = it.next().ok_or("--frame 需要數字")?.parse()?,
            "--font" => a.font = it.next().ok_or("--font 需要數字")?.parse()?,
            "--pal" => a.pal = it.next().ok_or("--pal 需要數字")?.parse()?,
            "--scale" => a.scale = it.next().ok_or("--scale 需要數字")?.parse()?,
            "--cjk-font" => a.cjk_font = Some(it.next().ok_or("--cjk-font 需要字型檔路徑")?.into()),
            _ if arg.starts_with('-') && arg.len() > 1 => return Err(format!("未知選項 {arg}").into()),
            _ => a.pos.push(arg),
        }
    }
    Ok(a)
}

fn parse_id(s: &str) -> R<u32> {
    let s = s.trim();
    Ok(match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => u32::from_str_radix(h, 16)?,
        None => s.parse()?,
    })
}

fn tsv_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")
}

fn tsv_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// 檢查 `export` 是否會誤蓋既有譯文或混用錯誤遊戲的翻譯檔。
fn guard_export_overwrite(out: &std::path::Path, merge: bool, force: bool, kind: GameKind) -> R<Option<TranslationFile>> {
    if !out.exists() {
        return Ok(None);
    }
    if merge {
        let old = TranslationFile::load(out)?;
        if old.game != kind {
            return Err(format!("翻譯檔遊戲（{}）與指定遊戲目錄（{}）不符，已拒絕合併", old.game.code(), kind.code()).into());
        }
        return Ok(Some(old));
    }
    if !force {
        let old = TranslationFile::load(out).map_err(|e| format!("輸出檔 {} 無法解析（{e}）；為避免遺失資料已拒絕覆寫，請先修復或加上 --force", out.display()))?;
        let done = old.progress().0;
        if done > 0 {
            return Err(format!("輸出檔 {} 已有 {done} 筆譯文；請加上 --merge 保留既有譯文，或 --force 明確覆寫", out.display()).into());
        }
    }
    Ok(None)
}

struct ImportStats {
    updated: usize,
    skipped_empty: usize,
    skipped_source: usize,
    skipped_bad_cols: usize,
}

fn import_tsv(file: &mut TranslationFile, tsv: &str) -> ImportStats {
    let mut stats = ImportStats { updated: 0, skipped_empty: 0, skipped_source: 0, skipped_bad_cols: 0 };
    let mut map: std::collections::HashMap<String, (String, String)> = std::collections::HashMap::new();
    for (i, line) in tsv.lines().enumerate() {
        if i == 0 && line.starts_with("key\t") {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() != 4 {
            stats.skipped_bad_cols += 1;
            continue;
        }
        let key = cols[0];
        let source = tsv_unescape(cols[2]);
        let target = tsv_unescape(cols[3]);
        if target.is_empty() {
            stats.skipped_empty += 1;
            continue;
        }
        map.insert(key.to_string(), (source, target));
    }
    for e in &mut file.entries {
        if let Some((source, new_target)) = map.get(&e.key) {
            if *source != e.source {
                stats.skipped_source += 1;
                continue;
            }
            if e.target != *new_target {
                e.target = new_target.clone();
                stats.updated += 1;
            }
        }
    }
    stats
}

fn write_png(path: &std::path::Path, rgba: &[u8], w: u32, h: u32, scale: u32) -> R<()> {
    let s = scale.max(1) as usize;
    let (sw, sh) = (w as usize * s, h as usize * s);
    let mut buf = vec![0u8; sw * sh * 4];
    for y in 0..sh {
        for x in 0..sw {
            let src = ((y / s) * w as usize + x / s) * 4;
            buf[(y * sw + x) * 4..][..4].copy_from_slice(&rgba[src..src + 4]);
        }
    }
    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), sw as u32, sh as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&buf)?;
    Ok(())
}

fn format_save_report(raw: &[u8]) -> R<String> {
    use rexult_data::save::{SaveData, SavedTarget};
    use std::fmt::Write;
    let version = if raw.starts_with(b"RXSV2") {
        "RXSV2"
    } else if raw.starts_with(b"RXSV1") {
        "RXSV1"
    } else {
        "UNKNOWN"
    };
    let sd = SaveData::from_bytes(raw)?;
    let mut out = String::new();
    let slot = (sd.clock % 1440) / 180;
    let _ = writeln!(out, "format={version} bytes={}", raw.len());
    let avatar_oob = if sd.avatar.0 >= 3072 || sd.avatar.1 >= 3072 { " [WARN: OUT OF BOUNDS]" } else { "" };
    let _ = writeln!(out, "avatar=({}, {}, {}) facing={} clock={} slot={slot} female={}{avatar_oob}", sd.avatar.0, sd.avatar.1, sd.avatar.2, sd.facing, sd.clock, sd.female);
    if let Some(w) = &sd.world {
        let _ = writeln!(out, "world: day={} light={} ambient={} combat={} music={:?} foes={:?} eggs={} timers={}", w.day, w.light, w.ambient, w.combat, w.music, w.foes, w.eggs.len(), w.timers.len());
    }
    let _ = writeln!(
        out,
        "counts: objects={} contents={} monsters={} barges={} npc_places={}",
        sd.objects.len(),
        sd.contents.len(),
        sd.monsters.as_ref().map_or(0, Vec::len),
        sd.barges.as_ref().map_or(0, Vec::len),
        sd.npc_places.as_ref().map_or(0, Vec::len),
    );
    let dead: Vec<usize> = sd.npc_flags.iter().enumerate().filter(|&(_, f)| f & (1 << 4) != 0).map(|(i, _)| i).collect();
    let _ = writeln!(out, "dead_npcs ({}): {:?}", dead.len(), dead);
    if let Some(tasks) = &sd.tasks {
        let _ = writeln!(out, "tasks: scripts={} calls={}", tasks.scripts.len(), tasks.calls.len());
        for (i, s) in tasks.scripts.iter().enumerate() {
            let is_dead = matches!(s.target, SavedTarget::Npc(n) if sd.npc_flags.get(n as usize).is_some_and(|f| f & (1 << 4) != 0));
            let warn = if is_dead { " [WARN: DEAD NPC]" } else { "" };
            let _ = writeln!(out, "  script {i}: target={:?} wait={} no_halt={} ops={:?}{warn}", s.target, s.wait, s.no_halt, s.ops);
        }
    }
    if let Some(places) = &sd.npc_places {
        let talk_npcs: Vec<_> = places.iter().filter(|p| p.kind == 3).collect();
        let _ = writeln!(out, "npcs_with_talk_schedule ({}):", talk_npcs.len());
        for p in talk_npcs {
            let is_dead = sd.npc_flags.get(p.num as usize).is_some_and(|f| f & (1 << 4) != 0);
            let warn = if is_dead { " [WARN: DEAD NPC]" } else { "" };
            let _ = writeln!(out, "  npc {}: pos={:?} held={} align={}{warn}", p.num, p.pos, p.held, p.alignment);
        }
        if let Some(schedules) = &sd.npc_schedules {
            let mut mismatches = Vec::new();
            for p in places {
                let is_dead = sd.npc_flags.get(p.num as usize).is_some_and(|f| f & (1 << 4) != 0);
                if is_dead || p.held {
                    continue;
                }
                if let Some((_, entries)) = schedules.iter().find(|(num, _)| *num == p.num) {
                    if !entries.is_empty() && !entries.iter().any(|e| e.kind == p.kind) {
                        mismatches.push((p.num, p.kind, p.pos, entries.iter().map(|e| e.kind).collect::<Vec<_>>()));
                    }
                }
            }
            if !mismatches.is_empty() {
                let _ = writeln!(out, "schedule_mismatches ({}):", mismatches.len());
                for (num, kind, pos, sched_kinds) in mismatches {
                    let _ = writeln!(out, "  npc {num}: place.kind={kind} pos={pos:?} sched_kinds={sched_kinds:?} [WARN: SCHEDULE MISMATCH]");
                }
            }
        }
        let oob_npcs: Vec<_> = places.iter().filter(|p| p.pos.0 >= 3072 || p.pos.1 >= 3072).collect();
        if !oob_npcs.is_empty() {
            let _ = writeln!(out, "out_of_bounds_npcs ({}):", oob_npcs.len());
            for p in oob_npcs {
                let _ = writeln!(out, "  npc {}: pos={:?} [WARN: OUT OF BOUNDS]", p.num, p.pos);
            }
        }
    }
    let mut temp_counts: std::collections::HashMap<(u16, u16, u8, u16, u8), usize> = std::collections::HashMap::new();
    for o in sd.objects.iter().filter(|o| o.temporary) {
        *temp_counts.entry((o.tx, o.ty, o.tz, o.shape, o.frame)).or_default() += 1;
    }
    let mut dup_temps: Vec<_> = temp_counts.into_iter().filter(|&(_, c)| c > 1).collect();
    if !dup_temps.is_empty() {
        dup_temps.sort_by_key(|&(k, _)| k);
        let _ = writeln!(out, "duplicate_temporary_objects ({}):", dup_temps.len());
        for ((tx, ty, tz, shape, frame), count) in dup_temps.iter().take(20) {
            let _ = writeln!(out, "  ({tx}, {ty}, {tz}) shape={shape} frame={frame} count={count} [WARN: DUPLICATE TEMP]");
        }
    }
    Ok(out)
}

fn run() -> R<()> {
    let a = parse_args()?;
    let cmd = match a.pos.first().map(String::as_str) {
        Some("help") => {
            println!("{USAGE}");
            return Ok(());
        }
        Some(c) => c,
        None => {
            eprintln!("{USAGE}");
            return Err("缺少子命令".into());
        }
    };
    if a.dry_run && !matches!(cmd, "patch" | "import-tsv") {
        return Err(format!("子命令 {cmd} 不支援 --dry-run").into());
    }
    let dir = || -> R<GameDir> { Ok(GameDir::detect(a.pos.get(1).ok_or("缺少遊戲目錄")?, a.game)?) };
    match cmd {
        "info" => {
            let g = dir()?;
            let uc = Usecode::open(g.file("USECODE")?)?;
            let strings: usize = uc.functions.iter().map(|f| f.strings.len()).sum();
            let say = uc.functions.iter().flat_map(|f| &f.strings).filter(|s| s.is_dialogue()).count();
            let incomplete = uc.functions.iter().filter(|f| !f.scan_complete).count();
            println!("遊戲：{}（{}）", g.kind.title(), g.kind.code());
            println!("STATIC：{}", g.static_dir.display());
            println!("USECODE：{} 個函式，{} 個字串（其中 NPC 台詞 {}）", uc.functions.len(), strings, say);
            println!("  掃描未完整的函式：{incomplete}；解析失敗略過：{}", uc.skipped.len());
            if let Ok(p) = g.file("TEXT.FLX") {
                println!("TEXT.FLX：{} 筆文字", rexult_data::text::read_text_flx(p)?.len());
            }
        }
        "export" => {
            let g = dir()?;
            let out = a.out.clone().ok_or("export 需要 -o <檔案.json>")?;
            let existing = guard_export_overwrite(&out, a.merge, a.force, g.kind)?;
            let mut file = TranslationFile::new(g.kind, translation::extract(&g)?);
            if let Some(old) = existing {
                let (kept, dropped) = file.merge_from(&old);
                let mut bak = out.as_os_str().to_os_string();
                bak.push(".bak");
                std::fs::copy(&out, PathBuf::from(bak))?;
                if !dropped.is_empty() {
                    let drop_set: std::collections::HashSet<&str> = dropped.iter().map(String::as_str).collect();
                    let dropped_entries: Vec<_> = old.entries.iter().filter(|e| drop_set.contains(e.key.as_str())).cloned().collect();
                    let mut dropped_path = out.as_os_str().to_os_string();
                    dropped_path.push(".dropped.json");
                    let dropped_path = PathBuf::from(dropped_path);
                    let mut dropped_file = TranslationFile::new(old.game, dropped_entries);
                    if dropped_path.exists() {
                        let prev = TranslationFile::load(&dropped_path).map_err(|e| format!("既有的 {} 無法解析（{e}）；為避免遺失先前捨棄的譯文已中止合併", dropped_path.display()))?;
                        let existing: std::collections::HashSet<(String, String, String)> = dropped_file.entries.iter().map(|e| (e.key.clone(), e.source.clone(), e.target.clone())).collect();
                        for pe in prev.entries {
                            if !existing.contains(&(pe.key.clone(), pe.source.clone(), pe.target.clone())) {
                                dropped_file.entries.push(pe);
                            }
                        }
                    }
                    dropped_file.save(&dropped_path)?;
                    eprintln!("合併：沿用 {kept} 筆譯文；{} 筆因原文變動或缺失而捨棄（已另存 {}）", dropped.len(), dropped_path.display());
                } else {
                    eprintln!("合併：沿用 {kept} 筆譯文；0 筆捨棄（已備份至 .bak）");
                }
            }
            file.save(&out)?;
            let (done, total) = file.progress();
            eprintln!("已輸出 {total} 筆（已翻譯 {done}）→ {}", out.display());
            if let Some(tsv) = &a.tsv {
                if tsv.exists() && !a.force {
                    return Err(format!("TSV 檔 {} 已存在；為避免覆蓋既有譯文請換檔名或加上 --force", tsv.display()).into());
                }
                let mut s = String::from("key\troles\tsource\ttarget\n");
                for e in &file.entries {
                    s += &format!("{}\t{}\t{}\t{}\n", e.key, e.roles.join(","), tsv_escape(&e.source), tsv_escape(&e.target));
                }
                std::fs::write(tsv, s)?;
                eprintln!("TSV → {}", tsv.display());
            }
        }
        "show" => {
            let g = dir()?;
            let id = parse_id(a.pos.get(2).ok_or("缺少函式 id")?)?;
            let uc = Usecode::open(g.file("USECODE")?)?;
            let f = uc.functions.iter().find(|f| f.id == id).ok_or(format!("找不到函式 {id:#06x}"))?;
            println!("函式 {:#06x}  參數 {}  區域變數 {}", f.id, f.num_args, f.num_vars);
            for s in &f.strings {
                println!("  +{:04x} [{}] {}", s.offset, s.roles(g.kind).join(","), s.text);
            }
        }
        "patch" => {
            let g = dir()?;
            let tr = TranslationFile::load(a.pos.get(2).ok_or("缺少翻譯檔")?)?;
            if tr.game != g.kind {
                return Err(format!("翻譯檔是 {}，遊戲目錄是 {}", tr.game.code(), g.kind.code()).into());
            }
            if a.dry_run {
                let orig = std::fs::read(g.file("USECODE")?)?;
                let (bytes, rep) = patch::build_usecode_patch(&orig, &tr)?;
                let problems = patch::verify_usecode_patch(&orig, &bytes, &tr)?;
                for (id, why) in &rep.failed {
                    eprintln!("略過函式 {id:#06x}（沿用原版）：{why}");
                }
                for p in &problems {
                    eprintln!("驗證異常：{p}");
                }
                eprintln!("[dry-run] usecode：{} 個函式、{} 個字串、失敗 {}、驗證異常 {}", rep.functions_patched, rep.strings_replaced, rep.failed.len(), problems.len());
                if !rep.failed.is_empty() || !problems.is_empty() {
                    return Err("dry-run 驗證未通過".into());
                }
                return Ok(());
            }
            let out = a.out.clone().ok_or("patch 需要 -o <補丁目錄>")?;
            std::fs::create_dir_all(&out)?;
            let sum = patch::write_patch_dir(&g, &tr, &out)?;
            let rep = sum.report;
            for (id, why) in &rep.failed {
                eprintln!("略過函式 {id:#06x}（沿用原版）：{why}");
            }
            eprintln!("usecode：{} 個函式、{} 個字串 → {}", rep.functions_patched, rep.strings_replaced, out.join("usecode").display());
            if sum.text_replaced > 0 {
                eprintln!("text.flx：{} 筆 → {}", sum.text_replaced, out.join("text.flx").display());
            }
            if !rep.failed.is_empty() {
                return Err(format!("{} 個函式無法改寫，請見上方訊息", rep.failed.len()).into());
            }
        }
        "shape" => {
            let g = dir()?;
            let file = a.pos.get(2).ok_or("缺少檔名")?;
            let idx: usize = a.pos.get(3).ok_or("缺少索引")?.parse()?;
            let out = a.out.clone().ok_or("shape 需要 -o <圖.png>")?;
            // `.SHP`（如 POINTERS.SHP）整個檔案就是一個 shape，不是 FLEX；索引忽略。
            let raw = if file.to_ascii_uppercase().ends_with(".SHP") {
                std::fs::read(g.file(file)?)?
            } else {
                let flex = Flex::open(g.file(file)?)?;
                flex.get(idx).ok_or(format!("{file} 沒有第 {idx} 項（共 {} 項）", flex.len()))?.to_vec()
            };
            let frames = shape::parse_shape(&raw)?;
            let fr = frames.get(a.frame).ok_or(format!("第 {idx} 項只有 {} 個影格", frames.len()))?;
            let pal = Palette::from_flex(&Flex::open(g.file("PALETTES.FLX")?)?, a.pal)?;
            let s = a.scale.max(1) as usize;
            let (w, h) = (fr.width as usize * s, fr.height as usize * s);
            let rgba = fr.to_rgba(&pal);
            let mut buf = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let src = ((y / s) * fr.width as usize + x / s) * 4;
                    buf[(y * w + x) * 4..][..4].copy_from_slice(&rgba[src..src + 4]);
                }
            }
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&out)?), w.max(1) as u32, h.max(1) as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()?.write_image_data(&buf)?;
            eprintln!("{file}#{idx} 影格 {}/{}（{}×{}）→ {}", a.frame, frames.len(), fr.width, fr.height, out.display());
        }
        "paperdoll" => {
            // 蛇島：把主角（開局隨身物品，每個欄位取第一件能穿的）的紙娃娃疊成一張圖，用來檢查疊圖位置。
            let g = dir()?;
            let out = a.out.clone().ok_or("paperdoll 需要 -o <圖.png>")?;
            let infos = ShapeInfos::load(&g)?;
            let mut m = WorldMap::load(&g)?;
            m.add_initial_state(&g, &infos)?;
            let ready = rexult_data::monsters::read_ready(&g)?;
            let pd = rexult_data::paperdoll::Paperdoll::serpent_isle();
            let av = &m.npcs[0];
            let mut used = std::collections::HashSet::new();
            let mut worn = Vec::new();
            for it in &av.items {
                let sl = ready.get(&it.shape).copied().unwrap_or(0);
                let Some(sp) =
                    [(1u8, 0i32), (2, 10), (3, 9), (4, 5), (5, 6), (6, 3), (7, 8), (8, 3), (9, 4), (10, 7), (11, 2), (12, 11), (13, 15), (14, 16), (15, 14)].iter().find(|x| x.0 == sl).map(|x| x.1)
                else {
                    continue;
                };
                if used.insert(sp) {
                    worn.push((sp, it.shape, it.frame));
                }
            }
            let layers = pd.layers(av.shape, &worn, false, false);
            let pal = Palette::from_flex(&Flex::open(g.file("PALETTES.FLX")?)?, 0)?;
            let pdv = Flex::open(g.file("PAPERDOL.VGA")?)?;
            let shapes = Flex::open(g.file("SHAPES.VGA")?)?;
            let (cw, ch) = (133i32, 144i32);
            let mut canvas = vec![0u8; (cw * ch * 4) as usize];
            let blit = |canvas: &mut Vec<u8>, fr: &shape::Frame, ax: i32, ay: i32| {
                let rgba = fr.to_rgba(&pal);
                for y in 0..fr.height as i32 {
                    for x in 0..fr.width as i32 {
                        let (dx, dy) = (ax - fr.xleft + x, ay - fr.yabove + y);
                        let px = &rgba[((y * fr.width as i32 + x) * 4) as usize..][..4];
                        if px[3] != 0 && (0..cw).contains(&dx) && (0..ch).contains(&dy) {
                            canvas[((dy * cw + dx) * 4) as usize..][..4].copy_from_slice(px);
                        }
                    }
                }
            };
            let bg = shape::parse_shape(pdv.get(123).ok_or("沒有紙娃娃底圖")?)?;
            let bg0 = bg.first().ok_or("紙娃娃底圖沒有影格")?;
            blit(&mut canvas, bg0, bg0.xleft, bg0.yabove);
            for l in &layers {
                let (flex, dx, dy) = if l.pd { (&pdv, 26 + l.x, l.y) } else { (&shapes, 26 + l.x, l.y) };
                let Some(frames) = flex.get(l.shape as usize).and_then(|r| shape::parse_shape(r).ok()) else { continue };
                let Some(fr) = frames.get(l.frame as usize) else { continue };
                if l.pd {
                    blit(&mut canvas, fr, dx, dy);
                } else {
                    blit(&mut canvas, fr, dx - fr.width as i32 / 2 + fr.xleft, dy - fr.height as i32 / 2 + fr.yabove);
                }
            }
            write_png(&out, &canvas, cw as u32, ch as u32, a.scale.max(1))?;
            eprintln!("紙娃娃（shape {}，{} 層，裝備 {:?}）→ {}", av.shape, layers.len(), worn, out.display());
        }
        "text" => {
            let g = dir()?;
            let text = a.pos.get(2).ok_or("缺少文字")?.replace("\\n", "\n");
            let out = a.out.clone().ok_or("text 需要 -o <圖.png>")?;
            let fonts = Flex::open(g.file("FONTS.VGA")?)?;
            let raw = fonts.get(a.font).ok_or(format!("FONTS.VGA 沒有第 {} 項", a.font))?;
            let latin = BitmapFont::from_shape_bytes(raw, -1)?;
            let cjk = match &a.cjk_font {
                Some(p) => Some(CjkFont::load(p, 0)?),
                None => CjkFont::find_system(),
            };
            if cjk.is_none() {
                eprintln!("警告：找不到系統繁中字型，漢字將被略過；請用 --cjk-font 指定");
            }
            let pal = Palette::from_flex(&Flex::open(g.file("PALETTES.FLX")?)?, a.pal)?;
            let r = TextRenderer { latin: Some(&latin), cjk: cjk.as_ref(), palette: &pal };
            let c = r.render(&text, &TextStyle::default())?;
            let s = a.scale.max(1) as usize;
            let (w, h) = (c.width as usize * s, c.height as usize * s);
            let mut buf = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let src = ((y / s) * c.width as usize + x / s) * 4;
                    let px = &c.rgba[src..src + 4];
                    let a = px[3] as u32;
                    // 預覽用深色底，避免白字在透明背景上看不見。
                    for k in 0..3 {
                        buf[(y * w + x) * 4 + k] = ((px[k] as u32 * a + 40 * (255 - a)) / 255) as u8;
                    }
                    buf[(y * w + x) * 4 + 3] = 255;
                }
            }
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&out)?), w as u32, h as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()?.write_image_data(&buf)?;
            eprintln!("{}×{} → {}", c.width, c.height, out.display());
        }
        "map" => {
            let g = dir()?;
            let out = a.out.clone().ok_or("map 需要 -o <圖.png>")?;
            let t0 = std::time::Instant::now();
            let mut map = WorldMap::load(&g)?;
            let rep = if a.no_state { None } else { Some(map.add_initial_state(&g, &ShapeInfos::load(&g)?)?) };
            eprintln!(
                "地圖：{} 種地形、{} 個固定物件，載入 {:.2}s{}",
                map.terrains.len(),
                map.object_count(),
                t0.elapsed().as_secs_f32(),
                if map.missing_ifix.is_empty() { String::new() } else { format!("（缺 {} 個 IFIX）", map.missing_ifix.len()) }
            );
            if let Some(t) = a.time {
                eprintln!("依日程擺放 NPC：時段 {t}（{:02}:00～{:02}:00），共 {} 人", t * 3, t * 3 + 3, map.place_npcs(Some(t)));
            }
            if let Some(r) = &rep {
                eprintln!("初始狀態：{} 個可移動物件、{} 個 NPC（停用 {}），略過未知項目 {}", r.loose_objects, r.npcs, r.unused_npcs, r.skipped_entries);
            }
            let pal = Palette::from_flex(&Flex::open(g.file("PALETTES.FLX")?)?, a.pal)?;
            let shapes = Flex::open(g.file("SHAPES.VGA")?)?;
            let mut r = MapRenderer::new(&shapes, ShapeInfos::load(&g)?, pal);
            if let Ok(p) = g.file("XFORM.TBL") {
                r.set_xforms(&Flex::open(p)?);
            }
            if a.time.is_some() {
                map.apply_poses(&|s, f| r.has_frame(s, f));
                map.assign_furniture(&ShapeInfos::load(&g)?, &|s, f| r.has_frame(s, f));
            }
            map.hold_weapons(&rexult_data::monsters::read_ready(&g)?, None);
            map.sync_npc_objects();
            let t1 = std::time::Instant::now();
            let c = if a.overview {
                r.overview(&map)
            } else {
                let [tx, ty, w, h] = a.view;
                r.render(&map, View { tx, ty, w, h, lift_cutoff: a.lift, layers: a.layers })
            };
            eprintln!("渲染 {:.2}s", t1.elapsed().as_secs_f32());
            write_png(&out, &c.rgba, c.width, c.height, a.scale)?;
            eprintln!("{}×{} → {}", c.width * a.scale.max(1), c.height * a.scale.max(1), out.display());
        }
        "dialog" => {
            use rexult_data::dialog::{load_face, render_dialog, GameFonts};
            use rexult_data::vm::{Event, Stop, Vm};
            let g = dir()?;
            let npc: i32 = a.pos.get(2).ok_or("缺少 NPC 編號")?.parse()?;
            let out = a.out.clone().ok_or("dialog 需要 -o <圖.png>")?;
            let patched = match &a.usecode {
                Some(p) => Some(std::fs::read(p)?),
                None => None,
            };
            let mut vm = Vm::for_game(&g, patched.as_deref())?;
            vm.start_conversation(npc)?;
            let (mut text, mut face) = (String::new(), None);
            for _ in 0..200 {
                let stop = vm.run();
                for e in vm.drain_events() {
                    match e {
                        Event::Say(t) => text = t,
                        Event::Face { shape, frame, .. } => face = Some((shape, frame)),
                        _ => {}
                    }
                }
                if !matches!(stop, Stop::Click) {
                    break;
                }
            }
            let fonts = GameFonts::load(&g, a.font, a.cjk_font.as_deref())?;
            if fonts.cjk.is_none() {
                eprintln!("警告：找不到系統繁中字型，漢字將被略過");
            }
            let f = face.and_then(|(sh, fr)| load_face(&g, sh as usize, fr as usize));
            let c = render_dialog(&fonts, f.as_ref(), &text, vm.answers(), 12.0)?;
            let sc = a.scale.max(1) as usize;
            let (w, h) = (c.width as usize * sc, c.height as usize * sc);
            let mut buf = vec![255u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let src = ((y / sc) * c.width as usize + x / sc) * 4;
                    buf[(y * w + x) * 4..][..4].copy_from_slice(&c.rgba[src..src + 4]);
                }
            }
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&out)?), w as u32, h as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()?.write_image_data(&buf)?;
            eprintln!("→ {}", out.display());
        }
        "talk" => {
            use rexult_data::vm::{Event, Stop, Vm};
            use std::io::{BufRead, Write};
            let g = dir()?;
            let npc: i32 = a.pos.get(2).ok_or("缺少 NPC 編號")?.parse()?;
            let patched = match &a.usecode {
                Some(p) => Some(std::fs::read(p)?),
                None => None,
            };
            let mut vm = Vm::for_game(&g, patched.as_deref())?;
            if let Some(h) = a.hour {
                vm.hour = h;
            }
            let name = vm.npcs.get(npc as usize).map(|n| n.name.clone()).ok_or("NPC 編號超出範圍")?;
            eprintln!("與 #{npc} {name} 對話（函式 {:#06x}）", 0x400 + npc);
            vm.start_conversation(npc)?;
            let mut picks: std::collections::VecDeque<String> = a.pick.as_deref().map(|p| p.split(',').map(|s| s.trim().to_string()).collect()).unwrap_or_default();
            let scripted = a.pick.is_some();
            let show = |vm: &mut Vm| {
                for e in vm.drain_events() {
                    match e {
                        Event::Say(t) => println!("{name}：{}", t.replace('@', "\"").replace('*', "")),
                        Event::AvatarSays(t) => println!("  你：{t}"),
                        Event::Face { shape, frame, .. } => println!("[頭像 {shape}:{frame}]"),
                        Event::RemoveFace { shape } => println!("[移除頭像 {shape}]"),
                        Event::Bark { npc, text } => println!("[#{npc} 說：{text}]"),
                        Event::Message(m) => println!("[訊息：{m}]"),
                        // 終端機沒有世界可以播放。
                        Event::Endgame(won) => println!("[結局：{}]", if won { "通關" } else { "失敗" }),
                        Event::Destroy { at, .. } => println!("［物件損毀 {at:?}］"),
                        Event::Explode { .. } => println!("[爆炸]"),
                        Event::Sfx(n) => println!("[音效 {n}]"),
                        Event::Script { .. }
                        | Event::HaltScripts(_)
                        | Event::Summon { .. }
                        | Event::Kill { .. }
                        | Event::Beaten { .. }
                        | Event::Blocked { .. }
                        | Event::Wounded { .. }
                        | Event::NpcFrame { .. }
                        | Event::Resurrect { .. }
                        | Event::MoveParty { .. }
                        | Event::MoveNpc { .. }
                        | Event::Restart
                        | Event::Schedule { .. }
                        | Event::Alignment { .. }
                        | Event::Fade { .. }
                        | Event::Nap { .. }
                        | Event::AdvanceTime { .. }
                        | Event::Remove { .. }
                        | Event::Reschedule { .. }
                        | Event::RemoveArea { .. }
                        | Event::Polymorph { .. }
                        | Event::Opponent { .. }
                        | Event::BeginCasting { .. }
                        | Event::SetToAttack { .. }
                        | Event::Bolt { .. }
                        | Event::AttackAvatar
                        | Event::CallGuards
                        | Event::Speech(_)
                        | Event::StopArresting
                        | Event::Clone { .. }
                        | Event::Spawn { .. }
                        | Event::WizardEye { .. }
                        | Event::CloseGumps
                        | Event::ResetFace
                        | Event::FaceSlot { .. }
                        | Event::RemoveFaceSlot { .. }
                        | Event::FaceFrame { .. }
                        | Event::ClearSay { .. }
                        | Event::Picture(_)
                        | Event::Light { .. }
                        | Event::Ambient(_)
                        | Event::Camera { .. }
                        | Event::StopTime { .. }
                        | Event::CloseGump { .. }
                        | Event::Sit { .. }
                        | Event::Flash { .. }
                        | Event::Armageddon
                        | Event::Telekinesis { .. }
                        | Event::BargeMove { .. }
                        | Event::BargeTurn { .. }
                        | Event::RevertSchedule { .. }
                        | Event::ModifySchedule { .. }
                        | Event::RunSchedule { .. }
                        | Event::PathRun { .. }
                        | Event::Approach { .. }
                        | Event::PathFail { .. }
                        | Event::Sprite { .. }
                        | Event::Lightning
                        | Event::Quake { .. } => {}
                        Event::Sign { lines, .. } => println!("［告示］{}", lines.join(" / ")),
                        Event::Book { text, .. } => println!("［書］{text}"),
                    }
                }
            };
            let mut guard = 0;
            loop {
                guard += 1;
                if guard > 10_000 {
                    eprintln!("對話迴圈過長，停止");
                    break;
                }
                let stop = vm.run();
                show(&mut vm);
                match stop {
                    Stop::Click => {}
                    Stop::Target => vm.provide_target(None, None),
                    Stop::Number(ask) => {
                        print!("數字 {}–{}（直接 Enter 用 {}）> ", ask.min, ask.max, ask.default);
                        std::io::stdout().flush()?;
                        let mut line = String::new();
                        if !scripted && std::io::stdin().lock().read_line(&mut line)? == 0 {
                            break;
                        }
                        vm.provide_number(line.trim().parse().unwrap_or(ask.default));
                    }
                    Stop::Choice => {
                        let answers: Vec<String> = vm.answers().to_vec();
                        for (i, t) in answers.iter().enumerate() {
                            println!("  [{}] {t}", i + 1);
                        }
                        if answers.is_empty() {
                            break;
                        }
                        let idx = if scripted {
                            let want = picks.pop_front();
                            match want {
                                Some(w) => answers.iter().position(|t| t.eq_ignore_ascii_case(&w)).or_else(|| w.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).filter(|&n| n < answers.len())),
                                None => answers.iter().position(|t| t.eq_ignore_ascii_case("bye")).or_else(|| answers.len().checked_sub(1)),
                            }
                            .or_else(|| {
                                eprintln!("（--pick 的答案不在選項內，改選 bye／最後一項）");
                                answers.iter().position(|t| t.eq_ignore_ascii_case("bye")).or_else(|| answers.len().checked_sub(1))
                            })
                            .unwrap_or(0)
                        } else {
                            print!("> ");
                            std::io::stdout().flush()?;
                            let mut line = String::new();
                            if std::io::stdin().lock().read_line(&mut line)? == 0 {
                                break;
                            }
                            match line.trim().parse::<usize>() {
                                Ok(n) if n >= 1 && n <= answers.len() => n - 1,
                                _ => continue,
                            }
                        };
                        vm.choose(idx)?;
                    }
                    Stop::Done(v) => {
                        eprintln!("— 對話結束（回傳 {v:?}）—");
                        break;
                    }
                    Stop::Aborted => {
                        eprintln!("— 被中止 —");
                        break;
                    }
                    Stop::StepLimit => {
                        eprintln!("— 超過指令上限 —");
                        break;
                    }
                }
            }
            if !vm.warnings.is_empty() {
                eprintln!("警告 {} 則：", vm.warnings.len());
                for w in vm.warnings.iter().take(5) {
                    eprintln!("  {w}");
                }
            }
            if !vm.unimplemented.is_empty() {
                let mut u: Vec<_> = vm.unimplemented.iter().collect();
                u.sort();
                eprintln!("未實作的 intrinsic：{u:?}");
            }
        }
        "check" | "fill" => {
            let path = PathBuf::from(a.pos.get(1).ok_or("缺少翻譯檔")?);
            let mut f = TranslationFile::load(&path)?;
            if cmd == "fill" {
                let n = f.fill_by_source();
                f.save(&path)?;
                println!("已補上 {n} 筆");
            } else {
                let mut bad = 0;
                for e in &f.entries {
                    for w in translation::check_control_codes(&e.source, &e.target) {
                        bad += 1;
                        println!("{}：{w}\n  原文：{}\n  譯文：{}", e.key, e.source, e.target);
                    }
                }
                let (done, total) = f.progress();
                println!("進度 {done}/{total}；控制碼警告 {bad} 項");
                if bad > 0 {
                    return Err("控制碼檢查未通過".into());
                }
            }
        }
        "import-tsv" => {
            let json_path = PathBuf::from(a.pos.get(1).ok_or("import-tsv 需要翻譯檔 JSON 路徑")?);
            let tsv_path = PathBuf::from(a.pos.get(2).ok_or("import-tsv 需要 TSV 路徑")?);
            let out_path = a.out.clone().unwrap_or_else(|| json_path.clone());
            let mut file = TranslationFile::load(&json_path)?;
            let tsv = std::fs::read_to_string(&tsv_path)?;
            let stats = import_tsv(&mut file, &tsv);
            if a.dry_run {
                eprintln!("[dry-run] 預計匯入 {} 筆；略過：空譯文 {}、原文不符 {}、欄數異常 {}", stats.updated, stats.skipped_empty, stats.skipped_source, stats.skipped_bad_cols);
            } else {
                if out_path.exists() {
                    let mut bak = out_path.as_os_str().to_os_string();
                    bak.push(".bak");
                    std::fs::copy(&out_path, PathBuf::from(bak))?;
                }
                file.save(&out_path)?;
                eprintln!("已匯入 {} 筆譯文 → {}（略過：空譯文 {}、原文不符 {}、欄數異常 {}）", stats.updated, out_path.display(), stats.skipped_empty, stats.skipped_source, stats.skipped_bad_cols);
            }
        }
        "inspect-save" => {
            let path = PathBuf::from(a.pos.get(1).ok_or("inspect-save 需要存檔路徑")?);
            let raw = std::fs::read(&path)?;
            print!("{}", format_save_report(&raw)?);
        }
        _ => return Err(format!("未知子命令 {cmd}").into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("錯誤：{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_id, tsv_escape, write_png};

    #[test]
    fn parse_id_accepts_decimal_and_hex() {
        assert_eq!(parse_id("42").unwrap(), 42);
        assert_eq!(parse_id(" 0x400 ").unwrap(), 0x400);
        assert_eq!(parse_id("0X1a").unwrap(), 0x1a);
        assert!(parse_id("not-a-number").is_err());
    }

    #[test]
    fn tsv_escape_escapes_control_chars_and_backslash() {
        let raw = "a\\b\tc\nd\re";
        let esc = tsv_escape(raw);
        assert_eq!(esc, "a\\\\b\\tc\\nd\\re");
        assert_eq!(super::tsv_unescape(&esc), raw);
        assert_eq!(tsv_escape("hello"), "hello");
    }

    #[test]
    fn import_tsv_updates_matching_keys() {
        use rexult_data::game::GameKind;
        use rexult_data::translation::{Entry, TranslationFile};
        let mut tr = TranslationFile::new(
            GameKind::BlackGate,
            vec![
                Entry { key: "uc:0400+0".into(), source: "Hello".into(), target: String::new(), roles: vec!["say".into()] },
                Entry { key: "uc:0400+1".into(), source: "Bye".into(), target: "再見".into(), roles: vec!["say".into()] },
            ],
        );
        let tsv = "key\troles\tsource\ttarget\nuc:0400+0\tsay\tHello\t哈囉\\n世界\nunknown\tsay\tx\ty\n";
        let stats = super::import_tsv(&mut tr, tsv);
        assert_eq!((stats.updated, stats.skipped_empty, stats.skipped_source, stats.skipped_bad_cols), (1, 0, 0, 0));
        assert_eq!(tr.entries[0].target, "哈囉\n世界");
        assert_eq!(tr.entries[1].target, "再見");

        // 空譯文、原文不符、以及欄數異常（多出 tab）都不可覆蓋既有譯文。
        let bad_tsv = "key\troles\tsource\ttarget\nuc:0400+1\tsay\tBye\t\nuc:0400+1\tsay\tChanged\t新譯文\nuc:0400+1\tsay\tBye\t好\textra\n";
        let bad_stats = super::import_tsv(&mut tr, bad_tsv);
        assert_eq!((bad_stats.updated, bad_stats.skipped_empty, bad_stats.skipped_source, bad_stats.skipped_bad_cols), (0, 1, 1, 1));
        assert_eq!(tr.entries[1].target, "再見");
    }

    #[test]
    fn write_png_scales_pixels_without_error() {
        let path = std::env::temp_dir().join(format!("rexult-cli-test-{}.png", std::process::id()));
        let rgba = [255, 0, 0, 255];
        write_png(&path, &rgba, 1, 1, 2).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn format_save_report_flags_dead_npc_script() {
        use rexult_data::save::{SaveData, SavedScript, SavedTarget, Tasks};
        let mut sd = SaveData { clock: 912, avatar: (807, 2260, 0), facing: 32, ..SaveData::default() };
        sd.npc_flags = vec![0; 5];
        sd.npc_flags[2] = 1 << 4; // dead NPC
        sd.tasks = Some(Tasks { scripts: vec![SavedScript { target: SavedTarget::Npc(2), wait: 1, ip: 0, no_halt: true, must_finish: false, ops: Vec::new() }], calls: Vec::new() });
        let raw = sd.to_bytes();
        let report = super::format_save_report(&raw).unwrap();
        assert!(report.contains("format=RXSV2"));
        assert!(report.contains("avatar=(807, 2260, 0)"));
        assert!(report.contains("[WARN: DEAD NPC]"));
    }

    #[test]
    fn format_save_report_flags_unheld_schedule_mismatch() {
        use rexult_data::save::{SaveData, SavedPlace};
        use rexult_data::state::ScheduleEntry;
        let mut sd = SaveData { clock: 912, avatar: (807, 2260, 0), facing: 32, ..SaveData::default() };
        sd.npc_flags = vec![0; 5];
        sd.npc_places = Some(vec![SavedPlace { num: 1, pos: (812, 2261, 0), kind: 3, alignment: 0, held: false }]);
        sd.npc_schedules = Some(vec![(1, vec![ScheduleEntry { slot: 0, kind: 11, tx: 802, ty: 2266 }])]);
        let report = super::format_save_report(&sd.to_bytes()).unwrap();
        assert!(report.contains("[WARN: SCHEDULE MISMATCH]"));
    }

    #[test]
    fn format_save_report_flags_oob_and_duplicate_temp_objects() {
        use rexult_data::map::{FixedObject, ObjKind};
        use rexult_data::save::{SaveData, SavedPlace};
        let mut sd = SaveData { clock: 100, avatar: (3100, 100, 0), facing: 0, ..SaveData::default() };
        sd.npc_places = Some(vec![SavedPlace { num: 3, pos: (50, 4000, 0), kind: 11, alignment: 0, held: false }]);
        let obj = FixedObject { kind: ObjKind::Loose, tx: 10, ty: 20, tz: 0, shape: 377, frame: 0, quality: 0, temporary: true };
        sd.objects = vec![obj, obj];
        let report = super::format_save_report(&sd.to_bytes()).unwrap();
        assert!(report.contains("[WARN: OUT OF BOUNDS]"));
        assert!(report.contains("out_of_bounds_npcs (1):"));
        assert!(report.contains("[WARN: DUPLICATE TEMP]"));
    }

    #[test]
    fn guard_export_overwrite_protects_existing_translations() {
        use rexult_data::game::GameKind;
        use rexult_data::translation::{Entry, TranslationFile};
        let path = std::env::temp_dir().join(format!("rexult-export-guard-{}.json", std::process::id()));
        let tr = TranslationFile::new(GameKind::BlackGate, vec![Entry { key: "k".into(), source: "src".into(), target: "譯文".into(), roles: vec![] }]);
        tr.save(&path).unwrap();
        assert!(super::guard_export_overwrite(&path, false, false, GameKind::BlackGate).is_err());
        assert!(super::guard_export_overwrite(&path, true, false, GameKind::SerpentIsle).is_err());
        assert!(super::guard_export_overwrite(&path, true, false, GameKind::BlackGate).unwrap().is_some());
        assert!(super::guard_export_overwrite(&path, false, true, GameKind::BlackGate).unwrap().is_none());
        // 既有檔案 JSON 損毀時，未加 --force 必須拒絕覆寫。
        std::fs::write(&path, b"{ \"broken\": , }").unwrap();
        assert!(super::guard_export_overwrite(&path, false, false, GameKind::BlackGate).is_err());
        assert!(super::guard_export_overwrite(&path, false, true, GameKind::BlackGate).unwrap().is_none());
        let _ = std::fs::remove_file(&path);
    }
}
