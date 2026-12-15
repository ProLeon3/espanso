// 所有用户内容只写入 DOM 文本或表单属性，不作为 HTML 或脚本执行。
const $ = (id) => document.getElementById(id);
const icons = {
    phrases: "M4 4h16v13H9l-5 4z M8 9h8 M8 13h5",
    global: "M4 6h5m4 0h7M4 12h11m4 0h1M4 18h2m4 0h10 M9 4h4v4H9z M15 10h4v4h-4z M6 16h4v4H6z",
    apps: "M3 4h18v13H3z M3 8h18 M8 21h8 M12 17v4",
    backups: "M3 11a9 9 0 1 1 2.2 7 M3 4v7h7 M12 7v5l3 2",
    file: "M5 3h9l5 5v13H5z M14 3v6h5 M9 13h6 M9 17h4",
    plus: "M12 5v14M5 12h14",
    close: "M6 6l12 12M18 6 6 18",
    search: "M17 10.5a6.5 6.5 0 1 1-13 0 6.5 6.5 0 1 1 13 0M16 16l5 5",
    menu: "M4 6h16M4 12h16M4 18h16",
    back: "M20 12H4m7-7-7 7 7 7",
    shield: "M12 3 4 6v6q0 6 8 10 8-4 8-10V6z M8.5 12l2.5 2.5 5-5",
    refresh: "M20 11a8 8 0 1 0-2 6M20 5v6h-6",
    trash: "M4 6h16M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7m4-7v7",
    lock: "M5 10h14v11H5z M8 10V7a4 4 0 0 1 8 0v3 M12 14v3",
    arrow: "M4 12h16m-6-6 6 6-6 6",
    check: "M4 12l5 5L20 6",
    pen: "M4 16 16 4l4 4L8 20H4z M13 7l4 4",
};

function icon(name) {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("aria-hidden", "true");
    const path = document.createElementNS(svg.namespaceURI, "path");
    path.setAttribute("d", icons[name]);
    svg.append(path);
    return svg;
}

function el(tag, cls = "", text = "") {
    const node = document.createElement(tag);
    node.className = cls;
    node.textContent = text;
    return node;
}

function button(label, name, cls, action) {
    const node = el("button", cls);
    node.type = "button";
    if (name) node.append(icon(name));
    if (cls.includes("icon")) {
        node.title = label;
        node.setAttribute("aria-label", label);
    } else {
        node.append(el("span", "", label));
    }
    node.onclick = action;
    return node;
}

function selectBox(options, value) {
    const node = el("select");
    for (const [v, label] of options) node.add(new Option(label, v));
    node.value = String(value);
    return node;
}

// 与后端 Rust 正则的 \w 一致：字母、组合符号、数字和连接符，因此可以用中文名称。
const fieldName = /^[\p{Alphabetic}\p{M}\p{Nd}\p{Pc}\p{Join_Control}]+$/u;
// 表单窗口把同一行内的 [[...]] 当作输入框。
const fieldTag = /\[\[(.*?)\]\]/gu;

// 按出现顺序列出表单模板中的字段，重复的只算一个；名称无效的写法单独返回用于提示。
// 只用于页面提示，保存时以后端校验为准。
function formFields(text) {
    const names = [];
    const invalid = [];
    for (const [tag, name] of text.matchAll(fieldTag)) {
        if (!fieldName.test(name)) invalid.push(tag);
        else if (!names.includes(name)) names.push(name);
    }
    return { names, invalid };
}

// 预览中把字段显示成待填写的占位块，其余部分保持纯文本。
function withSlots(text) {
    const nodes = [];
    let last = 0;
    for (const match of text.matchAll(fieldTag)) {
        nodes.push(text.slice(last, match.index));
        nodes.push(
            fieldName.test(match[1]) ? el("mark", "slot", match[1]) : match[0],
        );
        last = match.index + match[0].length;
    }
    nodes.push(text.slice(last));
    return nodes;
}

function field(title, control, hint) {
    const label = el("label", "field");
    label.append(el("span", "label", title), control);
    if (hint) label.append(el("small", "", hint));
    return label;
}

for (const node of document.querySelectorAll("[data-icon]"))
    node.append(icon(node.dataset.icon));
const titles = {
    phrases: "全部短语",
    global: "全局设置",
    apps: "按应用设置",
    backups: "备份与恢复",
};
let data = { files: [], backups: [] };
let view = "phrases",
    file = "",
    selected = null,
    query = "";
let dirty = false,
    busy = false,
    toastTimer;
const matches = () => data.files.filter((f) => f.path.startsWith("match/"));
const apps = () =>
    data.files.filter((f) => f.path.startsWith("config/") && !isGlobal(f));
const isGlobal = (f) => /^config\/default\.ya?ml$/i.test(f.path);
// 和加载器保持一致，同时存在两个扩展名时优先使用 default.yml。
const globalFile = () =>
    byPath("config/default.yml") || data.files.find(isGlobal);
const byPath = (path) => data.files.find((f) => f.path === path);
const short = (path) => path.slice(path.indexOf("/") + 1);
const small = window.matchMedia("(max-width: 900px)");

// 凭据仅保留在当前标签页，允许刷新，无需写入配置文件或长期存储。
if (location.hash) {
    sessionStorage.setItem("session", location.hash.slice(1));
    history.replaceState(null, "", location.pathname);
}
async function api(route, body = {}) {
    let result;
    try {
        result = await fetch(`/${route}`, {
            method: "POST",
            headers: {
                "Content-Type": "application/json",
                Authorization: `Bearer ${sessionStorage.getItem("session")}`,
            },
            body: JSON.stringify(body),
        });
    } catch {
        throw new Error("连接已断开。请从 Espanso 托盘重新打开配置管理。");
    }
    if (result.status === 403)
        throw new Error("会话已失效，请从 Espanso 托盘重新打开配置管理。");
    const value = await result.json();
    if (!result.ok)
        throw new Error(value.error || "操作失败，请重新读取配置。");
    return value;
}

function notice(text = "", warning = false) {
    $("notice").hidden = !text;
    $("notice").className = warning ? "warning" : "";
    $("notice").textContent = text;
}

function toast(text) {
    clearTimeout(toastTimer);
    $("toast").hidden = false;
    $("toast").replaceChildren(icon("check"), document.createTextNode(text));
    toastTimer = setTimeout(() => {
        $("toast").hidden = true;
    }, 3200);
}

function dialog(title, text, ok, askName = false, danger = false) {
    const modal = $("dialog");
    $("prompt-title").textContent = title;
    $("prompt-body").textContent = text;
    $("prompt-field").hidden = !askName;
    $("filename").value = "";
    $("filename").required = askName;
    $("confirm").textContent = ok;
    $("confirm").className = danger ? "danger" : "primary";
    modal.returnValue = "";
    // 取消是普通按钮，确认才是表单的默认按钮，这样在文件名输入框里按回车会提交而不是取消。
    $("cancel").onclick = () => modal.close();
    return new Promise((resolve) => {
        modal.onclose = () =>
            resolve(
                modal.returnValue === "ok" &&
                    (askName ? $("filename").value.trim() : true),
            );
        modal.showModal();
        if (askName) $("filename").focus();
    });
}

async function canLeave() {
    return (
        !busy &&
        (!dirty ||
            (await dialog(
                "放弃未保存的修改？",
                "切换后，刚才的输入会丢失。",
                "放弃修改",
                false,
                true,
            )))
    );
}

window.onbeforeunload = (event) => {
    if (dirty || busy) {
        event.preventDefault();
        event.returnValue = "";
    }
};

function setBusy(value) {
    busy = value;
    $("workspace").setAttribute("aria-busy", String(value));
    $("workspace").inert = $("side").inert = $("tools").inert = value;
}

async function refresh() {
    if (!(await canLeave())) return;
    setBusy(true);
    try {
        data = await api("state");
        dirty = false;
        if (!byPath(file)) file = "";
        selected = null;
        render();
        drawer(false);
    } catch (error) {
        notice(error.message);
        if (!$("detail").querySelector("form"))
            $("detail").replaceChildren(button("重试", "refresh", "", refresh));
    } finally {
        setBusy(false);
    }
}

async function change(path, operation, done) {
    if (busy) return;
    setBusy(true);
    let saved = false;
    try {
        await api("change", {
            path,
            revision: byPath(path)?.revision ?? null,
            ...operation,
        });
        dirty = false;
        saved = true;
        data = await api("state");
        done?.();
        render();
        toast(operation.action === "restore" ? "备份已恢复" : "已保存到本机");
    } catch (error) {
        notice(saved ? "已写入文件，请重新读取配置。" : error.message);
    } finally {
        setBusy(false);
    }
}

function drawer(open) {
    document.body.classList.toggle("drawer", open);
    $("shade").hidden = !open;
    document.querySelector("main").inert = open;
    if (open) $("close").focus();
}
small.addEventListener("change", () => drawer(false));

$("reload").onclick = refresh;
$("menu").onclick = () => drawer(true);
$("shade").onclick = $("close").onclick = () => drawer(false);
window.addEventListener("keydown", (event) => {
    if ($("dialog").open) return;
    if (event.key === "Escape") drawer(false);
    if (
        (event.ctrlKey || event.metaKey) &&
        event.key.toLowerCase() === "k" &&
        $("search")
    ) {
        event.preventDefault();
        $("search").focus();
        $("search").select();
    }
    if (
        (event.ctrlKey || event.metaKey) &&
        event.key.toLowerCase() === "s" &&
        dirty
    ) {
        event.preventDefault();
        $("detail").querySelector("form")?.requestSubmit();
    }
});

async function navigate(next, path = "") {
    if (!(await canLeave())) return;
    view = next;
    file = path;
    selected = null;
    query = "";
    dirty = false;
    drawer(false);
    render();
}

$("new-file").onclick = async () => {
    drawer(false);
    if (!(await canLeave())) return;
    const name = await dialog(
        "新建规则文件",
        "把同一类短语放在一起，方便查找和管理。",
        "创建文件",
        true,
    );
    if (!name) return;
    if (name.includes("/")) return notice("请填写文件名，不要包含目录。");
    const path = `match/${name}${/\.ya?ml$/.test(name) ? "" : ".yml"}`;
    await change(path, { action: "create" }, () => {
        file = path;
        query = "";
        selected = null;
        view = "phrases";
    });
};

function navItem(label, name, active, action, count) {
    const item = button(label, name, "nav-item", action);
    item.title = label;
    if (active) item.setAttribute("aria-current", "page");
    if (count !== undefined) item.append(el("small", "count", String(count)));
    return item;
}

function render() {
    const all = matches();
    const count = all.reduce((sum, f) => sum + (f.entries?.length || 0), 0);
    $("nav").replaceChildren(
        ...Object.entries(titles).map(([key, label]) =>
            navItem(
                label,
                key,
                view === key && !file,
                () => navigate(key),
                key === "phrases" ? count : undefined,
            ),
        ),
    );
    $("files").replaceChildren(
        ...all.map((f) =>
            navItem(
                short(f.path),
                "file",
                f.path === file,
                () => navigate("phrases", f.path),
                f.error ? "!" : f.entries.length,
            ),
        ),
    );
    $("title").textContent = file ? short(file) : titles[view];
    $("title").title = $("title").textContent;
    $("tools").replaceChildren();
    $("detail").replaceChildren();
    $("list").replaceChildren();
    $("workspace").className = ["phrases", "apps"].includes(view)
        ? "split"
        : "";
    const auto = globalFile()?.values?.auto_restart;
    notice(
        auto === false
            ? "自动重载已关闭。保存后请从托盘选择「Reload config」使改动生效。"
            : "",
        true,
    );
    const errors = data.files.filter((f) => f.error);
    if (errors.length)
        notice(errors.map((f) => `${f.path} · ${f.error}`).join("\n"));
    if (view === "phrases") renderPhrases();
    if (view === "global") renderGlobal();
    if (view === "apps") renderApps();
    if (view === "backups") renderBackups();
}

function empty(title, explanation, action) {
    const block = el("div", "empty");
    block.append(el("h2", "", title), el("p", "", explanation));
    if (action) block.append(action);
    return block;
}

function editPane(title, subtitle, readOnly = false) {
    const panel = el("form", "editor");
    const heading = el("div", "heading");
    if ($("workspace").classList.contains("split")) {
        heading.append(
            button("返回列表", "back", "icon mobile", async () => {
                if (await canLeave()) {
                    dirty = false;
                    selected = null;
                    render();
                }
            }),
        );
    }
    heading.append(el("h2", "", title));
    if (subtitle) {
        const source = el("small", "source", subtitle);
        source.title = subtitle;
        heading.append(source);
    }
    panel.append(heading);
    panel.onsubmit = (event) => event.preventDefault();
    panel.oninput = () => {
        if (readOnly) return;
        dirty = true;
        const save = panel.querySelector("button[type=submit]");
        if (save) save.disabled = false;
    };
    $("detail").replaceChildren(panel);
    $("detail").scrollTop = 0;
    return panel;
}

function actions(form, submit, remove, saveLabel = "保存修改", ready = false) {
    const row = el("div", "actions");
    if (remove)
        row.append(button(remove.label, "trash", "text-danger", remove.run));
    const save = button(saveLabel, "check", "primary");
    save.type = "submit";
    save.disabled = !ready;
    const cancel = button("取消", null, "", async () => {
        if (!(await canLeave())) return;
        dirty = false;
        if (selected?.fresh || small.matches) selected = null;
        render();
    });
    row.append(cancel, save);
    form.append(row);
    form.onsubmit = (event) => {
        event.preventDefault();
        if (!save.disabled) submit();
    };
}

async function removeFile(path) {
    if (
        !(await dialog(
            "删除此文件？",
            `将先备份 ${path}，之后可以从「备份与恢复」找回。`,
            "删除文件",
            false,
            true,
        ))
    )
        return;
    await change(path, { action: "remove_file" }, () => {
        file = "";
        selected = null;
    });
}

function renderPhrases() {
    const usable = matches().filter((f) => !f.error);
    const current = byPath(file);
    if (current?.removable)
        $("tools").append(
            button("删除空文件", "trash", "icon text-danger", () =>
                removeFile(file),
            ),
        );
    const create = button("新建短语", "plus", "primary", async () => {
        if (!(await canLeave())) return;
        const target =
            current ||
            usable.find((f) => /\/base\.ya?ml$/.test(f.path)) ||
            usable[0];
        selected = { path: target.path, fresh: true };
        dirty = false;
        query = "";
        render();
        $("workspace").classList.add("opened");
        $("triggers").querySelector("input").focus();
    });
    create.disabled = !usable.length || Boolean(current?.error);
    $("tools").append(create);
    const search = el("label", "search");
    const input = el("input");
    input.id = "search";
    input.type = "search";
    input.placeholder = "搜索触发词或内容";
    input.setAttribute("aria-label", "搜索短语");
    input.value = query;
    search.append(icon("search"), input, el("kbd", "", "Ctrl K"));
    const results = el("div", "results");
    $("list").append(search, results);
    const records = (current ? [current] : usable).flatMap((f) =>
        (f.entries || []).map((entry, index) => ({
            ...entry,
            index,
            path: f.path,
        })),
    );

    function list() {
        const term = query.toLowerCase().trim();
        const filtered = records.filter((r) =>
            [...r.triggers, r.label, r.regex, r.replace]
                .join(" ")
                .toLowerCase()
                .includes(term),
        );
        results.replaceChildren();
        if (!filtered.length)
            results.append(
                el(
                    "p",
                    "muted",
                    term ? "没有找到匹配的短语" : "此处还没有短语",
                ),
            );
        if (!selected && filtered.length) selected = filtered[0];
        const frag = document.createDocumentFragment();
        for (const row of filtered) {
            const item = el("button", "phrase");
            item.type = "button";
            const line = el("div", "trigger-line");
            line.append(
                el(
                    "code",
                    "",
                    row.triggers[0] || row.regex || row.label || "高级规则",
                ),
            );
            if (row.triggers.length > 1)
                line.append(el("small", "", `+${row.triggers.length - 1}`));
            if (row.form) line.append(el("small", "tag", "表单"));
            if (!row.editable) {
                const lock = el("small", "locked", "只读");
                lock.prepend(icon("lock"));
                line.append(lock);
            }
            const summary = el(
                "span",
                "excerpt",
                row.label || row.replace || "动态内容",
            );
            item.append(line, summary);
            if (selected?.path === row.path && selected.index === row.index)
                item.setAttribute("aria-current", "true");
            item.onclick = async () => {
                if (!(await canLeave())) return;
                dirty = false;
                selected = row;
                list();
                showPhrase();
                $("workspace").classList.add("opened");
            };
            frag.append(item);
        }
        results.append(frag);
    }
    input.oninput = () => {
        query = input.value;
        if (!dirty && !selected?.fresh) selected = null;
        list();
        if (!dirty && !selected?.fresh) showPhrase();
    };

    function showPhrase() {
        if (selected?.fresh) return phraseEditor(selected, usable);
        const row = records.find(
            (r) => r.path === selected?.path && r.index === selected?.index,
        );
        if (row) phraseEditor(row, usable);
        else if (current?.error)
            $("detail").replaceChildren(
                empty("暂时无法编辑", "请检查原文件或从备份中恢复。"),
            );
        else if (!usable.length)
            $("detail").replaceChildren(
                empty(
                    "还没有可用的规则文件",
                    "先创建一个文件，用来保存常用短语。",
                    button("新建规则文件", "plus", "primary", () =>
                        $("new-file").click(),
                    ),
                ),
            );
        else
            $("detail").replaceChildren(
                empty(
                    query ? "换个关键词试试" : "创建第一条短语",
                    "例如，输入 :hello 就能展开为「你好，世界！」。",
                ),
            );
    }
    list();
    showPhrase();
    results
        .querySelector("[aria-current]")
        ?.scrollIntoView({ block: "nearest" });
}

function phraseEditor(row, files) {
    const fresh = row.fresh;
    const readonly = !fresh && !row.editable;
    const form = editPane(
        fresh ? "新建短语" : readonly ? "高级规则" : "编辑短语",
        fresh ? "" : short(row.path),
        readonly,
    );
    if (readonly) {
        const text = el(
            "pre",
            "readonly",
            row.replace || row.label || "动态内容",
        );
        const hint = el(
            "p",
            "hint",
            "此规则包含动态内容或高级选项。请在原文件中编辑，页面不会执行脚本。",
        );
        form.append(
            el(
                "code",
                "pattern",
                row.triggers.join("、") || row.regex || "无固定触发词",
            ),
            text,
            hint,
        );
        return;
    }
    const target = selectBox(
        files.map((f) => [f.path, short(f.path)]),
        row.path,
    );
    if (fresh) form.append(field("保存到", target));
    const triggers = el("div", "trigger-inputs");
    triggers.id = "triggers";
    const heading = el("div", "row");
    heading.append(
        el("span", "label", "触发词"),
        button("添加触发词", "plus", "link", () => {
            addTrigger("").focus();
            form.oninput();
        }),
    );
    function addTrigger(value) {
        const control = el("div", "trigger-input");
        const input = el("input");
        input.setAttribute("aria-label", "触发词");
        input.placeholder = "例如 :hello";
        input.autocomplete = "off";
        input.spellcheck = false;
        input.value = value;
        input.required = true;
        control.append(
            input,
            button("移除触发词", "close", "icon", () => {
                control.remove();
                update();
                form.oninput();
            }),
        );
        triggers.append(control);
        return input;
    }
    (row.triggers || [""]).forEach(addTrigger);
    // 展开方式：固定文本直接替换；填写表单先弹出窗口，填好 [[名称]] 处的内容再替换。
    let kind = row.form ? "form" : "text";
    // 勾选过的多行字段。字段暂时从模板中删掉再加回来时，保留原来的选择。
    const multiline = new Set(row.form?.multiline || []);
    const kinds = el("fieldset", "segmented");
    const choices = el("div", "choices");
    for (const [value, label] of [
        ["text", "固定文本"],
        ["form", "填写表单"],
    ]) {
        const option = el("label");
        const radio = el("input");
        radio.type = "radio";
        radio.name = "kind";
        radio.value = value;
        radio.checked = kind === value;
        radio.onchange = () => {
            kind = value;
            update();
        };
        option.append(radio, label);
        choices.append(option);
    }
    const kindHint = el("small");
    kinds.append(el("legend", "label", "展开方式"), choices, kindHint);

    const replace = el("textarea");
    replace.id = "content";
    replace.required = true;
    replace.value = row.replace || "";
    replace.rows = 6;
    const counter = el("small", "counter");
    counter.setAttribute("aria-hidden", "true");
    const contentTitle = el("label", "label");
    contentTitle.htmlFor = replace.id;
    // 插入 [[名称]] 并选中名称，方便直接输入。选中的文字本身是有效名称时直接用作字段名。
    const insert = button("插入字段", "plus", "link", () => {
        const { selectionStart: start, selectionEnd: end } = replace;
        const picked = replace.value.slice(start, end);
        const name = fieldName.test(picked) ? picked : "名称";
        replace.setRangeText(`[[${name}]]`, start, end, "end");
        replace.focus();
        replace.setSelectionRange(start + 2, start + 2 + name.length);
        update();
        form.oninput();
    });
    const contentHead = el("div", "row");
    contentHead.append(contentTitle, counter, insert);
    const syntax = el(
        "small",
        "",
        "用 [[名称]] 标出要填写的位置，名称只能包含文字、数字和下划线。",
    );
    const content = el("div", "field");
    content.append(contentHead, replace, syntax);

    // 表单字段列表：每个字段可以选择单行或多行输入框。
    const slots = el("div", "slots");
    slots.setAttribute("aria-live", "polite");
    const slotsBox = el("div", "field");
    slotsBox.append(
        el("span", "label", "表单字段"),
        slots,
        el(
            "small",
            "",
            "单行字段按回车提交；多行字段可以换行，按 Ctrl+Enter 提交。",
        ),
    );
    let shownSlots = "";
    function renderSlots({ names, invalid }) {
        // 字段没有变化时不重建列表，避免打断复选框的焦点。
        const key = JSON.stringify([names, invalid]);
        if (key === shownSlots) return;
        shownSlots = key;
        slots.replaceChildren();
        for (const name of names) {
            const item = el("div", "slot-row");
            const check = el("input");
            check.type = "checkbox";
            check.checked = multiline.has(name);
            check.setAttribute("aria-label", `字段 ${name} 使用多行输入`);
            check.onchange = () => {
                if (check.checked) multiline.add(name);
                else multiline.delete(name);
            };
            const toggle = el("label", "follow");
            toggle.append(check, "多行输入");
            item.append(el("code", "", name), toggle);
            slots.append(item);
        }
        if (!names.length && !invalid.length)
            slots.append(
                el(
                    "p",
                    "muted",
                    "还没有字段。点「插入字段」，或直接输入 [[名称]]。",
                ),
            );
        for (const tag of invalid)
            slots.append(
                el(
                    "p",
                    "field-error",
                    `${tag} 不是有效的字段，名称只能包含文字、数字和下划线。`,
                ),
            );
    }

    const preview = el("div", "preview");
    const previewTitle = el("h3", "", "展开预览");
    const output = el("div", "output");
    preview.append(previewTitle, output);
    function update() {
        const isForm = kind === "form";
        const fields = formFields(replace.value);
        counter.textContent = `${Array.from(replace.value).length} 个字符`;
        contentTitle.textContent = isForm ? "表单模板" : "替换内容";
        replace.placeholder = isForm
            ? "例如：我想做的是[[想法]]。请帮我整理成需求书。"
            : "输入要展开的文字，支持多行";
        kindHint.textContent = isForm
            ? "输入触发词后先弹出窗口，填写完成再替换。"
            : "输入触发词后，直接替换为下面的文字。";
        insert.hidden = syntax.hidden = slotsBox.hidden = !isForm;
        if (isForm) renderSlots(fields);
        previewTitle.textContent =
            isForm && fields.names.length
                ? `展开预览 · 先填写 ${fields.names.length} 个字段`
                : "展开预览";
        const name = triggers.querySelector("input").value || "触发词";
        const text = el("span");
        if (!replace.value) text.append(isForm ? "表单模板" : "替换内容");
        else if (isForm) text.append(...withSlots(replace.value));
        else text.append(replace.value);
        output.replaceChildren(el("code", "", name), icon("arrow"), text);
    }
    replace.oninput = triggers.oninput = update;
    form.append(heading, triggers, kinds, content, slotsBox, preview);
    update();
    const remove = fresh
        ? null
        : {
              label: "删除短语",
              run: async () => {
                  if (
                      await dialog(
                          "删除这条短语？",
                          `删除后，${row.triggers.join("、")} 将不再展开。`,
                          "确认删除",
                          false,
                          true,
                      )
                  ) {
                      await change(
                          row.path,
                          { action: "delete", index: row.index },
                          () => {
                              selected = null;
                          },
                      );
                  }
              },
          };
    actions(
        form,
        () => {
            const path = target.value;
            const words = [...triggers.querySelectorAll("input")].map(
                (input) => input.value,
            );
            const index = fresh ? byPath(path).entries.length : row.index;
            // 只提交模板中仍然存在的多行字段。
            const spec =
                kind === "form"
                    ? {
                          multiline: formFields(replace.value).names.filter(
                              (name) => multiline.has(name),
                          ),
                      }
                    : undefined;
            change(
                path,
                {
                    action: "save",
                    index: row.index,
                    triggers: words,
                    replace: replace.value,
                    form: spec,
                },
                () => {
                    selected = { path, index };
                    if (file) file = path;
                    query = "";
                },
            );
        },
        remove,
        fresh ? "保存短语" : "保存修改",
        fresh,
    );
}

// 与 Espanso 的默认值和应用继承规则一致。保存时仅发送用户真正改动的选项。
const common = [
    ["enable", "启用文本替换", "关闭后，即使输入了触发词也不会展开。", true],
    [
        "backend",
        "文字输入方式",
        "自动模式会根据文本长度选择模拟按键或粘贴。",
        "Auto",
        [
            ["Auto", "自动"],
            ["Clipboard", "剪贴板"],
            ["Inject", "模拟按键"],
        ],
    ],
    [
        "clipboard_threshold",
        "剪贴板阈值",
        "自动模式下，超过这个字符数时使用剪贴板。",
        100,
    ],
    [
        "preserve_clipboard",
        "保留剪贴板内容",
        "完成粘贴后，恢复之前复制的内容。",
        true,
    ],
    ["undo_backspace", "退格撤销", "短语展开后，按退格键可还原触发词。", true],
];
const keys = [["OFF", "关闭"]];
for (const [prefix, side] of [
    ["", ""],
    ["LEFT_", "左 "],
    ["RIGHT_", "右 "],
]) {
    for (const key of ["ALT", "CTRL", "SHIFT", "CMD"])
        keys.push([prefix + key, side + (key === "CMD" ? "Win / Cmd" : key)]);
}
const globals = [
    [
        "toggle_key",
        "启用或暂停快捷键",
        "连续按两次所选按键，切换文本替换状态。",
        "OFF",
        keys,
    ],
    ["auto_restart", "自动重载", "配置文件变化后，自动应用新设置。", true],
    ["show_notifications", "桌面通知", "配置重载或切换状态时显示通知。", true],
];

function optionsForm(panel, values, global) {
    const readers = [];
    for (const [key, label, hint, defaultValue, choices] of global
        ? [...common, ...globals]
        : common) {
        const row = el("div", "setting");
        const copy = el("div", "copy");
        const title = el("label", "label", label);
        title.htmlFor = key;
        const help = el("small", "", hint);
        help.id = `${key}-help`;
        copy.append(title, help);
        const group = el("div", "setting-control");
        const fallback = global
            ? defaultValue
            : // 全局文件解析失败时没有 values，此时退回内置默认值。
              (globalFile()?.values?.[key] ?? defaultValue);
        const inherited = !global && values[key] == null;
        const current = values[key] ?? fallback;
        let input, read;
        if (choices) {
            const normalized = String(current)
                .toUpperCase()
                .replace("META", "CMD");
            const value =
                choices.find(([v]) => v.toUpperCase() === normalized)?.[0] ??
                defaultValue;
            input = selectBox(choices, value);
            read = () => input.value;
        } else if (typeof defaultValue === "number") {
            input = el("input");
            input.type = "number";
            input.value = current;
            input.min = 0;
            input.max = 4294967295;
            input.required = true;
            read = () => input.valueAsNumber;
        } else {
            input = el("input", "toggle");
            input.type = "checkbox";
            input.role = "switch";
            input.checked = current;
            read = () => input.checked;
        }
        input.id = key;
        input.setAttribute("aria-describedby", help.id);
        group.append(input);
        if (!global) {
            const follow = el("label", "follow");
            const check = el("input");
            check.type = "checkbox";
            check.checked = inherited;
            input.disabled = inherited;
            check.onchange = () => {
                input.disabled = check.checked;
                if (!check.checked) input.focus();
                else if (input.type === "checkbox") input.checked = fallback;
                else
                    input.value =
                        choices?.find(
                            ([v]) =>
                                v.toLowerCase() ===
                                String(fallback).toLowerCase(),
                        )?.[0] ?? fallback;
            };
            follow.append(check, "跟随全局");
            group.append(follow);
        }
        row.append(copy, group);
        panel.append(row);
        const get = () => (input.disabled ? null : read());
        const initial = get();
        readers.push(() => [key, get(), initial]);
    }
    return () =>
        Object.fromEntries(
            readers.map((fn) => fn()).filter(([, v, old]) => v !== old),
        );
}

function renderGlobal() {
    const entry = globalFile();
    if (entry?.error)
        return $("detail").append(
            empty("暂时无法编辑", "请先修复文件或恢复备份。"),
        );
    const form = editPane(
        "默认行为",
        short(entry?.path || "config/default.yml"),
    );
    const get = optionsForm(form, entry?.values || {}, true);
    actions(form, () => {
        const values = get();
        if (!Object.keys(values).length) {
            dirty = false;
            render();
            return toast("设置没有变化");
        }
        change(entry?.path || "config/default.yml", {
            action: "settings",
            values,
        });
    });
}

function appName(entry) {
    const pattern = entry.values?.filter_exec;
    const start = "(?i)(?:^|[\\\\/])";
    if (pattern?.startsWith(start) && pattern.endsWith("$"))
        return pattern.slice(start.length, -1).replace(/\\(.)/g, "$1");
    return short(entry.path);
}

function renderApps() {
    const records = apps();
    const create = button("添加应用", "plus", "primary", async () => {
        if (!(await canLeave())) return;
        dirty = false;
        selected = { fresh: true };
        render();
        $("workspace").classList.add("opened");
        $("application").focus();
    });
    $("tools").append(create);
    const list = el("div", "results");
    $("list").append(
        el("h3", "list-title", `应用配置 · ${records.length}`),
        list,
    );
    if (!selected) selected = records[0] || { fresh: true };
    if (!records.length) {
        list.append(
            el("p", "muted", "添加应用后，就能为它单独设置文本替换方式。"),
        );
        $("workspace").classList.add("opened");
    }
    for (const entry of records) {
        const item = el("button", "phrase");
        item.append(
            el("strong", "excerpt", appName(entry)),
            el(
                "span",
                "excerpt",
                entry.error
                    ? "读取失败"
                    : entry.values.enable == null
                      ? "启用状态跟随全局"
                      : entry.values.enable
                        ? "已启用文本替换"
                        : "已禁用文本替换",
            ),
        );
        if (entry.path === selected.path)
            item.setAttribute("aria-current", "true");
        item.onclick = async () => {
            if (!(await canLeave())) return;
            dirty = false;
            selected = { path: entry.path };
            render();
            $("workspace").classList.add("opened");
        };
        list.append(item);
    }
    const fresh = selected.fresh;
    const record = byPath(selected.path);
    if (record?.error)
        return $("detail").append(
            empty("暂时无法编辑", "请先修复文件或恢复备份。"),
        );
    const form = editPane(
        fresh ? "添加应用" : appName(record),
        fresh ? "" : short(record.path),
    );
    const app = el("input");
    if (fresh) {
        app.id = "application";
        app.placeholder = "例如 notepad.exe";
        app.required = true;
        form.append(
            field(
                "程序文件名",
                app,
                "输入应用的可执行文件名，无需填写完整路径。",
            ),
        );
    } else {
        const filters = Object.entries(record.values).filter(([k]) =>
            k.startsWith("filter_"),
        );
        const names = {
            filter_exec: "程序",
            filter_class: "窗口类",
            filter_title: "窗口标题",
            filter_os: "系统",
        };
        if (filters.length !== 1 || appName(record) === short(record.path)) {
            const summary = filters
                .map(([k, v]) => `${names[k]} · ${v}`)
                .join("，");
            form.append(
                el(
                    "p",
                    "hint",
                    summary || "此文件没有应用匹配条件，请在原文件中指定。",
                ),
            );
        }
    }
    const get = optionsForm(form, record?.values || {}, false);
    const remove = record?.removable
        ? { label: "删除应用配置", run: () => removeFile(record.path) }
        : null;
    actions(
        form,
        () => {
            const name = app.value.trim();
            const values = get();
            if (fresh && !name) return notice("请输入程序文件名。");
            if (!Object.keys(values).length)
                return notice(
                    fresh
                        ? "请先取消至少一项「跟随全局」，为应用设置独立的值。"
                        : "设置没有变化。",
                    true,
                );
            const path = fresh
                ? `config/${name.replace(/\.exe$/i, "")}.yml`
                : record.path;
            if (
                fresh &&
                (isGlobal({ path }) ||
                    byPath(path) ||
                    records.some(
                        (f) => appName(f).toLowerCase() === name.toLowerCase(),
                    ))
            )
                return notice("此应用或同名配置已存在，请选择已有配置。");
            change(
                path,
                {
                    action: "settings",
                    values,
                    application: fresh ? name : undefined,
                },
                () => {
                    selected = { path };
                },
            );
        },
        remove,
        fresh ? "保存应用" : "保存修改",
        fresh,
    );
}

function renderBackups() {
    const page = el("section", "editor");
    page.append(
        el("h2", "", "文件历史"),
        el(
            "p",
            "hint",
            "修改前的文件保存在本机。恢复只影响所选文件，当前版本也会自动备份。",
        ),
    );
    if (!data.backups.length)
        page.append(
            empty("还没有备份", "第一次修改已有文件后，备份会出现在这里。"),
        );
    const time = new Intl.DateTimeFormat("zh-CN", {
        dateStyle: "medium",
        timeStyle: "medium",
        hour12: false,
    });
    for (const { path, backup } of data.backups) {
        const date = time.format(new Date(Number(backup) / 1_000_000));
        const row = el("div", "setting backup");
        const copy = el("div", "copy");
        copy.append(el("strong", "", path), el("small", "", date));
        row.append(
            icon("file"),
            copy,
            button("恢复", "backups", "", async () => {
                if (
                    !(await dialog(
                        "恢复这份备份？",
                        `${path} 将恢复至 ${date} 的版本。`,
                        "确认恢复",
                    ))
                )
                    return;
                await change(path, { action: "restore", backup });
            }),
        );
        page.append(row);
    }
    $("detail").append(page);
}
refresh();
