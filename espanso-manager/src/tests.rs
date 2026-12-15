use super::*;
use crate::{
    model::{self, Change},
    yaml::{Body, Document},
};
use espanso_config::config::AppProperties;
use serde_json::Value;
use std::fs;
use tempfile::TempDir;

const BASE: &str = include_str!("../../espanso/src/res/config/base.yml");
const DEFAULT: &str = include_str!("../../espanso/src/res/config/default.yml");

fn setup() -> (TempDir, Store) {
    let dir = TempDir::new().unwrap();
    for (name, data) in [("config/default.yml", DEFAULT), ("match/base.yml", BASE)] {
        let path = dir.path().join(name);
        fs::create_dir(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    let store = Store::new(dir.path()).unwrap();
    (dir, store)
}

// 普通短语的展开内容。
fn plain(text: &str) -> Body<'_> {
    Body {
        key: "replace",
        text,
        fields: None,
    }
}

fn request(store: &Store, path: &str, mut action: Value) -> Change {
    action["path"] = json!(path);
    for file in store.state().unwrap()["files"].as_array().unwrap() {
        if file["path"] == path {
            action["revision"] = file["revision"].clone();
        }
    }
    serde_json::from_value(action).unwrap()
}

#[test]
fn preserves_original_examples_and_restores_exact_bytes() {
    let (dir, store) = setup();
    let path = "match/base.yml";
    let action = json!({"action":"save","index":0,"triggers":[":你好",":hello"],"replace":"你好，世界！\n第二行"});
    store.change(request(&store, path, action)).unwrap();
    let state = store.state().unwrap();
    let entries = &state["files"][0]["entries"];
    assert_eq!(entries[0]["replace"], "你好，世界！\n第二行");
    assert_eq!(entries[1]["editable"], false);
    assert_eq!(entries[2]["editable"], false);
    let changed = fs::read_to_string(dir.path().join(path)).unwrap();
    assert!(changed.ends_with(BASE.split_once("Hi there!\"").unwrap().1));
    let backup = &state["backups"][0]["backup"];
    store
        .change(request(
            &store,
            path,
            json!({"action":"restore","backup":backup}),
        ))
        .unwrap();
    assert_eq!(fs::read_to_string(dir.path().join(path)).unwrap(), BASE);
    assert_eq!(
        store.state().unwrap()["backups"].as_array().unwrap().len(),
        2
    );
}

#[test]
fn edits_bom_crlf_inline_comments_and_multiline_text() {
    let raw = "\u{feff}# 保留\r\nmatches:\r\n  - trigger: ':a' # 热键\r\n    replace: |- # 说明\r\n      旧内容\r\n      还有一行\r\n    label: 原名\r\n  # 日期\r\n  - trigger: ':d'\r\n    replace: '{{date}}'\r\n";
    let result = Document::new(raw)
        .unwrap()
        .edit(0, "trigger", ":b".into(), &plain("第一行\n第二行"))
        .unwrap();
    assert!(result.starts_with("\u{feff}# 保留\r\nmatches:\r\n  - trigger: \":b\" # 热键\r\n"));
    assert!(result.contains("# 说明"));
    assert!(result.ends_with(raw.split_once("还有一行").unwrap().1));
    assert!(!result.replace("\r\n", "").contains('\n'));
}

#[test]
fn manages_empty_files_and_detects_stale_edits() {
    let (dir, store) = setup();
    let path = "match/常用语.yaml";
    store
        .change(request(&store, path, json!({"action":"create"})))
        .unwrap();
    let save = json!({"action":"save","triggers":[":a"], "replace":"hello # 一"});
    let stale = request(&store, path, save.clone());
    store.change(request(&store, path, save.clone())).unwrap();
    assert!(store.change(stale).is_err());
    assert!(store.change(request(&store, path, save)).is_err());
    assert!(store
        .change(request(&store, path, json!({"action":"remove_file"})))
        .is_err());
    store
        .change(request(&store, path, json!({"action":"delete","index":0})))
        .unwrap();
    assert!(store.state().unwrap()["files"][1]["entries"]
        .as_array()
        .unwrap()
        .is_empty());
    store
        .change(request(&store, path, json!({"action":"remove_file"})))
        .unwrap();
    assert!(!dir.path().join(path).exists());
    let id = &store.state().unwrap()["backups"][0]["backup"];
    store
        .change(request(
            &store,
            path,
            json!({"action":"restore","backup":id}),
        ))
        .unwrap();
    assert!(dir.path().join(path).exists());
}

#[test]
fn validates_with_real_loader_and_scopes_windows_app() {
    let (dir, store) = setup();
    let path = "config/default.yml";
    store.change(request(&store,path,json!({"action":"settings","values":{"toggle_key":"CTRL","clipboard_threshold":43,"auto_restart":true}}))).unwrap();
    let app = "config/editor.yml";
    store
        .change(request(
            &store,
            app,
            json!({"action":"settings","values":{"enable":false},"application":"Notepad.exe"}),
        ))
        .unwrap();
    store
        .change(request(
            &store,
            "match/base.yml",
            json!({"action":"save","triggers":[":hello"],"replace":"你好，世界！"}),
        ))
        .unwrap();
    let (config, matches, warnings) = espanso_config::load(dir.path()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let active = |exec| {
        config.active(&AppProperties {
            exec: Some(exec),
            title: None,
            class: None,
        })
    };
    assert!(!active(r"C:\Windows\notepad.EXE").enable());
    assert!(!active("notepad.exe").enable());
    assert!(active("mynotepad.exe").enable());
    assert!(active("notepadXexe").enable());
    assert_eq!(active("notepad.exe").clipboard_threshold(), 43);
    assert_eq!(
        matches.query(config.default().match_paths()).matches.len(),
        4
    );
    store
        .change(request(
            &store,
            app,
            json!({"action":"settings","values":{"enable":null}}),
        ))
        .unwrap();
    let (config, _, _) = espanso_config::load(dir.path()).unwrap();
    assert!(config
        .active(&AppProperties {
            exec: Some("notepad.exe"),
            title: None,
            class: None
        })
        .enable());
}

#[test]
fn refuses_invalid_input_and_advanced_rules_without_writing() {
    let (dir, store) = setup();
    let base = "match/base.yml";
    for action in [
        json!({"action":"delete","index":1}),
        json!({"action":"save","index":2,"triggers":["a"],"replace":"bad"}),
        json!({"action":"save","triggers":[" "],"replace":"bad"}),
        json!({"action":"save","triggers":["a"],"replace":"{{cmd}}"}),
    ] {
        assert!(store.change(request(&store, base, action)).is_err());
    }
    for invalid in [
        json!({"toggle_key":"XYZ"}),
        json!({"backend":"unknown"}),
        json!({"clipboard_threshold":-1}),
        json!({"includes":["*"]}),
    ] {
        assert!(store
            .change(request(
                &store,
                "config/default.yml",
                json!({"action":"settings","values":invalid})
            ))
            .is_err());
    }
    assert_eq!(fs::read_to_string(dir.path().join(base)).unwrap(), BASE);
    assert_eq!(
        fs::read_to_string(dir.path().join("config/default.yml")).unwrap(),
        DEFAULT
    );
    assert_eq!(store.state().unwrap()["backups"], json!([]));
}

#[test]
fn confines_paths_and_restore_to_config() {
    let (_dir, store) = setup();
    for path in [
        "../x.yml",
        "match/../bad.yml",
        "match/C:/bad.yml",
        "match/..\\bad.yml",
        "match/packages/a.yml",
        "match/CON.yml",
        "match/test.txt",
        "config/sub/a.yml",
        "/tmp/x.yml",
    ] {
        assert!(store
            .change(request(&store, path, json!({"action":"create"})))
            .is_err());
    }
    assert!(store
        .change(request(
            &store,
            "match/base.yml",
            json!({"action":"restore","backup":"../1"})
        ))
        .is_err());
    #[cfg(unix)]
    {
        let outside = TempDir::new().unwrap();
        std::os::unix::fs::symlink(outside.path(), _dir.path().join("match/link")).unwrap();
        assert!(store
            .change(request(
                &store,
                "match/link/test.yml",
                json!({"action":"create"})
            ))
            .is_err());
        assert!(!outside.path().join("test.yml").exists());
    }
}

#[test]
fn handles_flow_style_and_standalone_comments() {
    let source = "matches: [{trigger: ':a', replace: 'a'}, {trigger: ':b', replace: 'b'}] # 备注\n";
    let updated = Document::new(source)
        .unwrap()
        .edit(0, "trigger", ":x".into(), &plain("x"))
        .unwrap();
    let added = Document::new(&updated)
        .unwrap()
        .add("trigger", ":c".into(), &plain("c"))
        .unwrap();
    let removed = Document::new(&added).unwrap().delete(1).unwrap();
    assert!(removed.ends_with("] # 备注\n"));
    assert_eq!(
        model::describe("match/t.yml", &removed).unwrap()["entries"][1]["replace"],
        "c"
    );
    for input in [
        "",
        "# 文件\n",
        "global_vars: []\n",
        "matches: []\n",
        "matches:\n",
    ] {
        Document::new(input)
            .unwrap()
            .add("trigger", ":c".into(), &plain("c"))
            .unwrap();
    }
}

#[test]
fn changing_one_setting_keeps_comments_and_unrelated_options() {
    let raw = "\u{feff}# 示例\r\nbackend: Auto # 保持\r\nclipboard_threshold: 100 # 数量\r\nextra_includes: ['../custom.yml']\r\n";
    let edited = Document::new(raw)
        .unwrap()
        .settings(&[("clipboard_threshold".into(), 45.into())])
        .unwrap();
    assert_eq!(edited, raw.replace("100", "45"));
}

#[test]
fn refuses_writes_when_backup_fails_and_restores_a_damaged_file() {
    let (dir, store) = setup();
    let path = "match/base.yml";
    let action = json!({"action":"save","index":0,"triggers":[":ok"],"replace":"你好"});
    let blocked = dir.path().join(BACKUPS).join("match");
    fs::create_dir(blocked.parent().unwrap()).unwrap();
    fs::write(&blocked, "此处无法创建目录").unwrap();
    assert!(store.change(request(&store, path, action.clone())).is_err());
    assert_eq!(fs::read_to_string(dir.path().join(path)).unwrap(), BASE);
    fs::remove_file(blocked).unwrap();
    store.change(request(&store, path, action)).unwrap();
    let backup = store.state().unwrap()["backups"][0]["backup"].clone();
    fs::write(dir.path().join(path), "matches: [").unwrap();
    let state = store.state().unwrap();
    assert!(state["files"][0]["error"].is_string());
    store
        .change(request(
            &store,
            path,
            json!({"action":"restore","backup":backup}),
        ))
        .unwrap();
    assert_eq!(fs::read_to_string(dir.path().join(path)).unwrap(), BASE);
}

#[test]
fn nested_file_cycles_and_foreign_edits() {
    let (dir, store) = setup();
    let path = "match/team/replies.yml";
    fs::create_dir(dir.path().join("match/team")).unwrap();
    store
        .change(request(&store, path, json!({"action":"create"})))
        .unwrap();
    let save = json!({"action":"save","triggers":[":r"],"replace":"# 第一行\n中文\"引号\""});
    let remove = json!({"action":"delete","index":0});
    for _ in 0..3 {
        store.change(request(&store, path, save.clone())).unwrap();
        store.change(request(&store, path, remove.clone())).unwrap();
    }
    let raw = fs::read_to_string(dir.path().join(path)).unwrap();
    assert!(raw.lines().count() <= 2);
    let stale = request(&store, path, save);
    fs::write(dir.path().join(path), "# 外部修改").unwrap();
    assert!(store.change(stale).is_err());
    assert_eq!(
        fs::read_to_string(dir.path().join(path)).unwrap(),
        "# 外部修改"
    );
}

#[test]
fn empties_and_refills_unindented_lists() {
    // 列表项与 matches 同列时，删空后的 [] 需要补缩进才能再次解析。
    for newline in ["\n", "\r\n"] {
        let raw = "matches:\n- trigger: ':a'\n  replace: a\n".replace('\n', newline);
        let emptied = Document::new(&raw).unwrap().delete(0).unwrap();
        assert_eq!(emptied, format!("matches:{newline}  []{newline}"));
        let refilled = Document::new(&emptied)
            .unwrap()
            .add("trigger", ":b".into(), &plain("b"))
            .unwrap();
        let entries = &model::describe("match/t.yml", &refilled).unwrap()["entries"];
        assert_eq!(entries[0]["triggers"], json!([":b"]));
    }
}

#[test]
fn keeps_pasted_control_characters() {
    // 这些字符不能原样写入 YAML，保存后读回的内容必须和输入完全一致。
    let text = "a\u{7f}b\u{85}c\u{9f}d\u{2028}e\u{feff}f\u{fffe}g\t\u{1b}😀";
    let saved = Document::new("matches: []\n")
        .unwrap()
        .add("trigger", ":c".into(), &plain(text))
        .unwrap();
    let edited = Document::new(&saved)
        .unwrap()
        .edit(0, "triggers", json_list(&[":c", ":d\u{85}"]), &plain(text))
        .unwrap();
    for raw in [saved, edited] {
        assert_eq!(
            model::describe("match/t.yml", &raw).unwrap()["entries"][0]["replace"],
            text
        );
    }
}

fn json_list(items: &[&str]) -> serde_norway::Value {
    serde_norway::to_value(items).unwrap()
}

#[test]
fn restores_over_unreadable_file_and_into_removed_folder() {
    let (dir, store) = setup();
    let path = "match/team/replies.yml";
    let file = dir.path().join(path);
    fs::create_dir(file.parent().unwrap()).unwrap();
    fs::write(&file, "matches: []\n").unwrap();
    let save = json!({"action":"save","triggers":[":r"],"replace":"回复"});
    store.change(request(&store, path, save.clone())).unwrap();
    // 模拟被其他编辑器存成非 UTF-8 编码：页面报错并拒绝编辑，但仍可恢复。
    let damaged = b"matches: \xff\xfe";
    fs::write(&file, damaged).unwrap();
    let state = store.state().unwrap();
    let files = state["files"].as_array().unwrap();
    let broken = files.iter().find(|f| f["path"] == path).unwrap();
    assert!(broken["error"].is_string() && broken["revision"].is_string());
    assert!(store.change(request(&store, path, save)).is_err());
    assert_eq!(fs::read(&file).unwrap(), damaged);
    // 目前唯一的备份是第一次保存前的空文件。
    let backups = state["backups"].as_array().unwrap();
    assert_eq!(backups.len(), 1);
    let restore = json!({"action":"restore","backup":backups[0]["backup"]});
    store
        .change(request(&store, path, restore.clone()))
        .unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"matches: []\n");
    // 损坏的内容按原字节进了备份，之后还能找回。
    let state = store.state().unwrap();
    let stamp = state["backups"][0]["backup"].as_str().unwrap();
    let kept = dir.path().join(BACKUPS).join(format!("{path}.{stamp}.bak"));
    assert_eq!(fs::read(kept).unwrap(), damaged);

    // 整个目录被删除后，恢复操作会补建目录。
    fs::remove_dir_all(file.parent().unwrap()).unwrap();
    store.change(request(&store, path, restore)).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"matches: []\n");
}

// 表单短语：replace 是模板，form 列出多行字段。
fn form_save(index: Option<usize>, layout: &str, multiline: &[&str]) -> Value {
    let mut action =
        json!({"action":"save","triggers":[":xq"],"replace":layout,"form":{"multiline":multiline}});
    if let Some(i) = index {
        action["index"] = json!(i);
    }
    action
}

fn entry(store: &Store, path: &str, index: usize) -> Value {
    let state = store.state().unwrap();
    let file = state["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == path)
        .unwrap()
        .clone();
    file["entries"][index].clone()
}

#[test]
fn saves_form_phrases_that_espanso_loads() {
    use espanso_config::matches::{MatchEffect, Value as Param};
    let (dir, store) = setup();
    let path = "match/base.yml";
    let layout = "我想做的是[[想法]]。请通过访谈把它整理成一份能交给别人直接执行的需求书。";
    store
        .change(request(&store, path, form_save(None, layout, &["想法"])))
        .unwrap();
    let saved = entry(&store, path, 3);
    assert_eq!(saved["editable"], true);
    assert_eq!(saved["replace"], layout);
    assert_eq!(saved["form"], json!({"multiline":["想法"]}));

    // 用真实加载器确认：展开内容引用表单变量，表单窗口拿到模板和多行设置。
    let (config, matches, warnings) = espanso_config::load(dir.path()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let set = matches.query(config.default().match_paths());
    let item = set
        .matches
        .iter()
        .find(|m| m.cause.as_trigger().is_some_and(|t| t.triggers == [":xq"]))
        .unwrap();
    let MatchEffect::Text(effect) = &item.effect else {
        panic!("表单短语应当展开为文本");
    };
    assert_eq!(
        effect.replace,
        "我想做的是{{form1.想法}}。请通过访谈把它整理成一份能交给别人直接执行的需求书。"
    );
    let var = &effect.vars[0];
    assert_eq!(var.var_type, "form");
    assert_eq!(var.params["layout"], Param::String(layout.into()));
    let fields = var.params["fields"].as_object().unwrap();
    let options = fields["想法"].as_object().unwrap();
    assert_eq!(options["multiline"], Param::Bool(true));
}

#[test]
fn switches_between_text_and_form_with_minimal_changes() {
    let (dir, store) = setup();
    let path = "match/base.yml";
    let file = dir.path().join(path);
    // 普通短语改成表单：只改字段名和内容，并在模板后补上 form_fields。
    store
        .change(request(
            &store,
            path,
            form_save(Some(0), "你好，[[名字]]！\n[[备注]]", &["备注"]),
        ))
        .unwrap();
    let raw = fs::read_to_string(&file).unwrap();
    assert!(raw.contains(
        "  - trigger: \":xq\"\n    form: \"你好，[[名字]]！\\n[[备注]]\"\n    form_fields: {\"备注\":{\"multiline\":true}}\n"
    ));
    assert!(raw.ends_with(BASE.split_once("Hi there!\"").unwrap().1));
    assert_eq!(
        entry(&store, path, 0)["form"],
        json!({"multiline":["备注"]})
    );

    // 取消全部多行后，form_fields 整行删除。
    store
        .change(request(
            &store,
            path,
            form_save(Some(0), "你好，[[名字]]！", &[]),
        ))
        .unwrap();
    let raw = fs::read_to_string(&file).unwrap();
    assert!(!raw.contains("form_fields"));
    assert!(raw.contains("    form: \"你好，[[名字]]！\"\n"));
    assert_eq!(entry(&store, path, 0)["form"], json!({"multiline":[]}));

    // 改回普通短语。
    store
        .change(request(
            &store,
            path,
            json!({"action":"save","index":0,"triggers":[":xq"],"replace":"你好"}),
        ))
        .unwrap();
    let saved = entry(&store, path, 0);
    assert_eq!(saved["form"], Value::Null);
    assert_eq!(saved["replace"], "你好");
    let (_, _, warnings) = espanso_config::load(dir.path()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn keeps_original_form_fields_when_options_are_unchanged() {
    for nl in ["\n", "\r\n"] {
        let raw = "matches:\n  - trigger: ':f'\n    form: |\n      [[a]] [[b]]\n    form_fields:\n      a:\n        multiline: true # 多行\n      b: {multiline: false}\n    label: 示例\n".replace('\n', nl);
        let path = "match/t.yml";
        let view = model::describe(path, &raw).unwrap();
        assert_eq!(view["entries"][0]["form"], json!({"multiline":["a"]}));
        let action = |layout: &str, multiline: &[&str]| -> model::Action {
            let mut value = form_save(Some(0), layout, multiline);
            value["triggers"] = json!([":f"]);
            serde_json::from_value(value).unwrap()
        };
        let edit = |layout, multiline| {
            model::update(path, Some(&raw), action(layout, multiline))
                .unwrap()
                .unwrap()
        };
        let head = format!("matches:{nl}  - trigger: ':f'{nl}    form: \"[[a]] [[b]]\"{nl}");
        // 只改模板：form_fields 原样保留，包括注释和 b 的写法。
        let edited = edit("[[a]] [[b]]", &["a"]);
        assert_eq!(
            edited,
            format!(
                "{head}{}",
                raw.split_once("[[b]]")
                    .unwrap()
                    .1
                    .trim_start_matches(['\r', '\n'])
            )
        );
        // 改了多行设置：新值紧跟在冒号后，原注释和其他字段保留。
        assert_eq!(
            edit("[[a]] [[b]]", &["b", "a"]),
            format!("{head}    form_fields: {{\"a\":{{\"multiline\":true}},\"b\":{{\"multiline\":true}}}} # 多行{nl}    label: 示例{nl}")
        );
        // 不再需要多行字段时，整段 form_fields 删除，其中的注释保留。
        assert_eq!(
            edit("[[a]] [[b]]", &[]),
            format!("{head}    # 多行{nl}    label: 示例{nl}")
        );
    }
}

#[test]
fn edits_forms_in_flow_style() {
    let source = "matches: [{trigger: ':a', replace: 'a'}, {trigger: ':b', replace: 'b'}] # 备注\n";
    let action = |multiline: &[&str]| -> model::Action {
        let mut value = form_save(Some(1), "[[x]]", multiline);
        value["triggers"] = json!([":b"]);
        serde_json::from_value(value).unwrap()
    };
    let path = "match/t.yml";
    let form = model::update(path, Some(source), action(&["x"]))
        .unwrap()
        .unwrap();
    assert_eq!(
        form,
        "matches: [{trigger: ':a', replace: 'a'}, {trigger: ':b', form: \"[[x]]\", form_fields: {\"x\":{\"multiline\":true}}}] # 备注\n"
    );
    let single = model::update(path, Some(&form), action(&[]))
        .unwrap()
        .unwrap();
    assert_eq!(
        model::describe(path, &single).unwrap()["entries"][1]["form"],
        json!({"multiline":[]})
    );
    assert!(single.ends_with("] # 备注\n") && !single.contains("form_fields"));
    // 新增的表单短语同样写成行内格式。
    let added = Document::new(&single)
        .unwrap()
        .add(
            "trigger",
            ":c".into(),
            &Body {
                key: "form",
                text: "[[y]]",
                fields: None,
            },
        )
        .unwrap();
    assert_eq!(
        model::describe(path, &added).unwrap()["entries"][2]["form"],
        json!({"multiline":[]})
    );
}

#[test]
fn refuses_unsupported_forms_without_writing() {
    let (dir, store) = setup();
    let base = "match/base.yml";
    for (layout, multiline) in [
        ("没有字段", &[][..]),
        ("[[a b]]", &[]),
        ("[[ a ]]", &[]),
        ("[[a.b]]", &[]),
        ("[[\na]]", &[]),
        ("[[a]] {{date}}", &[]),
        ("[[a]]", &["b"]),
    ] {
        let action = form_save(None, layout, multiline);
        assert!(
            store.change(request(&store, base, action)).is_err(),
            "{layout:?}"
        );
    }
    assert_eq!(fs::read_to_string(dir.path().join(base)).unwrap(), BASE);
    assert_eq!(store.state().unwrap()["backups"], json!([]));

    // 选择框、默认值、同时写了 replace 等写法只读。
    let path = "match/t.yml";
    for row in [
        "{trigger: ':f', form: '[[a]]', form_fields: {a: {type: choice, values: [x, y]}}}",
        "{trigger: ':f', form: '[[a]]', form_fields: {a: {default: x}}}",
        "{trigger: ':f', form: '[[a]]', form_fields: {b: {multiline: true}}}",
        "{trigger: ':f', form: '[[a]]', replace: 'x'}",
        "{trigger: ':f', replace: 'x', form_fields: {}}",
    ] {
        let raw = format!("matches: [{row}]\n");
        let view = model::describe(path, &raw).unwrap();
        assert_eq!(view["entries"][0]["editable"], false, "{row}");
        assert_eq!(view["entries"][0]["form"], Value::Null, "{row}");
    }
}
