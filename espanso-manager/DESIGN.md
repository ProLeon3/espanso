---
name: Espanso 配置管理
description: 随程序提供的中文本机编辑工具
colors:
  primary: "#007667"
  primary-deep: "#00584e"
  ink: "#1c302e"
  muted: "#596c69"
  background: "#ffffff"
  sidebar: "#f3f7f6"
  error: "#ad352e"
typography:
  body:
    fontFamily: "Segoe UI, Microsoft YaHei UI, PingFang SC, Noto Sans CJK SC, sans-serif"
    fontSize: "15px"
    lineHeight: 1.55
rounded:
  control: "8px"
spacing:
  regular: "8px"
  field: "23px"
components:
  button-primary:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.background}"
    rounded: "{rounded.control}"
    padding: "8px 15px"
---

# 配置管理界面

## 配色与文字

沿用 Espanso 的程序图标。主操作、选中项和开启状态使用青绿色，删除和错误使用红色。状态同时以文字或控件位置标明。中文优先使用系统字体，触发词用等宽字体，帮助用户核对冒号和空格。

## 布局

桌面上左侧切换功能和文件，中间搜索与选择短语，右侧编辑并预览。设置表单把说明和对应控件放在同一行，保存操作固定在可滚动区域底部。窗口宽度不超过 900 像素时，用抽屉打开导航，列表和编辑器分开显示。

## 操作反馈

只读规则显示锁和文字标识，表单短语显示「表单」标识。修改尚未保存时，切换页面前提示确认。保存成功短暂提示，失败时保留表单并显示原因。删除、恢复和放弃修改使用确认对话框。界面资源全部来自本机。
