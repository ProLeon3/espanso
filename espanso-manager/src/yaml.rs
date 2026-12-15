//! 语法树提供原文位置，serde 提供独立的语义校验。绝不重新序列化整个文件。
use anyhow::{bail, ensure, Context, Result};
use serde_norway::{Mapping, Value};
use std::{fmt::Write, ops::Range};
use tree_sitter::{Node, Parser, Tree};

pub struct Document<'a> {
    source: &'a str,
    bom: &'a str,
    pub data: Value,
    tree: Tree,
    newline: &'static str,
}

type Patch = (Range<usize>, String);

/// 短语的展开部分：普通短语写入 `replace`；表单短语写入 `form`，多行等字段选项写入 `form_fields`。
pub struct Body<'b> {
    pub key: &'static str,
    pub text: &'b str,
    pub fields: Option<Value>,
}

const FIELDS: &str = "form_fields";

// JSON 字符串本身就是合法的 YAML 双引号标量，但 YAML 不允许直接写入 DEL、C1 控制符
// 等字符，NEL 还会被当作换行折叠。统一改写成转义形式，避免粘贴来的文本保存失败。
fn encode<T: serde::Serialize + ?Sized>(value: &T) -> Result<String> {
    let json = serde_json::to_string(value)?;
    let mut text = String::with_capacity(json.len());
    for ch in json.chars() {
        if matches!(ch, '\u{7f}'..='\u{9f}' | '\u{fffe}' | '\u{ffff}') {
            let _ = write!(text, "\\u{:04x}", u32::from(ch));
        } else {
            text.push(ch);
        }
    }
    Ok(text)
}

fn parse(input: &str) -> Result<Value> {
    if input
        .lines()
        .all(|line| line.trim().is_empty() || line.trim_start().starts_with('#'))
    {
        return Ok(Value::Mapping(Mapping::new()));
    }
    let data: Value = serde_norway::from_str(input).context("YAML 格式错误")?;
    ensure!(data.is_mapping(), "文件顶层应为配置项");
    Ok(data)
}

fn children<'a>(node: Node<'a>, kind: &str) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| n.kind() == kind)
        .collect()
}

// 只穿过语法包装节点，避免把嵌套变量中的同名字段当成顶层设置。
fn inner(mut node: Node<'_>) -> Result<Node<'_>> {
    while matches!(
        node.kind(),
        "stream" | "document" | "block_node" | "flow_node" | "block_sequence_item"
    ) {
        let mut cursor = node.walk();
        let mut items = node.named_children(&mut cursor).filter(|n| !n.is_extra());
        node = items.next().context("此处没有可编辑的值")?;
        ensure!(
            items.next().is_none(),
            "含锚点、标签或多个文档的结构请在原文件中编辑"
        );
    }
    Ok(node)
}

fn value(node: Node<'_>) -> Result<Node<'_>> {
    node.child_by_field_name("value").context("字段缺少内容")
}

fn entries(node: Node<'_>) -> Result<Vec<Node<'_>>> {
    match node.kind() {
        "block_sequence" => Ok(children(node, "block_sequence_item")),
        "flow_sequence" => Ok(children(node, "flow_node")),
        _ => bail!("无法定位短语列表"),
    }
}

impl<'a> Document<'a> {
    pub fn new(raw: &'a str) -> Result<Self> {
        let source = raw.trim_start_matches('\u{feff}');
        let bom = &raw[..raw.len() - source.len()];
        let data = parse(source)?;
        let mut parser = Parser::new();
        parser.set_language(&tree_sitter_yaml::LANGUAGE.into())?;
        let tree = parser.parse(source, None).context("无法定位配置字段")?;
        ensure!(
            !tree.root_node().has_error(),
            "无法安全定位 YAML 内容，请检查原文件"
        );
        Ok(Self {
            source,
            bom,
            data,
            tree,
            newline: if source.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            },
        })
    }

    fn root(&self) -> Result<Node<'_>> {
        inner(self.tree.root_node())
    }

    fn pair<'t>(&self, map: Node<'t>, key: &str) -> Result<Node<'t>> {
        let kind = if map.kind() == "flow_mapping" {
            "flow_pair"
        } else {
            "block_mapping_pair"
        };
        children(map, kind)
            .into_iter()
            .find(|node| {
                node.child_by_field_name("key")
                    .is_some_and(|k| self.source[k.byte_range()].trim_matches(['\'', '"']) == key)
            })
            .with_context(|| format!("找不到字段 {key}，请检查原文件"))
    }

    // 排除语法节点末尾的换行。替换带注释的块标量时，把原注释移到新值后面。
    fn span(&self, node: Node<'_>) -> Range<usize> {
        let len = self.source[node.byte_range()]
            .trim_end_matches(['\r', '\n'])
            .len();
        node.start_byte()..node.start_byte() + len
    }

    fn patch(&self, node: Node<'_>, mut replacement: String) -> Result<Patch> {
        let mut cursor = node.walk();
        loop {
            let current = cursor.node();
            ensure!(
                !matches!(current.kind(), "anchor" | "alias" | "tag"),
                "引用或锚点请在原文件中编辑"
            );
            if current.kind() == "comment" {
                replacement.push(' ');
                replacement.push_str(&self.source[current.byte_range()]);
                replacement.push_str(self.newline);
            }
            if cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return Ok((
                        self.span(node),
                        replacement.trim_end_matches(['\r', '\n']).to_owned(),
                    ));
                }
            }
        }
    }

    // 在当前行的尾注之后插入，保留文件原有的结尾换行习惯。
    fn after(&self, end: usize, text: &str) -> Patch {
        if let Some(offset) = self.source[end..].find('\n') {
            let pos = end + offset + 1;
            (pos..pos, format!("{text}{}", self.newline))
        } else {
            let pos = self.source.len();
            let sep = if pos == 0 { "" } else { self.newline };
            (pos..pos, format!("{sep}{text}"))
        }
    }

    fn append_fields(&self, fields: &[(String, String)]) -> Result<Patch> {
        let format_field = |key: &str, val: &str| {
            let space = if val.starts_with(self.newline) {
                ""
            } else {
                " "
            };
            format!("{key}:{space}{val}")
        };
        if self.data.as_mapping().is_some_and(Mapping::is_empty)
            && self
                .source
                .lines()
                .all(|s| s.trim().is_empty() || s.trim_start().starts_with('#'))
        {
            let text = fields
                .iter()
                .map(|(k, v)| format_field(k, v))
                .collect::<Vec<_>>()
                .join(self.newline);
            let end = self.source.trim_end_matches(['\r', '\n']).len();
            return Ok(if self.source.is_empty() {
                (0..0, format!("{text}{}", self.newline))
            } else {
                self.after(end, &text)
            });
        }
        let map = self.root()?;
        if map.kind() == "flow_mapping" {
            let pos = map.start_byte() + 1;
            let suffix = if self.data.as_mapping().is_some_and(Mapping::is_empty) {
                ""
            } else {
                ", "
            };
            let text = fields
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join(", ");
            return Ok((pos..pos, format!("{text}{suffix}")));
        }
        let indent = " ".repeat(map.start_position().column);
        let text = fields
            .iter()
            .map(|(k, v)| format!("{indent}{}", format_field(k, v)))
            .collect::<Vec<_>>()
            .join(self.newline);
        Ok(self.after(self.span(map).end, &text))
    }

    fn finish(&self, mut patches: Vec<Patch>, expected: &Value) -> Result<String> {
        patches.sort_by_key(|(range, _)| range.start);
        let mut result = self.source.to_owned();
        let mut boundary = result.len();
        for (range, replacement) in patches.into_iter().rev() {
            ensure!(range.end <= boundary, "修改位置重叠，已取消保存");
            boundary = range.start;
            result.replace_range(range, &replacement);
        }
        ensure!(
            &parse(&result)? == expected,
            "保存可能影响其他配置，原文件未改动"
        );
        result.insert_str(0, self.bom);
        Ok(result)
    }

    pub fn settings(&self, fields: &[(String, Value)]) -> Result<String> {
        let mut expected = self.data.clone();
        let mut patches = vec![];
        let mut additions = vec![];
        for (key, new) in fields {
            if expected.get(key.as_str()) == Some(new) {
                continue;
            }
            let encoded = encode(new)?;
            if self.data.get(key.as_str()).is_some() {
                let pair = self.pair(self.root()?, key)?;
                if let Some(old) = pair.child_by_field_name("value") {
                    patches.push(self.patch(old, encoded)?);
                } else {
                    patches.push((pair.end_byte()..pair.end_byte(), format!(" {encoded}")));
                }
            } else {
                additions.push((key.clone(), encoded));
            }
            expected[key.as_str()] = new.clone();
        }
        if !additions.is_empty() {
            patches.push(self.append_fields(&additions)?);
        }
        self.finish(patches, &expected)
    }

    pub fn add(&self, key: &str, trigger: Value, body: &Body<'_>) -> Result<String> {
        let mut expected = self.data.clone();
        let mut item = Mapping::new();
        item.insert(key.into(), trigger);
        item.insert(body.key.into(), body.text.into());
        if let Some(fields) = &body.fields {
            item.insert(FIELDS.into(), fields.clone());
        }
        let item = Value::Mapping(item);
        let flow = encode(&item)?;
        // 每个字段占一行，第一行带列表符号。
        let row = |indent: usize| -> Result<String> {
            let spaces = " ".repeat(indent);
            let mut lines = vec![];
            for (i, (name, val)) in item.as_mapping().into_iter().flatten().enumerate() {
                let mark = if i == 0 { "- " } else { "  " };
                let name = name.as_str().context("字段名无效")?;
                lines.push(format!("{spaces}{mark}{name}: {}", encode(val)?));
            }
            Ok(lines.join(self.newline))
        };
        let patch = if let Some(list) = self.data.get("matches") {
            let pair = self.pair(self.root()?, "matches")?;
            if list.is_null() {
                (pair.end_byte()..pair.end_byte(), format!(" [{flow}]"))
            } else {
                let seq = inner(value(pair)?)?;
                let items = entries(seq)?;
                if seq.kind() == "block_sequence" {
                    let last = items.last().context("无法定位最后一条短语")?;
                    self.after(self.span(*last).end, &row(last.start_position().column)?)
                } else if items.is_empty() && self.root()?.kind() == "block_mapping" {
                    let new_row = row(pair.start_position().column + 2)?;
                    // 清空再添加时复用独占一行的 []，不累积空行或缩进。
                    let line_start = seq.start_byte() - seq.start_position().column;
                    if self.source[line_start..seq.start_byte()].trim().is_empty() {
                        let mut patch = self.patch(seq, new_row)?;
                        patch.0.start = line_start;
                        patch
                    } else {
                        let mut patch = self.patch(seq, format!("{}{new_row}", self.newline))?;
                        patch.0.start = self.source[..seq.start_byte()].trim_end_matches(' ').len();
                        patch
                    }
                } else {
                    let pos = items.last().map_or(seq.start_byte() + 1, Node::end_byte);
                    let sep = if items.is_empty() { "" } else { ", " };
                    (pos..pos, format!("{sep}{flow}"))
                }
            }
        } else {
            let content = if self.root().is_ok_and(|m| m.kind() == "flow_mapping") {
                format!("[{flow}]")
            } else {
                let indent = self.root().map_or(2, |m| m.start_position().column + 2);
                format!("{}{}", self.newline, row(indent)?)
            };
            self.append_fields(&[("matches".into(), content)])?
        };
        if expected["matches"].is_null() {
            expected["matches"] = Value::Sequence(vec![]);
        }
        expected["matches"]
            .as_sequence_mut()
            .context("短语列表格式错误")?
            .push(item);
        self.finish(vec![patch], &expected)
    }

    pub fn edit(&self, index: usize, key: &str, trigger: Value, body: &Body<'_>) -> Result<String> {
        let seq = inner(value(self.pair(self.root()?, "matches")?)?)?;
        let item = inner(*entries(seq)?.get(index).context("找不到这条短语")?)?;
        let mut expected = self.data.clone();
        let row = expected["matches"].get_mut(index).context("短语已删除")?;
        let mut patches = vec![];
        let old_trigger = if row.get("trigger").is_some() {
            "trigger"
        } else {
            "triggers"
        };
        let old_body = if row.get("replace").is_some() {
            "replace"
        } else {
            "form"
        };
        // 普通短语和表单短语互相切换时，replace 与 form 像 trigger 与 triggers 一样只改字段名。
        for (original, name, new) in [
            (old_trigger, key, trigger),
            (old_body, body.key, Value::String(body.text.into())),
        ] {
            let pair = self.pair(item, original)?;
            if original != name {
                patches.push((
                    pair.child_by_field_name("key")
                        .context("缺少字段名")?
                        .byte_range(),
                    name.to_owned(),
                ));
                row.as_mapping_mut()
                    .context("短语格式错误")?
                    .remove(original);
            }
            if row.get(name) != Some(&new) {
                patches.push(self.set_value(pair, encode(&new)?)?);
                row[name] = new;
            }
        }
        if row.get(FIELDS) != body.fields.as_ref() {
            match (row.get(FIELDS).is_some(), &body.fields) {
                (true, Some(fields)) => {
                    let pair = self.pair(item, FIELDS)?;
                    patches.push(self.set_value(pair, encode(fields)?)?);
                }
                (true, None) => patches.extend(self.remove_pair(item, self.pair(item, FIELDS)?)?),
                (false, Some(fields)) => {
                    // 新字段紧跟在表单模板后面，方便对照阅读。
                    let anchor = self.pair(item, old_body)?;
                    let text = format!("{FIELDS}: {}", encode(fields)?);
                    patches.push(if item.kind() == "flow_mapping" {
                        (anchor.end_byte()..anchor.end_byte(), format!(", {text}"))
                    } else {
                        let indent = " ".repeat(anchor.start_position().column);
                        self.after(self.span(anchor).end, &format!("{indent}{text}"))
                    });
                }
                (false, None) => {}
            }
            match &body.fields {
                Some(fields) => row[FIELDS] = fields.clone(),
                None => {
                    row.as_mapping_mut().context("短语格式错误")?.remove(FIELDS);
                }
            }
        }
        self.finish(patches, &expected)
    }

    // 替换字段的值。原值是另起一行的块时，新值紧跟在冒号后面。
    fn set_value(&self, pair: Node<'_>, text: String) -> Result<Patch> {
        let old = value(pair)?;
        let mut patch = self.patch(old, text)?;
        let mut cursor = pair.walk();
        let colon = pair.children(&mut cursor).find(|n| n.kind() == ":");
        if let Some(colon) = colon {
            let gap = &self.source[colon.end_byte()..old.start_byte()];
            // 中间只有空白时才合并，冒号后的注释保持原样。
            if gap.contains('\n') && gap.trim().is_empty() {
                patch.0.start = colon.end_byte();
                patch.1.insert(0, ' ');
            }
        }
        Ok(patch)
    }

    // 删除映射中的一个字段。独占的行整行删除；行内写法连同一个逗号一起删除。
    fn remove_pair(&self, map: Node<'_>, pair: Node<'_>) -> Result<Vec<Patch>> {
        let mut patch = self.patch(pair, String::new())?;
        if map.kind() == "flow_mapping" {
            let mut cursor = map.walk();
            let commas: Vec<_> = map
                .children(&mut cursor)
                .filter(|n| n.kind() == ",")
                .collect();
            let position = children(map, "flow_pair")
                .iter()
                .position(|n| n.id() == pair.id())
                .context("无法定位要删除的字段")?;
            let mut patches = vec![patch];
            // 不是第一个字段时删前面的逗号，否则删后面的逗号。
            let comma = match position {
                0 => commas.first(),
                n => commas.get(n - 1),
            };
            if let Some(comma) = comma {
                patches.push((comma.byte_range(), String::new()));
            }
            return Ok(patches);
        }
        let column = pair.start_position().column;
        let line_start = patch.0.start - column;
        let tail = self.source[patch.0.end..]
            .split_once('\n')
            .map(|(tail, _)| tail);
        if self.source[line_start..patch.0.start].trim().is_empty() {
            if patch.1.is_empty() {
                if let Some(tail) = tail.filter(|tail| tail.trim().is_empty()) {
                    patch.0.start = line_start;
                    patch.0.end += tail.len() + 1;
                }
            } else {
                // 字段里的注释留在原位置，与其他字段对齐。
                let indent = patch.1.len() - patch.1.trim_start().len();
                patch.1.drain(..indent);
            }
        }
        Ok(vec![patch])
    }

    pub fn delete(&self, index: usize) -> Result<String> {
        let seq = inner(value(self.pair(self.root()?, "matches")?)?)?;
        let items = entries(seq)?;
        let item = *items.get(index).context("找不到这条短语")?;
        let mut expected = self.data.clone();
        let rows = expected["matches"]
            .as_sequence_mut()
            .context("短语列表格式错误")?;
        ensure!(index < rows.len(), "短语已删除");
        rows.remove(index);
        let mut patches = vec![];
        if seq.kind() == "flow_sequence" {
            // 只移除被选项及一个分隔符，保留相邻项的注释。
            let mut cursor = seq.walk();
            let commas: Vec<_> = seq
                .children(&mut cursor)
                .filter(|n| n.kind() == ",")
                .collect();
            if let Some(comma) = commas.get(index).or_else(|| commas.last()) {
                patches.push((comma.byte_range(), String::new()));
            }
            patches.push(self.patch(item, String::new())?);
        } else {
            let replacement = if rows.is_empty() {
                // 空列表写成 []，它必须比 matches 缩进更深。
                // 零缩进的列表（matches 下一行直接以 - 开头）删空后需要补上缩进，否则无法解析。
                let key = self.pair(self.root()?, "matches")?.start_position().column;
                let pad = (key + 2).saturating_sub(item.start_position().column);
                format!("{}[]", " ".repeat(pad))
            } else {
                String::new()
            };
            let mut patch = self.patch(item, replacement)?;
            if patch.1.is_empty() {
                let line_end = self.source[patch.0.end..]
                    .split_once('\n')
                    .map(|(tail, _)| tail);
                if let Some(tail) = line_end.filter(|tail| tail.trim().is_empty()) {
                    patch.0.start -= item.start_position().column;
                    patch.0.end += tail.len() + 1;
                }
            }
            patches.push(patch);
        }
        self.finish(patches, &expected)
    }
}
