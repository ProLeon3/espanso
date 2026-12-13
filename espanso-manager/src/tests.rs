use super::*;
use crate::{
    model::{self, Change},
    yaml::Document,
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
        .edit(0, "trigger", ":b".into(), "第一行\n第二行")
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
        .edit(0, "trigger", ":x".into(), "x")
        .unwrap();
    let added = Document::new(&updated)
        .unwrap()
        .add("trigger", ":c".into(), "c")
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
            .add("trigger", ":c".into(), "c")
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
            .add("trigger", ":b".into(), "b")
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
        .add("trigger", ":c".into(), text)
        .unwrap();
    let edited = Document::new(&saved)
        .unwrap()
        .edit(0, "triggers", json_list(&[":c", ":d\u{85}"]), text)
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
