use crate::commands::Context;
use crate::compositor::Compositor;
use crate::debug_ui::{self, DebugVariablesUi, VarKind, VarNode};
use crate::job::Callback;
use crate::ui::{self, Prompt, PromptEvent};
use helix_core::Selection;
use helix_dap as dap;
use helix_view::editor::DapIntent;
use helix_view::Editor;
use std::collections::HashSet;

pub(super) fn collect_variables<'a>(
    handle: &'a helix_dap::DapHandle,
    reference: usize,
    depth: usize,
    parent_path: &'a str,
    expanded: &'a HashSet<String>,
    nodes: &'a mut Vec<VarNode>,
) -> futures_util::future::BoxFuture<'a, helix_dap::Result<()>> {
    Box::pin(async move {
        let vars = handle.variables(reference).await?;
        for var in vars {
            let path = format!("{parent_path}/{}", var.name);
            let has_children = var.variables_reference > 0;
            let is_expanded = has_children && expanded.contains(&path);
            nodes.push(VarNode {
                name: var.name.clone(),
                value: var.value,
                ty: var.ty.unwrap_or_default(),
                variables_reference: var.variables_reference,
                parent_ref: Some(reference),
                parent_name: Some(var.name.clone()),
                path: path.clone(),
                depth,
                kind: VarKind::Variable,
                has_children,
                expanded: is_expanded,
            });
            if is_expanded && depth < 4 && var.variables_reference > 0 {
                collect_variables(
                    handle,
                    var.variables_reference,
                    depth + 1,
                    &path,
                    expanded,
                    nodes,
                )
                .await?;
            }
        }
        Ok(())
    })
}
pub(super) async fn fetch_variables_ui(
    handle: &helix_dap::DapHandle,
    frame_id: usize,
    expanded: HashSet<String>,
    watches: Vec<String>,
) -> Result<DebugVariablesUi, String> {
    let scopes = handle
        .scopes(frame_id)
        .await
        .map_err(|e| format!("scopes 失败: {e}"))?;
    let mut nodes = Vec::new();
    for scope in scopes {
        if scope.name.eq_ignore_ascii_case("registers") {
            continue;
        }
        let scope_path = format!("scope:{}", scope.name);
        nodes.push(VarNode {
            name: scope.name.clone(),
            value: String::new(),
            ty: String::new(),
            variables_reference: scope.variables_reference,
            parent_ref: None,
            parent_name: None,
            path: scope_path.clone(),
            depth: 0,
            kind: VarKind::Scope,
            has_children: true,
            expanded: true,
        });
        if let Err(err) = collect_variables(
            handle,
            scope.variables_reference,
            1,
            &scope_path,
            &expanded,
            &mut nodes,
        )
        .await
        {
            nodes.push(VarNode {
                name: "<error>".to_string(),
                value: format!("{err}"),
                ty: String::new(),
                variables_reference: 0,
                parent_ref: Some(scope.variables_reference),
                parent_name: None,
                path: format!("{scope_path}/<error>"),
                depth: 1,
                kind: VarKind::Variable,
                has_children: false,
                expanded: false,
            });
        }
    }
    for expr in watches {
        let path = format!("watch:{expr}");
        let result = handle
            .request::<dap::requests::Evaluate>(dap::requests::EvaluateArguments {
                expression: expr.clone(),
                frame_id: Some(frame_id),
                context: None,
                format: None,
            })
            .await;
        let node = match result {
            Ok(resp) => VarNode {
                name: expr,
                value: resp.result,
                ty: resp.ty.unwrap_or_default(),
                variables_reference: resp.variables_reference,
                parent_ref: None,
                parent_name: None,
                path,
                depth: 0,
                kind: VarKind::Watch,
                has_children: false,
                expanded: false,
            },
            Err(err) => VarNode {
                name: expr,
                value: format!("<error: {err}>"),
                ty: String::new(),
                variables_reference: 0,
                parent_ref: None,
                parent_name: None,
                path,
                depth: 0,
                kind: VarKind::Watch,
                has_children: false,
                expanded: false,
            },
        };
        nodes.push(node);
    }
    Ok(DebugVariablesUi {
        nodes,
        line_nodes: Vec::new(),
        expanded,
        frame_id: Some(frame_id),
    })
}
pub(super) fn render_variables_ui(ui: &mut DebugVariablesUi) -> String {
    let mut lines: Vec<(String, Option<usize>)> = Vec::new();
    lines.push(("Debug Variables (read-only)".to_string(), None));
    lines.push((String::new(), None));
    if ui.nodes.is_empty() {
        lines.push(("(no variables)".to_string(), None));
    }
    for (idx, node) in ui.nodes.iter().enumerate() {
        let line = match node.kind {
            VarKind::Scope => format!("▾ {}", node.name),
            VarKind::Variable => {
                let mark = if node.has_children {
                    if node.expanded {
                        "▾"
                    } else {
                        "▸"
                    }
                } else {
                    " "
                };
                let ty = if node.ty.is_empty() {
                    String::new()
                } else {
                    format!(" :{}", node.ty)
                };
                format!(
                    "{}{} {} = {}{}",
                    "  ".repeat(node.depth),
                    mark,
                    node.name,
                    node.value,
                    ty
                )
            }
            VarKind::Watch => {
                let ty = if node.ty.is_empty() {
                    String::new()
                } else {
                    format!(" :{}", node.ty)
                };
                format!("⌚ {} = {}{}", node.name, node.value, ty)
            }
        };
        lines.push((line, Some(idx)));
    }
    let mut text = String::new();
    ui.line_nodes.clear();
    for (line, node) in lines {
        text.push_str(&line);
        text.push('\n');
        ui.line_nodes.push(node);
    }
    text
}
fn word_at(text: &helix_core::RopeSlice, pos: usize) -> Option<String> {
    let is_word =
        |c: char| c.is_alphanumeric() || c == '_' || c == '.' || c == ':' || c == '>' || c == '-';
    let len = text.len_chars();
    if len == 0 {
        return None;
    }
    let start_at = pos.min(len - 1);
    let mut start = start_at;
    while start > 0 && is_word(text.char(start - 1)) {
        start -= 1;
    }
    let mut end = start_at;
    while end + 1 < len && is_word(text.char(end + 1)) {
        end += 1;
    }
    let word: String = text.slice(start..end + 1).chars().collect();
    let word = word
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '_')
        .to_string();
    if word.is_empty() {
        None
    } else {
        Some(word)
    }
}

/// 光标下的标识符（用于 `K` 求值）。取不到就返回 None。
pub(super) fn word_under_cursor(editor: &mut Editor) -> Option<String> {
    let (view, doc) = current!(editor);
    let text = doc.text().slice(..);
    let pos = doc.selection(view.id).primary().cursor(text);
    word_at(&text, pos)
}
/// `K`（调试态）/ `:debug-eval-under-cursor`：对光标下的标识符求值，结果显示在状态栏。
pub fn dap_eval_under_cursor(cx: &mut Context) {
    let Some(expr) = word_under_cursor(cx.editor) else {
        cx.editor.set_error("光标下没有可求值的标识符");
        return;
    };
    let debugger = match cx.editor.debug_adapters.get_active_client() {
        Some(d) => d,
        None => {
            cx.editor
                .set_error("求值：没有活动调试会话（先 :debug-start）");
            return;
        }
    };
    if debugger.caps.is_none() {
        cx.editor
            .set_error("求值：调试会话还没就绪（adapter 启动中）");
        return;
    }
    let handle = debugger.handle();
    // 带上**当前栈帧 id**：不带的话 lldb-dap 会拒绝（`context: hover` + 无帧 ⇒ success:false）
    let frame_id = debugger.current_stack_frame().map(|f| f.id);
    let args = dap::requests::EvaluateArguments {
        expression: expr.clone(),
        frame_id,
        context: Some("hover".to_string()),
        format: None,
    };
    let request = handle.call::<dap::requests::Evaluate>(args);
    // 不走 `dap_callback`：那个把失败吞进日志（表达式写错时"按了没反应"）。
    // 这里成功/失败都给状态栏一条消息。
    cx.jobs.callback(async move {
        let call: anyhow::Result<Callback> = match request.await {
            Ok(json) => {
                let resp: dap::requests::EvaluateResponse = serde_json::from_value(json)?;
                let ty = resp.ty.unwrap_or_default();
                let mut body = String::new();
                if !ty.is_empty() {
                    body.push_str(&format!("`{ty}`\n\n"));
                }
                body.push_str("```text\n");
                body.push_str(&resp.result);
                body.push_str("\n```");
                Ok(Callback::EditorCompositor(Box::new(
                    move |editor: &mut Editor, compositor: &mut Compositor, _js| {
                        use crate::ui::{lsp::hover::Hover, Popup};
                        let hover = helix_lsp::lsp::Hover {
                            contents: helix_lsp::lsp::HoverContents::Markup(
                                helix_lsp::lsp::MarkupContent {
                                    kind: helix_lsp::lsp::MarkupKind::Markdown,
                                    value: format!("DAP: `{expr}`\n\n{body}"),
                                },
                            ),
                            range: None,
                        };
                        let contents =
                            Hover::new(vec![("DAP".to_string(), hover)], editor.syn_loader.clone());
                        let popup = Popup::new(Hover::ID, contents).auto_close(true);
                        compositor.replace_or_push(Hover::ID, popup);
                    },
                )))
            }
            Err(err) => Ok(Callback::EditorCompositor(Box::new(
                move |editor: &mut Editor, _c: &mut Compositor, _js| {
                    editor.set_error(format!("求值 {expr} 失败: {err:#}"))
                },
            ))),
        };
        call
    });
}
pub fn dap_variables(cx: &mut Context) {
    // 前置条件全在这里挡住（同步、错误明确）；真正拉数据交给 `dispatch_dap_intents`
    // —— 那是异步的，不能 `block_on` 卡 UI（一次变量视图要 1+2N 次往返）。
    let debugger = debugger!(cx.editor);

    if debugger.thread_id.is_none() {
        cx.editor
            .set_status("Cannot access variables while target is running.");
        return;
    }
    let (frame, thread_id) = match (debugger.active_frame, debugger.thread_id) {
        (Some(frame), Some(thread_id)) => (frame, thread_id),
        _ => {
            cx.editor
                .set_status("Cannot find current stack frame to access variables.");
            return;
        }
    };

    let frame_id = match debugger
        .stack_frames
        .get(&thread_id)
        .and_then(|frames| frames.get(frame))
    {
        Some(stack_frame) => stack_frame.id,
        None => {
            cx.editor.set_error(format!(
                "Failed to get stack frame for thread {thread_id} and frame {frame}."
            ));
            return;
        }
    };

    cx.editor.dap_intents.push(DapIntent::Variables {
        frame_id,
        focus: true,
    });
}
pub(super) fn open_path_at_line(editor: &mut Editor, path: &std::path::Path, line: usize) -> bool {
    if let Err(err) = editor.open(path, helix_view::editor::Action::Replace) {
        editor.set_error(format!("无法打开 {}: {err}", path.display()));
        return false;
    }
    let (view, doc) = current!(editor);
    let last = doc.text().len_lines().saturating_sub(1);
    let pos = doc.text().line_to_char(line.min(last));
    doc.set_selection(view.id, Selection::point(pos));
    true
}
pub(super) fn active_debug_handle(
    editor: &Editor,
) -> Result<(helix_dap::DapHandle, Option<usize>, u64), String> {
    let client = editor
        .debug_adapters
        .get_active_client()
        .ok_or_else(|| "没有活动调试会话（先 :debug-start）".to_string())?;
    let public = editor
        .debug_adapters
        .active_id()
        .and_then(|id| editor.debug_adapters.public_id(id))
        .unwrap_or(0);
    Ok((
        client.handle(),
        client.current_stack_frame().map(|f| f.id),
        public,
    ))
}
pub(super) fn refresh_variables_intent(editor: &mut Editor, focus: bool) -> bool {
    let Some(client) = editor.debug_adapters.get_active_client() else {
        editor.set_error("没有活动调试会话（先 :debug-start）");
        return false;
    };
    let Some(frame_id) = client.current_stack_frame().map(|f| f.id) else {
        editor.set_status("Cannot access variables while target is running.");
        return false;
    };
    editor
        .dap_intents
        .push(DapIntent::Variables { frame_id, focus });
    true
}
// ============================ `:` 命令（与键位同一实现） ============================
//
// 为什么要有：DAP 动作原先**只有键位**（`<space>G b` 之类），`:` 补全里一个都看不到 ——
// 用户的原话就是"完全找不到怎么进入"。这里把常用的几个接成 typed 命令，
// 实现一律走 `DapIntent`（与键位路径完全同一条代码）。

// ============================ 核心调试视图命令 ============================

/// `:debug-output`（兼容入口：没有布局上下文时退回旧聚焦行为）。
pub fn debug_output_open(editor: &mut Editor) {
    if debug_ui::refresh_output(editor, true).is_none() {
        editor.set_error("无法打开调试输出 buffer");
    }
}
/// `:debug-output`：在固定 `inspect` 槽位打开/复用只读输出 buffer。
pub fn debug_output_open_in_layout(
    editor: &mut Editor,
    compositor: &mut Compositor,
    js: Option<&mut helix_js::host::JsHost>,
) {
    let text = debug_ui::output_buffer_text(editor);
    if debug_ui::open_debug_view_in_inspect_slot(
        editor,
        compositor,
        js,
        debug_ui::OUTPUT_KEY,
        debug_ui::OUTPUT_TITLE,
        &text,
        true,
    )
    .is_none()
    {
        editor.set_error("无法打开调试输出 buffer");
    }
}
/// `:debug-output-clear`
pub fn debug_output_clear(editor: &mut Editor) {
    editor.debug_output.clear();
    debug_ui::refresh_output(editor, false);
    editor.set_status("调试输出已清空");
}
/// `:debug-eval [expr]`：无参数时打开提示符（预填选区/光标词）。
pub fn eval_expression(cx: &mut crate::compositor::Context, expr: String) {
    if expr.trim().is_empty() {
        cx.editor.set_error("debug-eval: 需要一个表达式");
        return;
    }
    let (handle, frame_id, session) = match active_debug_handle(cx.editor) {
        Ok(v) => v,
        Err(err) => {
            cx.editor.set_error(err);
            return;
        }
    };
    let job = Box::pin(async move {
        let result = handle
            .request::<dap::requests::Evaluate>(dap::requests::EvaluateArguments {
                expression: expr.clone(),
                frame_id,
                context: None,
                format: None,
            })
            .await;
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, _js| match result {
                Ok(resp) => {
                    let ty = resp
                        .ty
                        .filter(|t| !t.is_empty())
                        .map(|t| format!(" :{t}"))
                        .unwrap_or_default();
                    let line = format!("{expr} = {}{ty}", resp.result);
                    editor.push_debug_output(session, "eval", &line);
                    debug_ui::refresh_output(editor, false);
                    editor.set_status(line);
                }
                Err(err) => editor.set_error(format!("debug-eval 失败: {err}")),
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}
pub fn eval_prompt(cx: &mut crate::compositor::Context) {
    let prefill = selected_expression(cx.editor).unwrap_or_default();
    let job = Box::pin(async move {
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, compositor: &mut Compositor, _js| {
                let mut prompt = Prompt::new(
                    "debug-eval:".into(),
                    None,
                    ui::completers::none,
                    move |cx, input: &str, event: PromptEvent| {
                        if event == PromptEvent::Validate {
                            eval_expression(cx, input.to_string());
                        }
                    },
                );
                if !prefill.is_empty() {
                    prompt.insert_str(&prefill, editor);
                }
                compositor.push(Box::new(prompt));
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}
pub(super) fn selected_expression(editor: &mut Editor) -> Option<String> {
    let selected = {
        let (view, doc) = current!(editor);
        let sel = doc.selection(view.id).primary();
        doc.text().slice(sel.from()..sel.to()).to_string()
    };
    let trimmed = selected.trim();
    if !trimmed.is_empty() {
        return Some(trimmed.to_string());
    }
    word_under_cursor(editor)
}
/// `:debug-add-watch [expr]`
pub fn add_watch(cx: &mut crate::compositor::Context, expr: Option<String>) {
    let expr = match expr {
        Some(expr) if !expr.trim().is_empty() => expr,
        _ => match selected_expression(cx.editor) {
            Some(e) => e,
            None => {
                cx.editor
                    .set_error("debug-add-watch: 需要表达式或光标下的词");
                return;
            }
        },
    };
    if !cx.editor.debug_watches.contains(&expr) {
        cx.editor.debug_watches.push(expr.clone());
    }
    let focus = cx.editor.debug_variables_doc.is_none();
    if !refresh_variables_intent(cx.editor, focus) {
        return;
    }
    cx.editor.set_status(format!("Watch: {expr}"));
}
/// `:debug-clear-watches`
pub fn clear_watches(cx: &mut crate::compositor::Context) {
    cx.editor.debug_watches.clear();
    if cx.editor.debug_variables_doc.is_some() {
        refresh_variables_intent(cx.editor, false);
    }
    cx.editor.set_status("Watches 已清空");
}
/// `:debug-copy-value`：复制当前变量行 / 选区的值。
pub fn copy_value(cx: &mut crate::compositor::Context) {
    let value = if let Some(node) = debug_ui::node_at_cursor(cx.editor) {
        node.value
    } else {
        let selected = {
            let (view, doc) = current_ref!(cx.editor);
            let sel = doc.selection(view.id).primary();
            doc.text().slice(sel.from()..sel.to()).to_string()
        };
        if selected.trim().is_empty() {
            cx.editor
                .set_error("debug-copy-value: 光标不在变量行且没有选区");
            return;
        }
        selected
    };
    let _ = cx.editor.registers.write('"', vec![value.clone()]);
    let _ = cx.editor.registers.write('+', vec![value.clone()]);
    cx.editor.set_status(format!("已复制: {value}"));
}
/// `:debug-set-value <value>`
pub fn set_value(cx: &mut crate::compositor::Context, value: String) {
    let Some(node) = debug_ui::node_at_cursor(cx.editor) else {
        cx.editor.set_error("debug-set-value: 光标不在变量/监视行");
        return;
    };
    let (handle, frame_id, _) = match active_debug_handle(cx.editor) {
        Ok(v) => v,
        Err(err) => {
            cx.editor.set_error(err);
            return;
        }
    };
    let job = Box::pin(async move {
        let result = match node.kind {
            VarKind::Watch => handle
                .set_expression(node.name.clone(), value.clone(), frame_id)
                .await
                .map(|r| r.value),
            VarKind::Variable => match (node.parent_ref, node.parent_name.clone()) {
                (Some(reference), Some(name)) => handle
                    .set_variable(reference, name, value.clone())
                    .await
                    .map(|r| r.value),
                _ => Err(helix_dap::Error::Other(anyhow::anyhow!(
                    "这个节点没有父引用，无法设值"
                ))),
            },
            VarKind::Scope => Err(helix_dap::Error::Other(anyhow::anyhow!("作用域不能设值"))),
        };
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, _js| match result {
                Ok(now) => {
                    let line = format!("{} = {now}", node.name);
                    let session = editor
                        .debug_adapters
                        .active_id()
                        .and_then(|id| editor.debug_adapters.public_id(id))
                        .unwrap_or(0);
                    editor.push_debug_output(session, "set", &line);
                    debug_ui::refresh_output(editor, false);
                    editor.set_status(format!("已设值: {line}"));
                    refresh_variables_intent(editor, false);
                }
                Err(err) => editor.set_error(format!("debug-set-value 失败: {err}")),
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}
/// `:debug-expand` / `:debug-collapse`
pub fn set_expanded(cx: &mut crate::compositor::Context, expand: bool) {
    let Some(node) = debug_ui::node_at_cursor(cx.editor) else {
        cx.editor.set_error("debug-expand: 光标不在变量行");
        return;
    };
    if !node.has_children {
        cx.editor.set_status("该变量没有子节点");
        return;
    }
    let mut ui = debug_ui::variables_ui(cx.editor);
    if expand {
        ui.expanded.insert(node.path.clone());
    } else {
        ui.expanded.remove(&node.path);
    }
    debug_ui::set_variables_ui(cx.editor, ui);
    refresh_variables_intent(cx.editor, false);
}
pub(super) fn frame_instruction_pointer(editor: &Editor) -> Option<String> {
    editor
        .debug_adapters
        .get_active_client()
        .and_then(|c| c.current_stack_frame())
        .and_then(|f| f.instruction_pointer_reference.clone())
}
pub(super) fn parse_count(args: &[String], idx: usize, default: usize) -> usize {
    args.get(idx)
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(default)
}
/// `:debug-disassemble [address]`
pub fn disassemble(cx: &mut crate::compositor::Context, args: &[String]) {
    let (handle, _frame_id, _) = match active_debug_handle(cx.editor) {
        Ok(v) => v,
        Err(err) => {
            cx.editor.set_error(err);
            return;
        }
    };
    let address = args
        .first()
        .cloned()
        .or_else(|| frame_instruction_pointer(cx.editor));
    let Some(address) = address else {
        cx.editor
            .set_error("debug-disassemble: 需要地址（当前帧没有 instructionPointerReference）");
        return;
    };
    let count = parse_count(args, 1, 32);
    let job = Box::pin(async move {
        let result = handle.disassemble(address.clone(), count, None, None).await;
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, compositor: &mut Compositor, js| match result {
                Ok(instructions) => {
                    let mut text = format!("Disassembly @ {address}\n\n");
                    for ins in instructions {
                        let symbol = ins.symbol.unwrap_or_default();
                        let location = ins
                            .location
                            .and_then(|s| s.path)
                            .map(|p| format!(" {}", p.display()))
                            .unwrap_or_default();
                        text.push_str(&format!(
                            "{}  {}{}  {}\n",
                            ins.address, ins.instruction, location, symbol
                        ));
                    }
                    let _ = debug_ui::open_debug_view_in_inspect_slot(
                        editor,
                        compositor,
                        js,
                        debug_ui::DISASSEMBLY_KEY,
                        debug_ui::DISASSEMBLY_TITLE,
                        &text,
                        true,
                    );
                }
                Err(err) => editor.set_error(format!("debug-disassemble 失败: {err}")),
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}
pub(super) fn decode_base64(input: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => continue,
        } as u32;
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    out
}
/// `:debug-memory [address] [count]`
pub fn memory(cx: &mut crate::compositor::Context, args: &[String]) {
    let (handle, _frame_id, _) = match active_debug_handle(cx.editor) {
        Ok(v) => v,
        Err(err) => {
            cx.editor.set_error(err);
            return;
        }
    };
    let address = args
        .first()
        .cloned()
        .or_else(|| frame_instruction_pointer(cx.editor));
    let Some(address) = address else {
        cx.editor
            .set_error("debug-memory: 需要地址（当前帧没有 instructionPointerReference）");
        return;
    };
    let count = parse_count(args, 1, 64);
    let job = Box::pin(async move {
        let result = handle.read_memory(address.clone(), count, None).await;
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, compositor: &mut Compositor, js| match result {
                Ok(resp) => {
                    let bytes = decode_base64(&resp.data);
                    let base = u64::from_str_radix(
                        resp.address
                            .trim_start_matches("0x")
                            .trim_start_matches("0X"),
                        16,
                    )
                    .ok();
                    let mut text = format!("Memory @ {}\n\n", resp.address);
                    for (chunk_idx, chunk) in bytes.chunks(16).enumerate() {
                        let addr = base.map(|b| b + (chunk_idx * 16) as u64);
                        let mut hex = String::new();
                        for (i, byte) in chunk.iter().enumerate() {
                            if i == 8 {
                                hex.push(' ');
                            }
                            hex.push_str(&format!("{byte:02x} "));
                        }
                        let ascii: String = chunk
                            .iter()
                            .map(|b| {
                                if (0x20..0x7f).contains(b) {
                                    *b as char
                                } else {
                                    '.'
                                }
                            })
                            .collect();
                        if let Some(addr) = addr {
                            text.push_str(&format!("{addr:016x}  {:<48}  {ascii}\n", hex));
                        } else {
                            text.push_str(&format!(
                                "{:<16}  {:<48}  {ascii}\n",
                                chunk_idx * 16,
                                hex
                            ));
                        }
                    }
                    if let Some(n) = resp.unreadable_bytes {
                        if n > 0 {
                            text.push_str(&format!("\nunreadable bytes: {n}\n"));
                        }
                    }
                    let _ = debug_ui::open_debug_view_in_inspect_slot(
                        editor,
                        compositor,
                        js,
                        debug_ui::MEMORY_KEY,
                        debug_ui::MEMORY_TITLE,
                        &text,
                        true,
                    );
                }
                Err(err) => editor.set_error(format!("debug-memory 失败: {err}")),
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}
/// `:debug-exception-info`：把当前线程的异常详情写成只读 buffer。
pub fn exception_info(cx: &mut crate::compositor::Context) {
    let (handle, _, _) = match active_debug_handle(cx.editor) {
        Ok(v) => v,
        Err(err) => {
            cx.editor.set_error(err);
            return;
        }
    };
    let Some(thread_id) = cx
        .editor
        .debug_adapters
        .get_active_client()
        .and_then(|c| c.thread_id)
    else {
        cx.editor
            .set_error("debug-exception-info: 当前没有停止线程");
        return;
    };
    let job = Box::pin(async move {
        let result = handle.exception_info(thread_id).await;
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, compositor: &mut Compositor, js| match result {
                Ok(info) => {
                    let mut text = String::new();
                    text.push_str(&format!("Exception: {}\n", info.exception_id));
                    if let Some(desc) = info.description {
                        text.push_str(&format!("Description: {desc}\n"));
                    }
                    if let Some(mode) = info.break_mode {
                        text.push_str(&format!("Break mode: {mode}\n"));
                    }
                    if let Some(details) = info.details {
                        text.push_str(&format!(
                            "Details:\n{}\n",
                            serde_json::to_string_pretty(&details).unwrap_or_default()
                        ));
                    }
                    let _ = debug_ui::open_debug_view_in_inspect_slot(
                        editor,
                        compositor,
                        js,
                        debug_ui::EXCEPTIONS_KEY,
                        debug_ui::EXCEPTIONS_TITLE,
                        &text,
                        true,
                    );
                }
                Err(err) => editor.set_error(format!("debug-exception-info 失败: {err}")),
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}
/// `:debug-variables`（弹层列作用域/变量）
pub fn typed_variables(cx: &mut crate::compositor::Context) {
    let Some(debugger) = cx.editor.debug_adapters.get_active_client() else {
        cx.editor.set_error("没有活动调试会话（先 :debug-start）");
        return;
    };
    let (Some(thread_id), Some(frame)) = (debugger.thread_id, debugger.active_frame) else {
        cx.editor
            .set_status("Cannot access variables while target is running.");
        return;
    };
    let Some(frame_id) = debugger
        .stack_frames
        .get(&thread_id)
        .and_then(|frames| frames.get(frame))
        .map(|f| f.id)
    else {
        cx.editor
            .set_error(format!("Failed to get stack frame for thread {thread_id}"));
        return;
    };
    cx.editor.dap_intents.push(DapIntent::Variables {
        frame_id,
        focus: true,
    });
}
#[cfg(test)]
mod debug_view_tests {
    use super::*;

    #[test]
    fn renders_variables_tree_lines_and_node_map() {
        let mut ui = DebugVariablesUi {
            nodes: vec![
                VarNode {
                    name: "Locals".into(),
                    value: String::new(),
                    ty: String::new(),
                    variables_reference: 1,
                    parent_ref: None,
                    parent_name: None,
                    path: "scope:Locals".into(),
                    depth: 0,
                    kind: VarKind::Scope,
                    has_children: true,
                    expanded: true,
                },
                VarNode {
                    name: "a".into(),
                    value: "2".into(),
                    ty: "i32".into(),
                    variables_reference: 0,
                    parent_ref: Some(1),
                    parent_name: Some("a".into()),
                    path: "scope:Locals/a".into(),
                    depth: 1,
                    kind: VarKind::Variable,
                    has_children: false,
                    expanded: false,
                },
                VarNode {
                    name: "a + b".into(),
                    value: "5".into(),
                    ty: "i32".into(),
                    variables_reference: 0,
                    parent_ref: None,
                    parent_name: None,
                    path: "watch:a + b".into(),
                    depth: 0,
                    kind: VarKind::Watch,
                    has_children: false,
                    expanded: false,
                },
            ],
            line_nodes: Vec::new(),
            expanded: HashSet::new(),
            frame_id: Some(7),
        };
        let text = render_variables_ui(&mut ui);
        assert!(text.contains("Debug Variables (read-only)"), "{text}");
        assert!(text.contains("▾ Locals"), "{text}");
        assert!(text.contains("  a = 2 :i32"), "{text}");
        assert!(text.contains("⌚ a + b = 5 :i32"), "{text}");
        // 行映射与输出行一一对应；只有节点行有下标。
        assert_eq!(ui.line_nodes.len(), text.lines().count());
        assert!(ui.line_nodes[0].is_none());
        assert_eq!(ui.line_nodes[2], Some(0));
        assert_eq!(ui.line_nodes[3], Some(1));
        assert_eq!(ui.line_nodes[4], Some(2));
    }

    #[test]
    fn word_at_extracts_identifier_without_collecting_chars() {
        let rope = helix_core::Rope::from_str("let foo_bar = a.b;");
        let slice = rope.slice(..);
        assert_eq!(word_at(&slice, 6).as_deref(), Some("foo_bar"));
        assert_eq!(word_at(&slice, 0).as_deref(), Some("let"));
        let punct = helix_core::Rope::from_str("(x)");
        assert_eq!(word_at(&punct.slice(..), 0).as_deref(), Some("x"));
        let empty = helix_core::Rope::new();
        assert_eq!(word_at(&empty.slice(..), 0), None);
    }

    #[test]
    fn decodes_base64_for_memory_view() {
        assert_eq!(decode_base64("aGVsbG8="), b"hello");
        assert_eq!(decode_base64("AAEC"), vec![0, 1, 2]);
        assert_eq!(decode_base64(""), Vec::<u8>::new());
    }
}
