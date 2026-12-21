# thumper

**為自主 AI 編程代理打造的本機執行與復原基座。**

[English](README.md) · [简体中文](README.zh-CN.md) · **繁體中文**

Thumper 維護預熱的沙箱工作區池、掛載工具鏈、為熱的套件快取建符號連結、保持常駐的背景 LSP 連線,並執行次秒級的本機編譯錯誤自癒。它是墊在 [korgex](https://github.com/New1Direction/korgex) 之下的那一層,把「模型改了個檔案」變成「模型改了個檔案、工作區跑了測試、結果被串流傳回——全部在一秒之內」。

本儲存庫提供兩塊互補的部分:

| 子目錄 | 語言 | 角色 |
|---|---|---|
| [`thumper/`](thumper/) | Rust | 原生 `thump` 二進位——ratatui TUI、點字電漿進度條、原生 Bun 執行器、NDJSON 事件流、ACP/stdio 代理模式 |
| [`thump/`](thump/) | Python | 語義工具層——在 Bun 執行時之上的結構化事件層,在原生路徑不可用時使用 |
| [`tests/`](tests/) | Python | Python 工具層的橫切測試 |

Rust 一側是快速路徑;Python 工具層是語義後備。在 `thump` 下,Python 的 `thump` 套件會透過 `THUMP_PARENT_ACTIVE=1` 自動升級到原生執行器——零設定。

---

## 快速開始

### 原生二進位(Rust)

```bash
cargo install thumper-cli        # 安裝 `thump` 二進位
thump --help
thump            # 全螢幕 TUI
thump --demo     # 上手示範(推薦的第一次執行)
```

> 在中國大陸?用 cargo 國內鏡像更快——見 korgex 文件的[在中國安裝](https://korgex-docs.pages.dev/zh-TW/docs/install-china)。

<details><summary>……或從原始碼建置</summary>

```bash
git clone https://github.com/New1Direction/thumper.git
cd thumper/thumper
cargo build --release
./target/release/thump --help
```
</details>

### 僅 Python 工具層

```bash
pip install thump
python -m thump --help
```

---

## 盒子裡有什麼

- **原生 Rust 執行器**——`bun install`、`bun run`、`bun add` 等經由串流解析器執行,帶真實離開碼
- **感知階段的電漿 TUI**——點字碎形進度,會隨 Bun 階段(解析 / 安裝 / 執行)、速度與效能分數而變化
- **自癒演練**——互動式錯誤卡片 →`[I]` 觸發復原 → 電漿「情緒」切換 → 成功
- **無頭模式**——`--json`、NDJSON 事件流、完整的 ACP(供 Zed / Neovim / Cursor 使用)
- **多語言產生器**——產生 FastAPI / axum / Go 伺服器,或把一個工具吸收為工具層 + API + 測試

每一塊的深入細節見 [`thumper/README.md`](thumper/README.md)(Rust 二進位)與 [`thump/README.md`](thump/README.md)(Python 工具層)。

---

## 狀態

- 全工作區 **50 個測試通過**(22 lib + 22 bin + 6 個 TMUX 驅動的端到端整合)
- Rust 與 Python 兩條路徑在本機使用上都已是生產級
- 已發佈:**`thumper-cli`** 在 [crates.io](https://crates.io/crates/thumper-cli)(即 `thump` 二進位)· **`thump`** 在 [PyPI](https://pypi.org/project/thump/)

---

## 相關專案

- [**korgex**](https://github.com/New1Direction/korgex) —— 跑在 thumper 之上的自主編程代理
- [**korg**](https://github.com/New1Direction/korg) —— 記錄每個代理決策的、按因果排序的事件帳本;兩者一同部署時,thumper 的事件會匯入 korg 的帳本
- [**korgchat**](https://github.com/New1Direction/korg/tree/main/apps/korgchat) —— 建立在同一本帳本上的聊天產品

---

## 授權

MIT 或 Apache-2.0,任選其一。
