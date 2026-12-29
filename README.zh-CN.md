<p align="center">
  <img src="assets/uuei-pulse.png" alt="UueiPulse Avatar" width="110" />
</p>

<h1 align="center">UueiPulse（由 uuei 打造）</h1>

<p align="center">
  <b>极致轻量化、安全可回溯的 Rust Windows 后台进程治理、智能内存瘦身与 AI 时代存储清理中枢</b><br/>
  <a href="README.md">English</a> · <a href="docs/ARCHITECTURE.md">架构设计</a> · <a href="docs/THREAT_MODEL.md">安全威胁模型</a>
</p>

---

## 核心能力一览

1. **智能内存瘦身（零卡顿）**
   - **温和模式（默认）**：自动保护前台活跃窗口与系统/用户白名单，仅对长时闲置后台进程修剪工作集 + 清理 Priority-0 低优先级待机页，并内置冷却防抖（Cooldown），避免频繁缺页反而卡顿。
   - **深度应急释放**：内存高水位（如 >85%）或手动一键触发完整待机页、修改页、系统文件缓存与物理内存合并释放。
2. **进程治理、自动 EcoQoS 能效降权与一键冰冻**
   - 自动为非前台后台进程启用 Windows 11/10 **效率模式（EcoQoS）**，切回前台毫秒级恢复满血；**无论移出规则、关闭开关还是程序退出，100% 自动恢复全部进程的原始优先级与节流标志**。
   - 支持通过 `NtSuspendProcess` 一键**冰冻**闲置重型软件（CPU 归零 + 可选压出内存），随时瞬间唤醒不丢现场。
   - 实时整合动态 NVIDIA NVML 显存统计，直击本地大模型显存占用。
3. **AI“影子进程”与孤儿进程雷达**
   - 基于内核 ETW（`Microsoft-Windows-Kernel-Process`）零轮询构建实时父子进程血缘图谱，即便父 IDE/终端早已退出且 PID 被系统回收，仍清楚记录来源。
   - 精准定位 Cursor、Claude Code/Desktop、Codex、Antigravity、VS Code、Ollama、ComfyUI 遗留的孤儿 MCP Server / `node.exe` / `uvx` / `python.exe` / Playwright 无头浏览器进程，四维打分 + 白话解释原因 + 宽限期倒计时 + `(PID, 启动时间, 镜像路径)` 三重校验防 PID 复用误杀。
4. **AI 时代 + 全场景极速安全磁盘清理**
   - **AI & 开发者体检**：覆盖 HuggingFace、Ollama（仅提示 30 天未用模型，绝不默认勾选）、LM Studio、PyTorch/CUDA、Cursor/Claude/Antigravity/VS Code 缓存、沉睡项目构建产物（`target` / `node_modules` / `.venv`，自动检测 Git 未提交改动），以及 **WSL2 / Docker `.vhdx` 虚拟磁盘膨胀检测与安全压缩指引**。
   - **系统与社区规则**：内置高速 `Winapp2.ini` 解析器（可直接导入 4,000+ 条社区规则）+ Windows Storage Sense (`VolumeCaches`) 集成 + 无损 SQLite `VACUUM` 压缩（操作前自动检测文件锁与 WAL）。
   - **秒级空间透视与文件锁雷达**：管理员模式直读 NTFS `$MFT` 秒级生成交互式大文件视图（非管理员自动无缝降级并行扫描）+ 多阶段 BLAKE3 极速查重 + Windows Restart Manager 文件占用追踪。
5. **简易 / 专家双模式 + 绝对安全五铁律**
   - 🟢 安全可重建 / 🟡 需人工确认 / 🔴 永久保护禁区（强制保护 AI Memories、Skills、Prompts、`.git`、用户文档与系统核心进程）。
   - 回收站优先（`FOF_ALLOWUNDO`）+ 跳过符号链接/目录联接防越界 + 白名单 Fail-Closed 安全熔断 + `operations.jsonl` 原子审计日志。

## 常用命令行与本地 MCP Server

```powershell
# 查看系统健康与 AI 影子进程概况
uuei-pulse status

# 预演温和内存瘦身（不实际修改）
uuei-pulse mem trim --mode gentle --dry-run

# 扫描 AI / MCP 孤儿影子进程
uuei-pulse shadow scan

# 扫描 AI 与开发者可清理存储
uuei-pulse clean scan

# 查明是谁锁住了指定文件
uuei-pulse disk locks C:\path\to\file.db

# 启动默认只读的本地 stdio MCP Server（供 AI 工具自查）
uuei-pulse mcp
```

## 许可协议

采用 **MIT / Apache-2.0** 双开源协议。Copyright © 2026 **uuei**。
