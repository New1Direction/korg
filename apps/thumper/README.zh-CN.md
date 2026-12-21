# thumper

**为自主 AI 编程智能体打造的本地执行与恢复基座。**

[English](README.md) · **简体中文** · [繁體中文](README.zh-TW.md)

Thumper 维护预热的沙箱工作区池、挂载工具链、为热的包缓存建符号链接、保持常驻的后台 LSP 连接,并执行亚秒级的本地编译错误自愈。它是垫在 [korgex](https://github.com/New1Direction/korgex) 之下的那一层,把“模型改了个文件”变成“模型改了个文件、工作区跑了测试、结果被流式传回——全部在一秒之内”。

本仓库提供两块互补的部分:

| 子目录 | 语言 | 角色 |
|---|---|---|
| [`thumper/`](thumper/) | Rust | 原生 `thump` 二进制——ratatui TUI、盲文等离子进度条、原生 Bun 运行器、NDJSON 事件流、ACP/stdio 智能体模式 |
| [`thump/`](thump/) | Python | 语义框架——在 Bun 运行时之上的结构化事件层,在原生路径不可用时使用 |
| [`tests/`](tests/) | Python | Python 框架的横切测试 |

Rust 一侧是快速路径;Python 框架是语义后备。在 `thump` 下,Python 的 `thump` 包会通过 `THUMP_PARENT_ACTIVE=1` 自动升级到原生运行器——零配置。

---

## 快速开始

### 原生二进制(Rust)

```bash
cargo install thumper-cli        # 安装 `thump` 二进制
thump --help
thump            # 全屏 TUI
thump --demo     # 上手演示(推荐的第一次运行)
```

> 在中国大陆?用 cargo 国内镜像更快——见 korgex 文档的[在中国安装](https://korgex-docs.pages.dev/zh-CN/docs/install-china)。

<details><summary>……或从源码构建</summary>

```bash
git clone https://github.com/New1Direction/thumper.git
cd thumper/thumper
cargo build --release
./target/release/thump --help
```
</details>

### 仅 Python 框架

```bash
pip install thump
python -m thump --help
```

---

## 盒子里有什么

- **原生 Rust 运行器**——`bun install`、`bun run`、`bun add` 等经由流式解析器执行,带真实退出码
- **感知阶段的等离子 TUI**——盲文分形进度,会随 Bun 阶段(解析 / 安装 / 运行)、速度与性能分数而变化
- **自愈演练**——交互式错误卡片 →`[I]` 触发恢复 → 等离子“情绪”切换 → 成功
- **无头模式**——`--json`、NDJSON 事件流、完整的 ACP(供 Zed / Neovim / Cursor 使用)
- **多语言生成器**——生成 FastAPI / axum / Go 服务,或把一个工具吸收为框架 + API + 测试

每一块的深入细节见 [`thumper/README.md`](thumper/README.md)(Rust 二进制)与 [`thump/README.md`](thump/README.md)(Python 框架)。

---

## 状态

- 全工作区 **50 个测试通过**(22 lib + 22 bin + 6 个 TMUX 驱动的端到端集成)
- Rust 与 Python 两条路径在本地使用上都已是生产级
- 已发布:**`thumper-cli`** 在 [crates.io](https://crates.io/crates/thumper-cli)(即 `thump` 二进制)· **`thump`** 在 [PyPI](https://pypi.org/project/thump/)

---

## 相关项目

- [**korgex**](https://github.com/New1Direction/korgex) —— 跑在 thumper 之上的自主编程智能体
- [**korg**](https://github.com/New1Direction/korg) —— 记录每个智能体决策的、按因果排序的事件账本;两者一同部署时,thumper 的事件会汇入 korg 的账本
- [**korgchat**](https://github.com/New1Direction/korg/tree/main/apps/korgchat) —— 建立在同一本账本上的聊天产品

---

## 许可证

MIT 或 Apache-2.0,任选其一。
