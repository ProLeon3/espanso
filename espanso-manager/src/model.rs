//! 对外只提供明确支持的操作，浏览器不能提交整份 YAML 或可执行脚本。
use crate::yaml::{Body, Document};
use anyhow::{bail, ensure, Context, Result};
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value as Json};
use serde_norway::{Mapping, Value};
use std::{
    collections::{BTreeMap, HashSet},
    sync::LazyLock,
};

#[derive(Deserialize)]
pub struct Change {
    pub path: String,
    pub revision: Option<String>,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Create,
    Save {
        index: Option<usize>,
        triggers: Vec<String>,
        // 普通短语的展开内容；表单短语的模板，其中用 [[名称]] 标出要填写的位置。
        replace: String,
        // 有值时保存为表单短语。
        form: Option<Form>,
    },
    Delete {
        index: usize,
    },
    Settings {
        values: BTreeMap<String, Json>,
        application: Option<String>,
    },
    RemoveFile,
    Restore {
        backup: String,
    },
}

// 只支持文本字段的单行、多行两种输入框；默认值、选择框等写法仍在原文件中编辑。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Form {
    #[serde(default)]
    pub multiline: Vec<String>,
}

// Espanso 加载器把 [[名称]] 换成变量（名称中可以有空白和 .子名），表单窗口则把
// 同一行内任意 [[...]] 都当作输入框。两边识别的范围不同，所以都要检查。
static WINDOW_FIELD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[(.*?)\]\]").unwrap());
static LOADER_FIELD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[\[\s*\w+(?:\.\w+)?\s*\]\]").unwrap());
// 两边都能正确对应的写法：[[ 与 ]] 之间只有文字、数字和下划线。
static FIELD_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[\[(\w+)\]\]$").unwrap());

const COMMON: &[&str] = &[
    "enable",
    "backend",
    "clipboard_threshold",
    "preserve_clipboard",
    "undo_backspace",
];
const GLOBAL: &[&str] = &["toggle_key", "auto_restart", "show_notifications"];
const FILTERS: &[&str] = &["filter_exec", "filter_class", "filter_title", "filter_os"];

pub fn is_global(path: &str) -> bool {
    matches!(
        path.to_ascii_lowercase().as_str(),
        "config/default.yml" | "config/default.yaml"
    )
}

pub fn validate(path: &str, raw: &str) -> Result<()> {
    if path.starts_with("match/") {
        espanso_config::matches::validate_yaml(raw).context("规则校验失败")?;
    } else {
        espanso_config::config::validate_yaml(raw).context("设置校验失败")?;
    }
    Ok(())
}

fn check_setting(key: &str, val: &Json, global: bool) -> Result<()> {
    ensure!(
        COMMON.contains(&key) || global && GLOBAL.contains(&key),
        "不支持此设置项 {key}"
    );
    // 应用设置中的 null 表示取消覆盖，重新使用全局值。
    if val.is_null() && !global {
        return Ok(());
    }
    let valid = match key {
        "backend" => matches!(val.as_str(), Some("Clipboard" | "Inject" | "Auto")),
        "clipboard_threshold" => val.as_u64().is_some_and(|n| u32::try_from(n).is_ok()),
        "toggle_key" => {
            let key = val.as_str().unwrap_or_default();
            let key_base = key
                .strip_prefix("LEFT_")
                .or_else(|| key.strip_prefix("RIGHT_"))
                .unwrap_or(key);
            key == "OFF" || matches!(key_base, "CTRL" | "SHIFT" | "ALT" | "CMD" | "META")
        }
        _ => val.is_boolean(),
    };
    ensure!(valid, "设置值无效，请检查 {key}");
    Ok(())
}

fn triggers_of(row: &Value) -> Vec<&str> {
    if let Some(trigger) = row["trigger"].as_str() {
        vec![trigger]
    } else {
        row["triggers"]
            .as_sequence()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    }
}

/// 按出现顺序返回表单模板中的字段名，重复的只保留一个。
fn form_fields(layout: &str) -> Result<Vec<String>> {
    ensure!(!layout.contains("{{"), "含变量的动态内容请在原文件中编辑");
    let mut names: Vec<String> = vec![];
    for tag in WINDOW_FIELD
        .find_iter(layout)
        .chain(LOADER_FIELD.find_iter(layout))
    {
        let caps = FIELD_TAG.captures(tag.as_str()).with_context(|| {
            format!(
                "{} 不是有效的字段，名称只能包含文字、数字和下划线",
                tag.as_str().replace(['\r', '\n'], " ")
            )
        })?;
        if !names.iter().any(|name| name == &caps[1]) {
            names.push(caps[1].to_owned());
        }
    }
    ensure!(!names.is_empty(), "表单至少需要一个字段，例如 [[想法]]");
    Ok(names)
}

/// 页面能编辑的表单短语返回多行字段的列表，其他写法返回 None。
fn form_of(row: &Value) -> Option<Vec<String>> {
    let names = form_fields(row.get("form")?.as_str()?).ok()?;
    let mut multiline = HashSet::new();
    if let Some(fields) = row.get("form_fields") {
        for (name, options) in fields.as_mapping()? {
            let name = name.as_str().filter(|n| names.iter().any(|f| f == n))?;
            for (key, val) in options.as_mapping()? {
                if key.as_str()? != "multiline" {
                    return None;
                }
                if val.as_bool()? {
                    multiline.insert(name);
                }
            }
        }
    }
    Some(
        names
            .iter()
            .filter(|n| multiline.contains(n.as_str()))
            .cloned()
            .collect(),
    )
}

// 有脚本、变量、复杂表单或未知扩展字段时只展示摘要，禁止覆盖和删除。
fn editable(row: &Value) -> bool {
    let triggers = triggers_of(row);
    row.as_mapping().is_some_and(|m| {
        m.keys().all(|key| {
            matches!(
                key.as_str(),
                Some(
                    "trigger"
                        | "triggers"
                        | "replace"
                        | "form"
                        | "form_fields"
                        | "label"
                        | "search_terms"
                        | "word"
                        | "left_word"
                        | "right_word"
                        | "propagate_case"
                        | "uppercase_style"
                        | "force_clipboard"
                        | "force_mode"
                )
            )
        })
    }) && row.get("trigger").is_some() != row.get("triggers").is_some()
        && !triggers.is_empty()
        && row["triggers"]
            .as_sequence()
            .is_none_or(|list| list.len() == triggers.len())
        // 普通短语和表单短语二选一。Espanso 遇到 replace 时会忽略表单相关字段。
        && match (row.get("replace"), row.get("form")) {
            (Some(text), None) => {
                row.get("form_fields").is_none() && text.as_str().is_some_and(|s| !s.contains("{{"))
            }
            (None, Some(_)) => form_of(row).is_some(),
            _ => false,
        }
}

fn rows(data: &Value) -> &[Value] {
    data["matches"].as_sequence().map_or(&[], Vec::as_slice)
}

fn removable(path: &str, data: &Value) -> bool {
    if is_global(path) {
        return false;
    }
    if path.starts_with("match/") {
        return !matches!(path, "match/base.yml" | "match/base.yaml")
            && rows(data).is_empty()
            && data
                .as_mapping()
                .is_some_and(|m| m.keys().all(|k| k == "matches"));
    }
    data.as_mapping().is_some_and(|m| {
        m.keys().all(|k| {
            k.as_str()
                .is_some_and(|name| COMMON.contains(&name) || name == "filter_exec")
        })
    }) && data["filter_exec"].is_string()
}

pub fn describe(path: &str, raw: &str) -> Result<Json> {
    validate(path, raw)?;
    let doc = Document::new(raw)?;
    let mut view = json!({"removable": removable(path, &doc.data)});
    if path.starts_with("match/") {
        view["entries"] = Json::Array(
            rows(&doc.data)
                .iter()
                .map(|row| {
                    let triggers = triggers_of(row);
                    let summary = ["replace", "form", "markdown", "html", "image_path"]
                        .into_iter()
                        .find_map(|key| row[key].as_str())
                        .unwrap_or_default();
                    let editable = editable(row);
                    // 可编辑的表单短语附带多行字段，页面据此还原表单设置。
                    let form = editable
                        .then(|| form_of(row))
                        .flatten()
                        .map(|multiline| json!({"multiline": multiline}));
                    json!({"triggers": triggers, "replace": summary, "label": row["label"].as_str(),
                "regex": row["regex"].as_str(), "editable": editable, "form": form})
                })
                .collect(),
        );
    } else {
        let mut values = json!({});
        for &name in COMMON.iter().chain(GLOBAL).chain(FILTERS) {
            if let Some(val) = doc.data.get(name) {
                values[name] = serde_json::to_value(val)?;
            }
        }
        view["values"] = values;
        view["global"] = json!(is_global(path));
    }
    Ok(view)
}

fn verify_row(data: &Value, index: usize) -> Result<()> {
    ensure!(
        rows(data).get(index).is_some_and(editable),
        "这条规则为只读或已被删除"
    );
    Ok(())
}

pub fn update(path: &str, old: Option<&str>, action: Action) -> Result<Option<String>> {
    let is_match = path.starts_with("match/");
    let doc = Document::new(old.unwrap_or_default())?;
    let result = match action {
        Action::Create if is_match && old.is_none() => "matches: []\n".to_owned(),
        Action::Save {
            index,
            triggers,
            replace,
            form,
        } if is_match && old.is_some() => {
            ensure!(
                !triggers.is_empty()
                    && triggers
                        .iter()
                        .all(|s| !s.trim().is_empty() && !s.contains(['\n', '\r', '\0'])),
                "请填写有效的触发词"
            );
            let unique: HashSet<_> = triggers.iter().map(String::as_str).collect();
            ensure!(unique.len() == triggers.len(), "触发词有重复");
            ensure!(
                !replace.is_empty() && !replace.contains('\0'),
                "请填写替换内容"
            );
            ensure!(!replace.contains("{{"), "含变量的动态内容请在原文件中编辑");
            if let Some(i) = index {
                verify_row(&doc.data, i)?;
            }
            let body = match form {
                None => Body {
                    key: "replace",
                    text: &replace,
                    fields: None,
                },
                Some(Form { multiline }) => {
                    let names = form_fields(&replace)?;
                    for name in &multiline {
                        ensure!(names.contains(name), "表单中没有字段 [[{name}]]");
                    }
                    // 多行设置没变时沿用原来的 form_fields，避免改写原文件中的写法。
                    let previous = index.map(|i| &rows(&doc.data)[i]);
                    let fields = match previous {
                        Some(row)
                            if form_of(row).is_some_and(|old| {
                                old.iter().collect::<HashSet<_>>() == multiline.iter().collect()
                            }) =>
                        {
                            row.get("form_fields").cloned()
                        }
                        _ => {
                            let mut fields = Mapping::new();
                            for name in names.iter().filter(|n| multiline.contains(n)) {
                                let mut options = Mapping::new();
                                options.insert("multiline".into(), true.into());
                                fields.insert(name.as_str().into(), options.into());
                            }
                            (!fields.is_empty()).then_some(Value::Mapping(fields))
                        }
                    };
                    Body {
                        key: "form",
                        text: &replace,
                        fields,
                    }
                }
            };
            let unchanged = index.is_some_and(|i| triggers_of(&rows(&doc.data)[i]) == triggers);
            if !unchanged {
                for (i, row) in rows(&doc.data).iter().enumerate() {
                    if Some(i) != index {
                        ensure!(
                            !triggers_of(row).iter().any(|t| unique.contains(t)),
                            "本文件中已存在相同触发词"
                        );
                    }
                }
            }
            let (key, value) = if triggers.len() == 1
                && index.is_none_or(|i| rows(&doc.data)[i].get("triggers").is_none())
            {
                ("trigger", Value::String(triggers[0].clone()))
            } else {
                ("triggers", serde_norway::to_value(triggers)?)
            };
            if let Some(i) = index {
                doc.edit(i, key, value, &body)?
            } else {
                doc.add(key, value, &body)?
            }
        }
        Action::Delete { index } if is_match && old.is_some() => {
            verify_row(&doc.data, index)?;
            doc.delete(index)?
        }
        Action::Settings {
            values,
            application,
        } if !is_match => {
            let global = is_global(path);
            let mut fields = Vec::new();
            if let Some(name) = application {
                ensure!(!global && old.is_none(), "不能更改已有应用的匹配条件");
                let name = name.trim();
                ensure!(
                    !name.is_empty() && !name.contains(['/', '\\', '\0', '\r', '\n']),
                    "请填写程序文件名，例如 notepad.exe"
                );
                // 用户只输入文件名。锚定边界，避免误匹配 mynotepad.exe。
                let pattern = format!(r"(?i)(?:^|[\\/]){}$", regex::escape(name));
                fields.push(("filter_exec".into(), Value::String(pattern)));
            } else {
                ensure!(old.is_some() || global, "请先指定应用");
            }
            for (name, val) in values {
                check_setting(&name, &val, global)?;
                fields.push((name, serde_norway::to_value(val)?));
            }
            ensure!(!fields.is_empty(), "没有需要保存的设置");
            doc.settings(&fields)?
        }
        Action::RemoveFile if old.is_some() && removable(path, &doc.data) => return Ok(None),
        _ => bail!("不支持此操作，请刷新后重试"),
    };
    Ok(Some(result))
}
