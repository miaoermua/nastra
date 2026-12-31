# 协作方式

## 分支与提交

- `main` 始终可用，不直接推送代码改动。
- 每个任务一个分支：`feat/…`、`fix/…`、`docs/…`。
- 提交信息用 Conventional Commits，例如 `feat(agent): add RestartUnit`。
- 一个 PR 只做一件事。

## 合并前

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

涉及 agent、认证、文件路径或磁盘的改动必须由维护者人工审查。

## 使用 AI 助手

允许使用，提交者对内容负责。AI 生成的改动同样走分支和审查，不直接合入 `main`。

适合交给小模型：测试用例、文档校对、翻译、重复的样板代码。
不适合：`nastra-agent`、认证、文件路径处理、任何会写磁盘的代码。

不要把密钥、令牌或内网地址写进仓库。
