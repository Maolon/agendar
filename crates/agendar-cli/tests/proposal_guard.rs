use agendar_cli::hooks::{asks_human, mail_reply_needs_ask};

#[test]
fn inline_chinese_proposals_need_an_ask() {
    assert!(mail_reply_needs_ask(
        "如需优化（例如：① 卡片补显 t1g0；② 降级静音；③ 缩短 TTL），直接回复方案偏好即可立刻派发修改。"
    ));
    for message in [
        "已完成排查。\n\n直接回复选择即可，我马上处理。",
        "两种做法都可行，你倾向哪个？",
        "方案 A：保留旧接口；方案 B：直接迁移。请选一个。",
        "方案A 更快，方案B 更稳，你偏好哪种",
        "選項 1 保留，選項 2 刪除，傾向哪個方案",
        "要不要我顺手把旧接口也删掉？\n\n测试全绿。",
        "修好了。按哪种方式发布",
        "改完了，回复方案编号我就派发。",
        "已经拆好两个版本，你希望采用哪一个",
    ] {
        assert!(mail_reply_needs_ask(message), "{message}");
    }
}

#[test]
fn inline_english_proposals_need_an_ask() {
    for message in [
        "Should I go with Option A or Option B?",
        "Let me know which approach you prefer.",
        "Pick one: option 1 or option 2",
        "Two ways forward:\nA) keep the cache\nB) drop it\nWhich do you prefer.",
        "Would you like me to also migrate the old rows?\n\nEverything else is done.",
        "Option A is faster, option B is safer. Reply with your preference.",
        "We need to choose between a queue and a cron job.",
        "A) ship it today\nB) wait for the review\nReply A or B.",
        "Two paths:\nA. keep the cache\nB. drop it\nLet me know.",
        "A) keep the cache B) drop it — A or B?",
    ] {
        assert!(mail_reply_needs_ask(message), "{message}");
    }
}

#[test]
fn status_reports_root_causes_and_code_pass() {
    for message in [
        "已完成并合入 commit abc123，测试 692/692 全绿。",
        "已完成并合入 commit abc123，1. 修复 A 2. 修复 B。",
        "已定位根因：\n1. 原因一\n2. 原因二",
        "已完成修复：\n- ① 修复了 A\n- ② 修复了 B",
        "Fixed in abc123. All 692 tests pass.",
        "Root cause:\n1. the cache was full\n2. the retry never fired\n\nBoth fixed.",
        "Why did it fail? The cache was full.\n\nFixed it; all green.",
        "不再需要我手动处理，已自动迁移。",
        "Updated the schema (see the diff) and the web view (b) now loads.",
        "Ran the option assessment; option analysis attached.",
        "Done:\nA. fixed the cache\nB. fixed the retry\nAll green.",
        "Here is the fix:\n\n```rust\nlet value = parse(input)?;\n// Option A or Option B?\n```",
        "Changed `Option<A>` handling; `which?` stays.",
        "",
        "```\nshould i?\n```",
    ] {
        assert!(!mail_reply_needs_ask(message), "{message}");
    }
}

#[test]
fn the_stop_hook_detector_keeps_its_contract() {
    assert!(asks_human(
        "Built and tested.\n\nShould I delete the build cache?"
    ));
    assert!(asks_human("全部完成。\n\n要不要现在安装？"));
    assert!(asks_human("修好了。\n\n要我顺手发布吗"));
    assert!(!asks_human("Built and tested. Everything passes."));
    assert!(!asks_human("已迁移完成，不需要我再动手。"));
}
