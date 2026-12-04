// CodeMirror 6 编辑器，嵌在 FileMindMap 的备注面板里。
// Rust 端通过 window.fmmOpen(path, text, theme) 打开，window.fmmTheme(t) 换主题。
// 保存时调用 window.ipc.postMessage(JSON)。

import { EditorView, basicSetup } from "codemirror";
import { markdown } from "@codemirror/lang-markdown";
import { EditorState, Compartment } from "@codemirror/state";
import { keymap, placeholder } from "@codemirror/view";
import { defaultKeymap } from "@codemirror/commands";

const themeCompartment = new Compartment();

function buildTheme(dark) {
  const bg = dark ? "#14161c" : "#ffffff";
  const fg = dark ? "#e4e9f3" : "#1c212b";
  const dim = dark ? "#7d8798" : "#8b93a3";
  const sel = dark ? "#2b3446" : "#dbe6ff";
  const caret = dark ? "#6ea8ff" : "#1f6feb";
  const line = dark ? "#222630" : "#eef1f6";
  const panel = dark ? "#191c24" : "#f7f8fa";

  return EditorView.theme(
    {
      "&": { color: fg, backgroundColor: "transparent", height: "100%" },
      ".cm-content": {
        caretColor: caret,
        fontFamily:
          'ui-monospace, "SF Mono", "JetBrains Mono", Menlo, Consolas, "PingFang SC", monospace',
        fontSize: "13px",
        lineHeight: "1.65",
        padding: "10px 0",
      },
      ".cm-scroller": { fontFamily: "inherit", overflow: "auto" },
      "&.cm-focused": { outline: "none" },
      ".cm-cursor, .cm-dropCursor": { borderLeftColor: caret, borderLeftWidth: "2px" },
      "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection":
        { backgroundColor: sel },
      ".cm-activeLine": { backgroundColor: dark ? "#1b1f28" : "#f6f8fb" },
      ".cm-gutters": {
        backgroundColor: panel,
        color: dim,
        border: "none",
        borderRight: `1px solid ${line}`,
      },
      ".cm-activeLineGutter": { backgroundColor: dark ? "#20242e" : "#eef2f8", color: fg },
      ".cm-panels": { backgroundColor: panel, color: dim },
      ".cm-tooltip": {
        backgroundColor: panel,
        border: `1px solid ${line}`,
        borderRadius: "6px",
        color: fg,
      },
      ".cm-tooltip-autocomplete > ul > li[aria-selected]": {
        backgroundColor: dark ? "#2a3242" : "#e3ecff",
        color: fg,
      },
      ".cm-selectionMatch": { backgroundColor: dark ? "#2a3550" : "#dbe8ff" },
      ".cm-searchMatch": { backgroundColor: dark ? "#4a3a12" : "#ffe9a8" },
      ".cm-scroller::-webkit-scrollbar": { width: "10px", height: "10px" },
      ".cm-scroller::-webkit-scrollbar-thumb": {
        background: dark ? "#333a48" : "#c8cedb",
        borderRadius: "5px",
      },
      ".cm-scroller::-webkit-scrollbar-track": { background: "transparent" },
      ".ͼc, .ͼd, .ͼe": { color: "" }, // 占位，避免未使用告警
    },
    { dark },
  );
}

let view = null;
let currentPath = null;
let saveTimer = null;
let lastSaved = "";

function post(msg) {
  try {
    window.ipc.postMessage(JSON.stringify(msg));
  } catch (e) {
    console.error(e);
  }
}

function scheduleSave(text) {
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = setTimeout(() => {
    if (text !== lastSaved) {
      lastSaved = text;
      post({ type: "save", path: currentPath, text });
      flash("已保存");
    }
  }, 500);
}

let flashTimer = null;
function flash(msg) {
  const el = document.getElementById("hint");
  if (!el) return;
  el.textContent = msg;
  el.style.opacity = "1";
  if (flashTimer) clearTimeout(flashTimer);
  flashTimer = setTimeout(() => (el.style.opacity = "0"), 1200);
}

const updateListener = EditorView.updateListener.of((u) => {
  if (u.docChanged) scheduleSave(u.state.doc.toString());
});

function mount(text, dark) {
  const host = document.getElementById("editor");
  if (view) view.destroy();
  lastSaved = text;
  view = new EditorView({
    state: EditorState.create({
      doc: text,
      extensions: [
        basicSetup,
        markdown(),
        keymap.of(defaultKeymap),
        placeholder("写点什么……支持 Markdown，⌘B / ⌘I 等快捷键可用"),
        EditorView.lineWrapping,
        themeCompartment.of(buildTheme(dark)),
        updateListener,
      ],
    }),
    parent: host,
  });
  setTimeout(() => view.focus(), 30);
}

window.fmmOpen = function (path, title, text, dark) {
  currentPath = path;
  document.getElementById("title").textContent = title;
  document.getElementById("path").textContent = path;
  document.body.classList.add("open");
  mount(text || "", dark);
  requestAnimationFrame(() => view && view.focus());
};

window.fmmClose = function () {
  document.body.classList.remove("open");
  if (view) {
    view.destroy();
    view = null;
  }
  currentPath = null;
};

window.fmmTheme = function (dark) {
  if (view) {
    view.dispatch({ effects: themeCompartment.reconfigure(buildTheme(dark)) });
  }
  document.body.classList.toggle("dark", dark);
};

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    e.preventDefault();
    flushAndClose();
  }
  if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
    e.preventDefault();
    flushAndClose();
  }
});

function flushAndClose() {
  if (view && currentPath) {
    const text = view.state.doc.toString();
    if (text !== lastSaved) {
      post({ type: "save", path: currentPath, text });
    }
  }
  post({ type: "close" });
  window.fmmClose();
}

const closeBtn = document.getElementById("close");
if (closeBtn) closeBtn.addEventListener("click", flushAndClose);

const backdrop = document.getElementById("backdrop");
if (backdrop) backdrop.addEventListener("mousedown", flushAndClose);

document.body.classList.add("dark");
// 自检：注入一段文本，走完整的 dispatch → 防抖 → IPC 保存链路
window.fmmSelftest = function () {
  if (!view) return;
  view.dispatch({
    changes: {
      from: 0,
      to: view.state.doc.length,
      insert: "# 自检\n\nIPC 保存测试：" + new Date().toISOString() + "\n",
    },
  });
};
